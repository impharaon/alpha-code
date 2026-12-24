import { isSourceCommandFailure, type PackageSourceV1 } from "../../../../ext/host/shared/plugin-install"
import { UNAVAILABLE_PLUGIN_HOOKS } from "@codepuppy/kernel/plugin-hook-events"
import type { PluginSourceIdV1 } from "../../main/plugin-sources"
import type {
  CatalogPackageActionKindV1,
  CatalogPackageComponentV1,
  CatalogPackageReasonCodeV1,
  CatalogPackageVerdictV1,
  CatalogPackageViewV1,
} from "../../shared/catalog-package-view"
import type { PackageComponentSkipReasonV1 } from "../../shared/catalog-package-view"
import type { InstalledPackageV1 } from "../../preload/types"
import type { LanguageServerStateV1 } from "../../../../ext/host/main/codepuppy-sidecar-messages"
import type { NotRunningReasonV1 } from "../../shared/package-admission"
import type { ExtensionComponentStatus, ExtensionStatusProjectionV1 } from "../../../../ext/host/shared/extension-status-projection"

const NOT_RUNNING_KEYS = {
  "kind-not-supported-yet": "codepuppy.ext.packageNotRunningKind",
  "needs-plugin-files": "codepuppy.ext.packageNotRunningFiles",
  "unresolved-app-id": "codepuppy.ext.packageNotRunningApp",
  "native-js-plugin": "codepuppy.ext.packageNotRunningNative",
  "invalid-definition": "codepuppy.ext.packageNotRunningDefinition",
  "missing-entry": "codepuppy.ext.packageNotRunningMissing",
  "unavailable-trigger": "codepuppy.ext.packageNotRunningTrigger",
  "unsupported-host-capability": "codepuppy.ext.packageNotRunningCapability",
  "unsupported-setting": "codepuppy.ext.packageNotRunningSetting",
} as const satisfies Record<NotRunningReasonV1, string>

const UNAVAILABLE_HOOK_KEYS = {
  PermissionDenied: "codepuppy.ext.packageHookPermissionDenied",
  CwdChanged: "codepuppy.ext.packageHookCwdChanged",
  TaskCreated: "codepuppy.ext.packageHookTaskCreated",
  TaskCompleted: "codepuppy.ext.packageHookTaskCompleted",
  TeammateIdle: "codepuppy.ext.packageHookTeammateIdle",
} as const satisfies Record<keyof typeof UNAVAILABLE_PLUGIN_HOOKS, string>

/** Design v3.4 R-l: package row text for each language server state reported by its runtime. */
const LANGUAGE_SERVER_KEYS = {
  enabled: "codepuppy.ext.packageLanguageEnabled",
  "dependency-missing": "codepuppy.ext.packageLanguageMissing",
  "start-error": "codepuppy.ext.packageLanguageStartError",
  "protocol-error": "codepuppy.ext.packageLanguageProtocolError",
  "diagnostics-ready": "codepuppy.ext.packageLanguageReady",
} as const satisfies Record<LanguageServerStateV1, string>

export function pluginSourceLabelKey(source: PluginSourceIdV1 | "local-folder") {
  return ({
    catalog: "codepuppy.ext.packageSourceHub",
    "local-folder": "codepuppy.ext.packageSourceLocal",
    "claude-marketplace": "codepuppy.ext.packageSourceClaude",
    "codex-marketplace": "codepuppy.ext.packageSourceCodex",
    "opencode-npm": "codepuppy.ext.packageSourceOpenCode",
    "mcp-registry": "codepuppy.ext.packageSourceOfficialMcp",
  } as const)[source]
}

/**
 * 助手发起安装时执行闸记下的来源(`metadata.install.source` / `policy.install.source`)→ 来源名文案键。
 * wire 上的值不认识(含原型链上的键、本地文件夹)⇒ undefined,卡上不写来源。
 */
export function installSourceLabelKey(source: unknown) {
  if (source === "created") return "codepuppy.ext.packageSourceMine" as const
  const known = typeof source === "string" && source !== "local-folder" ? pluginSourceLabelKey(source as PluginSourceIdV1) : undefined
  return typeof known === "string" ? known : undefined
}

function sourceLabelKey(source: PackageSourceV1) {
  return source.kind === "created" ? "codepuppy.ext.packageSourceMine" as const
    : source.kind === "local-folder" ? "codepuppy.ext.packageSourceLocal" as const
    : source.kind === "git" ? "codepuppy.ext.packageSourceGit" as const
    : pluginSourceLabelKey(source.kind === "marketplace" ? source.ecosystem === "claude" ? "claude-marketplace" : "codex-marketplace" : source.kind === "npm" ? "opencode-npm" : source.kind)
}

