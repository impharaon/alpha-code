// DESIGN-desktop-sole-authority-and-ux §4.3.1–§4.3.3 / §4.2.1(#1994):扩展的「操作 × 账户 × 工具」唯一状态投影。
//
// main 是唯一生产者(hub-view.ts 的 status);定制中心列表、详情、问题提醒与助手的 codepuppy_hub_status 只消费它。
// 本文件只放共享契约与纯函数,不依赖 main / ext 私有模块。
import type { EntryV2 } from "@codepuppy/kernel"
import { parseFailureCode } from "@opencode/schema/codepuppy-net-failure"

export type ExtensionComponentKind = EntryV2["kind"]
export type PackageScopeKey = { packageId: string; scopeKey: string }

export type PackageOperationKind = "installing" | "activating" | "updating" | "removing" | "reconnecting"
export type PackageOperation = { kind: "idle" } | { kind: PackageOperationKind; operationId: string; startedAt: number }

export type ExtensionAuth =
  | { kind: "not_required" }
  | { kind: "authenticated"; accountLabel?: string }
  | { kind: "needs_auth" }
  | { kind: "auth_expired"; reason?: string }
  | { kind: "needs_api_key"; missingKeys: readonly { id: string; label: string }[] }
  | { kind: "client_config_error"; code: string; message: string }

export type ExtensionConnection =
  | { kind: "not_applicable" }
  | { kind: "connecting" }
  | { kind: "connected"; toolCount: number }
  | { kind: "disconnected"; error?: string; canReconnect: true }
  | { kind: "tripped"; error: string }
  /** 这个连接器在这个文件夹里不适用(例如 Git 连接器开在不是 Git 仓库的文件夹):不是故障,没有重连。 */
  | { kind: "inapplicable"; reason: ExtensionInapplicableReason }

/** 闭集:连接器在当前文件夹不适用的原因(引擎登记码 `workspace_not_git` ⇒ `not_git_repo`)。 */
export type ExtensionInapplicableReason = "not_git_repo"

export type ExtensionLoaded = "not_applicable" | "unknown" | "loaded" | "failed" | "tripped"
export type ExtensionReadiness = { auth: ExtensionAuth; connection: ExtensionConnection; loaded: ExtensionLoaded }

export type ExtensionDisplayAction =
  | "install" | "configure" | "get_api_key" | "authorize" | "reauthorize"
  | "reconnect" | "reset_auth" | "copy_diagnostic" | "retry" | "details"

export type ExtensionDisplayState =
  | "not_installed" | "disabled" | "needs_config" | "needs_auth" | "authorized_disconnected"
  | "enabled" | "connecting" | "startup_isolated" | "error" | "unknown" | "inapplicable"

/** `name`:连接器组件在引擎里的服务名(展示附加字段;问题提醒据此认出「这个连接器归某个已装包管」)。 */
export type ExtensionComponentStatus = ExtensionReadiness & { componentId: string; kind: ExtensionComponentKind; enabled: boolean; name?: string; displayName?: string; shortDescription?: string; authKind?: "none" | "secret" | "oauth" | "local-app"; waitingAppName?: string;
  tools?: readonly { name: string; title?: string; description?: string; annotations?: { readOnlyHint?: boolean; destructiveHint?: boolean }; risk: "low" | "mid" | "high" }[]
}

export type ExtensionStatusProjectionV1 = PackageScopeKey & {
  v: 1
  revision: number
  observedAt: number
  installed: boolean
  enabled: boolean
  operation: PackageOperation
  readiness: ExtensionReadiness
  components: readonly ExtensionComponentStatus[]
  observation: "current" | "unavailable"
  display: { state: ExtensionDisplayState; actions: readonly ExtensionDisplayAction[] }
  /** 展示附加字段(出参容错):用户认得的名字。 */
  displayName?: string
  /** 展示附加字段:这个包在定制中心以什么出现 —— `package` = 包管理页;`native` = 单条原生行(连接器 / 技能…)。 */
  surface?: "package" | "native"
}

// ── §4.3.2 定向收敛 ─────────────────────────────────────────────────────────────────────────────
export type ExtensionTarget = PackageScopeKey & { componentIds: readonly string[] }
export type ExtensionConvergence = { phase: "engine-ready" } | { phase: "reload" | "mutation"; targets: readonly ExtensionTarget[] }

