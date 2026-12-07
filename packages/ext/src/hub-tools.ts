import type { CreatedPluginDraftV1 } from "../../ui-mac/src/shared/plugin-install"
import { randomUUID } from "node:crypto"
import type { Plugin } from "@opencode/plugin"
import type { Info as ToolInfo, ToolContext } from "@opencode/plugin/promise/tool"
import { AUTOMATION_PROFILES } from "../../schema/src/codepuppy-unattended"
import { CLOUD_READ_ONLY_TOOLS, CLOUD_SERVICE_ORIGIN } from "../../schema/src/codepuppy-cloud-tools"
import type { ToolIdentity } from "../../schema/src/tool-identity"
import type { HubInstallRequest, HubRequestRecord, HubStatusItem, HubView, HubViewRow } from "../../ui-mac/src/main/codepuppy-sidecar-messages"
import { TOOL_TEXT } from "./context-injection"
import type { BridgeFailure, HubBridge, HubInstallSubject } from "./hub-bridge"

export const HUB_INSTALL_ACTION = "codepuppy_hub_install"
export const HUB_CREATE_ACTION = "codepuppy_hub_create"
export const HUB_SEARCH_ACTION = "codepuppy_hub_search"
export const HUB_STATUS_ACTION = "codepuppy_hub_status"
/** #1994 AC-01:只读诊断(密钥遮盖失败的闭集字段)。 */
export const HUB_DIAGNOSTICS_ACTION = "codepuppy_diagnostics"
/**
 * BR-01 / BR-10(SPEC-plugin-helper-and-hub v5):助手的只读工具 —— 查找发目录 / 市场 / 注册表查询,状态读 main 的定制中心视图。
 * 两者都不做受模型控制的写入(查询词与参数只在内存里排序、筛选,结果编号由 main 随机铸)、不安装、不返回任何凭据;唯一的落盘
 * 是 main 刷新它自己验过签名的目录缓存(refreshRemoteCatalog,与定制中心页面同一次刷新,不吃模型输入)。交互档位里它们不问
 * (档位规则见 codepuppy-config-injection.ts 的请求审批档与只读档);唯一的一张卡是安装(hubInstallAsk)。
 */
export const HUB_READ_ACTIONS = [HUB_SEARCH_ACTION, HUB_STATUS_ACTION, HUB_DIAGNOSTICS_ACTION] as const
/** #1897(AC-09):登录态查询工具,同样只读、免费、不返回凭据。 */
export const ACCESS_READ_ACTION = "codepuppy_access"
/**
 * #1897(AC-09,D-11):交互「只读」与「请求审批」档不问的只读工具,按 canonical 身份写成权限规则的动作。随包扩展的只读工具
 * 不限来源(`plugin:*:<name>`,来源是扩展模块路径);免费的云状态查询只认原生云服务来源(`plugin:codepuppy-cloud:<name>`),
 * 第三方插件的同名工具来源不同、拿不到。付费云工具不在其列。
 */
export const TIER_READ_ONLY_RESOURCES: readonly string[] = [
  ...[...HUB_READ_ACTIONS, ACCESS_READ_ACTION].map((name) => `plugin:*:${name}`),
  ...CLOUD_READ_ONLY_TOOLS.map((name) => `plugin:${CLOUD_SERVICE_ORIGIN}:${name}`),
]
/** 与 {@link TIER_READ_ONLY_RESOURCES} 同一张名单,按已铸好的身份判。 */
export function isTierReadOnlyTool(identity: ToolIdentity): boolean {
  if (identity.source !== "plugin") return false
  if (identity.origin === CLOUD_SERVICE_ORIGIN) return (CLOUD_READ_ONLY_TOOLS as readonly string[]).includes(identity.name)
  return ([...HUB_READ_ACTIONS, ACCESS_READ_ACTION] as readonly string[]).includes(identity.name)
}
export function denyHubMutationForAutomation(agent: string, action: string) {
  if (action !== HUB_INSTALL_ACTION && action !== HUB_CREATE_ACTION) return
  if (Object.hasOwn(AUTOMATION_PROFILES, agent)) throw Error("Permission denied: " + action)
}
/**
 * BR-10(DESIGN-plugin-helper-and-hub v7 §4.6「安装前确认一次」):助手发起的安装在每个交互档位都问一次,经执行闸的普通审批卡。
 * 别的工具 ⇒ undefined(照常判定)。安装工具 ⇒ 钉成每次询问;核验过的随包工具还带上卡上要写的名称与真实来源 —— 本进程没从
 * main 的搜索里拿到过的编号无从写名,拒绝并请模型先搜索(搜过之后就认得)。
 */