/** Where a source points, field by field; a field the source did not record (a catalog's upstream may lack a commit) is left out. */
function sourceDetailOf(source: PackageSourceV1 | undefined) {
  const parts = source?.kind === "local-folder" ? [source.path]
    : source?.kind === "git" ? [source.repository, source.ref, source.commit?.slice(0, 12), source.path]
    : source?.kind === "marketplace" ? [source.repository, source.commit, source.path]
    : source?.kind === "npm" ? [source.name, source.version]
    : source?.kind === "mcp-registry" ? [source.serverName, source.version]
    : []
  return parts.filter(Boolean).join(" · ") || undefined
}

/** Display-only graph projection; package names and prefixes never establish provenance. */
export function installedPackagePresentation(pack: Pick<InstalledPackageV1, "source" | "upstreamOrigin" | "origin" | "notRunning" | "languageServers">) {
  const source = pack.source
  const sourceKey = source ? sourceLabelKey(source) : pack.origin === "catalog" ? pluginSourceLabelKey("catalog") : "codepuppy.ext.packageSourceLocal"
  const upstream = pack.upstreamOrigin

  return {
    sourceKey,
    sourceDetail: sourceDetailOf(source),
    // §4.7: a catalog package's own upstream, on its own row; display only.
    upstream: upstream ? { key: sourceLabelKey(upstream), detail: sourceDetailOf(upstream) } : undefined,
    notRunning: (pack.notRunning ?? []).map((item) => ({
      sourceName: item.sourceName,
      reasonKey: item.reason === "unavailable-trigger" && Object.hasOwn(UNAVAILABLE_HOOK_KEYS, item.sourceName) ? UNAVAILABLE_HOOK_KEYS[item.sourceName as keyof typeof UNAVAILABLE_HOOK_KEYS] : NOT_RUNNING_KEYS[item.reason],
    })),
    languageServers: (pack.languageServers ?? []).map((item) => ({
      sourceName: item.sourceName,
      reasonKey: LANGUAGE_SERVER_KEYS[item.state],
      detail: item.detail ?? "",
      failed: item.state === "dependency-missing" || item.state === "start-error" || item.state === "protocol-error",
    })),
  } as const
}

const VERDICT_KEYS = {
  compatible: "codepuppy.ext.packageVerdictCompatible",
  "update-required": "codepuppy.ext.packageVerdictUpdateRequired",
  blocked: "codepuppy.ext.packageVerdictBlocked",
} as const satisfies Record<CatalogPackageVerdictV1, string>

const ACTION_KEYS = {
  install: "codepuppy.ext.packageActionInstall",
  "update-codepuppy": "codepuppy.ext.packageActionUpdateCodePuppy",
  "resolve-prerequisite": "codepuppy.ext.packageActionResolvePrerequisite",
  none: "codepuppy.ext.packageActionNone",
} as const satisfies Record<CatalogPackageActionKindV1, string>

const REASON_KEYS = {
  "package-compatible": "codepuppy.ext.packageReasonCompatible",
  "package-prerequisite-required": "codepuppy.ext.packageReasonPrerequisiteRequired",
  "package-host-update-required": "codepuppy.ext.packageReasonHostUpdateRequired",
  "package-invalid": "codepuppy.ext.packageReasonInvalid",
  "package-payload-unavailable": "codepuppy.ext.packageReasonPayloadUnavailable",
  "package-payload-integrity": "codepuppy.ext.packageReasonPayloadIntegrity",
  "package-payload-invalid": "codepuppy.ext.packageReasonPayloadInvalid",
  "package-prerequisite-invalid": "codepuppy.ext.packageReasonPrerequisiteInvalid",
  "package-platform-unsupported": "codepuppy.ext.packageReasonPlatformUnsupported",
} as const satisfies Record<CatalogPackageReasonCodeV1, string>

const PREREQUISITE_KEYS = {
  ready: "codepuppy.ext.packagePrerequisiteReady",
  "required-action": "codepuppy.ext.packagePrerequisiteRequired",
} as const satisfies Record<CatalogPackageViewV1["prerequisites"]["status"], string>

/**
 * `#697`:每个 skip token 都必须有一句用户读得懂的话。`satisfies Record<…>` 让 decoder 新增一个
 * token 时**这里编译不过**,而不是让详情页悄悄显示一个空字符串或一段原始 token。
 */