// ── §4.3.3 RPC ─────────────────────────────────────────────────────────────────────────────────
export type ExtensionScope = { kind: "global" } | { kind: "project"; directory: string }
export type InstallReference =
  | { kind: "catalog"; id: `package:${string}` }
  | { kind: "marketplace"; marketplace: string; plugin: string }
  | { kind: "candidate"; id: string }
export type InstallResult =
  | { status: "installed"; packageId: string; scopeKey: string; operationId: string; nextAction: "none" | "prompt_api_key" | "prompt_oauth" }
  | { status: "failed"; code: "unknown_entry" | "invalid_package" | "source_changed" | "denied" | "io" }
/**
 * C2 / AC-12:一次「测试连接」里某个组件的本次结果,取自同一次收敛在它实际适用的位置上的观测。
 * 有一处明确失败就是 failed(原因只用观测带回的);全部位置都连上才是 connected;其余(等待中、未载入、无可归属的观测)是 unconfirmed。
 */
export type ConnectorAttemptV1 = { componentId: string; outcome: "connected" | "failed" | "unconfirmed"; reason?: string }
export type PackageActionResult =
  | { ok: true; status: ExtensionStatusProjectionV1; attempts?: readonly ConnectorAttemptV1[] }
  | { ok: false; code: "not_found" | "conflict" | "invalid_input" | "credential_rejected" | "io"; message?: string }
export type ConnectorAuthFailureCode = "invalid_client" | "unrecognized_client_id" | "access_denied" | "expired" | "cancelled" | "transport"
export type ConnectorAuthFailure = { code: ConnectorAuthFailureCode; message: string }

const CONNECTOR_AUTH_FAILURE_CODES: ReadonlySet<string> = new Set<ConnectorAuthFailureCode>(["invalid_client", "unrecognized_client_id", "access_denied", "expired", "cancelled", "transport"])

/**
 * 引擎一次授权尝试的终态 ⇒ `ConnectorAuthFailure`(main 投影与 renderer 授权框共用这一份映射)。
 * 码来自已接管 `core/src/mcp/oauth.ts` 写的登记前缀;没有可识别的码按 `transport`(可重试)处理,原文照给。
 */
export function connectorAuthFailureOf(status: { status: string; message?: string }): ConnectorAuthFailure | undefined {
  if (status.status === "expired") return { code: "expired", message: "授权已过期" }
  if (status.status !== "failed") return undefined
  const raw = status.message ?? ""
  const parsed = parseFailureCode(raw)
  if (parsed && CONNECTOR_AUTH_FAILURE_CODES.has(parsed.code)) return { code: parsed.code as ConnectorAuthFailureCode, message: parsed.text }
  return { code: "transport", message: parsed?.text ?? raw }
}
export type ExtensionStatusQuery = { id?: string; kind?: ExtensionComponentKind; directory?: string }

/** #1994 AC-01:密钥遮盖失败诊断(只含闭集字段;与 sidecar 消息的 HubDiagnosticEntry 同形)。 */
export type ExtensionDiagnosticEntry = { at: number; event: "secret-mask.failed"; phase: string; errorCode: string; sourceKind: string; outcome: string; tool?: string }

/** §4.1.3:`extensions.diagnostics()`(IPC)与 `codepuppy_diagnostics`(经 hubBridge)共用的同一份脱敏诊断。
 *  只有白名单字段:没有路径、secretRefs、token、日志行、错误正文。 */
export type ExtensionDiagnosticsReport = {
  version: string
  channel: string
  os: string
  shell?: string
  extensions: ExtensionStatusProjectionV1[]
  diagnostics: ExtensionDiagnosticEntry[]
}

// ── §4.2.1 外部候选 ────────────────────────────────────────────────────────────────────────────
export type ExternalCandidateSource = "claude" | "codex"
export type ExternalCandidate = { candidateId: string; source: ExternalCandidateSource; name: string; componentCount: number; alreadyInstalled: boolean }
export type DiscoverExternalCandidatesInput = { source: ExternalCandidateSource; scope: ExtensionScope }
export type ImportSelectedCandidatesInput = { candidateIds: readonly string[]; scope: ExtensionScope }
export type ImportSelectedCandidatesResult =
  | { ok: true; packageIds: readonly string[]; revision: number }
  | { ok: false; code: "invalid_candidate" | "source_changed" | "invalid_package" | "consent_required" | "io" }