export function hubInstallAsk(call: { tool: string; input: unknown }, verified: boolean, known: HubBridge["installSubject"]): { subject?: HubInstallSubject } | undefined {
  if (call.tool !== HUB_INSTALL_ACTION && call.tool !== HUB_CREATE_ACTION) return
  if (!verified) return {}
  const input = call.input as { id?: unknown; name?: unknown } | undefined
  if (call.tool === HUB_CREATE_ACTION) {
    if (typeof input?.name === "string" && input.name.trim()) return { subject: { name: input.name, source: "created" } }
    throw Error("not installed: invalid-draft; the plugin needs a name")
  }
  // #1994 R-4:本进程没搜过的 ID 不再拒绝 —— 卡片显示「来源待核实」;要名字就用 resolveHubInstallAsk 问 main。
  const subject = typeof input?.id === "string" ? known(input.id) : undefined
  return subject ? { subject } : {}
}

/**
 * #1994 R-4:{@link hubInstallAsk} 的异步版,主题由 main 核实(目录、已发候选或官方市场坐标),不依赖搜索缓存。
 * 交给 Lane C 在 `policy/index.ts` 的 execute.before 里替换同步调用;两段合并后同步版与 `installSubject` 一并删除。
 */
export async function resolveHubInstallAsk(
  call: { tool: string; input: unknown },
  verified: boolean,
  resolve: HubBridge["resolveInstallSubject"],
): Promise<{ subject?: HubInstallSubject } | undefined> {
  if (call.tool !== HUB_INSTALL_ACTION || !verified) return hubInstallAsk(call, verified, () => undefined)
  const input = call.input as { id?: unknown } | undefined
  const resolved = typeof input?.id === "string" ? await resolve(input.id).catch(() => undefined) : undefined
  return resolved ? { subject: resolved.subject } : {}
}
export const HUB_INSTALL_OUTCOME = {
  available: "installed; available",
  submitted: "submitted; result pending",
  unknownEntry: "unknown entry",
} as const
export const HUB_PRICE_NOTE_MISSING = "本目录尚未提供价格说明;费用以服务端为准"
export const HUB_UNAVAILABLE = "The Customization Center is not available in this engine host."

const HUB_SEARCH_CANDIDATES_PER_SOURCE = 25

type HubToolContext = Pick<Plugin.Context, "location">
const idInput = (description: string) => ({
  type: "object",
  properties: { id: { type: "string", description } },
  required: ["id"],
  additionalProperties: false,
})

