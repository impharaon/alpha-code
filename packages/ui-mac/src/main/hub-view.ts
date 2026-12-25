import { buildPackageManagerControlReply, buildWriteScopeReply, type PackageManagerControlHandler, type WriteScopeRequest, type WriteScopeReply } from "../../../ext/host/main/codepuppy-sidecar-messages"
import type { VideoBridgeRequest, VideoBridgeReply } from "../../../ext/host/shared/video-understanding"
import type { CloudAccessStateV1, CloudCallReply, CloudCallRequest, CloudRunReady } from "../../../ext/host/shared/cloud-native-bridge"
import { linkedPluginSourceGap } from "./plugin-package-config"
import { networkEgressActivity, type NetworkInspection } from "../../../ext/host/main/network-egress-activity"
import { accountSignInNeeded, type PackageAuthorizationResultV1 } from "../shared/package-admission"
import type { InstallOutcomeV1 } from "../../../ext/host/shared/plugin-install"
import type { InstallSubjectV1, SourceSearchResultV1 } from "./plugin-sources"
import { unattendedRuns } from "../../../ext/host/main/codepuppy-unattended"
// REQ-234 `#1529`(基线 §2.2 / §2.5,不变量 I4)—— 「已安装 / 待重载 / 可用」的**唯一权威**。
//
// 定制中心(经 IPC `ext-hub-view`)与 agent 工具(经 parentPort `codepuppy.hub.view.request`)读的都是本模块对同一个
// `(id, scope, directory)` **即时**算出的同一档:没有缓存、没有中间文件,账本被谁改了下一次查询自然读到。
//
// 视图 = 已验 catalog 的可安装视图(installableCatalogEntries)∪ 该目录的安装行(ext-inventory:global 账本 + 该项目账本)。
// 每个安装行:
//   desiredState = disabled           ⇒ installed(原因 disabled;不承诺可用)
//   本目录即时核验通过                ⇒ available
//   否则                              ⇒ reload-pending,原因按序:在途重载(reload-coordinator)⇒ 即时核验没过的细节
//                                        (云条目除外,见下)
// 核验按种类(全部带 directory,全部可失败;**核不了 = 不标 available**):
// (`#1667`:OpenCode 2 的 `/api/*` 路由,目录经 `location[directory]` 选 Location)
//   mcp(global)  该目录 `/api/mcp` 里 name 那一项 = connected(verifyInstalledMcp)
//   mcp(project) 既有 D-scoped 判据 = active(信任门 + probeProjectMcpActivation)
//   cloud        云能力就绪(主进程的 CloudAccessState === "ready")∧ tool-policy inventory 里云服务的原生
//                `cloud_dispatch` 在列且 enabled(#1897 D-12;原判据是云 MCP connected,随云 MCP 退役)。没有重载环节:
//                核验不过时**最高 installed**,原因写明缺的是登录还是工具,不出重载入口、不取在途重载的原因
//   skill        GET /api/skill 有同名,且 path 落在 main 为它安装的目录里(generation live 目录,
//                否则账本根下的 skills/<name>)—— 身份,不只名字
//   agent        GET /api/agent 有同名(id 或 name)且没有 disabled
//   command      GET /api/command 有同名
//   其它种类      核不了 —— 落 installed + 原因(重载修不好「没有判据」),不出重载入口(`#1531`)
//   MCP 要授权    needs_auth / needs_client_registration 同上:installed + 原状态词,不出重载入口(`#1531`)
//   MCP 准备中    pending(引擎后台启动中)同上;后台重连时细节附上次失败(`#1563`)
//
// 状态词与会话无关(I4)。会话 / agent 的权限只进 ext 侧应答的 agentNote,且只对技能行。

import { pluginInstructionDefinition, entrySecretNeeds, type DeclaredToolV2 } from "@codepuppy/kernel"
import { realpathSync } from "node:fs"
import { isAbsolute, join, relative } from "node:path"
import { engineClient, type EngineClient } from "./engine-client"
import { pluginsLoaded } from "../shared/engine-plugins-loaded"
import type { EngineConnection } from "../../../ext/host/main/engine-authorization"
import type { CatalogEntry } from "../renderer/extensions/catalog-types"
import { installableCatalogEntries, installableCatalogPackages } from "../renderer/extensions/catalog-installable-view"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import { readPackageLedgerStateV1 } from "./packages-store/queries"
import type { NativeFileState } from "../../../schema/src/codepuppy-project-config"
import { packageAppliesAt } from "./package-mcp-activation"
import type { PackageGraphV1 } from "../shared/installed-package-view"
import { installedPackages, packageNodeRecord } from "./packages-store/queries"
import { buildPackageAuthorizationReply, buildPackageLanguageOpen, type PackageLanguageStatusMessage, AGENT_NOTE_DENIED, AGENT_NOTE_UNVERIFIED, buildHubRequestReply, buildSourcesSearchReply, buildHubInstallReply, type HubInstallRequest, buildHubViewReply, buildNativeFileSyncReply, type NativeFileSync, isCodePuppySidecarMessage, isHubRequestId, parseCodePuppySidecarInbound, type CodePuppySidecarOutbound, type HubRequestRecord, type HubStateReason, type HubView, type HubViewRow, buildHubStatusReply, buildHubDiagnosticsReply, buildHubInstallSubjectReply, type HubStatusItem, type HubDiagnosticEntry, type HubInstallSubjectRequestMessage, type InstallSubjectCall } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { CLOUD_SERVICE_ORIGIN } from "../../../schema/src/codepuppy-cloud-tools"
import { parseFailureCode } from "../../../schema/src/codepuppy-net-failure"
import { collectInventory, type InventoryCatalogInput, type InventoryRow } from "./ext-inventory"
import { type McpVerification, verifyInstalledMcp } from "./ext-mcp-activation"


import type { ReloadCoordinator } from "./reload-coordinator"
import { createToolPolicyClient } from "./tool-policy-client"
import type { ToolPolicyInventoryToolV1 } from "../../../ext/host/shared/tool-policy-wire"
import type { HostCodeRuntimeView } from "../../../ext/host/shared/host-code"
import {
  aggregateReadiness,
  decodeDiagnosticsReport,
  hostCodeReadiness,
  projectExtensionDisplay,
  type ConnectorAuthFailure,
  type ExtensionComponentKind,
  type ExtensionComponentStatus,
  type ExtensionDiagnosticsReport,
  type ExtensionReadiness,
  type ExtensionStatusProjectionV1,
  type ExtensionStatusQuery,
  type PackageOperation,
  type PackageOperationKind,
  type PackageScopeKey,
} from "../../../ext/host/shared/extension-status-projection"

/** Display-only metadata: declarations never become executable schemas or permission authority. */
export function connectorToolPresentation(declared: readonly DeclaredToolV2[] | undefined, live: readonly ToolPolicyInventoryToolV1[] | undefined, descriptions?: Readonly<Record<string, string>>): ExtensionComponentStatus["tools"] {
  if (!live) return declared?.map(tool => ({ name: tool.name, title: tool.title, description: descriptions?.[tool.name] ?? tool.description, annotations: { readOnlyHint: tool.readOnlyHint, destructiveHint: tool.destructiveHint }, risk: tool.destructiveHint === true ? "high" : "mid" }))
  return live.map(tool => {
    const copy = declared?.find(item => item.name === tool.identity.name)
    const annotations = { readOnlyHint: copy?.readOnlyHint, destructiveHint: copy?.destructiveHint, ...tool.annotations }
    return { name: tool.identity.name, title: tool.title || copy?.title, description: descriptions?.[tool.identity.name] ?? ("description" in tool && typeof tool.description === "string" ? tool.description : copy?.description), annotations,
      risk: copy?.destructiveHint === true || annotations.destructiveHint === true ? "high" : tool.authority.kind !== "not-asserted" && annotations.readOnlyHint === true ? "low" : "mid" }
  })
}

/** 云表单派发的原生工具名(#1897;`CLOUD_NATIVE_TOOLS` 的一员,hub-view.test.ts 钉住)。 */
export const CLOUD_DISPATCH_TOOL = "cloud_dispatch"