// ── 纯函数:§4.3.1 的聚合顺序与 display ─────────────────────────────────────────────────────────

const READY = 8
/** 多组件包的聚合顺序:tripped/failed → client_config_error → needs_api_key → needs_auth/auth_expired → authenticated+disconnected
 *  → 本文件夹不适用 → connecting/unknown → 全部就绪。返回值越小越「靠前」。 */
function rank(readiness: ExtensionReadiness): number {
  if (readiness.loaded === "tripped" || readiness.connection.kind === "tripped") return 0
  if (readiness.loaded === "failed") return 1
  if (readiness.auth.kind === "client_config_error") return 2
  if (readiness.auth.kind === "needs_api_key") return 3
  if (readiness.auth.kind === "needs_auth" || readiness.auth.kind === "auth_expired") return 4
  if (readiness.connection.kind === "disconnected") return 5
  if (readiness.connection.kind === "inapplicable") return 6
  if (readiness.connection.kind === "connecting" || readiness.loaded === "unknown") return 7
  return READY
}

/** 组件状态 ⇒ 包聚合状态。混合包不能「任一个 connected 即 enabled」;toolCount 为去重后各连接器工具数之和。 */
export function aggregateReadiness(components: readonly ExtensionReadiness[]): ExtensionReadiness {
  if (!components.length) return { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "not_applicable" }
  const worst = components.reduce((a, b) => (rank(b) < rank(a) ? b : a))
  if (rank(worst) < READY) return worst
  const connected = components.filter((item) => item.connection.kind === "connected")
  const auth = components.find((item) => item.auth.kind === "authenticated")?.auth ?? { kind: "not_required" as const }
  return {
    auth,
    connection: connected.length
      ? { kind: "connected", toolCount: connected.reduce((sum, item) => sum + (item.connection.kind === "connected" ? item.connection.toolCount : 0), 0) }
      : { kind: "not_applicable" },
    loaded: components.some((item) => item.loaded === "loaded") ? "loaded" : "not_applicable",
  }
}

/** main 唯一给出 display 的地方;renderer / 助手不再按 error 子串自行推导。 */
export function projectExtensionDisplay(input: { installed: boolean; enabled: boolean; readiness: ExtensionReadiness }): ExtensionStatusProjectionV1["display"] {
  const { readiness } = input
  if (!input.installed) return { state: "not_installed", actions: ["install"] }
  if (!input.enabled) return { state: "disabled", actions: ["details"] }
  if (readiness.loaded === "tripped" || readiness.connection.kind === "tripped") return { state: "startup_isolated", actions: ["details", "retry"] }
  if (readiness.loaded === "failed") return { state: "error", actions: ["details", "retry"] }
  if (readiness.auth.kind === "client_config_error") return { state: "error", actions: ["reset_auth", "retry", "copy_diagnostic"] }
  if (readiness.auth.kind === "needs_api_key") return { state: "needs_config", actions: ["configure", "get_api_key"] }
  if (readiness.auth.kind === "needs_auth") return { state: "needs_auth", actions: ["authorize"] }
  if (readiness.auth.kind === "auth_expired") return { state: "needs_auth", actions: ["reauthorize"] }
  if (readiness.connection.kind === "disconnected")
    return readiness.auth.kind === "authenticated"
      ? { state: "authorized_disconnected", actions: ["reconnect", "reauthorize"] }
      : { state: "error", actions: ["reconnect", "details"] }
  // 不适用不是问题:只说原因,不给重连。
  if (readiness.connection.kind === "inapplicable") return { state: "inapplicable", actions: ["details"] }
  if (readiness.connection.kind === "connecting") return { state: "connecting", actions: ["details"] }
  if (readiness.loaded === "unknown") return { state: "unknown", actions: ["details"] }
  // 已连上的工具连接可以「测试连接」(重连同一条路);有账户的还能切换账户。
  const test: ExtensionDisplayAction[] = readiness.connection.kind === "connected" ? ["reconnect"] : []
  return { state: "enabled", actions: [...test, ...(readiness.auth.kind === "authenticated" ? (["reauthorize"] as const) : []), "details"] }
}

/** §2.2-E:host-code 运行态 ⇒ 组件就绪。熔断立即投影为 tripped(⇒ 启动异常(已隔离));准入被确定性拒绝
 *  (管理规则 / 项目未允许 / 不兼容 / 未授权…)投影为 failed(⇒ error)。只有换代中的 pending(运行时还没起来)
 *  不是本包的操作:loaded=unknown 且「没有新观测」,由调用方沿用上次已知稳态。 */