export function createHubTools(bridge: HubBridge, context: HubToolContext, askInstall: (call: { sessionID: string; messageID: string; id: string }) => Promise<void>): ToolInfo[] {
  const directory = context.location.directory
  const viewOf = (ctx: ToolContext) => bridge.view({ directory, sessionID: ctx.sessionID, agent: ctx.agent })
  const submit = async (ref: HubInstallRequest["ref"], scope: HubInstallRequest["scope"], ctx: ToolContext, action: string) => {
    denyHubMutationForAutomation(ctx.agent, action)
    if (!bridge.available) return result(HUB_UNAVAILABLE, { ok: false })
    // BR-10:先把要装的名称与真实来源记在本次调用上(时间线卡在等待审批与拒绝之后都读它),再问一次;拒绝原样抛出、不交给 main。
    // #1994:主题由 main 核实,不依赖本进程的搜索缓存;核实不了就不写(时间线卡显示「来源待核实」)。
    const subject = ref.kind === "created" ? (ref.draft.name.trim() ? { name: ref.draft.name, source: "created" as const } : undefined) : (await bridge.resolveInstallSubject(ref.id).catch(() => undefined))?.subject
    const named = subject ? { install: subject } : {}
    // 进度更新原样成为工具状态的 metadata(core session/runner/publish-llm-event.ts progress),所以是扁平的键,时间线直接读。
    await ctx.progress({ ...named, stage: "awaiting-approval" })
    await askInstall({ sessionID: ctx.sessionID, messageID: ctx.messageID, id: ctx.id })
    const requestId = randomUUID().replaceAll("-", "")
    const metadata = { ...named, requestId, stage: "submitted" }
    await ctx.progress(metadata)
    const accepted = await bridge.install({
      requestId,
      directory,
      sessionID: ctx.sessionID,
      agent: ctx.agent,
      ref,
      scope,
    })
    if (!accepted.ok)
      return result(
        accepted.reason === "timeout" ? HUB_INSTALL_OUTCOME.submitted : "not installed: " + accepted.detail,
        metadata,
      )
    while (!ctx.signal.aborted) {
      const answer = await bridge.request(requestId)
      if (!answer.ok || !answer.record) return result(HUB_INSTALL_OUTCOME.submitted, metadata)
      const record = answer.record
      if (record.stage === "submitted") {
        await new Promise<void>((resolve) => {
          const timer = setTimeout(done, 100)
          function done() {
            clearTimeout(timer)
            ctx.signal.removeEventListener("abort", done)
            resolve()
          }
          ctx.signal.addEventListener("abort", done, { once: true })
        })
        continue
      }
      const outcome = record.outcome
      const identity = {
        ...metadata,
        stage: record.stage,
        ...(record.packageId ? { packageId: record.packageId } : {}),
      }
      if (!outcome) return result(HUB_INSTALL_OUTCOME.submitted, identity)
      if (!outcome.ok) return result("not installed: " + outcome.code, identity)
      const after = await viewOf(ctx)
      const rows = after.ok
        ? after.view.rows.filter(
            (row) =>
              row.id === outcome.packageId ||
              outcome.installed.some((entry) => row.name === entry.hostName && row.kind === entry.kind),
          )
        : []
      const authorization = await bridge.packageAuthorization(outcome.packageId)
      const items = authorization.ok ? authorization.items : []
      const login = items.find(item => item.kind === "mcp-oauth" && !item.authenticated && item.status === "needs_auth")
      const token = items.find(item => (item.kind === "secret" && !item.saved || item.kind === "option" && item.required && !item.configured))
      // #1994:先读 main 的唯一投影;读不到再用下面的旧推导。
      const projected = await bridge.status({ directory, packageId: outcome.packageId }).catch(() => undefined)
      const projection = projected?.ok ? projected.items.find((item) => item.packageId === outcome.packageId) : undefined
      if (projection && !outcome.alreadyInstalled) return result(statusSentence(projection), { ...identity, state: projection.state })
      const state = login ? "installed; needs login: " + login.serviceName
        : token ? (token.kind === "option" ? "installed; needs configuration: " : "installed; needs token: ") + token.serviceName
        : outcome.alreadyInstalled
        ? "already installed"
        : outcome.notRunning.length
          ? "installed; partly running: " +
            outcome.notRunning.map((item) => item.sourceName + ": " + item.reason).join(", ")
          : rows.length && rows.every((row) => row.state === "available")
            ? HUB_INSTALL_OUTCOME.available
            : "installed; loading pending: " +
              (rows.find((row) => row.state !== "available")?.stateReason?.detail ??
                "engine state is not available")
      return result(state, identity)
    }
    return result(HUB_INSTALL_OUTCOME.submitted, metadata)
  }
  const scopeInput = {
    type: "string", description: TOOL_TEXT.codepuppy_hub_install.args.scope,
    enum: ["all-projects", "this-project"],
  }
  return [
    {
      name: HUB_SEARCH_ACTION,
      description: TOOL_TEXT.codepuppy_hub_search.description,
      input: {
        type: "object",
        properties: { query: { type: "string", description: TOOL_TEXT.codepuppy_hub_search.args.query } },
        required: ["query"],
        additionalProperties: false,
      },
      options: { codemode: false },
      async execute(input: { query: string }) {
        if (!bridge.available) return result(HUB_UNAVAILABLE, { ok: false })
        const answer = await bridge.search({ directory, query: input.query })
        if (!answer.ok) return result(unreachable(answer), { ok: false })
        const counts = new Map<string, number>()
        const candidates = answer.result.candidates.filter(candidate => {
          const count = counts.get(candidate.source) ?? 0
          counts.set(candidate.source, count + 1)
          return count < HUB_SEARCH_CANDIDATES_PER_SOURCE
        })
        return result(JSON.stringify({ ...answer.result, candidates }), { searchId: answer.result.searchId })
      },
    },
    {
      name: HUB_INSTALL_ACTION,
      description: TOOL_TEXT.codepuppy_hub_install.description,
      input: {
        ...idInput(TOOL_TEXT.codepuppy_hub_install.args.id),
        properties: {
          id: { type: "string", description: TOOL_TEXT.codepuppy_hub_install.args.id },
          scope: scopeInput,
        },
      },
      options: { codemode: false },
      async execute(input: { id: string; scope?: "all-projects" | "this-project" }, ctx) {
        return submit({ kind: "id", id: input.id }, input.scope ?? "all-projects", ctx, HUB_INSTALL_ACTION)
      },
    },
    {
      name: HUB_CREATE_ACTION,
      description: TOOL_TEXT.codepuppy_hub_create.description,
      input: {
        type: "object", additionalProperties: false,
        properties: {
          searchId: { type: "string", description: TOOL_TEXT.codepuppy_hub_create.args.searchId },
          name: { type: "string", description: TOOL_TEXT.codepuppy_hub_create.args.name },
          description: { type: "string", description: TOOL_TEXT.codepuppy_hub_create.args.description },
          files: { type: "array", description: TOOL_TEXT.codepuppy_hub_create.args.files, items: {
            type: "object", properties: { path: { type: "string" }, text: { type: "string" } }, required: ["path", "text"], additionalProperties: false,
          } },
          scope: scopeInput,
        },
        required: ["searchId", "name", "description", "files"],
      },
      options: { codemode: false },
      async execute(input: CreatedPluginDraftV1 & { scope?: HubInstallRequest["scope"] }, ctx) {
        return submit({ kind: "created", draft: { searchId: input.searchId, name: input.name, description: input.description, files: input.files } }, input.scope ?? "all-projects", ctx, HUB_CREATE_ACTION)
      },
    },
    {
      name: HUB_STATUS_ACTION,
      description: TOOL_TEXT.codepuppy_hub_status.description,
      input: {
        type: "object",
        properties: {
          id: { type: "string", description: TOOL_TEXT.codepuppy_hub_status.args.id },
          kind: { type: "string", enum: ["mcp", "skill", "agent", "command", "plugin"], description: TOOL_TEXT.codepuppy_hub_status.args.kind },
        },
        additionalProperties: false,
      },
      options: { codemode: false },
      async execute(input: { id?: string; kind?: string }, ctx) {
        if (!bridge.available) return result(HUB_UNAVAILABLE, { ok: false })
        const [answer, projected] = await Promise.all([
          viewOf(ctx),
          bridge.status({ directory, ...(input.id ? { packageId: input.id } : {}), ...(input.kind ? { kind: input.kind === "plugin" ? "opencode-plugin" : input.kind } : {}) }).catch(() => undefined),
        ])
        if (!answer.ok) return result(unreachable(answer), { ok: false, ...(input.id ? { id: input.id } : {}) })
        const states = new Map((projected?.ok ? projected.items : []).map((item) => [item.packageId, item]))
        const rows = input.id
          ? answer.view.rows.filter((row) => row.id === input.id)
          : answer.view.rows.filter((row) => row.installed && (!input.kind || states.has(row.id)))
        return result(rows.length ? renderRows(answer.view, rows, states) : input.id ? HUB_INSTALL_OUTCOME.unknownEntry : "No installed extensions.", {
          ok: true,
          ...(input.id ? { id: input.id } : {}),
        })
      },
    },
    {
      name: HUB_DIAGNOSTICS_ACTION,
      description: TOOL_TEXT.codepuppy_diagnostics.description,
      input: { type: "object", properties: {}, additionalProperties: false },
      options: { codemode: false },
      async execute(_input: Record<string, never>) {
        if (!bridge.available) return result(HUB_UNAVAILABLE, { ok: false })
        const answer = await bridge.diagnostics()
        if (!answer.ok) return result(unreachable(answer), { ok: false })
        if (!answer.entries.length) return result("No recent diagnostics.", { ok: true, count: 0 })
        return result(answer.entries.map((entry) => JSON.stringify({ at: new Date(entry.at).toISOString(), event: entry.event, phase: entry.phase, errorCode: entry.errorCode, sourceKind: entry.sourceKind, outcome: entry.outcome, ...(entry.tool ? { tool: entry.tool } : {}) })).join("\n"), { ok: true, count: answer.entries.length })
      },
    },
  ]
}