export type HubViewDeps = {
  /** 已验 catalog(remote/cache 验签 → 随包快照),与 governance 只读查询同一个 resolve 面(ext-ipc 的 resolveEffectiveCatalog)。
   *  `packages` = main 评估过的签名包视图(同一次刷新的 packageViews;随包快照没有)。 */
  resolveCatalog(): Promise<(InventoryCatalogInput & { packages?: CatalogPackageViewV1[] }) | null>
  advisoryBlocked(): ReadonlySet<string>
  seedDir: string | null
  globalRoot(): string
  /** 与 IPC 同口径的项目解析;不是项目 ⇒ 只读 global 账本。 */
  projectEntry(directory: string): { ok: true; projectDir: string; root: string } | { ok: false; reason: string }
  /** renderer 不在项目里时用的目录:引擎的初始工作区。 */
  defaultDirectory(): string
  /** 项目 MCP 的既有 D-scoped 判据(信任门 + probeProjectMcpActivation);`active` 才算可用。 */
  projectMcpState(name: string, projectDir: string): Promise<string>
  awaitServer(): Promise<EngineConnection>
  mcpDependencyError(directory: string, name: string): string | undefined
  /** #1994 §4.3.1:逐包用户 / 助手操作的唯一账本;缺席(测试宿主)= 全部 idle。重载在途**不是**卡片状态输入。 */
  operations?: ActivePackageOperations
  /** #1994 §4.3.1:包的前置条件(密钥 / 选项 / 连接器账户)与 host-code 运行态;缺席 = 无此事实。 */
  packageAuthorization?(packageId: string, scopeKey: string): Promise<PackageAuthorizationResultV1>
  hostCodeView?(directory?: string): readonly HostCodeRuntimeView[]
  /** #1994 D-1:main 跟踪到的 OAuth 尝试终态(componentKey → 失败);缺席 = 无。 */
  authFailure?(key: PackageScopeKey, componentId: string): ConnectorAuthFailure | undefined
  /** #1897:主进程的云能力就绪态;缺席(测试宿主)⇒ logged-out。 */
  cloudAccess?(): CloudAccessStateV1
  /** #1994 §4.3.1:引擎**明确报告失败**的那次重载(reload-coordinator 的 `reload-failed`,按组件 id 归属)。在途或等待中的重载
   *  不是卡片输入,这里只给失败;缺席 = 无。 */
  reloadFailure?(directory: string, componentId: string): HubStateReason | undefined
  fetch?: typeof fetch
  timeoutMs?: number
}

export type HubAgentViewRequest = { directory: string; sessionID?: string; agent?: string; query?: string }

export type HubViewService = {
  /** 定制中心:只按目录(renderer 从不发送会话字段)。 */
  view(directory?: string): Promise<HubView>
  /** agent 工具:同一份计算 + 技能行的 agentNote + query 过滤。 */
  viewForAgent(request: HubAgentViewRequest): Promise<HubView>
  /** #1994 §4.3.1:已装包的唯一状态投影(列表、详情、问题提醒、codepuppy_hub_status 同读)。 */
  status(query?: ExtensionStatusQuery): Promise<ExtensionStatusProjectionV1[]>
}

type Verdict = { ok: true } | { ok: false; detail: string; code?: HubStateReason["code"] }

/** 原因细节:状态词原样;后台重连中的 pending 附上一次失败(`#1563`)。 */
const mcpDetail = (label: string, status: McpVerification) =>
  status.status === "pending" && status.lastFailure
    ? `${label} pending (last failure: ${status.lastFailure})`
    : `${label} ${status.status}`
type Read = { ok: true; items: Record<string, unknown>[] } | { ok: false; detail: string }

const DEFAULT_TIMEOUT_MS = 5_000

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value)
}

function withTimeout<T>(promise: Promise<T>, ms: number, label: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout>
  return Promise.race([
    promise.finally(() => clearTimeout(timer)),
    new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(label)), ms)
    }),
  ])
}

function authorizationOf(entry: CatalogEntry | undefined, byId: ReadonlyMap<string, CatalogEntry>): string {
  if (!entry) return "none"
  if (entry.type === "cloud") return "platform-login"
  const vars = new Set<string>()
  const add = (e: CatalogEntry | undefined) => {
    if (e?.installSpec?.kind === "mcp") for (const v of e.installSpec.requiredEnvVars ?? []) vars.add(v)
  }
  if (entry.type === "bundle") for (const item of entry.bundleItems ?? []) add(byId.get(item.catalogEntryId))
  else add(entry)
  return vars.size > 0 ? `secret:${[...vars].sort().join(",")}` : "none"
}

/** location 是否落在 dir 之内(两侧都 realpath;读不出 = 否)。 */
function isInside(location: string, dir: string): boolean {
  try {
    const rel = relative(realpathSync(dir), realpathSync(location))
    return rel !== "" && !rel.startsWith("..") && !isAbsolute(rel)
  } catch {
    return false
  }
}

/** 与上游 `@opencode-ai/core/util/wildcard` 的 `match` 同一规则(ui-mac 不依赖 core 包;
 *  逐用例对照见 hub-view.test.ts 的 parity 用例)。 */
export function wildcardMatch(input: string, pattern: string): boolean {
  const normalized = input.replaceAll("\\", "/")
  let escaped = pattern
    .replaceAll("\\", "/")
    .replace(/[.+^${}()|[\]\\]/g, "\\$&")
    .replace(/\*/g, ".*")
    .replace(/\?/g, ".")
  if (escaped.endsWith(" .*")) escaped = escaped.slice(0, -3) + "( .*)?"
  return new RegExp("^" + escaped + "$", process.platform === "win32" ? "si" : "s").test(normalized)
}

/** `#1667`:OpenCode 2 的权限规则 `{ action, resource, effect }`(`packages/schema/src/permission.ts` 的 `Permission.Rule`)。 */
type Rule = { action: string; resource: string; effect: string }
function asRuleset(value: unknown): Rule[] | undefined {
  if (!Array.isArray(value)) return
  const rules: Rule[] = []
  for (const rule of value) {
    if (!isRecord(rule) || typeof rule.action !== "string" || typeof rule.resource !== "string" || typeof rule.effect !== "string")
      return
    rules.push({ action: rule.action, resource: rule.resource, effect: rule.effect })
  }
  return rules
}

/** 引擎的求值:agent ruleset ++ session ruleset 扁平拼接,findLast(`packages/core/src/permission.ts` 的 `evaluate`)。 */
export function skillActionFor(name: string, agentRules: readonly Rule[], sessionRules: readonly Rule[]): string {
  const rule = [...agentRules, ...sessionRules].findLast(
    (r) => wildcardMatch("skill", r.action) && wildcardMatch(name, r.resource),
  )
  return rule?.effect ?? "ask"
}