export function hostCodeReadiness(
  row: { state: "normal" | "disabled" | "quarantined" | "pending"; reason?: string; tripReason?: string } | undefined,
  auth: ExtensionAuth,
): { readiness: ExtensionReadiness; observed: boolean } {
  if (row?.state === "quarantined") return { readiness: { auth, connection: { kind: "tripped", error: row.tripReason ?? "quarantined" }, loaded: "tripped" }, observed: true }
  if (row?.state === "normal") return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "loaded" }, observed: true }
  if (row?.state === "disabled") return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "not_applicable" }, observed: true }
  if (row?.state === "pending" && row.reason && row.reason !== "runtime-unavailable")
    return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "failed" }, observed: true }
  return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "unknown" }, observed: false }
}

// ── §4.1.3 诊断用的投影:按白名单重建,丢掉一切自由文本 ─────────────────────────────────────────

const AUTH_KINDS = new Set(["not_required", "authenticated", "needs_auth", "auth_expired", "needs_api_key", "client_config_error"])
const CONNECTION_KINDS = new Set(["not_applicable", "connecting", "connected", "disconnected", "tripped", "inapplicable"])
const INAPPLICABLE_REASONS = new Set<string>(["not_git_repo"])
const LOADED = new Set<string>(["not_applicable", "unknown", "loaded", "failed", "tripped"])
const OPERATION_KINDS = new Set<string>(["installing", "activating", "updating", "removing", "reconnecting"])
const DISPLAY_STATES = new Set<string>(["not_installed", "disabled", "needs_config", "needs_auth", "authorized_disconnected", "enabled", "connecting", "startup_isolated", "error", "unknown", "inapplicable"])
const DISPLAY_ACTIONS = new Set<string>(["install", "configure", "get_api_key", "authorize", "reauthorize", "reconnect", "reset_auth", "copy_diagnostic", "retry", "details"])
const COMPONENT_KINDS = new Set<string>(["skill", "agent", "command", "mcp", "cloud", "opencode-plugin"])
const TOKEN = /^[a-z0-9_.:-]{1,64}$/i

function diagnosticReadiness(raw: unknown): ExtensionReadiness | undefined {
  if (!isRecord(raw) || !isRecord(raw.auth) || !isRecord(raw.connection) || typeof raw.loaded !== "string" || !LOADED.has(raw.loaded)) return
  const authKind = raw.auth.kind
  if (typeof authKind !== "string" || !AUTH_KINDS.has(authKind)) return
  let auth: ExtensionAuth
  if (authKind === "needs_api_key") {
    const keys = raw.auth.missingKeys
    if (!Array.isArray(keys) || !keys.every((key) => isRecord(key) && text(key.id, 256) && text(key.label, 256))) return
    auth = { kind: "needs_api_key", missingKeys: keys.map((key) => ({ id: String(key.id), label: String(key.label) })) }
  } else if (authKind === "client_config_error") {
    // 码是闭集;原文不进诊断(core 写的固定短句之外的任何文本都可能带地址 / 令牌)。
    if (typeof raw.auth.code !== "string" || !TOKEN.test(raw.auth.code)) return
    auth = { kind: "client_config_error", code: raw.auth.code, message: "" }
  } else auth = { kind: authKind } as ExtensionAuth
  const connectionKind = raw.connection.kind
  if (typeof connectionKind !== "string" || !CONNECTION_KINDS.has(connectionKind)) return
  const connection: ExtensionConnection | undefined =
    connectionKind === "connected"
      ? { kind: "connected", toolCount: typeof raw.connection.toolCount === "number" && Number.isFinite(raw.connection.toolCount) ? raw.connection.toolCount : 0 }
      : connectionKind === "disconnected"
        ? { kind: "disconnected", canReconnect: true }
        : connectionKind === "tripped"
          ? { kind: "tripped", error: typeof raw.connection.error === "string" && TOKEN.test(raw.connection.error) ? raw.connection.error : "quarantined" }
          : connectionKind === "inapplicable"
            ? typeof raw.connection.reason === "string" && INAPPLICABLE_REASONS.has(raw.connection.reason) ? { kind: "inapplicable", reason: raw.connection.reason as ExtensionInapplicableReason } : undefined
            : ({ kind: connectionKind } as ExtensionConnection)
  if (!connection) return
  return { auth, connection, loaded: raw.loaded as ExtensionLoaded }
}

