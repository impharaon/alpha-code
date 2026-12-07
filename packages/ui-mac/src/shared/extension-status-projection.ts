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

export type ExtensionLoaded = "not_applicable" | "unknown" | "loaded" | "failed" | "tripped"
export type ExtensionReadiness = { auth: ExtensionAuth; connection: ExtensionConnection; loaded: ExtensionLoaded }

export type ExtensionDisplayAction =
  | "install" | "configure" | "get_api_key" | "authorize" | "reauthorize"
  | "reconnect" | "reset_auth" | "copy_diagnostic" | "retry" | "details"

export type ExtensionDisplayState =
  | "not_installed" | "disabled" | "needs_config" | "needs_auth" | "authorized_disconnected"
  | "enabled" | "connecting" | "startup_isolated" | "error" | "unknown"

export type ExtensionComponentStatus = ExtensionReadiness & { componentId: string; kind: ExtensionComponentKind }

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
export type PackageActionResult =
  | { ok: true; status: ExtensionStatusProjectionV1 }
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

// ── §4.2.1 外部候选 ────────────────────────────────────────────────────────────────────────────
export type ExternalCandidateSource = "claude" | "codex"
export type ExternalCandidate = { candidateId: string; source: ExternalCandidateSource; name: string; componentCount: number; alreadyInstalled: boolean }
export type DiscoverExternalCandidatesInput = { source: ExternalCandidateSource; scope: ExtensionScope }
export type ImportSelectedCandidatesInput = { candidateIds: readonly string[]; scope: ExtensionScope }
export type ImportSelectedCandidatesResult =
  | { ok: true; packageIds: readonly string[]; revision: number }
  | { ok: false; code: "invalid_candidate" | "source_changed" | "invalid_package" | "io" }

// ── 纯函数:§4.3.1 的聚合顺序与 display ─────────────────────────────────────────────────────────

/** 多组件包的聚合顺序:tripped/failed → client_config_error → needs_api_key → needs_auth/auth_expired → authenticated+disconnected
 *  → connecting/unknown → 全部就绪。返回值越小越「靠前」。 */
function rank(readiness: ExtensionReadiness): number {
  if (readiness.loaded === "tripped" || readiness.connection.kind === "tripped") return 0
  if (readiness.loaded === "failed") return 1
  if (readiness.auth.kind === "client_config_error") return 2
  if (readiness.auth.kind === "needs_api_key") return 3
  if (readiness.auth.kind === "needs_auth" || readiness.auth.kind === "auth_expired") return 4
  if (readiness.connection.kind === "disconnected") return 5
  if (readiness.connection.kind === "connecting" || readiness.loaded === "unknown") return 6
  return 7
}

/** 组件状态 ⇒ 包聚合状态。混合包不能「任一个 connected 即 enabled」;toolCount 为去重后各连接器工具数之和。 */
export function aggregateReadiness(components: readonly ExtensionReadiness[]): ExtensionReadiness {
  if (!components.length) return { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "not_applicable" }
  const worst = components.reduce((a, b) => (rank(b) < rank(a) ? b : a))
  if (rank(worst) < 7) return worst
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
  if (readiness.connection.kind === "connecting") return { state: "connecting", actions: ["details"] }
  if (readiness.loaded === "unknown") return { state: "unknown", actions: ["details"] }
  return { state: "enabled", actions: readiness.auth.kind === "authenticated" ? ["reconnect", "reauthorize", "details"] : ["details"] }
}

/** §2.2-E:host-code 运行态 ⇒ 组件就绪。换代 / 等待中的 pending 不是本包的操作:loaded=unknown 且「没有新观测」,
 *  由调用方沿用上次已知稳态;只有熔断立即投影为 tripped(⇒ 启动异常(已隔离))。 */
export function hostCodeReadiness(
  row: { state: "normal" | "disabled" | "quarantined" | "pending"; tripReason?: string } | undefined,
  auth: ExtensionAuth,
): { readiness: ExtensionReadiness; observed: boolean } {
  if (row?.state === "quarantined") return { readiness: { auth, connection: { kind: "tripped", error: row.tripReason ?? "quarantined" }, loaded: "tripped" }, observed: true }
  if (row?.state === "normal") return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "loaded" }, observed: true }
  return { readiness: { auth, connection: { kind: "not_applicable" }, loaded: "unknown" }, observed: false }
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