function packageRowsFor(views: CatalogPackageViewV1[], rows: HubViewRow[], graphs: PackageGraphV1[], directory: string, root: string): HubViewRow[] {
  const definitions = views.filter(view => !rows.some(row => row.id === view.catalogId)).map((view) => ({
    id: view.catalogId, name: view.catalogId, kind: "package", displayName: view.presentation.displayName, description: view.presentation.description,
    authorization: view.prerequisites.items.length ? "secret:" + view.prerequisites.items.map((item) => item.prerequisiteId).sort().join(",") : "none",
    ...(view.cloud ? { priceNote: priceNoteFor(view) } : {}),
  }))
  for (const graph of graphs.filter((graph) => !views.some((view) => view.catalogId === graph.packageId) && !rows.some(row => row.id === graph.packageId))) definitions.push({
    id: graph.packageId, name: graph.packageId, kind: "package", displayName: graph.displayName ?? graph.root.name, description: "",
    authorization: graph.declarations?.some((entry) => entry.secretNeeds.length) ? "secret:" + graph.declarations.flatMap((entry) => entry.secretNeeds.map((need) => need.needId)).join(",") : "none",
  })
  return definitions.map((base): HubViewRow => {
    const graph = graphs.find((item) => item.packageId === base.id)
    if (!graph) return { ...base, scope: null, installed: false, enabled: false, state: "not-installed" }
    const components = [graph.root, ...graph.children].filter(node => node.kind !== "bundle").map((node) => ({
      node,
      row: rows.find((row) => row.scope === (graph.effect?.kind === "project" ? "project" : "global") && row.kind === node.kind && row.name === node.name),
    }))
    const enabled = components.every((component) => component.row?.enabled === true)
    if (!packageAppliesAt(graph, directory))
      return { ...base, scope: "global", installed: true, enabled, state: "installed", stateReason: { code: "not-loaded", detail: "This package applies to another project" } }
    // DESIGN-local-plugin-install §4.16 / BR-11: a linked package whose printed directory went away names that dependency.
    const gap = linkedPluginSourceGap(root, graph)
    if (gap) return { ...base, scope: "global", installed: true, enabled, state: "installed", stateReason: { code: "not-loaded", detail: gap } }
    const blocking = components.find((component) => component.row?.state !== "available")
    if (!blocking) return { ...base, scope: "global", installed: true, enabled, state: "available" }
    const label = `${blocking.node.kind} ${blocking.node.name}`
    if (!blocking.row)
      return { ...base, scope: "global", installed: true, enabled, state: "installed", stateReason: { code: "not-loaded", detail: `${label}: not in the install ledger` } }
    const reason = blocking.row.stateReason
    const state = blocking.row.state === "reload-pending" ? "reload-pending" : "installed"
    return {
      ...base,
      scope: "global",
      installed: true,
      enabled,
      state,
      ...(reason ? { stateReason: { code: reason.code, ...(reason.code === "not-loaded" ? { detail: `${label}: ${reason.detail ?? "not loaded"}` } : reason.detail ? { detail: reason.detail } : {}) } } : {}),
    }
  })
}

/** REQ-235 的结算说明,沿用云表单文案。目录的预留额是美元,而钱只写人民币(INT-web-ux-greenfield I-22),所以不写金额。 */
function priceNoteFor(view: CatalogPackageViewV1 | undefined) {
  return view?.cloud && "holdUsd" in view.cloud ? "按实际用量结算;失败时已产生的费用仍会结算。" : undefined
}


// ── #1994 §4.3.1 ActivePackageOperations ────────────────────────────────────────────────────────
//
// main 唯一的短期操作账本:key = (目标, scopeKey);已装包用 packageId,落库前的目录 / 市场 / 候选安装用 installRefKey,
// 提交瞬间经 bind 原子改绑到 packageId。只有真正开始执行的变更置非 idle;每包串行;同一 requestId 加入同一结果。
// 后台核验、重载、host-code 换代都不经过这里,所以它们**不可能**让任何包转圈。

const IDLE: PackageOperation = { kind: "idle" }
const NOT_APPLICABLE: ExtensionReadiness = { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "not_applicable" }

export type ActivePackageOperations = {
  get(key: PackageScopeKey): PackageOperation
  /** 目录浏览:落库前 installRefKey 上的安装(只让被点的那张目录卡片显示「正在安装」)。 */
  pendingInstalls(): readonly { installRefKey: string; scopeKey: string; operation: PackageOperation }[]
  run<T>(
    target: { targetKey: string; scopeKey: string },
    kind: PackageOperationKind,
    fn: (bind: (packageId: string) => void, operationId: string) => Promise<T>,
    requestId?: string,
  ): Promise<T>
  onChange(listener: () => void): () => void
}