/** 一条投影 ⇒ 诊断里那一条(main 产出与 ext 解析用同一个函数);形状不对 ⇒ undefined。 */
export function diagnosticProjection(raw: unknown): ExtensionStatusProjectionV1 | undefined {
  if (!isRecord(raw) || raw.v !== 1 || !text(raw.packageId, 256) || typeof raw.scopeKey !== "string" || raw.scopeKey.length > 256) return
  if (typeof raw.revision !== "number" || typeof raw.observedAt !== "number" || typeof raw.installed !== "boolean" || typeof raw.enabled !== "boolean") return
  if (raw.observation !== "current" && raw.observation !== "unavailable") return
  const readiness = diagnosticReadiness(raw.readiness)
  if (!readiness || !isRecord(raw.operation) || !isRecord(raw.display) || !Array.isArray(raw.components)) return
  const operationKind = raw.operation.kind
  const operation: PackageOperation =
    operationKind === "idle"
      ? { kind: "idle" }
      : typeof operationKind === "string" && OPERATION_KINDS.has(operationKind) && text(raw.operation.operationId, 128) && typeof raw.operation.startedAt === "number"
        ? { kind: operationKind as PackageOperationKind, operationId: raw.operation.operationId, startedAt: raw.operation.startedAt }
        : { kind: "idle" }
  const components: ExtensionComponentStatus[] = []
  for (const component of raw.components) {
    const value = diagnosticReadiness(component)
    if (!value || !isRecord(component) || !text(component.componentId, 256) || typeof component.kind !== "string" || !COMPONENT_KINDS.has(component.kind)) return
    components.push({ ...value, componentId: component.componentId, kind: component.kind as ExtensionComponentKind, enabled: component.enabled === true,
      ...Object.fromEntries(["name", "displayName", "shortDescription", "waitingAppName"].flatMap(key => text(component[key], 1024) ? [[key, component[key]]] : [])),
      ...(["none", "secret", "oauth", "local-app"].includes(String(component.authKind)) ? { authKind: component.authKind as ExtensionComponentStatus["authKind"] } : {}),
      ...(Array.isArray(component.tools) ? { tools: component.tools.flatMap(tool => isRecord(tool) && text(tool.name, 256) && ["low", "mid", "high"].includes(String(tool.risk)) ? [{ name: tool.name, risk: tool.risk as "low" | "mid" | "high", ...(isRecord(tool.annotations) ? { annotations: { ...(typeof tool.annotations.readOnlyHint === "boolean" ? { readOnlyHint: tool.annotations.readOnlyHint } : {}), ...(typeof tool.annotations.destructiveHint === "boolean" ? { destructiveHint: tool.annotations.destructiveHint } : {}) } } : {}), ...(text(tool.title, 1024) ? { title: tool.title } : {}), ...(text(tool.description, 4096) ? { description: tool.description } : {}) }] : []) } : {}),
    })
  }
  if (typeof raw.display.state !== "string" || !DISPLAY_STATES.has(raw.display.state) || !Array.isArray(raw.display.actions)) return
  return {
    v: 1,
    packageId: raw.packageId,
    scopeKey: raw.scopeKey,
    revision: raw.revision,
    observedAt: raw.observedAt,
    installed: raw.installed,
    enabled: raw.enabled,
    operation,
    readiness,
    components,
    observation: raw.observation,
    display: { state: raw.display.state as ExtensionDisplayState, actions: raw.display.actions.filter((action): action is ExtensionDisplayAction => typeof action === "string" && DISPLAY_ACTIONS.has(action)) },
    ...(text(raw.displayName, 256) ? { displayName: raw.displayName } : {}),
    ...(raw.surface === "package" || raw.surface === "native" ? { surface: raw.surface } : {}),
  }
}

