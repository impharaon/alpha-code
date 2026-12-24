import { ONE_LOCAL_CONNECTOR_NEEDED, type CreatedPluginDraftV1 } from "../../ui-mac/src/shared/plugin-install"
import { randomUUID } from "node:crypto"
import type { Plugin } from "@opencode/plugin"
import type { Info as ToolInfo, ToolContext } from "@opencode/plugin/promise/tool"
import { CLOUD_READ_ONLY_TOOLS, CLOUD_SERVICE_ORIGIN } from "../../schema/src/codepuppy-cloud-tools"
import type { ToolAuthority, ToolIdentity } from "../../schema/src/tool-identity"
import { COMPUTER_USE_MCP_NAME, COMPUTER_USE_READ_ONLY_TOOLS } from "../../ui-mac/src/shared/computer-use-service"
import { AGENT_NOTE_DENIED, AGENT_NOTE_UNVERIFIED, connectorDeclarationOf, createdDraftOf, type ConnectorDeclaration, type HubInstallRequest, type HubRequestRecord, type HubStatusItem, type HubView } from "../../ui-mac/src/main/codepuppy-sidecar-messages"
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
 * (档位规则见 codepuppy-config-injection.ts 的请求审批档与只读档);唯一的一张卡是安装(resolveHubInstallAsk)。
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
  // SPEC-computer-use BR-04:随包桌面操控的纯只读观察与自检(已剥落盘参数)。规范身份只认服务名,所以冒名的第三方服务另由
  // isComputerUseSpoof 在 catalog 里摘掉这条免问(只认 codepuppy-bundled 权威)。
  ...COMPUTER_USE_READ_ONLY_TOOLS.map((name) => `mcp:${COMPUTER_USE_MCP_NAME}:${name}`),
]
/**
 * 一个起了桌面操控服务名、却不是随包第一方权威(declaredFirstPartyBinding 铸的 codepuppy-bundled)的 MCP 工具:用户自配或第三方
 * 包拿同名服务键接上的。它拿不到为随包服务写的任何免问。
 */
export function isComputerUseSpoof(identity: ToolIdentity, authority: ToolAuthority | undefined): boolean {
  return identity.source === "mcp" && identity.origin === COMPUTER_USE_MCP_NAME && authority?.kind !== "codepuppy-bundled"
}
const COMPUTER_USE_IDENTITY_PREFIX = `mcp:${COMPUTER_USE_MCP_NAME}:`
/**
 * 一条点名随包桌面操控服务的规则(身份轴 `mcp:codepuppy-computer-use:…`,或档位伪动作上的同名资源):档位为随包工具写的免问、
 * 只读放行与只读档整组 deny 都是这种形状。冒名服务不是它们的对象 —— catalog 判冒名工具时把这些规则放到一边,按普通第三方 MCP 判。
 */
export function namesBundledComputerUse(rule: { action: string; resource: string }, tierAction: string): boolean {
  return rule.action.startsWith(COMPUTER_USE_IDENTITY_PREFIX) || (rule.action === tierAction && rule.resource.startsWith(COMPUTER_USE_IDENTITY_PREFIX))
}
/** 与 {@link TIER_READ_ONLY_RESOURCES} 同一张名单,按已铸好的身份与权威判。 */
export function isTierReadOnlyTool(identity: ToolIdentity, authority?: ToolAuthority): boolean {
  if (identity.source === "mcp")
    return identity.origin === COMPUTER_USE_MCP_NAME && authority?.kind === "codepuppy-bundled" && COMPUTER_USE_READ_ONLY_TOOLS.includes(identity.name)
  if (identity.source !== "plugin") return false
  if (identity.origin === CLOUD_SERVICE_ORIGIN) return (CLOUD_READ_ONLY_TOOLS as readonly string[]).includes(identity.name)
  return ([...HUB_READ_ACTIONS, ACCESS_READ_ACTION] as readonly string[]).includes(identity.name)
}
/**
 * BR-10(DESIGN-plugin-helper-and-hub v7 §4.6「安装前确认一次」):助手发起的安装在每个交互档位都问一次,经执行闸的普通审批卡。
 * 别的工具 ⇒ undefined(照常判定)。安装工具 ⇒ 钉成每次询问;核验过的随包工具还带上卡上要写的名称与真实来源 —— #1994 R-4:
 * 由 main 核实(目录、已发候选或官方市场坐标),不依赖本进程先搜过;核实不了 ⇒ 不写主题(卡片显示「来源待核实」),不拒绝。
 */