export function createActivePackageOperations(now: () => number = Date.now): ActivePackageOperations {
  const active = new Map<string, Exclude<PackageOperation, { kind: "idle" }> & { installRefKey?: string; scopeKey: string }>()
  const tails = new Map<string, Promise<unknown>>()
  const requests = new Map<string, Promise<unknown>>()
  const listeners = new Set<() => void>()
  const keyOf = (targetKey: string, scopeKey: string) => JSON.stringify([targetKey, scopeKey])
  const changed = () => { for (const listener of listeners) try { listener() } catch { /* a listener failure never blocks an operation */ } }
  return {
    get: (key) => {
      const found = active.get(keyOf(key.packageId, key.scopeKey))
      return found ? { kind: found.kind, operationId: found.operationId, startedAt: found.startedAt } : IDLE
    },
    pendingInstalls: () => [...active.values()].flatMap((entry) => entry.installRefKey ? [{ installRefKey: entry.installRefKey, scopeKey: entry.scopeKey, operation: { kind: entry.kind, operationId: entry.operationId, startedAt: entry.startedAt } }] : []),
    run(target, kind, fn, requestId) {
      if (requestId && requests.has(requestId)) return requests.get(requestId) as Promise<never>
      let key = keyOf(target.targetKey, target.scopeKey)
      const tailKey = key
      const previous = tails.get(tailKey) ?? Promise.resolve()
      const operationId = crypto.randomUUID()
      const result = previous.catch(() => {}).then(async () => {
        active.set(key, { kind, operationId, startedAt: now(), scopeKey: target.scopeKey, ...(target.targetKey.startsWith("ref:") ? { installRefKey: target.targetKey } : {}) })
        changed()
        const bind = (packageId: string) => {
          const entry = active.get(key)
          active.delete(key)
          key = keyOf(packageId, target.scopeKey)
          if (entry) active.set(key, { kind: entry.kind, operationId: entry.operationId, startedAt: entry.startedAt, scopeKey: target.scopeKey })
          changed()
        }
        try {
          return await fn(bind, operationId)
        } finally {
          if (active.get(key)?.operationId === operationId) active.delete(key)
          changed()
        }
      })
      tails.set(tailKey, result)
      void result.catch(() => {}).finally(() => { if (tails.get(tailKey) === result) tails.delete(tailKey) })
      if (requestId) {
        requests.set(requestId, result)
        while (requests.size > 256) requests.delete(requests.keys().next().value!)
      }
      return result
    },
    onChange(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
  }
}

export function createHubViewService(deps: HubViewDeps): HubViewService {
  const timeoutMs = deps.timeoutMs ?? DEFAULT_TIMEOUT_MS
  const fetchImpl = deps.fetch ?? fetch
  const toolPolicy = createToolPolicyClient({ awaitServer: deps.awaitServer, fetch: fetchImpl, timeoutMs })

  /** 一次计算内的引擎读(每种只读一次)。`#1667`:OpenCode 2 的 `/api/skill` / `/api/agent` / `/api/command`(`{ location, data }`)
   *  与 `/api/session/:id`,经上游客户端 `@opencode/client`;目录经 `location[directory]` 选 Location。 */
  function engineReads(directory: string) {
    let client: Promise<EngineClient> | undefined
    const getClient = () =>
      (client ??= withTimeout(deps.awaitServer(), timeoutMs, "timed out waiting for the engine").then(async (server) => {
        const connected = engineClient(server, fetchImpl)
        await pluginsLoaded(() => connected.plugin.list({ location })) // 2.6.7: a cold folder's lists answer empty
        return connected
      }))
    const location = { directory }
    const list = (label: string, call: (c: EngineClient) => Promise<{ data: readonly unknown[] }>) => {
      let memo: Promise<Read> | undefined
      return () =>
        (memo ??= (async (): Promise<Read> => {
          try {
            const response = await withTimeout(getClient().then(call), timeoutMs, `timed out reading ${label}`)
            if (!isRecord(response) || !Array.isArray(response.data)) return { ok: false, detail: `${label} unreadable` }
            return { ok: true, items: response.data.filter(isRecord) }
          } catch (error) {
            return { ok: false, detail: error instanceof Error ? error.message : String(error) }
          }
        })())
    }
    let inventory: ReturnType<typeof toolPolicy.inventory> | undefined
    return {
      mcp: list("mcp", (c) => c.mcp.list({ location })),
      skills: list("skills", (c) => c.skill.list({ location })),
      agents: list("agents", (c) => c.agent.list({ location })),
      commands: list("commands", (c) => c.command.list({ location })),
      toolInventory: () => (inventory ??= toolPolicy.inventory({ directory })),
      session: async (sessionID: string): Promise<Rule[] | undefined> => {
        try {
          const session = await withTimeout(
            getClient().then((c) => c.session.get({ sessionID })),
            timeoutMs,
            "timed out reading the session",
          )
          if (!isRecord(session)) return
          return session.permissions === undefined ? [] : asRuleset(session.permissions)
        } catch {
          return
        }
      },
    }
  }

  async function verify(
    row: InventoryRow,
    directory: string,
    project: { projectDir: string; root: string } | undefined,
    reads: ReturnType<typeof engineReads>,
  ): Promise<Verdict> {
    if (row.kind === "bundle") {
      const installed = installedPackages().find(pkg => pkg.manifest.id === row.id && (row.scope === "global" ? pkg.scope === "global" : pkg.scope !== "global" && pkg.scope.project === directory))
      if (!installed) return { ok: false, detail: "Package is not installed" }
      const entries = installed.entries.filter(item => ["skill", "agent", "command", "mcp", "cloud"].includes(item.entry.kind))
      if (!entries.length) return { ok: false, detail: "No runtime status is available for this package" }
      for (const item of entries) {
        const verdict = await verify({ ...row, id: item.entry.id, kind: item.entry.kind, name: item.hostName }, directory, project, reads)
        if (!verdict.ok) return verdict
      }
      return { ok: true }
    }
    if (row.kind === "mcp") {
      if (row.scope === "project") {
        if (!project) return { ok: false, detail: "project MCP outside its project" }
        const state = await deps.projectMcpState(row.name, project.projectDir)
        if (state === "active") return { ok: true }
        // `#1563`:pending = 引擎还在后台启动它(准备中);重载修不好「还没连上」,不出重载入口。
        if (state === "pending") return { ok: false, detail: "project MCP pending" }
        return { ok: false, detail: `project MCP ${state}` }
      }
      const status = await verifyInstalledMcp(row.name, directory, deps.awaitServer, fetchImpl, { awaitServer: timeoutMs, status: timeoutMs })
      if (status.status === "connected") return { ok: true }
      const dependency = deps.mcpDependencyError(directory, row.name)
      if (dependency) return { ok: false, detail: dependency }
      // `#1563`:pending = 引擎还在后台启动它(准备中),不是失败;与要授权一样,重载修不好,不出重载入口。
      if (status.status === "needs_auth" || status.status === "needs_client_registration" || status.status === "pending")
        return { ok: false, detail: mcpDetail("MCP", status) }
      return { ok: false, detail: mcpDetail("MCP", status) }
    }
    if (row.kind === "cloud") {
      const access = deps.cloudAccess?.() ?? "logged-out"
      if (access !== "ready") return { ok: false, code: "cloud-connection", detail: `cloud access is ${access}` }
      const inventory = await reads.toolInventory()
      if (!inventory.ok) return { ok: false, code: "cloud-tools", detail: `tool list unreadable (${inventory.code})` }
      const tool = inventory.inventory.services
        .filter((service) => service.source === "plugin" && service.origin === CLOUD_SERVICE_ORIGIN)
        .flatMap((service) => service.tools)
        .find((candidate) => candidate.identity.name === CLOUD_DISPATCH_TOOL)
      if (!tool) return { ok: false, code: "cloud-tools", detail: `${CLOUD_DISPATCH_TOOL} is not in this directory's tool list` }
      if (tool.effective.state !== "enabled") return { ok: false, code: "cloud-policy", detail: `${CLOUD_DISPATCH_TOOL} is ${tool.effective.state} by tool policy` }
      return { ok: true }
    }
    if (row.kind === "skill") {
      const root = row.scope === "project" ? project?.root : deps.globalRoot()
      if (!root) return { ok: false, detail: "project skill outside its project" }
      const installed = installedPackages().find(pkg => (row.scope === "global" ? pkg.scope === "global" : pkg.scope !== "global" && pkg.scope.project === directory) && pkg.entries.some(item => item.entry.kind === "skill" && item.hostName === row.name))
      const entry = installed?.entries.find(item => item.entry.kind === "skill" && item.hostName === row.name)?.entry
      if (!installed || entry?.kind !== "skill") return { ok: false, detail: "Installed skill is unavailable" }
      const installDir = join(installed.root, entry.directory)
      const skills = await reads.skills()
      if (!skills.ok) return { ok: false, detail: skills.detail }
      const loaded = skills.items.find((skill) => skill.name === row.name || skill.id === "skill--" + row.name)
      if (!loaded) return { ok: false, detail: "skill not loaded" }
      if (typeof loaded.path !== "string" || !isInside(loaded.path, installDir))
        return { ok: false, detail: "a different skill with this name is loaded" }
      return { ok: true }
    }
    if (row.kind === "agent") {
      const agents = await reads.agents()
      if (!agents.ok) return { ok: false, detail: agents.detail }
      return agents.items.some((agent) => (agent.id === row.name || agent.name === row.name) && agent.disabled !== true)
        ? { ok: true }
        : { ok: false, detail: "agent not loaded" }
    }
    if (row.kind === "command") {
      const commands = await reads.commands()
      if (!commands.ok) return { ok: false, detail: commands.detail }
      return commands.items.some((command) => command.name === row.name)
        ? { ok: true }
        : { ok: false, detail: "command not loaded" }
    }
    return { ok: false, detail: `no verification for kind "${row.kind}"` }
  }

  async function compute(directory: string): Promise<{ view: HubView; reads: ReturnType<typeof engineReads> }> {
    const warnings: string[] = []
    let catalog: (InventoryCatalogInput & { packages?: CatalogPackageViewV1[] }) | null = null
    try {
      catalog = await deps.resolveCatalog()
    } catch (error) {
      warnings.push(`catalog unavailable: ${error instanceof Error ? error.message : String(error)}`)
    }
    const projectResolved = deps.projectEntry(directory)
    const project = projectResolved.ok ? { projectDir: projectResolved.projectDir, root: projectResolved.root } : undefined
    const inventory = collectInventory({
      catalog,
      seedDir: deps.seedDir,
      globalRoot: deps.globalRoot(),
      ...(project ? { projectDir: project.projectDir } : {}),
    })
    warnings.push(...inventory.warnings)
    const entries = catalog?.entries ?? []
    const byId = new Map(entries.map((entry) => [entry.id, entry] as const))
    const installable = new Set(installableCatalogEntries(entries, deps.advisoryBlocked()).map((entry) => entry.id))
    const state = readPackageLedgerStateV1(deps.globalRoot(), { sideEffectFree: true })
    if (!state.ok) warnings.push(`package ledger unreadable: ${state.reason}`)
    const graphs = state.ok ? state.packageGraphs : []
    const reads = engineReads(directory)
    // #1994 §2.2-A/C:「待重载」只来自**本包自己**在途的用户 / 助手操作;在途重载与核验未过都不再让旁观包转圈。
    const ownOperation = (row: InventoryRow): PackageOperation => {
      const owners = graphs.filter((graph) => [graph.root, ...graph.children].some((node) => node.kind === row.kind && node.name === row.name))
      for (const graph of owners) {
        const operation = deps.operations?.get({ packageId: graph.packageId, scopeKey: graph.effect?.projectPathHash ?? "" }) ?? IDLE
        if (operation.kind !== "idle") return operation
      }
      return IDLE
    }

    const rows = await Promise.all(
      inventory.rows
        .filter((row) => row.kind !== "bundle" && (row.scope !== null || installable.has(row.id)))
        .map(async (row): Promise<HubViewRow> => {
          const entry = byId.get(row.id)
          const priceNote = row.kind === "cloud"
            ? priceNoteFor(catalog?.packages?.find((view) => view.components.some((component) => component.included && component.componentId === row.id)))
            : undefined
          const base = {
            id: row.id,
            scope: row.scope,
            name: row.name,
            kind: row.kind,
            displayName: entry?.displayName ?? row.name,
            description: entry?.description ?? "",
            authorization: authorizationOf(entry, byId),
            ...(priceNote !== undefined ? { priceNote } : {}),
          }
          if (row.scope === null) return { ...base, installed: false, enabled: false, state: "not-installed" }
          const operation = ownOperation(row)
          if (operation.kind !== "idle")
            return { ...base, installed: true, enabled: row.activation !== "disabled", state: "reload-pending", stateReason: { code: "reload-waiting", detail: operation.kind } }
          if (row.activation === "disabled")
            return { ...base, installed: true, enabled: false, state: "installed", stateReason: { code: "disabled" } }
          const owners = graphs.filter((graph) => [graph.root, ...graph.children].some((node) => node.kind === row.kind && node.name === row.name))
          if (owners.length && owners.every((graph) => !packageAppliesAt(graph, directory)))
            return { ...base, installed: true, enabled: true, state: "installed", stateReason: { code: "not-loaded", detail: "This package applies to another project" } }
          const verdict = await verify(row, directory, project, reads)
          if (verdict.ok) return { ...base, installed: true, enabled: true, state: "available" }
          // #1994 §2.2-A:核验没过 = 没有拿到新证据,不是「本包正在执行操作」—— 落 installed + 原因,不转圈。
          return { ...base, installed: true, enabled: true, state: "installed", stateReason: { code: verdict.code ?? "not-loaded", detail: verdict.detail } }
        }),
    )
    // 审计 R1 Major 2:签名包也是客户端可安装的条目(与定制中心同一个可安装视图 installableCatalogPackages)。
    // 包只装 global;装上之后的档按它的组件行定(组件行就在上面,同一次即时核验):全部可用 = available,
    // 否则取第一条没可用的组件的档与原因(带组件名)。
    const packageRows = packageRowsFor(
      installableCatalogPackages(catalog?.packages ?? [], entries, deps.advisoryBlocked()),
      rows,
      graphs,
      directory,
      deps.globalRoot(),
    )
    return { view: { directory, rows: [...rows, ...packageRows], warnings }, reads }
  }

  // ── #1994 §4.3.1 状态投影 ──────────────────────────────────────────────────────────────────────
  // 缓存只是展示事实:没拿到新证据时沿用上次观测并标 observation=unavailable;真实失败 / 授权 / 熔断事件照常覆盖。
  const lastObserved = new Map<string, ExtensionComponentStatus>()
  let revision = 0

  async function status(query: ExtensionStatusQuery = {}): Promise<ExtensionStatusProjectionV1[]> {
    const directory = query.directory || deps.defaultDirectory()
    const state = readPackageLedgerStateV1(deps.globalRoot(), { sideEffectFree: true })
    if (!state.ok) return []
    const projectResolved = deps.projectEntry(directory)
    const project = projectResolved.ok ? { projectDir: projectResolved.projectDir, root: projectResolved.root } : undefined
    const reads = engineReads(directory)
    const current = ++revision
    const observedAt = Date.now()
    const hostCode = deps.hostCodeView?.(directory) ?? []
    const installed = installedPackages()
    const out: ExtensionStatusProjectionV1[] = []
    for (const graph of state.packageGraphs) {
      if (!packageAppliesAt(graph, directory)) continue
      const nodes = [graph.root, ...graph.children].filter((node) => (node.kind as string) !== "bundle")
      if (query.id && query.id !== graph.packageId && !nodes.some((node) => node.componentId === query.id)) continue
      const key: PackageScopeKey = { packageId: graph.packageId, scopeKey: graph.effect?.projectPathHash ?? "" }
      // 包账本的图不含 opencode-plugin 节点:运行代码组件按 packageId + scopeKey 从 host-code 运行视图接回同一个包。
      const runtime = nodes.some((node) => node.kind === "plugin") ? undefined : hostCode.find((item) => item.packageId === key.packageId && item.scopeKey === key.scopeKey)
      if (query.kind && !nodes.some((node) => (node.kind === "plugin" ? "opencode-plugin" : node.kind) === query.kind) && !(runtime && query.kind === "opencode-plugin")) continue
      const enabled = packageNodeRecord(graph, graph.root, state.records)?.desiredState !== "disabled"
      const authorization = enabled ? await deps.packageAuthorization?.(graph.packageId, key.scopeKey).catch(() => undefined) : undefined
      const pkg = installed.find(item => item.manifest.id === key.packageId && item.scopeKey === key.scopeKey)
      let observed = true
      const components: ExtensionComponentStatus[] = []
      for (const node of nodes) {
        const cacheKey = JSON.stringify([key.packageId, key.scopeKey, node.componentId, node.manifestDigest])
        const componentEnabled = enabled && packageNodeRecord(graph, node, state.records)?.desiredState !== "disabled"
        const entry = pkg?.entries.find(item => item.hostName === node.name)?.entry
        const read = componentEnabled ? await componentReadiness(graph, node, key, authorization, reads, hostCode, directory, project) : { readiness: NOT_APPLICABLE, observed: true }
        const shortDescription = entry?.display?.shortDescription ?? (entry?.kind === "agent" || entry?.kind === "command" ? pluginInstructionDefinition(entry.instruction).description : undefined)
        const item: ExtensionComponentStatus = { ...read.readiness, componentId: node.componentId, enabled: componentEnabled, ...(entry?.display?.displayName ? { displayName: entry.display.displayName } : {}), ...(shortDescription ? { shortDescription } : {}), kind: (node.kind === "plugin" ? "opencode-plugin" : node.kind) as ExtensionComponentStatus["kind"], ...(node.kind === "mcp" ? { name: node.name } : {}) }
        if (entry?.kind === "mcp") {
          const needs = pkg ? entrySecretNeeds(pkg.manifest, entry) : []
          item.authKind = entry.localApp ? "local-app" : needs.length ? "secret" : entry.transport !== "stdio" && entry.oauth !== false ? "oauth" : "none"
          if (entry.localApp && item.connection.kind !== "connected") item.waitingAppName = entry.localApp.name
          const inventory = componentEnabled && item.connection.kind === "connected" && (item.auth.kind === "not_required" || item.auth.kind === "authenticated") ? await reads.toolInventory() : undefined
          const live = inventory?.ok ? inventory.inventory.services.find(service => service.source === "mcp" && service.origin === node.name)?.tools : undefined
          item.tools = connectorToolPresentation(entry.declaredTools, live, pkg?.manifest.presentation?.locales?.zh?.toolDescriptions)
        }
        if (read.observed) {
          lastObserved.set(cacheKey, item)
          components.push(item)
        } else {
          observed = false
          components.push(lastObserved.get(cacheKey) ?? item)
        }
      }
      if (runtime) {
        const componentId = `${graph.packageId}#host-code`
        const cacheKey = JSON.stringify([key.packageId, key.scopeKey, componentId, graph.envelopeDigest])
        const read = enabled ? hostCodeReadiness(runtime, { kind: "not_required" }) : { readiness: NOT_APPLICABLE, observed: true }
        const item: ExtensionComponentStatus = { ...read.readiness, componentId, enabled, kind: "opencode-plugin" }
        if (read.observed) {
          lastObserved.set(cacheKey, item)
          components.push(item)
        } else {
          observed = false
          components.push(lastObserved.get(cacheKey) ?? item)
        }
      }
      const readiness = aggregateReadiness(components.filter(component => component.enabled))
      out.push({
        v: 1,
        ...key,
        revision: current,
        observedAt,
        installed: true,
        enabled,
        operation: deps.operations?.get(key) ?? IDLE,
        readiness,
        components,
        observation: observed ? "current" : "unavailable",
        display: projectExtensionDisplay({ installed: true, enabled, readiness }),
        displayName: graph.displayName ?? graph.root.name,
        surface: (graph.root.kind as string) === "bundle" ? "package" : "native",
      })
    }
    return out
  }

  async function componentReadiness(
    graph: PackageGraphV1,
    node: PackageGraphV1["root"],
    key: PackageScopeKey,
    authorization: PackageAuthorizationResultV1 | undefined,
    reads: ReturnType<typeof engineReads>,
    hostCode: readonly HostCodeRuntimeView[],
    directory: string,
    project: { projectDir: string; root: string } | undefined,
  ): Promise<{ readiness: ExtensionReadiness; observed: boolean }> {
    const items = authorization?.ok ? authorization.items.filter((item) => item.componentId === node.componentId) : []
    const missingKeys = items.flatMap((item) =>
      (item.kind === "secret" && !item.optional && !item.saved) || (item.kind === "option" && item.required && !item.configured) ? [{ id: item.prerequisiteId, label: item.label }] : [],
    )
    const oauth = items.find((item) => item.kind === "mcp-oauth")
    const failure = deps.authFailure?.(key, node.componentId)
    const auth: ExtensionReadiness["auth"] = missingKeys.length
      ? { kind: "needs_api_key", missingKeys }
      : failure && (failure.code === "invalid_client" || failure.code === "unrecognized_client_id")
        ? { kind: "client_config_error", code: failure.code, message: failure.message }
        : oauth?.kind === "mcp-oauth"
          ? accountSignInNeeded(oauth)
            ? failure?.code === "expired" ? { kind: "auth_expired" } : { kind: "needs_auth" }
            : oauth.authenticated ? { kind: "authenticated" } : { kind: "not_required" }
          : { kind: "not_required" }
    if (node.kind === "mcp") {
      const listed = await reads.mcp()
      if (!listed.ok) return { readiness: { auth, connection: { kind: "connecting" }, loaded: "unknown" }, observed: false }
      const server = listed.items.find((item) => item.name === node.name)
      const live = isRecord(server?.status) && typeof server.status.status === "string" ? server.status : undefined
      if (!live) return { readiness: { auth, connection: { kind: "connecting" }, loaded: "unknown" }, observed: true }
      // 服务要求登录(远程服务回 401,不论包有没有声明账户前提):这是「待授权」,不是「未连接」;工具连接等授权后再说。
      if (live.status === "needs_auth") {
        const needs: ExtensionReadiness["auth"] = auth.kind === "needs_api_key" || auth.kind === "client_config_error" || auth.kind === "auth_expired" ? auth : { kind: "needs_auth" }
        return { readiness: { auth: needs, connection: { kind: "not_applicable" }, loaded: "loaded" }, observed: true }
      }
      const liveAuth = auth
      if (live.status === "connected") {
        const inventory = await reads.toolInventory()
        const toolCount = inventory.ok
          ? inventory.inventory.services.filter((service) => service.source === "mcp" && service.origin === node.name).reduce((sum, service) => sum + service.tools.length, 0)
          : 0
        return { readiness: { auth: liveAuth, connection: { kind: "connected", toolCount }, loaded: "loaded" }, observed: true }
      }
      if (live.status === "pending") return { readiness: { auth: liveAuth, connection: { kind: "connecting" }, loaded: "unknown" }, observed: true }
      const dependency = deps.mcpDependencyError(directory, node.name)
      const error = dependency ?? (typeof live.error === "string" ? live.error : undefined)
      // 引擎登记的原因原样带进状态:Git 连接器开在不是 Git 仓库的文件夹 = 在这里不适用,不是故障。
      if (!dependency && error && parseFailureCode(error)?.code === "workspace_not_git")
        return { readiness: { auth: liveAuth, connection: { kind: "inapplicable", reason: "not_git_repo" }, loaded: "loaded" }, observed: true }
      return { readiness: { auth: liveAuth, connection: { kind: "disconnected", ...(error ? { error } : {}), canReconnect: true }, loaded: "loaded" }, observed: true }
    }
    // §2.2-E:host-code 的换代 pending 不是本包的操作 —— 不转圈,沿用上次已知稳态。
    if (node.kind === "plugin") return hostCodeReadiness(hostCode.find((item) => item.packageId === graph.packageId && item.scopeKey === key.scopeKey), auth)
    if (node.kind === "skill" || node.kind === "agent" || node.kind === "command" || node.kind === "cloud") {
      const verdict = await verify({ id: node.componentId, name: node.name, kind: node.kind, scope: graph.effect ? "project" : "global" } as InventoryRow, directory, project, reads)
      if (verdict.ok) return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "loaded" }, observed: true }
      // 核验没过 + 引擎明确报告了这个组件的重载失败 = 真实失败,照常覆盖(⇒ 未能启用);没有这个报告 = 没拿到新证据,沿用上次稳态。
      if (deps.reloadFailure?.(directory, node.componentId))
        return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "failed" }, observed: true }
      return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "unknown" }, observed: false }
    }
    return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "not_applicable" }, observed: true }
  }

  return {
    status,
    async view(directory) {
      const target = typeof directory === "string" && directory.length > 0 ? directory : deps.defaultDirectory()
      return (await compute(target)).view
    },

    async viewForAgent(request) {
      const { view, reads } = await compute(request.directory)
      const query = request.query?.trim().toLowerCase()
      const rows = query
        ? view.rows.filter((row) =>
            [row.id, row.name, row.displayName, row.description].some((text) => text.toLowerCase().includes(query)),
          )
        : view.rows
      const installedSkills = rows.filter((row) => row.kind === "skill" && row.installed)
      if (installedSkills.length === 0) return { ...view, rows }

      let agentRules: Rule[] | undefined
      let sessionRules: Rule[] | undefined
      if (request.sessionID && request.agent) {
        const agents = await reads.agents()
        const agent = agents.ok ? agents.items.find((item) => item.id === request.agent || item.name === request.agent) : undefined
        agentRules = agent ? asRuleset(agent.permissions) : undefined
        sessionRules = await reads.session(request.sessionID)
      }
      return {
        ...view,
        rows: rows.map((row) => {
          if (row.kind !== "skill" || !row.installed) return row
          if (!agentRules || !sessionRules) return { ...row, agentNote: AGENT_NOTE_UNVERIFIED }
          return skillActionFor(row.name, agentRules, sessionRules) === "deny" ? { ...row, agentNote: AGENT_NOTE_DENIED } : row
        }),
      }
    },
  }
}