const SKIP_REASON_KEYS = {
  "component-capability-unsupported": "codepuppy.ext.packageSkipCapabilityUnsupported",
  "component-media-type-mismatch": "codepuppy.ext.packageSkipMediaTypeMismatch",
  "component-profile-unsupported": "codepuppy.ext.packageSkipProfileUnsupported",
} as const satisfies Record<PackageComponentSkipReasonV1, string>

export const packageSkipReasonKey = (reason: PackageComponentSkipReasonV1) => SKIP_REASON_KEYS[reason]

const ROLE_KEYS = {
  root: "codepuppy.ext.packageComponentRoot",
  leaf: "codepuppy.ext.packageComponentLeaf",
} as const satisfies Record<CatalogPackageComponentV1["role"], string>

/**
 * One row of the detail page's component table. `included` decides which of the two answers the
 * user gets — "this arrives" or "this does not arrive, because …" — and the reason travels as the
 * decoder's own token so the detail page, the confirm screen and the receipt cannot drift apart.
 */
export function packageComponentPresentation(component: CatalogPackageComponentV1) {
  return {
    roleKey: ROLE_KEYS[component.role],
    requirementKey: component.required ? "codepuppy.ext.packageRequired" : "codepuppy.ext.packageOptional",
    stateKey: component.included ? "codepuppy.ext.packageComponentIncluded" : "codepuppy.ext.packageComponentSkipped",
    skipReasonKey: component.skipReasonCode ? SKIP_REASON_KEYS[component.skipReasonCode] : undefined,
  }
}

/**
 * `#698`:整包移除之后,有些部件会**留下来**。用户看到「移除成功」却发现某个技能还在,如果
 * 系统说不出为什么,那和一个 bug 没有区别。四个 token 各对一句话:还有别的扩展包在用它 /
 * 你自己也单独装过它 / 它比 Code Puppy 开始记录扩展包还早 / 它不由 Code Puppy 管理。
 *
 * `satisfies Record<…>` 只在**编译期**挡漏项,而 bun 直接剥类型 —— 新增一个 token 时运行期
 * 拿到的是 `undefined`,`t(undefined)` 会渲染出空白。所以真正的判据是
 * `ext-package-presentation.test.ts` 里那条穷举:它遍历本表并对每个 key 断言 en/zh 都存在且非空。
 */
const RETAINED_REASON_KEYS = {
  "shared-with-package": "codepuppy.ext.packageKeptShared",
  "user-installed": "codepuppy.ext.packageKeptUserInstalled",
  "legacy-protected": "codepuppy.ext.packageKeptLegacy",
  unmanaged: "codepuppy.ext.packageKeptUnmanaged",
} as const satisfies Record<"shared-with-package" | "user-installed" | "legacy-protected" | "unmanaged", string>

export const PACKAGE_RETAINED_REASONS_V1 = ["shared-with-package", "user-installed", "legacy-protected", "unmanaged"] as const

export const packageRetainedReasonKey = (reason: string): string | undefined =>
  (RETAINED_REASON_KEYS as Record<string, string | undefined>)[reason]

export function packagePresentation(view: CatalogPackageViewV1) {
  return {
    verdictKey: VERDICT_KEYS[view.verdict],
    actionKey: ACTION_KEYS[view.action.kind],
    reasonKey: REASON_KEYS[view.action.reasonCode],
    prerequisiteKey: PREREQUISITE_KEYS[view.prerequisites.status],
  }
}


/** User-facing copy uses stable codes; main detail remains diagnostic text. */
export function pluginInstallFailureKey(code: Extract<import("../../../../ext/host/shared/plugin-install").InstallOutcomeV1, { ok: false }>["code"]) {
  return ({
    "unknown-id": "codepuppy.ext.sourceUnknownId",
    "source-unreachable": "codepuppy.ext.sourceUnreachable",
    "source-changed": "codepuppy.ext.sourceChanged",
    "nothing-runnable": "codepuppy.ext.sourceNothingRunnable",
    "invalid-draft": "codepuppy.ext.sourceInvalidDraft",
    "not-searched": "codepuppy.ext.sourceNotSearched",
    "transaction-failed": "codepuppy.ext.sourceInstallFailed",
    "consent-required": "codepuppy.ext.sourceInstallFailed",
  } as const)[code]
}

/** A failed marketplace source command also names the command and its actual error (BR-27); other details stay diagnostic text. */
export function pluginInstallFailureDetail(outcome: Extract<import("../../../../ext/host/shared/plugin-install").InstallOutcomeV1, { ok: false }>): string | undefined {
  return outcome.code === "source-unreachable" && isSourceCommandFailure(outcome.detail) ? outcome.detail : undefined
}