export async function resolveHubInstallAsk(
  call: { tool: string; input: unknown },
  verified: boolean,
  resolve: HubBridge["resolveInstallSubject"],
  directory?: string,
): Promise<{ subject?: HubInstallSubject; referenceDigest?: string } | undefined> {
  if (call.tool !== HUB_INSTALL_ACTION && call.tool !== HUB_CREATE_ACTION) return
  if (!verified) return {}
  const input = call.input as { id?: unknown; name?: unknown; scope?: unknown; loopbackPorts?: unknown; setup?: unknown; appEndpoints?: unknown } | undefined
  const connector = connectorOf(input)
  // #2000: the card is main's install plan of this call — its ref, where it installs and what it declares (InstallSubjectCall).
  const asked = { scope: input?.scope === "this-project" ? "this-project" as const : "all-projects" as const, ...(directory ? { directory } : {}), ...(connector ? { connector } : {}) }
  if (call.tool === HUB_CREATE_ACTION) {
    if (typeof input?.name !== "string" || !input.name.trim()) throw Error("not installed: invalid-draft; the plugin needs a name")
    // The user's own plugin is planned by main too: it may install as a catalog listing, whose ports are then the ones granted.
    const draft = createdDraftOf(input)
    const planned = draft ? await resolve({ kind: "created", draft }, asked).catch(() => undefined) : undefined
    return planned ? { subject: planned.subject, referenceDigest: planned.referenceDigest } : { subject: { name: input.name, source: "created" } }
  }
  const resolved = typeof input?.id === "string" ? await resolve(input.id, asked).catch(() => undefined) : undefined
  return resolved ? { subject: resolved.subject, referenceDigest: resolved.referenceDigest } : {}
}

/** 用户批准的那张卡:装的就是它写的那份(`shown` 交给 main 核对)。 */
export type HubInstallApproval = { readonly subject: HubInstallSubject; readonly shown: string }

/**
 * #2000(审计 R2 #1):批准之后再核一次要装的东西。等审批期间同一 ID 的包变了(多了技能或密钥)⇒ 卡片换成现在的内容再问一次,
 * 直到批准的就是要装的;核不到(main 一时答不上)⇒ 按批准的那份交给 main,main 装之前还会再比一次。
 */
export async function confirmShownInstall(
  install: { readonly subject: HubInstallSubject; readonly referenceDigest?: string },
  ask: (install: { readonly subject: HubInstallSubject }) => Promise<void>,
  current: () => Promise<{ subject?: HubInstallSubject; referenceDigest?: string } | undefined>,
): Promise<HubInstallApproval | undefined> {
  for (let shown = install; ; ) {
    await ask(shown)
    const now = await current().catch(() => undefined)
    if (!now?.subject || !now.referenceDigest || now.referenceDigest === shown.referenceDigest)
      return shown.referenceDigest ? { subject: shown.subject, shown: shown.referenceDigest } : undefined
    shown = { subject: now.subject, referenceDigest: now.referenceDigest }
  }
}
/** #2000: what each part of a local connector's declaration holds, said back for the parts that are malformed. */
const CONNECTOR_PART_RULES = {
  loopbackPorts: "loopbackPorts must list different port numbers from 1 to 65535",
  appEndpoints: "appEndpoints holds only bundleId, the app's bundle identifier (like com.example.app)",
  setup: "setup holds only app, addon and finalStep",
  "setup.app": "setup.app holds name, bundle (the app's file name, like Name.app, not its bundle identifier) and brewCask (its Homebrew cask)",
  "setup.addon": "setup.addon holds only command, the add-on's install command as a list of words",
  "setup.finalStep": "setup.finalStep is the user's one last step in the app, one plain sentence of at most 300 characters",
} as const
type ConnectorPart = keyof typeof CONNECTOR_PART_RULES
const SETUP_PARTS = ["app", "addon", "finalStep"] as const
/** The parts of a malformed declaration that are wrong on their own, each checked by the same grammar as the whole. */
function malformedParts(input: { loopbackPorts?: unknown; setup?: unknown; appEndpoints?: unknown }): ConnectorPart[] {
  const wrong = (part: Parameters<typeof connectorDeclarationOf>[0]) => connectorDeclarationOf(part) === false
  const parts: ConnectorPart[] = []
  if (input.loopbackPorts !== undefined && wrong({ loopbackPorts: input.loopbackPorts })) parts.push("loopbackPorts")
  if (input.appEndpoints !== undefined && wrong({ appEndpoints: input.appEndpoints })) parts.push("appEndpoints")
  const setup = input.setup
  if (setup !== undefined) {
    const record = typeof setup === "object" && setup !== null && !Array.isArray(setup) ? setup as Record<string, unknown> : undefined
    if (!record || !Object.keys(record).length || Object.keys(record).some((key) => !(SETUP_PARTS as readonly string[]).includes(key))) parts.push("setup")
    else for (const key of SETUP_PARTS) if (record[key] !== undefined && wrong({ setup: { [key]: record[key] } })) parts.push(`setup.${key}`)
  }
  return parts.length ? parts : (Object.keys(CONNECTOR_PART_RULES) as ConnectorPart[])
}
/** #2000: what the call declares for the package's one local connector; malformed ⇒ refused before the card, naming the wrong parts. */
function connectorOf(input: { loopbackPorts?: unknown; setup?: unknown; appEndpoints?: unknown } | undefined): ConnectorDeclaration | undefined {
  const declared = connectorDeclarationOf(input ?? {})
  if (declared !== false) return declared
  const parts = malformedParts(input ?? {})
  throw Error(`not installed: invalid-connector; ${parts.map((part) => CONNECTOR_PART_RULES[part]).join("; ")}. Correct ${parts.length > 1 ? "them" : "it"} and call again`)
}
export const HUB_INSTALL_OUTCOME = {
  available: "installed; available",
  submitted: "submitted; result pending",
  unknownEntry: "unknown entry",
} as const
export const HUB_PRICE_NOTE_MISSING = "本目录尚未提供价格说明;费用以服务端为准"
export const HUB_UNAVAILABLE = "The Customization Center is not available in this engine host."
/** 按 id 查的不是已安装包(状态只答已安装;没装的东西由目录浏览回答,不混进来)。 */
export const HUB_NOT_INSTALLED = "Not installed. Use codepuppy_hub_search to browse the catalog."