// ── 安装请求的阶段簿记(§2.3,I9 的 main 半边)───────────────────────────────────────────────────
//
// Main admits submitted records, completes them from the install entry, and publishes read-only changes.
// Sidecar shutdown or a tool abort does not cancel an admitted installation.

const MAX_REQUESTS = 256
export type HubRequestStages = {
  submit(requestId: string, identity: string, displayName?: string): "created" | "existing" | "conflict"
  settleInstall(requestId: string, outcome: InstallOutcomeV1): void
  get(requestId: string): HubRequestRecord | null
}
export function createHubRequestStages(deps: { log: (line: string) => void; onChange?: () => void }): HubRequestStages {
  const records = new Map<string, HubRequestRecord>()
  const identities = new Map<string, string>()
  return {
    submit(requestId, identity, displayName) {
      if (!isHubRequestId(requestId)) return "conflict"
      if (records.has(requestId)) return identities.get(requestId) === identity ? "existing" : "conflict"
      records.set(requestId, { requestId, stage: "submitted", ...(displayName ? { displayName } : {}) })
      identities.set(requestId, identity)
      while (records.size > MAX_REQUESTS) { const oldest = records.keys().next().value!; records.delete(oldest); identities.delete(oldest) }
      deps.onChange?.()
      return "created"
    },
    settleInstall(requestId, outcome) {
      const known = records.get(requestId)
      if (!known || known.stage !== "submitted") return
      records.set(requestId, { requestId, stage: outcome.ok ? "committed" : "failed", ...(known.displayName ? { displayName: known.displayName } : {}), outcome, ...(outcome.ok ? { packageId: outcome.packageId, displayName: outcome.displayName } : {}) })
      deps.onChange?.()
    },
    get(requestId) { const record = records.get(requestId); return record ? structuredClone(record) : null },
  }
}