const DIAGNOSTIC_FIELD = /^[a-z0-9_.-]{1,64}$/i
/** 诊断报告的白名单解码(ext 侧读 sidecar 应答、main 侧产出都过它);任何一项形状不对 ⇒ 整份作废。 */
export function decodeDiagnosticsReport(raw: unknown): ExtensionDiagnosticsReport | undefined {
  if (!isRecord(raw) || !text(raw.version, 64) || !text(raw.channel, 32) || !text(raw.os, 128)) return
  if (raw.shell !== undefined && (!text(raw.shell, 64) || raw.shell.includes("/"))) return
  if (!Array.isArray(raw.extensions) || !Array.isArray(raw.diagnostics)) return
  const extensions: ExtensionStatusProjectionV1[] = []
  for (const item of raw.extensions) {
    const projection = diagnosticProjection(item)
    if (!projection) return
    extensions.push(projection)
  }
  const diagnostics: ExtensionDiagnosticEntry[] = []
  for (const entry of raw.diagnostics) {
    if (!isRecord(entry) || typeof entry.at !== "number" || entry.event !== "secret-mask.failed") return
    if (![entry.phase, entry.errorCode, entry.sourceKind, entry.outcome].every((value) => typeof value === "string" && DIAGNOSTIC_FIELD.test(value))) return
    if (entry.tool !== undefined && !text(entry.tool, 256)) return
    diagnostics.push({ at: entry.at, event: "secret-mask.failed", phase: String(entry.phase), errorCode: String(entry.errorCode), sourceKind: String(entry.sourceKind), outcome: String(entry.outcome), ...(typeof entry.tool === "string" ? { tool: entry.tool } : {}) })
  }
  return { version: raw.version, channel: raw.channel, os: raw.os, ...(typeof raw.shell === "string" ? { shell: raw.shell } : {}), extensions, diagnostics }
}

// ── renderer → main 入参严格解码 ────────────────────────────────────────────────────────────────

const isRecord = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const onlyKeys = (value: Record<string, unknown>, keys: readonly string[]) => Object.keys(value).every((key) => keys.includes(key))
const text = (value: unknown, max = 512): value is string => typeof value === "string" && value.length > 0 && value.length <= max

export function decodePackageScopeKey(raw: unknown, extra: readonly string[] = []): (PackageScopeKey & Record<string, unknown>) | undefined {
  if (!isRecord(raw) || !onlyKeys(raw, ["packageId", "scopeKey", ...extra])) return
  if (!text(raw.packageId, 256) || typeof raw.scopeKey !== "string" || raw.scopeKey.length > 256) return
  return raw as PackageScopeKey & Record<string, unknown>
}

export function decodeExtensionScope(raw: unknown): ExtensionScope | undefined {
  if (!isRecord(raw)) return
  if (raw.kind === "global" && onlyKeys(raw, ["kind"])) return { kind: "global" }
  if (raw.kind === "project" && onlyKeys(raw, ["kind", "directory"]) && text(raw.directory, 4096)) return { kind: "project", directory: raw.directory }
}

export function decodeInstallReference(raw: unknown): InstallReference | undefined {
  if (!isRecord(raw)) return
  if (raw.kind === "catalog" && onlyKeys(raw, ["kind", "id"]) && text(raw.id, 256) && raw.id.startsWith("package:")) return { kind: "catalog", id: raw.id as `package:${string}` }
  if (raw.kind === "marketplace" && onlyKeys(raw, ["kind", "marketplace", "plugin"]) && text(raw.marketplace, 256) && text(raw.plugin, 256))
    return { kind: "marketplace", marketplace: raw.marketplace, plugin: raw.plugin }
  if (raw.kind === "candidate" && onlyKeys(raw, ["kind", "id"]) && text(raw.id, 256)) return { kind: "candidate", id: raw.id }
}

export function decodeStatusQuery(raw: unknown): ExtensionStatusQuery | undefined {
  if (raw === undefined) return {}
  if (!isRecord(raw) || !onlyKeys(raw, ["id", "kind", "directory"])) return
  if (raw.id !== undefined && !text(raw.id, 256)) return
  if (raw.kind !== undefined && !text(raw.kind, 64)) return
  if (raw.directory !== undefined && !text(raw.directory, 4096)) return
  return raw as ExtensionStatusQuery
}

/** 凭据值只收字符串;键是否为包声明的 key 由 main 对照账本再判。 */
export function decodeCredentialValues(raw: unknown): Record<string, string> | undefined {
  if (!isRecord(raw)) return
  const out: Record<string, string> = {}
  for (const [key, value] of Object.entries(raw)) {
    if (!text(key, 256) || typeof value !== "string" || value.length > 16_384) return
    out[key] = value
  }
  return out
}