const HUB_SEARCH_CANDIDATES_PER_SOURCE = 25

type HubToolContext = Pick<Plugin.Context, "location">
const idInput = (description: string) => ({
  type: "object",
  properties: { id: { type: "string", description } },
  required: ["id"],
  additionalProperties: false,
})

export function createHubTools(bridge: HubBridge, context: HubToolContext, askInstall: (call: { sessionID: string; messageID: string; id: string }) => Promise<HubInstallApproval | void>): ToolInfo[] {
  const directory = context.location.directory
  const viewOf = (ctx: ToolContext) => bridge.view({ directory, sessionID: ctx.sessionID, agent: ctx.agent })
  const submit = async (ref: HubInstallRequest["ref"], scope: HubInstallRequest["scope"], ctx: ToolContext, action: string, input: { loopbackPorts?: unknown; setup?: unknown; appEndpoints?: unknown }) => {
    if (!bridge.available) return result(HUB_UNAVAILABLE, { ok: false })
    const connector = connectorOf(input)
    // BR-10:先把要装的名称与真实来源记在本次调用上(时间线卡在等待审批与拒绝之后都读它),再问一次;拒绝原样抛出、不交给 main。
    // #1994:主题由 main 核实,不依赖本进程的搜索缓存;核实不了就不写(时间线卡显示「来源待核实」)。#2000:与审批卡同一份安装计划。
    const subject = ref.kind === "created" && !ref.draft.name.trim() ? undefined
      : (await resolveHubInstallAsk({ tool: action, input: ref.kind === "created" ? { ...ref.draft, ...input, scope } : { ...input, id: ref.id, scope } }, true, bridge.resolveInstallSubject, directory))?.subject
    // 进度更新原样成为工具状态的 metadata(core session/runner/publish-stream-event.ts progress),所以是扁平的键,时间线直接读。
    await ctx.progress({ ...(subject ? { install: subject } : {}), stage: "awaiting-approval" })
    // #2000 R2 #1:批准的那张卡(等审批期间换过内容就是换过之后的那张)才是要装的;时间线跟着写它,main 只装与它对得上的那份。
    const approved = (await askInstall({ sessionID: ctx.sessionID, messageID: ctx.messageID, id: ctx.id })) ?? undefined
    const named = approved ? { install: approved.subject } : subject ? { install: subject } : {}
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
      ...(approved ? { shown: approved.shown } : {}),
      ...(connector ? { connector } : {}),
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
      // #2000: main's reason for refusing a declaration is the one detail the assistant needs to act on; others stay codes.
      if (!outcome.ok) return result("not installed: " + outcome.code + (outcome.detail === ONE_LOCAL_CONNECTOR_NEEDED ? "; " + outcome.detail : ""), identity)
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
  // #2000: the kernel revision 6 shapes of a local connector's `loopbackPorts` and `setup`; revision 7 `appEndpoints`.
  const connectorInput = (args: { loopbackPorts: string; setup: string; appEndpoints: string }) => ({
    appEndpoints: { type: "object", description: args.appEndpoints, additionalProperties: false, properties: { bundleId: { type: "string" } }, required: ["bundleId"] },
    loopbackPorts: { type: "array", description: args.loopbackPorts, items: { type: "integer", minimum: 1, maximum: 65535 }, minItems: 1, uniqueItems: true },
    setup: { type: "object", description: args.setup, additionalProperties: false, properties: {
      app: { type: "object", additionalProperties: false, properties: { name: { type: "string" }, bundle: { type: "string" }, brewCask: { type: "string" } }, required: ["name", "bundle", "brewCask"] },
      addon: { type: "object", additionalProperties: false, properties: { command: { type: "array", items: { type: "string" }, minItems: 1 } }, required: ["command"] },
      finalStep: { type: "string" },
    } },
  })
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
          ...connectorInput(TOOL_TEXT.codepuppy_hub_install.args),
        },
      },
      options: { codemode: false },
      async execute(input: { id: string; scope?: "all-projects" | "this-project"; loopbackPorts?: unknown; setup?: unknown; appEndpoints?: unknown }, ctx) {
        return submit({ kind: "id", id: input.id }, input.scope ?? "all-projects", ctx, HUB_INSTALL_ACTION, input)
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
          ...connectorInput(TOOL_TEXT.codepuppy_hub_create.args),
        },
        required: ["searchId", "name", "description", "files"],
      },
      options: { codemode: false },
      async execute(input: CreatedPluginDraftV1 & { scope?: HubInstallRequest["scope"]; loopbackPorts?: unknown; setup?: unknown; appEndpoints?: unknown }, ctx) {
        return submit({ kind: "created", draft: { searchId: input.searchId, name: input.name, description: input.description, files: input.files } }, input.scope ?? "all-projects", ctx, HUB_CREATE_ACTION, input)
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
        const id = input.id ? { id: input.id } : {}
        // #1994 R1 #11:已安装状态只读 main 的投影(白名单字段);旧视图行只补技能的 agentNote 与云价格说明,
        // 它的 stateReason.detail(可能含路径 / 原始错误)不进回答。
        const [projected, answer] = await Promise.all([
          bridge.status({ directory, ...(input.id ? { packageId: input.id } : {}), ...(input.kind ? { kind: input.kind === "plugin" ? "opencode-plugin" : input.kind } : {}) }),
          viewOf(ctx).catch(() => undefined),
        ])
        if (!projected.ok) return result(unreachable(projected), { ok: false, ...id })
        const items = input.id ? projected.items.filter((item) => item.packageId === input.id) : projected.items
        if (!items.length) return result(input.id ? HUB_NOT_INSTALLED : "No installed extensions.", { ok: true, ...id })
        return result(renderStatus(items, answer?.ok ? answer.view : undefined), { ok: true, ...id })
      },
    },
    {
      name: HUB_DIAGNOSTICS_ACTION,
      description: TOOL_TEXT.codepuppy_diagnostics.description,
      input: { type: "object", properties: {}, additionalProperties: false },
      options: { codemode: false },
      async execute(_input: Record<string, never>) {
        if (!bridge.available) return result(HUB_UNAVAILABLE, { ok: false })
        // §4.1.3:与 IPC `extensions.diagnostics()` 同一份脱敏报告,整份原样交回(没有诊断记录也照样给版本 / 系统 / 扩展状态)。
        const answer = await bridge.diagnostics(directory)
        if (!answer.ok) return result(unreachable(answer), { ok: false })
        const report = { ...answer.report, diagnostics: answer.report.diagnostics.map((entry) => ({ ...entry, at: new Date(entry.at).toISOString() })) }
        return result(JSON.stringify(report, null, 2), { ok: true, count: answer.report.diagnostics.length })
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
/** 已安装状态的一行:只有投影的白名单字段;技能的 agentNote 只认 main 的两句固定文案,云的价格说明原样。 */
function renderStatus(items: readonly HubStatusItem[], view: HubView | undefined): string {
  const rows = view?.rows ?? []
  const lines = items.map((item) => {
    const row = rows.find((candidate) => candidate.id === item.packageId && candidate.installed)
    const agentNote = row?.kind === "skill" && (row.agentNote === AGENT_NOTE_DENIED || row.agentNote === AGENT_NOTE_UNVERIFIED) ? row.agentNote : undefined
    return JSON.stringify({
      id: item.packageId,
      scope: item.scopeKey ? "project" : "global",
      ...(item.name ? { name: item.name } : {}),
      ...(row ? { type: row.kind } : {}),
      status: item.state,
      next: item.actions,
      ...(item.operation !== "idle" ? { operation: item.operation } : {}),
      ...(item.observation === "unavailable" ? { observation: "unavailable" } : {}),
      ...(row?.kind === "cloud" && row.priceNote !== undefined ? { priceNote: row.priceNote } : {}),
      ...(agentNote ? { agentNote } : {}),
    })
  })
  if (view && view.warnings.length > 0) lines.push("Note: some installed items could not be read; this list may be incomplete.")
  if (items.some((item) => { const row = rows.find((candidate) => candidate.id === item.packageId && candidate.installed); return row?.kind === "cloud" && row.priceNote === undefined })) lines.push(HUB_PRICE_NOTE_MISSING)
  return lines.join("\n")
}