// ── parentPort 上 `codepuppy.*` 的 main 侧分发(I6)──────────────────────────────────────────────────
//
// server.ts 在 `child.on("message")` 旁挂这一个入口(与 writeProbes.receive 并列):来源查询、受理安装、
// 只读视图/阶段及重载报告。是本族但形状不对 ⇒ 丢弃 + 记一行;不是本族 ⇒ 返回 false,交还给别的接收者。
// 回复发不出去(sidecar 已退出)⇒ 记一行,不抛:ext 侧的请求簿记会按超时 / 子进程退出答「无法判断」。

export type CodePuppySidecarHost = {
  receive(message: unknown, post: (message: CodePuppySidecarOutbound) => void, readWriteScope: (request: Pick<WriteScopeRequest, "access" | "targets">) => Promise<WriteScopeReply["result"]>, packageManager: PackageManagerControlHandler): boolean
  /** sidecar ready:返回该次连接的断开函数(只断开自己那一次,晚到的旧 exit 不会断开新连接)。 */
  attach(post: (message: CodePuppySidecarOutbound) => void, generation?: number, inspect?: NetworkInspection): (reason: string) => void
  /** S-02: forward one successful workspace preview open to the attached sidecar; main runs no language server. */
  openLanguageFile(projectRoot: string, fileUri: string): void
  /** #1897:云能力就绪态变了,推给每个已连接的 sidecar(不重启引擎)。 */
  cloudAccessChanged(): void
  /** #1897:带会话来源的云任务产物已核验落盘;推给已连接的 sidecar,直到某个会话受理。 */
  cloudRunReady(run: CloudRunReady["run"]): void
  /** DESIGN-v033-core-reliability §4.6:当前整表已推到这一代并收到回执 ⇒ 请求一次非强制的 credential-recovery 重载(不重启引擎)。 */
  credentialRecovery(reason: "pull-timeout" | "table-unreadable"): void
  /** Design v3.4 R-l: latest state per package language server, only for the package's current installed tree. */
  languageServers(packageId: string, treeDigest: string | undefined): { sourceName: string; state: PackageLanguageStatusMessage["state"]; detail?: string }[]
}