function result(content: string, metadata: Record<string, unknown>) {
  return { content, metadata }
}

function unreachable(failure: BridgeFailure): string {
  return `the Customization Center could not answer (${failure.detail})`
}

/** 给人 / agent 读的原因短句(§2.1 codepuppy_hub_status 行)。 */
function reasonText(row: HubViewRow): string {
  const detail = row.stateReason?.detail
  const code = row.stateReason?.code
  switch (code) {
    case undefined:
      return ""
    case "disabled":
      return "disabled by policy"
    case "reload-waiting":
      return `waiting: ${detail ?? "queued"}`
    case "reload-failed":
      return `last reload failed: ${detail ?? "unknown reason"}`
    case "not-loaded":
      return `not loaded in this directory: ${detail ?? "unknown reason"}`
    case "cloud-connection":
      return `cloud connection: ${detail ?? "unknown reason"}`
    case "cloud-tools":
      return `cloud tool list: ${detail ?? "unknown reason"}`
    case "cloud-policy":
      return `cloud tool policy: ${detail ?? "unknown reason"}`
  }
  const exhaustive: never = code
  return exhaustive
}

/** #1994:投影的状态词 ⇒ 给 agent 的一句话(下一步动作照抄投影的 actions)。 */
const STATUS_SENTENCE: Record<string, string> = {
  enabled: HUB_INSTALL_OUTCOME.available,
  needs_config: "installed; needs configuration",
  needs_auth: "installed; needs login",
  authorized_disconnected: "installed; authorized but its tools are not connected",
  startup_isolated: "installed; isolated after a startup failure",
  connecting: "installed; connecting",
  error: "installed; error",
  disabled: "installed; disabled",
  unknown: "installed; state not observed yet",
  not_installed: "not installed",
}
function statusSentence(item: HubStatusItem): string {
  const sentence = STATUS_SENTENCE[item.state] ?? "installed; " + item.state
  return item.actions.length && item.state !== "enabled" ? `${sentence} (next: ${item.actions.join(", ")})` : sentence
}