export function pluginSourceFailureKey(reason: Extract<import("../../main/plugin-sources").SourceStatusV1, { status: "failed" }>["reason"]) {
  return ({ network: "codepuppy.ext.sourceNetworkFailed", http: "codepuppy.ext.sourceHttpFailed", format: "codepuppy.ext.sourceFormatFailed" } as const)[reason]
}
/** AC-13: the typed stage a source failure reason names (connect, response status, content check). */
export function pluginSourceStageKey(reason: Extract<import("../../main/plugin-sources").SourceStatusV1, { status: "failed" }>["reason"]) {
  return ({ network: "codepuppy.ext.sourceStageNetwork", http: "codepuppy.ext.sourceStageHttp", format: "codepuppy.ext.sourceStageFormat" } as const)[reason]
}

/** A package tree root owns resources; only its entries are displayed as components. */
export function packageComponentEntries<T extends { kind: string }>(items: readonly T[]): T[] {
  return items.filter(item => item.kind !== "bundle")
}

/** Secret IDs are local to their canonical V2 package. */
export function packageSecretKind(packageId: string, secretId: string): "sqlite" | "github" | "token" {
  if (packageId === "package:dbhub-readonly" && secretId === "DSN") return "sqlite"
  if (packageId === "package:github-official" && secretId === "GITHUB_PERSONAL_ACCESS_TOKEN") return "github"
  return "token"
}

export const packageSupportTierKey = (tier: NonNullable<CatalogPackageViewV1["ownership"]>["supportTier"]) => ({
  "first-party": "codepuppy.ext.supportFirstParty",
  curated: "codepuppy.ext.supportCurated",
  community: "codepuppy.ext.supportCommunity",
} as const)[tier]

/** 已装包详情里一条连接器能用:启用、已连上、不需要登录或已登录。 */
export function connectorReady(connector: ExtensionComponentStatus): boolean {
  return connector.enabled && connector.connection.kind === "connected" && (connector.auth.kind === "not_required" || connector.auth.kind === "authenticated")
}

/**
 * AC-12:启用了、但这个包还没有一次有效观测 —— 投影还没读到,或这一轮没读到引擎(observation 为 unavailable)且这一条没有已知稳态
 * (loaded 仍是 unknown)。这时说「检查中」,不说「正在连接」「未连接」。引擎自己报的「正在连接」是一次观测,照常显示。
 */
export function connectorChecking(connector: ExtensionComponentStatus, projection: Pick<ExtensionStatusProjectionV1, "observation"> | undefined): boolean {
  return connector.enabled && (!projection || (projection.observation === "unavailable" && connector.loaded === "unknown"))
}

export function connectorStateWord(connector: ExtensionComponentStatus, checking: boolean): string {
  if (!connector.enabled) return "已停用"
  if (checking) return "检查中"
  if (connector.auth.kind === "needs_api_key") return "待填密钥"
  if (["needs_auth", "auth_expired", "client_config_error"].includes(connector.auth.kind)) return "待登录"
  if (connectorReady(connector)) return "已连接"
  if (connector.waitingAppName) return `等待打开 ${connector.waitingAppName}`
  return connector.connection.kind === "connecting" ? "正在连接" : "未连接"
}

export function connectorAuthWord(connector: ExtensionComponentStatus): string {
  return ({ none: "免授权", secret: "API 令牌", oauth: "网页登录", "local-app": "本机应用" })[connector.authKind ?? "none"]
}

/** 详情头部的一个词与它的色:停用、全部停用、有一条还在检查、全部就绪、部分就绪 N / M。 */
export function packageHeaderState(input: {
  packageDisabled: boolean
  connectors: readonly ExtensionComponentStatus[]
  projection: Pick<ExtensionStatusProjectionV1, "observation"> | undefined
}): { text: string; tone: "idle" | "running" | "success" | "warning" } {
  const enabled = input.connectors.filter((item) => item.enabled)
  const ready = enabled.filter(connectorReady).length
  if (input.packageDisabled) return { text: "已停用", tone: "idle" }
  if (!input.connectors.length) return { text: "已就绪", tone: "success" }
  if (!enabled.length) return { text: "全部停用", tone: "idle" }
  if (enabled.some((item) => connectorChecking(item, input.projection))) return { text: "检查中", tone: "running" }
  return ready === enabled.length ? { text: "已就绪", tone: "success" } : { text: `部分就绪 ${ready} / ${enabled.length} 个连接器可用`, tone: "warning" }
}