/** agent 读的状态摘要:照抄投影,不重新判定(四处同源)。 */
/**
 * §4.1.3:诊断报告的唯一构造。投影按白名单重建(丢掉错误正文、账户名等自由文本),shell 只留程序名,
 * 不留路径;任何一项不合白名单就整份失败,不交半份。
 */
export function buildDiagnosticsReport(input: {
  version: string
  channel: string
  os: string
  shell?: string
  extensions: readonly ExtensionStatusProjectionV1[]
  diagnostics: readonly HubDiagnosticEntry[]
}): ExtensionDiagnosticsReport {
  const shell = input.shell?.split("/").pop()
  const report = decodeDiagnosticsReport({
    version: input.version,
    channel: input.channel,
    os: input.os,
    ...(shell ? { shell } : {}),
    extensions: input.extensions,
    diagnostics: input.diagnostics,
  })
  if (!report) throw new Error("diagnostics report could not be built")
  return report
}

function statusItemOf(projection: ExtensionStatusProjectionV1): HubStatusItem {
  return {
    packageId: projection.packageId,
    scopeKey: projection.scopeKey,
    ...(projection.displayName ? { name: projection.displayName } : {}),
    state: projection.display.state,
    actions: [...projection.display.actions],
    operation: projection.operation.kind,
    observation: projection.observation,
  }
}