/** 一行一条 JSON(只含视图字段);云条目缺价格说明时末尾固定缺项句;main 的 warnings 不原样外发(可能带内部细节),只说视图可能不全。 */
function renderRows(view: HubView, rows: HubViewRow[], states: ReadonlyMap<string, HubStatusItem> = new Map()): string {
  if (rows.length === 0) return "No matching entries."
  const lines = rows.map((row) =>
    JSON.stringify({
      id: row.id,
      scope: row.scope ?? "not installed",
      name: row.displayName,
      type: row.kind,
      description: row.description,
      installed: row.installed,
      enabled: row.enabled,
      state: row.state,
      ...(row.stateReason ? { reason: reasonText(row) } : {}),
      authorization: row.authorization,
      ...(row.priceNote !== undefined ? { priceNote: row.priceNote } : {}),
      ...(row.agentNote ? { agentNote: row.agentNote } : {}),
      ...(states.get(row.id) ? { status: states.get(row.id)!.state, next: states.get(row.id)!.actions } : {}),
    }),
  )
  if (view.warnings.length > 0) lines.push("Note: some installed items could not be read; this list may be incomplete.")
  if (rows.some((row) => row.kind === "cloud" && row.priceNote === undefined)) lines.push(HUB_PRICE_NOTE_MISSING)
  return lines.join("\n")
}