export function createCodePuppySidecarHost(deps: {
  video?: (request: VideoBridgeRequest) => Promise<VideoBridgeReply>
  /** #1897:原生云工具的执行面(cloud-native-tools.ts)与云能力就绪态;缺席(测试宿主)⇒ 答 not-authenticated / logged-out。 */
  cloud?: {
    /** connection = 发起这次调用的那条 sidecar 连接(其 post);取消只作用于同一连接上的同号调用。 */
    call(request: CloudCallRequest, connection: object): Promise<CloudCallReply>
    cancel(id: number, connection: object): void
    access(): { state: CloudAccessStateV1; host?: string }
    /** 一台引擎答复了一次回流(admitted / missing):main 从待会话受理清单里去掉它,退出重开后不再重交。 */
    admissionSettled(directory: string, runId: string): void
  }
  videoDisconnected?:()=>Promise<void>
  view: HubViewService
  requests: HubRequestStages
  installName(ref: HubInstallRequest["ref"]): string | undefined
  /**
   * #1994 AC-01:main 核实的安装主题(名字 + 来源),不依赖本 sidecar 先搜过;缺席(测试宿主)⇒ unavailable。
   * #2000:读自这次调用的安装计划(ID 或自制插件草稿、作用域、声明)。
   */
  installSubject?(ref: HubInstallSubjectRequestMessage["ref"], call: InstallSubjectCall): Promise<{ ok: true; subject: InstallSubjectV1; referenceDigest: string } | { ok: false; code: "unknown_entry" | "unavailable" }>
  /** #1994 AC-01:密钥遮盖失败的有界诊断环(只含闭集字段);缺席 ⇒ 空。 */
  /** §4.1.3:与 IPC `extensions-diagnostics` 同一份报告(main 的同一个构造)。 */
  diagnostics?(directory?: string): Promise<ExtensionDiagnosticsReport>
  packageAuthorization(packageId: string): Promise<PackageAuthorizationResultV1>
  searchSources(query: string): Promise<SourceSearchResultV1>
  install(request: HubInstallRequest): Promise<InstallOutcomeV1>
  reloads: ReloadCoordinator
  /** A package language server state changed; the installed package view should be read again. */
  languageStatusChanged(): void
  /** D6(§4.6):原生来源 sync 落账;缺席(测试宿主)⇒ 答 unavailable。 */
  nativeSources?: (directory: string, sources: NativeFileSync["sources"]) => Promise<{ ok: true; states: NativeFileState[] } | { ok: false; reason: string }>
  log: (line: string) => void
}): CodePuppySidecarHost {
  let videoConnection: object | undefined
  const posts = new Set<(message: CodePuppySidecarOutbound) => void>()
  /** #1897:已核验落盘、还没被会话受理的云任务回流(按项目 + run);受理回执到了才删。 */
  const cloudRuns = new Map<string, CloudRunReady["run"]>()
  // Latest value per packageId + entryId; a state computed for another installed tree is not the package's state.
  const languageStates = new Map<string, Map<string, PackageLanguageStatusMessage>>()
  const reply = (post: (message: CodePuppySidecarOutbound) => void, message: CodePuppySidecarOutbound) => {
    try {
      post(message)
    } catch (error) {
      deps.log(`alpha sidecar: reply ${"type" in message ? message.type : `#${message.id}`} could not be delivered: ${error instanceof Error ? error.message : String(error)}`)
    }
  }
  return {
    receive(message, post, readWriteScope, packageManager) {
      if (networkEgressActivity.receive(message, post)) return true
      if (!isCodePuppySidecarMessage(message)) return false
      const inbound = parseCodePuppySidecarInbound(message)
      if (!inbound) {
        deps.log(`alpha sidecar: dropped malformed or unknown message type=${String((message as { type: unknown }).type).slice(0, 80)}`)
        return true
      }
      if (inbound.type === "codepuppy.package-manager.request") {
        packageManager(inbound.request).then((result) => reply(post, buildPackageManagerControlReply(inbound.id, result)), () => reply(post, buildPackageManagerControlReply(inbound.id, { ok: false, error: "unavailable" })))
        return true
      }
      if (inbound.type === "codepuppy.write-scope.request") {
        readWriteScope(inbound).then((result) => reply(post, buildWriteScopeReply(inbound.id, result)), () => reply(post, buildWriteScopeReply(inbound.id, { error: "unavailable" })))
        return true
      }
      if (inbound.type === "codepuppy.cloud.call") {
        const cloud = deps.cloud
        if (!cloud) {
          reply(post, { type: "codepuppy.cloud.call.reply", id: inbound.id, ok: false, failure: { ok: false, code: "not-authenticated", message: "the cloud is not available in this host", next: "codepuppy_access" } })
          return true
        }
        cloud.call(inbound, post).then((value) => reply(post, value))
        return true
      }
      if (inbound.type === "codepuppy.cloud.call.cancel") {
        deps.cloud?.cancel(inbound.id, post)
        return true
      }
      if (inbound.type === "codepuppy.cloud.access.get") {
        reply(post, { type: "codepuppy.cloud.access", id: inbound.id, ...(deps.cloud?.access() ?? { state: "logged-out" as const }) })
        return true
      }
      if (inbound.type === "codepuppy.cloud.run-admission") {
        // 交互 / 自动化两台引擎都收到推送,各有自己的一份待投:本台投进了、或本台有该目录却没有这个会话 ⇒ 删本台这份;
        // 本台没有该目录的 Location ⇒ 留着,下次接上时再推。
        if (inbound.status !== "elsewhere") {
          cloudRuns.delete(`${inbound.directory}\0${inbound.runId}`)
          deps.cloud?.admissionSettled(inbound.directory, inbound.runId)
        }
        return true
      }
      if(inbound.type === "codepuppy.video.understand") {
        if(!deps.video){reply(post,{type:"codepuppy.video.understand.reply",id:inbound.id,ok:false,error:"unavailable"});return true}
        deps.video(inbound).then(value=>reply(post,value),error=>reply(post,{type:"codepuppy.video.understand.reply",id:inbound.id,ok:false,error:error instanceof Error && /^[a-z][a-z0-9_-]+$/.test(error.message) ? error.message : "cloud_failed"}))
        return true
      }
      if (inbound.type === "codepuppy.package.authorization.request") {
        deps.packageAuthorization(inbound.packageId).then(result => reply(post, buildPackageAuthorizationReply(inbound.id, result)), () => reply(post, buildPackageAuthorizationReply(inbound.id, { ok: false, reason: "Package authorization is unavailable" })))
        return true
      }
      if (inbound.type === "codepuppy.sources.search.request") {
        deps.searchSources(inbound.query).then((result) => reply(post, buildSourcesSearchReply(inbound.id, { result })), () => reply(post, buildSourcesSearchReply(inbound.id, { error: "unavailable" })))
        return true
      }
      if (inbound.type === "codepuppy.hub.install.request") {
        const { id, ...identity } = inbound
        const admitted = deps.requests.submit(inbound.requestId, JSON.stringify(identity), deps.installName(inbound.ref))
        if (admitted === "conflict") { reply(post, buildHubInstallReply(inbound.id, { error: "invalid" })); return true }
        reply(post, buildHubInstallReply(inbound.id, { accepted: true }))
        if (admitted === "created") deps.install(inbound).then((outcome) => deps.requests.settleInstall(inbound.requestId, outcome), () => deps.requests.settleInstall(inbound.requestId, { ok: false, code: "transaction-failed", detail: "Installation could not finish" }))
        return true
      }
      if (inbound.type === "codepuppy.hub.view.request") {
        deps.view.viewForAgent(inbound).then(
          (view) => reply(post, buildHubViewReply(inbound.id, { view })),
          (error) => reply(post, buildHubViewReply(inbound.id, { error: error instanceof Error ? error.message : String(error) })),
        )
        return true
      }
      if (inbound.type === "codepuppy.hub.request.request") {
        reply(post, buildHubRequestReply(inbound.id, { record: deps.requests.get(inbound.requestId) }))
        return true
      }
      if (inbound.type === "codepuppy.hub.status.request") {
        // 认不出的 kind 不会命中任何组件 ⇒ 空列表(不是错误)。
        deps.view.status({ directory: inbound.directory, ...(inbound.packageId ? { id: inbound.packageId } : {}), ...(inbound.kind ? { kind: inbound.kind as ExtensionComponentKind } : {}) }).then(
          (items) => reply(post, buildHubStatusReply(inbound.id, { items: items.map(statusItemOf) })),
          (error) => reply(post, buildHubStatusReply(inbound.id, { error: error instanceof Error ? error.message : String(error) })),
        )
        return true
      }
      if (inbound.type === "codepuppy.hub.diagnostics.request") {
        const build = deps.diagnostics
        if (!build) {
          reply(post, buildHubDiagnosticsReply(inbound.id, { error: "unavailable" }))
          return true
        }
        build(inbound.directory).then(
          (report) => reply(post, buildHubDiagnosticsReply(inbound.id, { report })),
          (error) => reply(post, buildHubDiagnosticsReply(inbound.id, { error: error instanceof Error ? error.message : String(error) })),
        )
        return true
      }
      if (inbound.type === "codepuppy.hub.install-subject.request") {
        const resolve = deps.installSubject
        if (!resolve) { reply(post, buildHubInstallSubjectReply(inbound.id, { ok: false, code: "unavailable" })); return true }
        const { type: _type, id: _id, ref, ...call } = inbound
        resolve(ref, call).then(
          (result) => reply(post, buildHubInstallSubjectReply(inbound.id, result)),
          () => reply(post, buildHubInstallSubjectReply(inbound.id, { ok: false, code: "unavailable" })),
        )
        return true
      }
      if (inbound.type === "codepuppy.unattended.ack") {
        unattendedRuns.acknowledge(inbound)
        return true
      }
      if (inbound.type === "codepuppy.package.lsp.status") {
        const states = languageStates.get(inbound.packageId) ?? new Map<string, PackageLanguageStatusMessage>()
        for (const [entryId, state] of states) if (state.treeDigest !== inbound.treeDigest) states.delete(entryId)
        states.set(inbound.entryId, inbound)
        languageStates.set(inbound.packageId, states)
        deps.languageStatusChanged()
        return true
      }
      if (inbound.type === "codepuppy.package.source") {
        const write = deps.nativeSources
        if (!write) { reply(post, buildNativeFileSyncReply(inbound.id, { code: "unavailable", message: "native source bindings are unavailable in this host" })); return true }
        write(inbound.directory, inbound.sources).then(
          (written) => {
            if (!written.ok) deps.log(`alpha sidecar: native source sync not written: ${written.reason}`)
            reply(post, buildNativeFileSyncReply(inbound.id, written.ok ? { states: written.states } : { code: "write-failed", message: "native source bindings could not be written" }))
          },
          () => reply(post, buildNativeFileSyncReply(inbound.id, { code: "write-failed", message: "native source bindings could not be written" })),
        )
        return true
      }
      if (inbound.type === "codepuppy.package.location.ready") {
        deps.reloads.locationReady(inbound.directory)
        return true
      }
      deps.reloads.receiveReport(inbound)
      return true
    },
    openLanguageFile(projectRoot, fileUri) {
      for (const post of posts) reply(post, buildPackageLanguageOpen(projectRoot, fileUri))
    },
    languageServers(packageId, treeDigest) {
      const states = languageStates.get(packageId)
      if (!states) return []
      for (const [entryId, state] of states) if (state.treeDigest !== treeDigest) states.delete(entryId)
      if (!states.size) languageStates.delete(packageId)
      return [...states.values()].map(({ sourceName, state, detail }) => ({ sourceName, state, ...(detail === undefined ? {} : { detail }) }))
    },
    cloudAccessChanged() {
      const access = deps.cloud?.access()
      if (!access) return
      for (const post of posts) reply(post, { type: "codepuppy.cloud.access", ...access })
    },
    cloudRunReady(run) {
      cloudRuns.set(`${run.directory}\0${run.runId}`, run)
      for (const post of posts) reply(post, { type: "codepuppy.cloud.run-ready", run })
    },
    credentialRecovery(reason) {
      deps.reloads.request({ origin: "credential-recovery", scope: "global", items: [], reason: `credential recovery (${reason})` })
    },
    attach(post, generation, inspect) {
      const connection={}
      videoConnection=connection
      // #1897:接上就告诉 ext 当前云能力就绪态,并补推还没被会话受理的云任务回流。
      const access = deps.cloud?.access()
      if (access) reply(post, { type: "codepuppy.cloud.access", ...access })
      for (const run of cloudRuns.values()) reply(post, { type: "codepuppy.cloud.run-ready", run })
      const detachNetwork = process.platform === "darwin" && generation !== undefined && inspect ? networkEgressActivity.attach(generation, post, inspect) : undefined
      // Unattended execution attaches only to the automation instance in server.ts.
      const detachReloads = deps.reloads.attach(post)
      posts.add(post)
      return (reason) => {
        posts.delete(post)
        detachNetwork?.()
        detachReloads(reason)
        if(videoConnection === connection){videoConnection=undefined;void deps.videoDisconnected?.().catch(error=>deps.log(`video disconnect: ${String(error)}`))}
      }
    },
  }
}
