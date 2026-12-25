import type { ServerReadyData } from "../../../ext/host/main/engine-authorization"
import type { DiscoverExternalCandidatesInput, ExtensionDiagnosticsReport, ExtensionScope, ExtensionStatusProjectionV1, ExtensionStatusQuery, ExternalCandidate, ImportSelectedCandidatesInput, ImportSelectedCandidatesResult, InstallReference, InstallResult, PackageActionResult, PackageScopeKey } from "../../../ext/host/shared/extension-status-projection"
import type { FeedbackSubmission, FeedbackSubmissionResult } from "../main/feedback-ipc"
import type { HostCodePreviewRequest, HostCodePreview, HostCodeResult, HostCodeRecoveryRequest, HostCodeRuntimeView } from "../../../ext/host/shared/host-code"
import type { ConnectorLaunchApi } from "../../../util/src/codepuppy-connector-launch"
import type { DirectoryAccessDescriptionInput, DirectoryAccessDescription, DirectoryWriteApproval, DirectoryWriteApprovalResult } from "../../../ext/host/shared/directory-write-approval"
import type { NetworkEgressApi } from "../../../ext/host/shared/network-egress-wire"
import type { InstalledEditor } from "../shared/editor-apps"
import type { SourceSearchResultV1, PreparePluginSourceInputV1, PreparePluginSourceResultV1 } from "../main/plugin-sources"
import type { InstallRequestV1, InstallOutcomeV1, PackageUpdateCheckV1 } from "../../../ext/host/shared/plugin-install"
import type { DesktopMenuAction } from "../shared/desktop-menu-contract"
import type { WslServersPlatform } from "../shared/wsl-types"
import type { UpdaterState } from "../shared/updater-types"
import type { CodePuppyEndpoints } from "../../../ext/host/shared/codepuppy-config"
import type { BuildIdentity } from "../shared/build-identity"
import type { CodePuppyEnvironmentInfo } from "../../../ext/host/main/codepuppy-environment"
// Type-only (erased at build): the IPC row must not restate the wire's kind enum and drift from it.
import type { AccountStatusV1, CloudPipelineKind, LedgerFactKindV1 } from "@codepuppy/contracts-consumer"
import type {
  AuthorizationConfirmationWire,
  CapabilityDiffWire,
  TxStageNonAuthorizeWire,
} from "../shared/ext-capability-authorization"
import type { JournalAdminEntry, JournalRetireIntentWire, JournalRetireResult } from "../shared/ext-journal-admin"
import type {
  SessionGrantResultWire,
  SessionGrantWire,
  SessionGrantsEndedEventWire,
} from "../shared/ext-session-grant-wire"
// #408:preload/index.ts 只许 import "./types"(ext-security-boundaries AC4③ 装载路径钉)—— wire 类型经此转口。
export type { SessionGrantsEndedEventWire } from "../shared/ext-session-grant-wire"
import type { ArtifactDescriptor } from "../shared/cloud-artifact-descriptor"
import type { NetFailureLayer } from "@opencode/schema/codepuppy-net-failure"
import type { ToolPolicyApi } from "../../../ext/host/shared/tool-policy-wire"
import type { PackageEffectV1 } from "../../../ext/host/shared/plugin-install"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import type { OfficeRuntimeReadiness } from "../../../ext/host/shared/office-advisories"
import type { MediaAttachmentResult } from "../../../ext/host/shared/media-attachment"
import type { AttachmentReader, AttachmentStageResult } from "../../../ext/host/shared/attachment-path"
import type {
  PackageAdmissionAuthorizationV1,
  PackageAdmissionPreviewV1,
  PackageAuthorizationResultV1,
  PackageActionResultV1,
  PackageSourceV1,
  PackageNotRunningV1,
} from "../shared/package-admission"
// Deep links reach the renderer already decoded by the route manifest — the wire carries the
// delivery, never a URL, so no second codec can exist on the renderer side.
import type { DeepLinkBatch } from "../shared/route-manifest"
export type { DeepLinkBatch, DeepLinkDelivery } from "../shared/route-manifest"
import type { SurfaceId } from "../shared/codepuppy-surfaces"
import type { RecoveryAction, RecoveryActionResult, RecoveryIncidentWire } from "../shared/recovery"
import type {
  CodePuppySettings,
  ExtensionStorageResult,
  ExtensionStorageSnapshot,
  SettingsReadResult,
  SettingsValidateResult,
  SettingsWriteResult,
} from "../shared/settings-adapters"
import type {
  AutomationEvent,
  AutomationGlobalState,
  AutomationParseErrorCode,
  AutomationRunNowErrorCode,
  AutomationStopErrorCode,
  AutomationTask,
  AutomationSchedule,
  AutomationEdit,
  AutomationRecheckResult,
  LocalAutomationRunProgress,
} from "../shared/automation-types"
import type {
  CodePuppyModelCatalog,
  CatalogRefreshHealth,
  EffectiveCatalog,
  ModelLimits,
  PlatformModelDisplay,
  PricingMultiplier,
  ProviderAddressRejection,
  ProviderInput,
  ProviderKeyStatus,
  ProviderResult,
  ProviderTestInput,
  ProviderTestResult,
  CustomProviderSummary,
} from "../../../ext/host/shared/codepuppy-model-types"
export type { CatalogRefreshFailure, CatalogRefreshHealth } from "../../../ext/host/shared/codepuppy-model-types"
export type {
  WslDistroProbe,
  WslInstalledDistro,
  WslJob,
  WslOnlineDistro,
  WslOpencodeCheck,
  WslRuntimeCheck,
  WslServerConfig,
  WslServerItem,
  WslServerRuntime,
  WslServersEvent,
  WslServersState,
} from "../shared/wsl-types"

/**
 * `#1667`(#1662 接口文档 I8,基线 S8):renderer 能看到的只有引擎的源地址。口令留在 main,renderer 发往这个源的请求由
 * main 在 `onBeforeSendHeaders` 里补 `Authorization`(windows.ts);main 内部带口令的类型是 `main/engine-authorization.ts`
 * 的 `EngineConnection`,不经 IPC 出去。
 */
export type { ServerReadyData }

/**
 * `#1669`:main 持有的两个引擎目录(main/engine-internal-directories.ts),每项是引擎可能记下的几种写法。引擎适配器据此
 * 把它们从项目清单里拿掉:`scratch` 永远不是项目;`defaultWorkspace` 有对话之后才是。
 */
export type EngineInternalDirectories = { scratch: string[]; defaultWorkspace: string[] }

export type SidecarGenerationReason = "boot" | "structural"

/** REQ-159 `#1322`:工作区写探针的回答(合同本体在 main/workspace-write-probe.ts,这里是 renderer 可见的形状)。 */
export type WorkspaceWriteProbeResult = import("../../../ext/host/main/workspace-write-probe").WorkspaceWriteProbeResult
export type WorkspaceWriteProbeRequest = import("../../../ext/host/main/workspace-write-probe").WorkspaceWriteProbeRequest
export type WorkspaceOpenRecordRequest = import("../../../ext/host/main/workspace-write-probe").WorkspaceOpenRecordRequest
export type WorkspaceOpenRecordResult = import("../../../ext/host/main/workspace-write-probe").WorkspaceOpenRecordResult
export type WorkspaceWritableChanged = import("../../../ext/host/main/workspace-write-probe").WorkspaceWritableChanged
// #577:"failed" 是健康探测失败/超时的终态 —— consumer 拿到事实后自证(有界自探),
// 而不是永远等一个不会再来的 "ready"。
// #613:"injection-failed" 是与其并列的第三终态 —— 引擎就绪(健康线已过)但 alpha 配置注入
// 整份丢失(模型全灰的真因),renderer 据此与「引擎未就绪」区分呈现;同代终态仍恰好一个。
export type SidecarGenerationState = {
  status: "recovering" | "ready" | "failed" | "injection-failed"
  generation: number
  reason: SidecarGenerationReason
  /**
   * REQ-159 `#1322`:这一代引擎**装上了进程围栏**(sidecar 自报:darwin 上 fence 计划进了 start 命令,
   * 且 sidecar 在 apply 成功之后才发 ready)。只随引擎在线的终态(ready / injection-failed)上车;
   * 缺席 = 没装(非 darwin)或引擎不在 —— 披露面据此**不出现**,没有围栏就不说有。
   */
  fence?: "applied"
}

export const STARTUP_TIMELINE_CHANNEL = "startup-timeline-mark"
export const RENDERER_STARTUP_MARK_NAMES = [
  "renderer.root.mount",
  // #1099(REQ-109):`renderer.root.mount` → `renderer.composer.mount` 之间此前**一条事件都没有**
  // (`docs/verification/2026-08-24-req109-p95-post1083/` §4:最快样本 2,612 ms、超线样本 4,257 ms、
  // 最慢一次 12,089 ms,而两个样本的事件序列结构完全相同 —— 差别全在这段空白里)。下面这十条把
  // 那段窗口按**真实交接点**拆开,顺序即启动路径的顺序:
  //   四个壳资源各自落定 → 壳门放行 → 上游 AppInterface 渲染到 alpha 侧栏 → 渲染到首页 surface
  //   → projects 数据层连上引擎 → 首拉项目列表返回 → 启动 draft 的四步 → 落到新对话页 → composer 挂载。
  // 只加观测,不改任何一步的行为(票面第三条)。
  "renderer.shell.resource.settled",
  "renderer.shell.ready",
  "renderer.sidebar.setup",
  "renderer.home.surface.setup",
  "renderer.projects.connect",
  "renderer.projects.store_ready",
  "renderer.launch_draft.start",
  "renderer.launch_draft.step",
  "renderer.launch_draft.end",
  "renderer.new_session.surface.setup",
  "renderer.composer.mount",
  "renderer.composer.auth_epoch.increment",
  "renderer.home.workspace.provisional_to_real",
  "renderer.home.account_summary.start",
  "renderer.home.account_summary.end",
  "renderer.home.model_list.start",
  // #881:目录**真就绪时刻**。与 `.end` 分开是因为 `.end.durationMs` 把「屏障等待」与
  // 「随后的 model.list 往返」压成一个标量,归因需要的分项在那个标量下产不出来。
  "renderer.home.catalog_ready",
  "renderer.home.model_list.end",
  "renderer.home.model_list.retry_tick",
  "renderer.sidecar.generation.received",
  "renderer.sse.reconnected",
  "renderer.retry_backoff.cancel",
  "renderer.generation.interruption",
  // #2000:点开一段对话 → 画出它的第一帧(session-switch-timing.ts)。
  "renderer.session_switch.painted",
  // DESIGN-desktop-execution-feedback §4.6(SEND 与性能区间):按下发送(气泡同一拍上屏)→ 受理结局 → 首发交接 →
  // 引擎受理入队 → 送达 → 模型步骤 → 回合第一段输出(文字 / 推理 / 工具先行)→ 回合结算。只带原操作的 id(提交的
  // messageID 贯穿各点)、引擎事件时间 eventAt(渲染时点另由 rendererNow 带)、枚举结局与目录有无,不带正文与路径。
  "renderer.send.submitted",
  "renderer.send.settled",
  "renderer.send.handoff",
  "renderer.turn.accepted",
  "renderer.turn.delivered",
  "renderer.turn.step",
  "renderer.turn.first_output",
  "renderer.turn.settled",
] as const
export type RendererStartupMarkName = (typeof RENDERER_STARTUP_MARK_NAMES)[number]
export type StartupTimelineValue = string | number | boolean | null
export type StartupTimelineExtra = Record<string, StartupTimelineValue>
export type RendererStartupMarkPayload = {
  name: RendererStartupMarkName
  rendererNow: number
  extra?: StartupTimelineExtra
}

export type WslServersAPI = WslServersPlatform
export type UpdaterAPI = {
  subscribe: (cb: (state: UpdaterState) => void) => Promise<() => void>
  check: () => Promise<UpdaterState>
  install: () => Promise<void>
}

export type LinuxDisplayBackend = "wayland" | "auto"
export type TitlebarTheme = {
  mode: "light" | "dark"
}
export type FatalRendererError = {
  error: string
  url: string
  version?: string
  platform: string
  os?: string
}

// Renderer/preload projection of the safe contract-health wire. The runtime authority and decoder
// remain in @codepuppy/contracts-consumer; this type intentionally carries no producer payload.
export type ContractFailure = {
  code: "contract-incompatible"
  surface:
    | "identity"
    | "endpoint-discovery"
    | "account"
    | "model-catalog"
    | "byok-catalog"
    | "cloud-http"
    | "cloud-mcp"
    | "artifact"
  /** #681:代际是**逐契约**的 —— `/v1/models` 期望 ModelCatalogV4(`#1896`),其余 wire 仍是第 1 代。 */
  expected_version: 1 | 3
  received_version: number | "missing" | "unknown"
  reason: "schema-validation" | "size-limit" | "route-purpose-mismatch"
}

// alpha-code ↔ platform auth (see main/codepuppy-auth.ts + docs/contracts/platform-integration.md). Defined
// here so main, preload and renderer share one shape (the established cross-bundle type pattern).
export type AuthMode = "byok" | "platform"
export type AuthStatus = "logged-out" | "logged-in"
export type AuthState = {
  status: AuthStatus
  mode: AuthMode
  /** `phone`:打码手机号(`138****1234`),手机号登录没有邮箱时当账户名(#2000)。 */
  account?: { email?: string; plan?: string; phone?: string }
  expiresAt?: number
  /** 登录态的平台代理凭证是否已经验证可用；过期续期与瞬态恢复窗口必须保持 recovering。 */
  platformStatus?: "ready" | "recovering"
  /** #1543:当前凭证这一代最近一次续期因网络错误失败(连不上登录服务器)。续期成功 / 登录 / 登出即消失;
   *  只在登录态出现。渲染层据此把 recovering 说成「连不上、自动重试」而不是「正在同步」。 */
  refreshUnreachable?: true
  /** #1686:登入 / 登出才推进的不透明计数(main `authIdentityEpoch`),只在登录态出现。它**不是**账号标识,
   *  渲染层只拿它判「换了一个登录」:签发端不给 email / plan,不先退出就换号时其余字段都不变。 */
  identityEpoch?: number
}
// B11 复扫行16:登录链失败原因(main 只送 code,文案由 renderer i18n 映射)。
export type AuthErrorCode =
  | "provider_error"
  | "invalid_callback"
  | "state_mismatch"
  | "exchange_failed"
  | "contract_incompatible"

// alpha account summary — balance / membership / token usage, read from the alpha-platform (B)
// in-region account-server using the stored JWT. Shared cross-bundle like AuthState. Contract:
// alpha-platform docs/contracts/account-billing.md (GET /v1/account/summary).
export type AccountWindow = { usedCredits: number; limitCredits: number; resetsInMin: number }
export type AccountPlan =
  | {
      id: string
      name: string
      status: "active"
      window5h?: AccountWindow
      window7d: AccountWindow
      renewsAt: string
      daysLeft: number
    }
  // Inactive plan. `codepuppy.web-account.summary.v1` requires only { id, status } on a plan, leaves
  // `name` optional, and constrains `id` to any non-empty string — and alpha-platform#106's
  // emptyPlan() emits { id: "none", name: "None", status: "none" }. Narrowing this to a literal
  // `id: "none"` with no name would make every plan-less account decode as contract-incompatible.
  | { id: string; name?: string; status: "none" }
export type AccountSummary = {
  balanceFen: number
  walletUsedFen: number
  plan: AccountPlan
  usage: { todayTokens: number; weekTokens: number; tasksThisMonth: number }
  usageSeries: Array<{ date: string; tokens: number }>
}
// #640 Ledger V1 hard cut: one row = one append-only ledger fact, mirroring LedgerEntryV1 1:1.
// There is no `status` (a fact already happened) and no `title` (the wire carries no display copy —
// rendering is the reader's job). `amount` is signed and its unit follows `domain`: wallet is fen,
// allowance is credits, so the two domains must never be added together. `createdAt` is epoch ms.
export type AccountTransaction = {
  seq: number
  opId: string
  kind: LedgerFactKindV1
  domain: "wallet" | "allowance"
  amount: number
  actionId?: string
  reservationId?: string
  windowId?: string
  externalRef?: string
  createdAt: number
  /** main 从本页事实推出的花费来源(事实自己的 action_id,或同一笔预扣的 reservation_created 上的 action_id);推不出不给。 */
  source?: SpendSource
}
/** Result envelope: the payload, or an error code (not-authenticated / unauthorized / http-NNN / network).
 *  [#965] HTTP 拒绝额外带 `status`(**结构槽**):`error` 是**呈现槽**(经 platform-error-code 咽喉的
 *  分类码,无码时回落 `http-<status>`,进 UI),`status` 是原始 HTTP status,**只给控制流判定用**。
 *  非 HTTP 结局(not-authenticated / unauthorized / contract-incompatible / network)**不带 status** ——
 *  消费方据此区分「服务拒绝了」与「根本没走到服务 / 服务没拒绝」。与 #963 在
 *  codepuppy-cloud-schedules.ts 的 CloudErr 同形。 */
export type AccountResult<T> = T | { error: string; status?: number }

// DESIGN-desktop-ux-standardization §4.6 领域服务的数据形状,唯一定义在 shared/domain-services.ts。
import type {
  ActivityCancelResult,
  ActivityDelta,
  ActivitySnapshot,
  ContextBreakdownResult,
  ContextMeterResult,
  DailyUsageDay,
  MemoryDeleteResult,
  MemoryItem,
  MemoryItemResult,
  MemoryReadResult,
  MemoryUpsertInput,
  RuntimeId,
  RuntimeInstallResult,
  RuntimeStatus,
  SessionExportFormat,
  SessionExportResult,
  SessionRef,
  SessionStatsResult,
  SpendSource,
  StorageUsage,
} from "../shared/domain-services"

// Extension-hub install receipts (REQ-018): alpha's record of installed items and the files/config
// keys each install owns. Engine visibility truth remains the SDK (mcp.status / app.skills / …);
// receipts ⨝ SDK drives installed/pending-reload UI states, uninstall and update.
/** REQ-037:治理真源形状(main codepuppy-governance.ts 与 renderer 共用)。 */
export interface CodePuppyBuiltinPolicy {
  version: 1
  mode: "denylist" | "allowlist"
  agents: { hide: string[]; disable: string[]; allow: string[]; override: Record<string, Record<string, unknown>> }
  /** REQ-067:deny = 用户自禁;allowFactory = 对「出厂默认禁」项的解禁(出厂禁本身内置、零明文)。 */
  skills: { deny: string[]; allowFactory: string[] }
  commands: { override: Record<string, { template: string; description?: string }> }
}

export type InstallReceiptType = "mcp" | "skill" | "agent" | "command" | "plugin" | "bundle" | "cloud"
export type InstallReceiptScope = "global" | "project"
export type InstallReceiptOrigin = "catalog" | "created" | "imported" | "imported-claude" | "imported-agents"
/** REQ-136 C4/C5:renderer-safe project MCP state. Config/status bytes never cross IPC. */
export type ProjectMcpState =
  | "awaiting-consent"
  | "consent-denied"
  | "disabled"
  | "reload-pending"
  | "active"
  | "shadowed"
  | "pending"
  | "unverifiable"
export type InstallReceipt = {
  /** catalog entry id (e.g. "mcp:markitdown") or "user:<name>" for created/imported items */
  id: string
  /** install name: mcp server key / skill dir / agent file basename */
  name: string
  type: InstallReceiptType
  scope: InstallReceiptScope
  version?: string
  /** REQ-105(#319):安装时记录的**执行物内容地址**(`sha256:<64 hex>`)。version 命名的是
   *  catalog 卡片,digest 命名的是真正跑起来的字节。缺省 = 本次安装没有可寻址字节负载或该事实
   *  未被记录 —— **绝不等于「已审计」**;呈现层必须把缺省说成「未记录」。 */
  payloadDigest?: string
  /** ISO timestamp */
  installedAt: string
  origin: InstallReceiptOrigin
  /** absolute paths owned by this install (fs types + bridge symlinks) */
  files?: string[]
  /** config ownership, e.g. "mcp.markitdown" / "plugin:example@1.0.0" */
  configKey?: string
  /** Main supplies consent/disabled/probe state; a failed D-scoped reload may overlay pending. Never persisted. */
  projectMcpState?: ProjectMcpState
}
export type InstallLedgerView = { global: InstallReceipt[]; project: InstallReceipt[]; warnings: string[] }
/** REQ-100 #313:key-based 卸载/列代/回滚意图 —— renderer 不供 receipt/绝对路径(ADR-028 §1)。 */
export type UninstallKeyIntent =
  | { type: InstallReceiptType; name: string; scope: "global" }
  | { type: InstallReceiptType; name: string; scope: "project"; projectDir: string }
/** REQ-104 #395:key-based 启停意图(卸载同信任边界 + 目标态)。 */
export type SetStateKeyIntent = UninstallKeyIntent & {
  state: "enabled" | "disabled"
  /** #397:curated 条目复审过期后的 enable 显式确认位(确认对话后重发)。 */
  confirmExpiredReview?: boolean
}
/** #397:enable 闸的机器可判别拒绝码(过期确认 / 会话级拒持久启用 / 审核数据不可核实)。 */
export type SetStateRefusalCodeWire =
  | "session-grant-persistent-enable"
  | "expired-review-confirmation-required"
  | "curation-unverifiable"
/** REQ-100 #313:generation 历史条目(安全元数据面;eligible = 有可读快照可离线回滚)。 */
export type SkillGenerationInfo = {
  genId: string
  current: boolean
  version?: string
  manifestDigest?: string
  installedAt?: string
  eligible: boolean
}
/** Legacy installs found in the shared XDG config dir, offered for migration to the current-environment root (REQ-018 T3). */
/** Install destination: the frozen current-environment root or a specific project's .codepuppy. */
export type InstallTarget = { scope: "global" } | { scope: "project"; projectDir: string }
/** Catalog provenance recorded into the receipt (id + catalog snapshot version for update checks). */
export type InstallMeta = { catalogId?: string; version?: string }

// alpha-platform (B) cloud jobs API (ADR-016) — unified dispatch/status over the `cloud` worker.
// tier (T1/T2/T3) is invisible here (B routes internally); autonomy discriminates pipeline vs bounded-agent.
// #400 / platform#255: the renderer envelope deliberately has NO `idempotency_key` — the key is
// minted once per user intent inside main's guard (cloud-envelope-guard.ts) and a renderer-supplied
// key is rejected loud. `network` is narrowed to the only real execution shape "restricted".
export type CloudJobEnvelope = {
  autonomy: "pipeline" | "bounded-agent"
  kind?: string // pipeline: research|code-review|docs|office-report|data-analysis|bugfix|migration
  input?: Record<string, unknown> // pipeline input
  objective?: string // bounded-agent objective
  capabilities?: string[] // bounded-agent: drives B's tier-router (web_search|code_exec|file_mutation)
  budget?: { max_iter?: number; max_tokens?: number; max_wall_clock_sec?: number }
  constraints?: { allowed_tools?: string[]; denied_paths?: string[]; network?: "restricted" }
  output_schema?: Record<string, unknown>
}
/** platform#255 共享第七态枚举。`cancelling` = 取消已受理、停止协议未闭合 —— **不是** cancelled。 */
export type CloudJobPublicStatus =
  | "queued"
  | "running"
  | "blocked"
  | "cancelling"
  | "completed"
  | "failed"
  | "cancelled"
export type CloudDispatchResult = {
  schema_version: 1
  job_id: string
  status: "queued"
  autonomy: "pipeline" | "bounded-agent"
  kind?: string
  /** platform#255:同键同 payload 命中既有准入 —— 回的是原 job 的身份,不是第二个 job。 */
  idempotent_replay?: boolean
  urls: { status: string; events: string; result: string }
}
export type CloudJobStatus = {
  schema_version: 1
  job_id: string
  status: CloudJobPublicStatus
  autonomy: "pipeline" | "bounded-agent"
  kind?: string
  progress: { phase: string; completed_steps?: number; total_steps?: number }
  counters?: { model_calls: number; tokens_in: number; tokens_out: number; cost_usd: number }
  artifact_ids: string[]
  /** REQ-092:平台 status 现携带 descriptor 数组(schemaVersion=1;旧部署缺省)。 */
  artifacts?: CloudArtifactDescriptor[]
  result?: unknown
  /** platform#255:「派发从未成功」投影为 failed + 本判别字段,不加第八个枚举值。 */
  reason?: "dispatch_dead"
  error: string | null
}
/** platform#255:服务端可判定的取消结果 —— 本地显示 cancelled 前必须拿到并解码它。
 *  `accepted=false` = 该 job 已处于不可取消阶段;`status` 两种情况下都是服务端当前事实。 */
export type CloudJobCancelResult = {
  schema_version: 1
  job_id: string
  status: CloudJobPublicStatus
  accepted: boolean
}
/** REQ-092 跨端 artifact descriptor(镜像真相源 shared/cloud-artifact-descriptor.ts ← 平台 PR #42)。 */
export type CloudArtifactDescriptor = ArtifactDescriptor
/** artifacts 列表条目:新平台 = 完整 descriptor + 便利字段(mime/content_url);旧部署 = 纯 meta。
 *  两种形态都零内容字段 —— 内容唯一经 main 的流式下载 IPC(REQ-092 AC#1/#5)。 */
export type CloudArtifactMeta = {
  id: string
  name?: string
  mime?: string
  size?: number
  sha256?: string
  content_url?: string
} & Partial<Omit<CloudArtifactDescriptor, "id" | "name" | "size" | "sha256">>
export type CloudArtifactList = {
  schema_version: 1
  job_id: string
  status: CloudJobStatus["status"]
  artifacts: CloudArtifactDescriptor[]
  artifact_ids: string[]
  result: unknown
}
/** REQ-092:下载进度(main 推送;IPC 上只有计数,永远没有内容字节)。 */
export type CloudArtifactProgress = {
  runId: string
  artifactId: string
  bytes: number
  total?: number
  percent?: number
}
/** REQ-092:下载结果 —— 落盘路径 + 完整性结论,或分类错误码(错误文案已剥 token)。 */
export type CloudArtifactDownloadResult =
  | {
      ok: true
      path: string
      bytes: number
      sha256: string
      verification: "verified" | "unverified"
      via: "stream"
    }
  /** `#970`(同 `#965` 给 AccountResult 写的二分):`error` 是**呈现槽** —— 平台的分类码经
   *  main 的咽喉原样落进来,与本地铸造的名字共用这一个字段,故只管展示;`cancelled` 是
   *  **结构槽**,只有 main 写得进(平台的字节到不了),renderer 区分「服务端拒绝」与
   *  「用户按了取消」一律读它,不得比较 `error === "cancelled"`。 */
  | { ok: false; error: string; detail?: string; cancelled?: true }
/** #660 裁决 A1:run 回流落盘 settle 后 main 向全部窗口广播的最小提示事件。只有这两个字段 ——
 *  它是「去重读」的提示,不是数据源;消费端收到后仍走 projectUsage / list 重新取真相。 */
export type CloudRunSavedEvent = { directory: string; runId: string }
/** B3/ADR-019 artifact 回流:写 <projectDir>/.codepuppy/runs/<runId>/ 的结果清单(真源 main/codepuppy-workdir.ts;
 *  #1551 起带 `failures`,`ok:true` 只表示 status.json 已写)。 */
import type { CloudRunManifest, CloudRunSaveFailure } from "../main/codepuppy-workdir"
/** REQ-236 #1551:宿主交付状态(真源 main/cloud-run-tracker.ts;冻结面,供时间线生图卡与产物面板消费)。 */
import type { CloudRunDeliveryFailure, CloudRunOrigin, CloudRunState } from "../main/cloud-run-tracker"
export type { CloudRunDeliveryFailure, CloudRunManifest, CloudRunOrigin, CloudRunSaveFailure, CloudRunState }
/** SSE 进度事件(job.snapshot / job.started / job.running / workflow.step.completed / job.completed|failed|cancelled / error)。 */
export type CloudJobEvent = { event: string; data: unknown; id?: string }
/** Same shape as AccountResult; distinct alias for the cloud jobs surface.
 *  `#1572`:`error: "network"` 时可带 `netLayer`(卡在哪一层,@opencode/schema/codepuppy-net-failure),`error` 码集合不变。 */
export type CloudResult<T> = T | { error: string; netLayer?: NetFailureLayer }
/** #1686:云任务表单的只读预检结果(平台 AccountStatusV1,主进程已严格解码)。 */
export type CloudAccountStatus = AccountStatusV1
export type UploadFindingKind = "contact" | "identity" | "credential" | "protected" | "unknown"
export type UploadPreview = {
  pipeline: "code-review" | "video-understanding"
  fileCount: number
  totalBytes: number
  files: Array<{ path: string; sizeBytes: number; sensitive: boolean }>
  findings: Array<{ kind: UploadFindingKind; fileCount: number }>
  purpose: "artifact.upload"
  retentionClass: "standard"
}
/** #1895:kind 取自 vendored cloud-pipeline-registry.json;`input` 是该管线的输入(平台按注册表校验)。 */
export type CloudUploadIntent = { kind: CloudPipelineKind; input?: Record<string, unknown> }
export type CloudUploadResult =
  | { status: "consent-required"; requestId: string; preview: UploadPreview }
  | { status: "sent"; privacy: "clear" | "confirmed"; job: CloudDispatchResult; directory: string }
  | { status: "cancelled" }
  | {
      status: "failed"
      error:
        | "not-authenticated"
        | "upload-selection-invalid"
        | "upload-file-limit"
        | "upload-size-limit"
        | "upload-control-limit"
        | "upload-path-invalid"
        | "upload-file-unreadable"
        | "upload-not-text"
        | "upload-consent-issuance-failed"
        | "upload-consent-invalid"
        | "upload-main-gate-required"
        // [#940] 派发腿不再把错误坍缩成 "upload-dispatch-failed":平台分类码
        // (upload_reserved_input / upload_consent_replayed / billing_unready …)、
        // unauthorized / network / http-<status> 回退,经 main 的 platform-error-code 咽喉
        // 原样到达 renderer。类型层如实退化为 string(它本来就不是安全边界);renderer 分流
        // 用结构判据(本地准入码全是 `upload-` 前缀 kebab)而不是手抄名单。
        | (string & {})
    }
/** B gateway /v1/models 的一条 live 模型(真相源 allowlist)。 */
/** #681 / ADR-039:`pricing` 是**必填**的 —— ModelCatalogV2 每一行都携带双倍数,一行没有 pair 的
 *  目录不是「少了点数据」,而是整份不兼容(fetch 侧就整份拒绝了,不会到这里)。 */
export type PlatformLiveModel = {
  id: string
  provider?: string
  minPlan?: string
  pricing: PricingMultiplier
  display: PlatformModelDisplay
  /** `#1896`:ModelCatalogV4 `limits`(窗口 / 输出上限,正整数)。 */
  limits: ModelLimits
  /** `#1896`:ModelCatalogV4 `capabilities.image_input`。 */
  imageInput: boolean
}

// REQ-093(#185):run artifact manifest 只读查询面的共享形状。真源在 main 侧 electron-free 模块
// (artifact-manifest / artifact-service);type-only 引入,renderer 拿到 descriptor + 本地状态
// (savedPath 为 run 目录内相对路径 —— 响应内无绝对路径、无 bearer)。
import type {
  ArtifactInspectResult,
  ArtifactReadRef,
  ArtifactReadResult,
  ProjectUsageResult,
  RunArtifactSaveCopyResult,
  RunArtifactsListResult,
  RunUsageResult,
} from "../main/artifact-service"
import type { ArtifactExternalOpenResult } from "../main/artifact-external-open"
import type {
  ArtifactQuickLookResult,
  RunArtifactIdentity,
} from "../main/artifact-quick-look"
export type {
  ArtifactInspectResult,
  ArtifactReadRef,
  ArtifactReadResult,
  LegacyRunFile,
  ProjectArtifactUsage,
  ProjectUsageResult,
  RunArtifactSaveCopyResult,
  RunArtifactUsage,
  RunArtifactsListResult,
  RunUsageResult,
} from "../main/artifact-service"
export type {
  ArtifactManifestV1,
  LocalArtifactRecord,
  LocalArtifactState,
  ManifestArtifactEntry,
} from "../main/artifact-manifest"

// REQ-103(#195):governance 只读视图形状(真源 main/ext-inventory.ts;shared/ext-ownership +
// ext-states 的五维/三态纯值)。
import type { ExtInventory } from "../main/ext-inventory"
import type { HubRequestRecord, HubView, LanguageServerStateV1, ReloadItem } from "../../../ext/host/main/codepuppy-sidecar-messages"
export type { InventoryRow, ExtInventory } from "../main/ext-inventory"

/**
 * REQ-128 Phase 3 `#784` 第 6 跳:已装扩展包只读清单的 wire 形状。
 *
 * **安全投影**:无绝对路径、无 owner token(claims 的 owner 里带着别的包的 id,那不是这个面
 * 该说的事)。`main/ext-ipc.ts` 的 `ext-installed-packages` handler **按这个类型标注返回值** ——
 * 于是 main 的投影与 renderer 的读法漂移会是一条类型错误,而不是一次静默的少一栏。
 */
export type InstalledPackageComponentV1 = {
  componentId: string
  kind: string
  name: string
  required: boolean
  /** owner 裁决 B 之后本地包装完默认 `disabled` ⇒ 这一栏**必须**过线,否则 Hub 画不出
   *  「已安装 · 未启用」,用户装完拿不到任何东西。
   *  `null` = 图里有这个节点、账本里没有对应 record(两者不同步)—— **不是**「已启用」。 */
  desiredState: "enabled" | "disabled" | null
}
export type InstalledPackageV1 = {
  packageId: string
  desiredState: "enabled" | "disabled" | null
  installedGraphDigest: string
  /** `#784`:插件作者在 `.claude-plugin/plugin.json` 里自己声明的名字。
   *  `null` = 这张图是加这个字段之前落的(存量)⇒ 呈现层回退到 `rootComponentName`。
   *  **只管显示**:不是 provenance(那是 child record 的 `origin`)、不是身份(那是 `packageId`),
   *  也不是任何判定的输入。 */
  displayName: string | null
  /** #2000:包自己写的一句说明(目录里没有这个包时用它)。 */
  description?: string
  /** #2000:远程连接器连的主机名(只有主机名,不含路径与参数),详情页头上写出来。 */
  remoteHosts?: string[]
  /** #2000:它在哪里运行 —— 与搜索结果同一事实(`candidateRuntime`);读不到包内容(本机原生来源)时不写。 */
  runs?: "local" | "cloud"
  /** 回退名。它**是**包里某个技能的名字,不是包名 —— 只在 `displayName` 缺席时才用。 */
  rootComponentName: string
  version: string | null
  /** Fallback provenance when the graph has no source; never derive it from packageId.
   *  source, when present, owns the displayed source label (DESIGN v5 §4.4). */
  origin: string | null
  /** Safe graph presentation fields supplied by the source installation lane. */
  source?: PackageSourceV1
  /** DESIGN-v033-plugins-preview-office §4.7: a catalog package's own upstream, display only. */
  upstreamOrigin?: PackageSourceV1
  effect?: PackageEffectV1
  notRunning?: PackageNotRunningV1[]
  /** Design v3.4 R-l: latest runtime state of each package language server, state and safe reason only. */
  languageServers?: InstalledPackageLanguageServerV1[]
  components: InstalledPackageComponentV1[]
}
export type InstalledPackageLanguageServerV1 = { sourceName: string; state: LanguageServerStateV1; detail?: string }
export type InstalledPackagesResultV1 =
  | { ok: true; packages: InstalledPackageV1[] }
  /** 「读不出」**不许**折叠成「没装」:折叠会让用户在一本损坏的账本上看到「什么都没装」,
   *  于是去重装 —— 而重装会撞上同名拒绝。 */
  | { ok: false; reasonCode: "ledger-unreadable"; reason: string }

// REQ-096(#188):隔离 HTML preview 控制通道形状(真源 shared/html-preview.ts;host 本体在
// main/html-preview-host.ts)。renderer 只见 opaque previewId —— 一次性 host 的 URL/token、
// 文件字节与绝对路径永不过 IPC。
import type { HtmlPreviewClosedEvent, HtmlPreviewOpenResult, HtmlPreviewStatus } from "../shared/html-preview"
export type {
  HtmlPreviewClosedEvent,
  HtmlPreviewCloseReason,
  HtmlPreviewOpenResult,
  HtmlPreviewStatus,
} from "../shared/html-preview"

// REQ-108(#244):右栏文件查看器 —— workspace 文件有界读取 + html/pdf 叠放载体的契约转口
// (真源 shared/file-viewer.ts;守卫与 host 在 main/workspace-file-service.ts / rail-preview-host.ts)。
import type {
  RailPreviewBounds,
  RailPreviewClosedEvent,
  RailPreviewFocusTarget,
  RailPreviewKeyEvent,
  RailPreviewKind,
  RailPreviewOpenResult,
  RailPreviewStatus,
  RailPreviewStatusChangedEvent,
  RailPreviewZoom,
  WorkspaceFileActionResult,
  WorkspaceFileChunkResult,
  WorkspaceFileDigestResult,
  WorkspaceFileOpenResult,
  WorkspaceFileStatResult,
} from "../shared/file-viewer"
import type { HighFidelityOpenResult, OfficePreviewTarget, PptxPreviewPlan } from "../shared/office-preview"
export type {
  FileViewerRefusal,
  RailPreviewBounds,
  RailPreviewClosedEvent,
  RailPreviewCloseReason,
  RailPreviewFocusTarget,
  RailPreviewKeyEvent,
  RailPreviewKind,
  RailPreviewOpenResult,
  RailPreviewStatus,
  RailPreviewStatusChangedEvent,
  RailPreviewZoom,
  WorkspaceFileActionResult,
  WorkspaceFileChunkResult,
  WorkspaceFileDigestResult,
  WorkspaceFileOpenResult,
  WorkspaceFileStatResult,
} from "../shared/file-viewer"

/** REQ-098:App 运行环境快照,定义在 codepuppy-environment.ts(`#1709`:那份环境模块被 sidecar 里的 ext 引用,不能反过来
 *  拖进本文件的整张 IPC 类型图)。 */
export type { CodePuppyEnvironmentInfo }

export type ElectronAPI = {
  /** MCP 2026 §4.9: remote skill consent, background task cards and a tool card's view; all through main. */
  mcp: {
    consents(): Promise<import("../shared/mcp-extension-views").McpSkillConsentItem[]>
    consentAct(action: import("../shared/mcp-extension-views").McpSkillConsentAction): Promise<import("@opencode/util/codepuppy-skill-consent").SkillConsentReply>
    onConsentsChanged(listener: () => void): () => void
    tasks(sessionID: string): Promise<import("@opencode/util/codepuppy-mcp-runtime").McpTaskView[]>
    cancelTask(owner: import("@opencode/util/codepuppy-mcp-runtime").McpTaskOwner): Promise<{ ok: boolean }>
    onTaskChanged(listener: (task: import("@opencode/util/codepuppy-mcp-runtime").McpTaskView) => void): () => void
    toolView(input: { directory: string; server: string; tool: string }): Promise<{ serverKey: string; resourceUri: `ui://${string}` } | undefined>
    /** Validated icons of this server's tools (AC-06); raw MCP icons never reach the renderer. */
    toolIcons(input: { directory: string; server: string }): Promise<Record<string, import("../shared/mcp-safe-icons").SafeIcon>>
  }
  /** MCP App views (MCP 2026 §4.5): the renderer sends typed actions; main owns every view. */
  /** ADR-058 决定 3:主窗口内原生视图(右栏预览、MCP 视图)的唯一显隐/坐标写入口。 */
  nativeView: {
    place(placement: import("../shared/native-view").NativePlacement): Promise<import("../shared/native-view").NativePlacementResult>
  }
  mcpView: {
    act(action: import("../shared/mcp-app").McpViewAction): Promise<import("../shared/mcp-app").McpViewReply>
    subscribe(listener: (view: import("../shared/mcp-app").McpViewState) => void): () => void
  }
  connectorLaunch: ConnectorLaunchApi
  networkEgress: NetworkEgressApi
  killSidecar: () => Promise<void>
  sidecarGeneration: {
    getState: () => Promise<SidecarGenerationState>
    subscribe: (cb: (state: SidecarGenerationState) => void) => () => void
  }
  startupTimeline: {
    mark: (name: RendererStartupMarkName, rendererNow: number, extra?: StartupTimelineExtra) => void
  }
  contracts: {
    health: () => Promise<ContractFailure | null>
    subscribe: (cb: (failure: ContractFailure) => void) => () => void
  }
  recovery: {
    onIncident: (cb: (incident: RecoveryIncidentWire) => void) => () => void
    submit: (request: { incident: string; action: RecoveryAction }) => Promise<RecoveryActionResult>
    /** #1557:不经 incident 执行「重试本地引擎」的同一组效果(输入框状态行的「重启引擎」)。 */
    retryEngine: () => Promise<boolean>
  }
  installCli: () => Promise<string>
  awaitInitialization: () => Promise<ServerReadyData>
  wslServers: WslServersAPI
  updater: UpdaterAPI
  consumeInitialDeepLinks: () => Promise<DeepLinkBatch[]>
  getDefaultServerUrl: () => Promise<string | null>
  setDefaultServerUrl: (url: string | null) => Promise<void>
  getDisplayBackend: () => Promise<LinuxDisplayBackend | null>
  setDisplayBackend: (backend: LinuxDisplayBackend | null) => Promise<void>
  parseMarkdownCommand: (markdown: string) => Promise<string>
  checkAppExists: (appName: string) => Promise<boolean>
  resolveAppPath: (appName: string) => Promise<string | null>
  /** 「打开文件用」可选的、本机装了的编辑器(#2000;非 macOS 恒空)。 */
  installedEditors: () => Promise<InstalledEditor[]>
  storeGet: (name: string, key: string) => Promise<string | null>
  storeSet: (name: string, key: string, value: string) => Promise<void>
  storeDelete: (name: string, key: string) => Promise<void>
  storeClear: (name: string) => Promise<void>
  storeKeys: (name: string) => Promise<string[]>
  storeLength: (name: string) => Promise<number>
  /** REQ-090:authoritative default.dat/settings.v3 adapter; failures expose stable codes only. */
  settings: {
    read: () => Promise<SettingsReadResult>
    validate: (value: unknown) => Promise<SettingsValidateResult>
    write: (input: { value: CodePuppySettings; expectedRevision: string }) => Promise<SettingsWriteResult>
  }
  /** REQ-090/#253:manual CAS GC; renderer receives only the closed aggregate projection. */
  extensionStorage: {
    snapshot: () => Promise<ExtensionStorageSnapshot>
    inspect: () => Promise<ExtensionStorageResult>
    collect: () => Promise<ExtensionStorageResult>
  }
  /** REQ-131/#1130:Settings「工具」节 —— 引擎 tool policy 面(inventory 读 / record 写 / reset),闭集结果码。 */
  toolPolicy: ToolPolicyApi

  getWindowCount: () => Promise<number>
  onMenuCommand: (cb: (id: string) => void) => () => void
  onDeepLink: (cb: (batch: DeepLinkBatch) => void) => () => void
  /**
   * Tell main the batch is now in this renderer's hands. Until this arrives main keeps its copy
   * and re-queues it if the renderer dies, so a payload lost in transit is redelivered rather than
   * vanishing — see `main/deep-link-queue.ts`.
   */
  acknowledgeDeepLinks: (batchId: number) => Promise<void>

  openDirectoryPicker: (opts?: {
    multiple?: boolean
    title?: string
    defaultPath?: string
  }) => Promise<string | string[] | null>
  /** REQ-071/ADR-025:`~/Alpha` 默认用户工作目录路径(只查询,不建目录)。 */
  workspaceDefaultDir: () => Promise<string>
  /** lazy 供给:dir 省略或等于默认工作目录时创建并返回;其他路径 no-op(ok:false)。 */
  workspaceEnsureDefault: (dir?: string) => Promise<{ ok: boolean; dir?: string }>
  /** `#1669`:引擎适配器认 Code Puppy 自己的目录用(见 `EngineInternalDirectories`)。 */
  engineInternalDirectories: () => Promise<EngineInternalDirectories>
  /**
   * REQ-159 `#1322`:「这个目录现在写得进去吗」—— 由**被围栏的引擎进程**在该目录真写一次再删。
   * writable / denied(围栏 EPERM)/ unknown(引擎不在 / 超时 / 别的失败)。呈现层只在 denied 时标记。
   */
  describeDirectoryAccess(input: DirectoryAccessDescriptionInput): Promise<DirectoryAccessDescription>
  approveDirectoryWrite(input: DirectoryWriteApproval): Promise<DirectoryWriteApprovalResult>
  workspaceWriteProbe: (input: WorkspaceWriteProbeRequest) => Promise<WorkspaceWriteProbeResult>
  recordWorkspaceOpen: (input: WorkspaceOpenRecordRequest) => Promise<WorkspaceOpenRecordResult>
  onWorkspaceWritableChanged: (cb: (change: WorkspaceWritableChanged) => void) => () => void
  openFilePicker: (opts?: {
    multiple?: boolean
    title?: string
    defaultPath?: string
    extensions?: string[]
  }) => Promise<{ token: string; files: { path: string; name: string; size: number }[] } | null>
  readPickedFile: (token: string, path: string) => Promise<ArrayBuffer>
  releasePickedFiles: (token: string) => Promise<void>
  saveFilePicker: (opts?: { title?: string; defaultPath?: string }) => Promise<string | null>
  openLink: (url: string) => void
  openPath: (path: string, app?: string) => Promise<void>
  /** win32 专用:弹原生应用菜单(frameless 无菜单栏的可见入口;非 win32 无 handler,调用即拒绝)。REQ-076。 */
  popupAppMenu: () => Promise<void>
  readClipboardImage: () => Promise<{ buffer: ArrayBuffer; width: number; height: number } | null>
  imageAction: (action: "copy" | "save", png: Uint8Array, name: string) => Promise<boolean>
  writeClipboard: (text: string) => Promise<boolean>
  pluginSessionViewed: (sessionId: string | undefined) => Promise<void>
  pluginSessionLeave: (input: Omit<Extract<import("../../../ext/host/main/codepuppy-sidecar-messages").PackageSessionMessage, { action: "leave" }>, "id" | "type">) => Promise<void>
  showNotification: (title: string, body?: string) => void
  getWindowFocused: () => Promise<boolean>
  setWindowFocus: () => Promise<void>
  showWindow: () => Promise<void>
  relaunch: () => void
  /** Resolved backend endpoints (env > userData pin > login discovery > default). Renderer reads these
   *  instead of baking the URLs. */
  endpoints: () => Promise<CodePuppyEndpoints>
  /** ac#1187:当前应用版本(app.getVersion(),唯一真源 = package.json;账户浮层显示用,只读)。 */
  appVersion: () => Promise<string>
  /** ac#237:运行中这个包的构建身份(账户浮层点版本行复制用;只含构建与系统事实,无个人信息)。 */
  buildIdentity: () => Promise<BuildIdentity>
  /** REQ-160 AC2(`#1353`):这句话在本机是否命中已同步的违规关键词。
   *
   *  **尽力而为,不是安全边界**:它跑在用户自己的机器上,懂技术的人能绕过;留证的权威在服务端
   *  入库时的复判。词表本身**不**经这条线(只回布尔值),否则「怎么写才能过」就摆在 devtools 里。
   *  词表没同步下来、或这条 IPC 读不到时恒 `false` —— 没做过的检查不摆出一个做过的样子
   *  (已批设计 `docs/design/2026-09-19-req160-send-blocked-notice/design.md` §3)。 */
  moderation: {
    check: (text: string) => Promise<boolean>
  }
  /** REQ-236 `#1553` AC2:把一份 PDF / Word / Excel / PPT 附件存进 `directory`(会话实例目录)的隐藏目录
   *  `attachments/<uuid>/<净化后的文件名>`;只在用户选择、拖入、粘贴时调用。`path` 相对隐藏目录根。 */
  attachments: {
    media: (file: File) => Promise<MediaAttachmentResult>
    /** #1775: the registered media source's duration from the pinned ffprobe, or null while unknown; never gates sending.
     *  `request` names the asking attachment; cancelling it ends that request's waits. */
    mediaDuration: (request: string, path: string, bytes: number) => Promise<number | null>
    cancelMediaDuration: (request: string) => void
    stage: (directory: string, name: string, reader: AttachmentReader, bytes: ArrayBuffer) => Promise<AttachmentStageResult>
  }
  /** REQ-098:App 环境快照(只读)。main 启动时解析后冻结;此 IPC 无参数、无对应写面 —— renderer
   *  既不能伪造环境,也没有任何通道改写环境根(AC#6)。 */
  environment: () => Promise<CodePuppyEnvironmentInfo>
  /** REQ-090:surface crash admission。main 按 crashID 建立唯一 incident，renderer 只能持有安全
   *  Recovery DTO；失败 surface 留在 Code Puppy 区域(没有可回退的第二种组合)。 */
  surfaces: {
    reportFailure: (payload: { crashID: string; surface: SurfaceId }) => Promise<RecoveryIncidentWire>
  }
  getZoomFactor: () => Promise<number>
  setZoomFactor: (factor: number) => Promise<void>
  getPinchZoomEnabled: () => Promise<boolean>
  setPinchZoomEnabled: (enabled: boolean) => Promise<void>
  onPinchZoomEnabledChanged: (cb: (enabled: boolean) => void) => () => void
  onZoomFactorChanged: (cb: (factor: number) => void) => () => void
  setTitlebar: (theme: TitlebarTheme) => Promise<void>
  runDesktopMenuAction: (action: DesktopMenuAction) => Promise<void>
  setBackgroundColor: (color: string) => Promise<void>
  exportDebugLogs: () => Promise<string>
  recordFatalRendererError: (error: FatalRendererError) => Promise<void>
  auth: {
    getState: () => Promise<AuthState>
    start: () => Promise<void>
    logout: () => Promise<void>
    setMode: (mode: AuthMode) => Promise<void>
    enableProxy: () => Promise<void>
    subscribe: (cb: (state: AuthState) => void) => () => void
    /** B11 复扫行16:登录链失败(provider 拒绝/回调残缺/state 不匹配/兑换失败)→ toast 呈现。 */
    onError: (cb: (e: { code: AuthErrorCode }) => void) => () => void
  }
  // Extension Hub (定制中心): thin privileged operations the renderer can't do itself. persistMcp
  // writes the user's opencode.jsonc (durable); the live add/connect happens in the renderer over
  // the SDK. See ADR-014 §4/§8.
  ext: {
    /** 未策展 MCP 通道(catalog 外自定义连接器专用;REQ-099 #305:不收 meta —— 未策展安装
     *  拿不到 catalog 身份,防伪造 catalog 来源;catalog MCP 走 installCatalog)。 */
    persistMcp: (
      name: string,
      server: Record<string, unknown>,
      /** env var names in server.environment whose values are secrets → routed to the {file:} channel */
      secretVars?: string[],
      /** `#1381`:远程地址被拒时带类别(与自定义节点同一套),renderer 据此用用户的语言说原因。 */
    ) => Promise<{ ok: true } | { ok: false; reason: string; code?: ProviderAddressRejection }>
    removeMcp: (name: string) => Promise<{ ok: true } | { ok: false; reason: string }>
    /** `command` is the entry's declared command: a package runner's own uv/Node come from the bundled launchers. */
    checkRuntime: (tool: string, command?: string[]) => Promise<{ ok: boolean }>
    /** #1564:随包 Office 运行时是否就绪(四个第一方 Office 条目的准备检查只读它)。 */
    officeRuntime: () => Promise<OfficeRuntimeReadiness>
    // B11/B23:全局配置健康(broken=引擎会整份忽略用户配置)
    configHealth: () => Promise<{ broken: boolean; reason?: string; path?: string }>
    /** REQ-036 出厂技能名单(skills.paths 注入的技能名;CODEPUPPY_FACTORY_SKILLS_DISABLE 时为空)——
     *  hub 用来把对应 catalog 条目标成「出厂内置」而非「可安装」(S18 X1)。 */
    factorySkillIds: () => Promise<string[]>
    /** REQ-037 上游能力治理(真源 <current-environment-root>/governance.json;物化 home jsonc 受控叶子,apply 后
     *  renderer 需自行 refreshEngine() 使 dispose 热生效)。 */
    builtinRead: () => Promise<{
      gov: CodePuppyBuiltinPolicy
      protection: { hard: string[]; codepuppyInjected: string[]; confirm: string[] }
      factoryDenied: string[]
    }>
    builtinApply: (
      gov: CodePuppyBuiltinPolicy,
      visibleAgents: string[],
      confirmBuildDisable?: boolean,
    ) => Promise<{
      ok: boolean
      reason?: string
      violations: { kind: string; name: string; reason: string }[]
      written: number
      removedStale: number
    }>
    builtinReset: () => Promise<{ ok: boolean; reason?: string }>
    /** REQ-033:agent 导入两段式(codex 审计后:preview 经 picker token 授权读,confirm 只收
     *  previewId —— 写入内容为 main 侧留存的 preview 产物,renderer 不可提供内容)。 */
    importAgentPreview: (
      token: string,
      filePath: string,
    ) => Promise<
      | {
          ok: true
          previewId: string
          name: string
          format: "opencode" | "claude-code"
          mapping: Array<{ source: string; value: string; target: string | null; note: string }>
          composed: string
        }
      | { ok: false; reason: string }
    >
    importAgentConfirm: (previewId: string) => Promise<{ ok: true; files?: string[] } | { ok: false; reason: string }>
    /** REQ-128 Phase 3 `#784` 第 6 跳:本机已装扩展包的**只读**清单。
     *  在此之前 renderer 结构上看不见任何已装包(唯一入口是目录条目详情页的 `kind==="package"`
     *  分支,只有远程 catalog 进得去)。
     *  **「读不出」与「没装」是两件事**,合并成一句「暂无扩展包」会让用户以为东西丢了。 */
    installedPackages: () => Promise<InstalledPackagesResultV1>
    /** D6 片 6b:本机文件条目行(main 的安全视图);`projectDir` 缺席 = 没打开项目,只列全局目录。 */
    nativeSources: (projectDir?: string) => Promise<import("../../../ext/host/shared/native-source-view").NativeSourceRowsResultV1>
    setNativeSourceState: (intent: import("../../../ext/host/shared/native-source-view").NativeSourceActionV1) => Promise<import("../../../ext/host/shared/native-source-view").NativeSourceActionResultV1>
    /** 0.3.7 r2:定制中心单个技能 / 助手的详情(包里的条目或看得见的本机绑定;只读,密钥只留占位)。 */
    entityDetail: (ref: import("../shared/hub-entity-detail").HubEntityRefV1) => Promise<import("../shared/hub-entity-detail").HubEntityDetailResultV1>
    installPackage: (packageId: string) => Promise<PackageActionResultV1>
    setPackageState: (intent: { packageId: string; state: "enabled" | "disabled" }) => Promise<PackageActionResultV1>
    packageAuthorization: (packageId: string, scopeKey?: string) => Promise<PackageAuthorizationResultV1>
    savePackageSecrets: (intent: import("../shared/package-admission").PackageSettingsIntentV1) => Promise<PackageActionResultV1>
    /** REQ-032:远程 catalog(main 拉取+ed25519 验签+ETag 缓存;source 指示回退层级,renderer 内置兜底)。
     *  REQ-098 #302:通道 = main 冻结环境快照(renderer 无输入权);via = 传输面,channel = 内容通道
     *  (结构化,勿解析 via)。 */
    remoteCatalog: () => Promise<
      | {
          source: "remote" | "cache"
          catalog: {
            version: string
            entries: unknown[]
            packages?: CatalogPackageViewV1[]
          }
          version: string
          fetchedAt: string
          error?: string
          via: string
          channel: "stable" | "preview" | "dev"
        }
      | { source: "none"; error: string }
    >
    /** REQ-128:main 从已签 Catalog 重新投影单包详情；renderer 只给 catalogId。 */
    packageDetail: (catalogId: string) => Promise<CatalogPackageViewV1 | null>
    /** REQ-104 #397:SBOM(kind="sbom")/ 来源溯源(kind="provenance")blob 按需拉取。
     *  合同 §7.3 采信前置全在 main(bytes/sha256 精确匹配 + canonical 字节复验 + 剖面校验,
     *  拒重定向,5MiB 帽);renderer 零 URL/digest 输入权。失败不影响货架/启用判定,详情面
     *  如实报错;重试 = 重调本方法。 */
    curationBlob: (
      catalogId: string,
      kind: "sbom" | "provenance",
    ) => Promise<
      { ok: true; kind: "sbom" | "provenance"; sha256: string; data: unknown } | { ok: false; reason: string }
    >
    /** REQ-102 #316:packaged seed 浏览(main-owned 纯读安全投影 —— 零绝对路径/blob 布局/url;
     *  availability=bundled 与激活态正交;选装走 installCatalog 的 seed 意图,UI 归 REQ-103)。 */
    browseSeed: () => Promise<
      | {
          ok: true
          catalogVersion: string
          totalBytes: number
          hasNotice: boolean
          assets: Array<{
            id: string
            type: string
            version: string
            license: string
            source: string
            bytes: number
            fileCount: number
            availability: "bundled"
            platformCompatible: boolean
          }>
        }
      | { ok: false; reason: string }
    >
    /** REQ-100 #311 / REQ-099 #305:main-owned catalog 安装唯一入口(mcp/plugin/skill/agent/cloud/bundle)。
     *  REQ-234 `#1529`:提交成功后由 main 请 ext 调度器重载(等会话空闲),不在当前回答里等;
     *  装上没有、能不能用,看 `hubView` 的三档状态。 */
    installCatalog: (
      intent:
        | {
            catalogId: string
            scope: { scope: "global" } | { scope: "project"; projectDir: string }
            grants?: {
              secrets?: Record<string, string>
              env?: Record<string, string>
              workspace?: string
              cnMirror?: boolean
            }
            /** REQ-128 package admission attempt identity; package intents require it. */
            attemptId?: string
            /** package 重驱还必须原样带回四组 digest binding；legacy 仍只交 confirmed。 */
            authorization?: AuthorizationConfirmationWire | PackageAdmissionAuthorizationV1
          }
        /** REQ-102 #317 / REQ-136:选中随包 seed 资产。Global generation 载荷从共享 CAS
         *  事务物化；project 仅容已验 MCP 的 config-only transaction。seedDir/清单/版本/
         *  receipt 语义全 main-owned。 */
        | {
            source: "seed"
            assetId: string
            scope: InstallTarget
            authorization?: AuthorizationConfirmationWire
          },
    ) => Promise<
      | {
          ok: true
          kind: string
          name: string
          manifestDigest?: string
          installedDisabled?: true
          /** `#704`:已安装,但可选的 Code Puppy Connection 未建立 —— 与「装完默认关」是两回事。 */
          connectionUnavailable?: true
          /** Bundle:实际装上的成员(package 走 component id,legacy planner 走 entry id)。 */
          installed?: string[]
          /** Bundle:被跳过的成员与**逐字**的原因 token(package 走 decoder 的 skipReasonCode)。 */
          skipped?: Array<{ id: string; reason: string }>
          warning?: string
        }
      /** #348:capability 授权闸 —— 零权威副作用暂停,带逐 item diff;确认后带 authorization 重驱同一通道。
       *  真判别联合(review minor):非 authorize 分支的 stage 类型排除 "authorize",中间层丢 diff 过不了类型检查。 */
      | {
          ok: false
          stage: "authorize"
          reason: string
          authorization: CapabilityDiffWire[]
          packageAuthorization?: PackageAdmissionPreviewV1
        }
      | {
          ok: false
          reason: string
          package: CatalogPackageViewV1
        }
      | { ok: false; reason: string; stage?: TxStageNonAuthorizeWire }
    >
    // REQ-019 T3:详情页 SKILL.md 预览(只读,资产键校验 + 256KB 帽;未打包时诚实失败)
    readBuiltinSkill: (
      builtinAssetKey: string,
    ) => Promise<{ ok: true; content: string } | { ok: false; reason: string }>
    // REQ-018 安装账本:current-environment global + project(<dir>/.codepuppy) receipts 合并只读视图
    listInstalls: (projectDir?: string) => Promise<InstallLedgerView>
    /** REQ-100 #313:key-based v2 卸载 —— renderer 只提供 type/name/scope,receipt 事实由 main
     *  账本自查(ADR-028 §1);generation skill 走锁内 journaled store+ledger teardown。 */
    uninstallV2: (
      intent: UninstallKeyIntent,
    ) => Promise<{ ok: true; files?: string[]; warning?: string } | { ok: false; reason: string }>
    /** REQ-128 `#698`:整包卸载。renderer 只运输 packageId —— 要删哪些 child、哪些必须留下
     *  (还有别的包在用 / 用户自己也装过 / legacy 存量),全部由 main 从**它自己的账本图**重算。
     *  这是 `#706` 之后唯一能把一个 Bundle 拿掉的通道:属于 Bundle 的 child 被单独卸载会被
     *  响亮拒绝,而在此之前它指向的「the package」根本没有入口。 */
    uninstallPackage: (
      packageId: string,
    ) => Promise<
      | {
          ok: true
          packageId: string
          removed: Array<{ kind: string; name: string }>
          retained: Array<{
            kind: string
            name: string
            decision: "delete" | "retain"
            remainingOwners: string[]
            reasonCode: "shared-with-package" | "user-installed" | "legacy-protected" | "unmanaged" | null
          }>
          files: string[]
          warning?: string
        }
      | { ok: false; reason: string; stage?: "plan" | "artifacts" | "ledger" }
    >
    /** DESIGN-v033-plugins-preview-office §4.5:已安装包的能力视图(main 从包账本投影,只读);
     *  账本里没有这一行或读不出时为 null —— 界面退回目录视图,不另报一种错。 */
    installedCapabilities: (packageId: string, scope: "global" | { project: string }) => Promise<import("../shared/catalog-package-view").InstalledPackageCapabilitiesV1 | null>
    /** REQ-128 `#698`:某个 packageId 在本机的安装事实(只读)。详情页据此决定要不要显示
     *  「移除此扩展包」。`installed:false` 与「装了但图读不出来」是两件事,后者响亮报错。 */
    packageInstalled: (
      catalogId: string,
    ) => Promise<
      | { installed: false }
      | {
          installed: true
          packageId: string
          installedGraphDigest: string
          components: Array<{ componentId: string; kind: string; name: string; required: boolean }>
        }
      | { ok: false; reason: string }
    >
    /** REQ-104 #395:key-based 启停 —— main 按账本自查。写序 = 账本翻转 + codepuppy.jsonc config 投影
     *  (两次写 + 失败补偿,非单事务);mcp/agent 的禁用**权威由 sidecar 注入 OPENCODE_CONFIG_CONTENT
     *  保证**(引擎最后加载 override),codepuppy.jsonc 投影仅 consistency;plugin 禁用 = 从 codepuppy.jsonc
     *  plugin[] 移除;skill 纯账本翻转(投影 = 引擎侧按账本注入)。enable 过 advisory 闸(R14)。 */
    setInstallState: (
      intent: SetStateKeyIntent,
    ) => Promise<{ ok: true; warning?: string } | { ok: false; reason: string; code?: SetStateRefusalCodeWire }>
    /** #397 PR-B:浏览/推荐面的公示阻断事实(main 派生已验公示;ids = 拦新激活的条目)。 */
    advisoryActive: () => Promise<{ ids: string[]; fresh: boolean }>
    /** REQ-100 #313:某 skill 的 generation 历史(current + 保留代)。只透安全元数据,不外泄绝对路径。 */
    listGenerations: (
      intent: UninstallKeyIntent,
    ) => Promise<{ ok: true; generations: SkillGenerationInfo[] } | { ok: false; reason: string }>
    /** REQ-100 #313:两版离线回滚 —— 目标 gen 健康门 + 锁内翻指针 + receipt 修订;任一前置失败零变更。 */
    rollback: (
      intent: UninstallKeyIntent,
      genId: string,
    ) => Promise<{ ok: true; previous: string | null } | { ok: false; reason: string }>
    /** REQ-060 信任门:项目含可执行扩展且未决策 → main 弹 per-project 确认;granted 后调用方 dispose 生效。
     *  `hub-allow`(I-47)= 用户在定制中心卡上点了「允许」:没有可执行物时,同一个确认框问项目里等待同意的本机条目。 */
    trustCheck: (directory: string, origin?: "hub-allow") => Promise<{ prompted: boolean; granted: boolean; persistError?: string; incomplete?: boolean }>
    /** ADR-030(#372):收回的 project 受管安装 —— 残留只读检测(项目打开位点另有 loud 日志)。
     *  unknown 店 / orphan agent 面 = 只报告;cleanBlockers = 账本失据,清理会整单拒。 */
    projectResidualsCheck: (projectDir: string) => Promise<
      | {
          ok: true
          projectPath: string
          catalogRecords: Array<{ type: string; name: string; hasStore: boolean }>
          ghostStoreKeys: string[]
          unknownStoreEntries: string[]
          orphanAgentFiles: string[]
          orphanAgentConfigEntries: string[]
          openJournals: Array<{ txId: string; op: string; state: string; terminal: boolean }>
          cleanBlockers: string[]
          warnings: string[]
        }
      | { ok: false; reason: string }
    >
    /** ADR-030(#372):显式清理(journal/账本失据 fail-closed;只删账本可证明的受控面)。
     *  #336:任一删账失败 → 整单 ok:false(cleaned/failed/reported 保留如实进度;幂等可重试)。 */
    projectResidualsClean: (
      projectDir: string,
    ) => Promise<
      | { ok: true; cleaned: string[]; reported: string[] }
      | {
          ok: false
          reason: string
          cleaned?: string[]
          failed?: Array<{ item: string; reason: string }>
          reported?: string[]
        }
    >
    /** REQ-100 #375:保留态 journal 只读诊断(global 三环境根恒聚合;projectDir 可选)。
     *  entries = 判别联合(kind: retained/already-quarantined/malformed-entry/unreadable-root/
     *  retire-incomplete);renderer 按 kind 分派(UI 归 Hub)。 */
    journalRetainedList: (intent?: {
      projectDir?: string
    }) => Promise<{ entries: JournalAdminEntry[] } | { ok: false; reason: string }>
    /** REQ-100 #375:显式 retire(entryId+fingerprint 定位;两个确认 flag 必须字面 true;
     *  UI 归 Hub —— 本通道只登记合同)。 */
    journalRetire: (intent: JournalRetireIntentWire) => Promise<JournalRetireResult>
    /** REQ-103(#195)governance 只读查询:逐扩展五维所有权 + availability/activation/health 三态
     *  (main 聚合真源 ext-inventory.ts;纯 JSON)。唯一 governance 通道 —— 无任何写面。 */
    inventoryView: (projectDir?: string) => Promise<ExtInventory>
    /** #408:labs(session-grant)条目的会话级启用。grant 纯 main 内存(sidecar 代际栅栏),
     *  零持久面(账本/config/注入 env 全不动)。ok 后调用方须对**同 directory** 调引擎
     *  POST /mcp/:name/connect 热连;引擎 global.disposed 后须经本通道 re-assert(重校验失败 =
     *  旧 grant 已被 main 撤下,开关必须回落)。复审过期拒绝码 = expired-review-confirmation-required,
     *  带 confirmExpiredReview:true 重试。 */
    sessionGrant: (input: {
      catalogId: string
      directory: string
      confirmExpiredReview?: boolean
    }) => Promise<SessionGrantResultWire>
    /** #408:撤销(幂等;directory 维度 —— 只撤该 instance 空间的授权,调用方随后对同 directory
     *  调 /mcp/:name/disconnect)。同条目多 directory 激活 = 多条 grant,经 sessionGrants 枚举可尽撤。 */
    sessionGrantRevoke: (input: {
      catalogId: string
      directory: string
    }) => Promise<{ ok: true } | { ok: false; reason: string; code: "session-grant-refused" }>
    /** #408:当前会话的 grant 全集(会话结束/未启动 = 空;含各 grant 的 directory)。 */
    sessionGrants: () => Promise<{ grants: SessionGrantWire[] }>
    /** #408:会话结束事件(蓄意停止 = sidecar-stop / 崩溃 = sidecar-exit)—— 收到即把全部会话
     *  开关归位;respawn 后的 renderer reload 重查空集 = 双保险。返回退订函数。 */
    onSessionGrantsEnded: (cb: (e: SessionGrantsEndedEventWire) => void) => () => void
    /** REQ-234 `#1529`:请 ext 调度器重载 —— global 或某项目目录;等同一引擎实例上所有会话空闲再动手。
     *  DESIGN-v033-core-reliability §4.4:`force` 只属于用户点的「立即重载」(会打断正在输出的回答);别的来源带 force 一律被拒。
     *  只记一笔、立即返回 generation,不等重载。 */
    reloadRequest: (
      input:
        | { origin: "user-reload-now"; scope: "global" | { directory: string }; items: ReloadItem[]; reason: string; force: true }
        | { origin: "ledger-commit"; scope: "global" | { directory: string }; items: ReloadItem[]; reason: string },
    ) => Promise<{ ok: true; generation: number } | { ok: false; reason: string }>
    /** REQ-234 `#1529`:「已安装 / 待重载 / 可用」—— main 对 (id, scope, directory) 即时算出的唯一权威,
     *  agent 工具读的是同一份。directory 缺省 = 引擎初始工作区。纯读。 */
    hubView: (directory?: string) => Promise<HubView>
    /** Main-owned installation progress; renderer cannot advance a stage. */
    hubRequest: (requestId: string) => Promise<HubRequestRecord | null>
    sourcesSearch: (query: string, requestId?: string) => Promise<SourceSearchResultV1>
    onSourcesSearchProgress: (callback: (requestId: string, result: SourceSearchResultV1) => void) => () => void
    preparePluginSource: (input: PreparePluginSourceInputV1) => Promise<PreparePluginSourceResultV1>
    hostCode: {
      preview(request: HostCodePreviewRequest): Promise<HostCodeResult<HostCodePreview>>
      confirm(request: { previewId: string; requestId: string }): Promise<HostCodeResult<{ packageId: string; enabled: boolean }>>
      recover(request: HostCodeRecoveryRequest): Promise<HostCodeResult<{ packageId: string }>>
      view(directory?: string): Promise<HostCodeResult<HostCodeRuntimeView[]>>
    }
    installFromSource: (request: InstallRequestV1) => Promise<InstallOutcomeV1>
    /** Compares installed packages with where each came from; an `available` row names the install that upgrades it. */
    checkPackageUpdates: (packageId?: string) => Promise<PackageUpdateCheckV1[]>
    /** Programs the candidate's connectors / language servers start that this computer lacks (empty when none or unknown). */
    preflightPackageSource: (candidateId: string) => Promise<string[]>
    /** REQ-234 `#1529`:「待重载」的原因变了(重载请求 / ext 报告 / 引擎连上或断开)—— 重读 `hubView`。返回退订函数。 */
    onHubViewChanged: (cb: () => void) => () => void
  }
  /** #1994 DESIGN §4.3.3:扩展的唯一状态投影与标准安装 / 授权动作(main 是唯一实现者)。 */
  extensions: {
    status: (query?: ExtensionStatusQuery) => Promise<readonly ExtensionStatusProjectionV1[]>
    /** 投影可能变了(操作开始 / 结束、引擎状态、host-code 熔断)—— 重读 status。返回退订函数。 */
    onStatusChanged: (cb: () => void) => () => void
    install: (reference: InstallReference, scope: ExtensionScope) => Promise<InstallResult>
    saveCredentials: (input: PackageScopeKey & { componentId?: string; values: Record<string, string> }) => Promise<PackageActionResult>
    cancelPrerequisite: (input: PackageScopeKey & { componentId?: string }) => Promise<PackageActionResult>
    reconnect: (input: PackageScopeKey & { componentId?: string }) => Promise<PackageActionResult>
    resetOAuthClient: (input: PackageScopeKey & { componentId?: string }) => Promise<PackageActionResult>
    /** D-1:renderer 只交尝试身份;main 自己读终态。 */
    trackOAuthAttempt: (input: PackageScopeKey & { componentId?: string; integrationID: string; attemptID: string }) => Promise<boolean>
    /** 授权尝试建出来之前就被拒(客户端配置类的码);main 据此投影成授权配置错误。 */
    reportOAuthFailure: (input: PackageScopeKey & { componentId?: string; code: "invalid_client" | "unrecognized_client_id" }) => Promise<boolean>
    discoverExternalCandidates: (input: DiscoverExternalCandidatesInput) => Promise<readonly ExternalCandidate[]>
    importSelectedCandidates: (input: ImportSelectedCandidatesInput) => Promise<ImportSelectedCandidatesResult>
    diagnostics: (query?: { directory?: string }) => Promise<ExtensionDiagnosticsReport>
  }
  // alpha account (balance / membership / usage) read from the alpha-platform (B) account-server
  // using the main-held JWT. The renderer gets only the resolved summary, never the token.
  account: {
    onRefresh: (cb: () => void) => () => void
    summary: () => Promise<AccountResult<AccountSummary>>
    transactions: (limit?: number) => Promise<AccountResult<{ transactions: AccountTransaction[] }>>
    /** design §4.6:近 7 日 token 与钱包花费(分),main 用 summary.usageSeries 与钱包域账本按日聚合。 */
    dailyUsage: (days: 7) => Promise<AccountResult<{ days: DailyUsageDay[] }>>
  }
  /** design §4.6 ActivityService:跨会话后台活动(云任务、产物下载、运行环境下载、MCP 后台任务)。 */
  activity: {
    snapshot: () => Promise<ActivitySnapshot>
    onUpdate: (cb: (delta: ActivityDelta) => void) => () => void
    cancel: (id: string) => Promise<ActivityCancelResult>
  }
  /** design §4.6 MemoryService:本机长期记忆(真源 Memory/*.md,ADR-025/031/045)。 */
  memory: {
    list: () => Promise<MemoryItem[]>
    read: (id: string) => Promise<MemoryReadResult>
    upsert: (input: MemoryUpsertInput) => Promise<MemoryItemResult>
    delete: (ids: string[]) => Promise<MemoryDeleteResult>
    confirmCandidate: (id: string) => Promise<MemoryItemResult>
    openFolder: () => Promise<void>
    onChange: (cb: () => void) => () => void
  }
  /** design §4.6 SessionInspectorService:上下文来源与水位、会话统计与导出。 */
  sessionInspector: {
    /** 输入框圆环的水位(切会话就读,只读最新一页)。 */
    contextBreakdown: (ref: SessionRef) => Promise<ContextMeterResult>
    /** 上下文弹层的来源与分项(只在打开弹层时读)。 */
    contextDetail: (ref: SessionRef) => Promise<ContextBreakdownResult>
    stats: (ref: SessionRef) => Promise<SessionStatsResult>
    exportSession: (ref: SessionRef & { format: SessionExportFormat }) => Promise<SessionExportResult>
  }
  /** #2000:本机存储按类的占用(只有聚合字节)。 */
  storageUsage: () => Promise<StorageUsage>
  /** design §4.6 RuntimesService:本机组件就绪状态与安装/更新。 */
  runtimes: {
    status: () => Promise<RuntimeStatus[]>
    installOrUpdate: (id: Exclude<RuntimeId, "wsl">) => Promise<RuntimeInstallResult>
    /** 取消在途下载;没有在途下载 ⇒ false。 */
    cancel: (id: Exclude<RuntimeId, "wsl" | "cli">) => Promise<boolean>
    onChange: (cb: () => void) => () => void
  }
  // alpha cloud jobs (ADR-016): dispatch a cloud job + poll status, via the main-held JWT (bearer never
  // reaches the renderer). The MCP facade path (agent-triggered cloud.* tools) is wired separately via
  // sidecar.ts mcp.servers.cloud; this HTTP surface is for app-driven dispatch/status.
  cloud: {
    openBillingPage: (page: "recharge" | "overflow" | "subscription" | "account") => Promise<void>
    /** Grandfathered input.diff/code-review dispatch. Explicit files use upload below.
     *  #1897:`directory` = 结果目录;受理即由主进程跟踪到产物落盘,界面经 `onRunState` 读交付态。 */
    dispatch: (envelope: CloudJobEnvelope, directory?: string) => Promise<CloudResult<CloudDispatchResult>>
    /** Main picks, reads, classifies and freezes explicit files. Sensitive scope returns a preview only. */
    upload: (intent: CloudUploadIntent) => Promise<CloudUploadResult>
    videoUploads: (identity?: {sessionID:string;directory:string}) => Promise<Array<{requestId:string;preview:UploadPreview}>>
    confirmUpload: (requestId: string) => Promise<CloudUploadResult>
    cancelUpload: (requestId: string) => Promise<CloudUploadResult>
    status: (jobId: string) => Promise<CloudResult<CloudJobStatus>>
    /** #400:返回的是解码过的 CloudJobCancelResultV1 —— 服务端可判定结果,不是本地乐观覆盖。 */
    cancel: (jobId: string) => Promise<CloudResult<CloudJobCancelResult>>
    artifacts: (jobId: string) => Promise<CloudResult<CloudArtifactList>>
    /** #1686:提交前预检(余额、额度、首步准入)。只作提示,不参与放行。 */
    accountStatus: (task: string) => Promise<CloudResult<CloudAccountStatus>>
    /** REQ-092:descriptor-only 下载 —— renderer 只送 descriptor/meta,main 流式写入
     *  <directory>/.codepuppy/runs/<runId>/artifacts/(bearer 与内容字节都不过 IPC);
     *  进度经 onArtifactProgress 推回,结果 = 落盘路径或分类错误。 */
    downloadArtifact: (
      directory: string,
      runId: string,
      artifact: CloudArtifactMeta | CloudArtifactDescriptor,
    ) => Promise<CloudArtifactDownloadResult>
    /** 取消本窗口对该 artifact 的进行中下载(main abort → .part 清理,结果回 cancelled)。 */
    cancelArtifactDownload: (artifactId: string) => Promise<{ ok: boolean }>
    /** 订阅下载进度(既有事件订阅 preload 模式;返回退订函数)。 */
    onArtifactProgress: (cb: (p: CloudArtifactProgress) => void) => () => void
    // B3/ADR-019 回流:终态后把 run(status/contract/artifacts)写进 <directory>/.codepuppy/runs/<runId>/。
    saveRun: (directory: string, runId: string, contract?: CloudJobEnvelope) => Promise<CloudRunManifest>
    /** #660 A1:订阅「run 回流已落盘」最小提示事件(全窗口广播;返回退订函数)。 */
    onRunSaved: (cb: (e: CloudRunSavedEvent) => void) => () => void
    /** REQ-236 #1551:让宿主跟住这个 run 直到产物落盘并核验(幂等,同一 run 单飞)。origin 只在
     *  「已受理的第一方 cloud_dispatch」时传,用来记下发起它的对话;先写者胜。 */
    trackRun: (directory: string, runId: string, origin?: CloudRunOrigin) => Promise<{ ok: boolean }>
    /** 重新下载:与自动重试共用同一协调,在途时不另起;永不重新派发任务。 */
    retry: (directory: string, runId: string) => Promise<{ ok: boolean }>
    /** 交付状态快照(重载后取);宿主没跟过这个 run = null。 */
    getRunState: (directory: string, runId: string) => Promise<CloudRunState | null>
    /** 订阅 `cloud-run-state`(全窗口广播;返回退订函数)。 */
    onRunState: (cb: (state: CloudRunState) => void) => () => void
    // 订阅 SSE 进度:main 流式 /events → 推 cloud-job-event。onEvent 注册监听,返回取消函数。
    subscribe: (jobId: string) => Promise<{ ok: boolean }>
    unsubscribe: (jobId: string) => Promise<{ ok: boolean }>
    onEvent: (cb: (payload: { jobId: string } & CloudJobEvent) => void) => () => void
    // REQ-020 T4(ADR-021 §1 diff-only):hub code-review dispatch 的 diff 采集。工作树有变更取
    // `git diff HEAD`,干净树回退最近一次 commit;非 git 仓库/无 diff 诚实报错。
    gitDiff: (
      directory: string,
    ) => Promise<{ ok: true; diff: string; source: "worktree" | "last-commit" } | { ok: false; reason: string }>
  }
  // REQ-093(#185):run artifact manifest 只读查询(artifacts.json + 磁盘 reconcile)。刻意无写面:
  // 下载归 cloud artifact 通道(#184),删除/GC 是 main 内部服务钩子(保留策略未定前不暴露)。
  runArtifacts: {
    /** manifest + 磁盘 reconcile 列表(missing/mismatch 降级持久化;legacy 文件只读发现)。 */
    list: (directory: string, runId: string) => Promise<RunArtifactsListResult>
    /** 按 artifact id 解析 descriptor + 本地状态。 */
    inspect: (directory: string, runId: string, artifactId: string) => Promise<ArtifactInspectResult>
    /** 单 run 字节/件数核算(manifest 账面 + 盘上 stat 真相)。 */
    usage: (directory: string, runId: string) => Promise<RunUsageResult>
    /** 项目级(managed project)核算 + 集中基线数字(REQ-093 §5;执行策略不在此)。 */
    projectUsage: (directory: string) => Promise<ProjectUsageResult>
    /** REQ-093 AC#4「打开前复核」钩子(#186):全量 sha256 比对,不符降级持久化。 */
    verify: (directory: string, runId: string, artifactId: string) => Promise<ArtifactInspectResult>
    /** REQ-094/095(#186/#187)受控内容读取 —— Workbench 预览唯一取字节入口:
     *  只可寻址 run artifacts/ 内文件;text ≤2 MiB 截断 + 诚实标记;bytes ≤20 MiB 超限拒绝。 */
    read: (
      directory: string,
      runId: string,
      ref: ArtifactReadRef,
      opts?: { mode?: "text" | "bytes"; maxBytes?: number },
    ) => Promise<ArtifactReadResult>
    /** Main-owned external open:identity-only input,manifest path re-resolution,and byte gate. */
    openExternal: (directory: string, runId: string, artifactId: string) => Promise<ArtifactExternalOpenResult>
    /** Main-owned macOS Quick Look:one identity object in,manifest containment + OOXML PASS re-check. */
    quickLook: (identity: RunArtifactIdentity) => Promise<ArtifactQuickLookResult>
    /** REQ-236 #1552「保存到…」:main 先全量 sha256 复核,通过才弹系统保存对话框;不回绝对路径。 */
    saveCopy: (directory: string, runId: string, artifactId: string) => Promise<RunArtifactSaveCopyResult>
  }
  // REQ-096(#188):隔离 HTML artifact preview 控制通道 —— main-owned 一次性静态 host
  // (html-preview-host.ts:独立 sandboxed 窗口、零 preload、一次性 partition/token)。
  // renderer 只拿 opaque previewId;字节/绝对路径/host URL/token 永不过 IPC。
  htmlPreview: {
    /** 打开隔离预览(manifest + ADR-019 守卫全过才开窗;并发上限内)。 */
    open: (directory: string, runId: string, artifactId: string) => Promise<HtmlPreviewOpenResult>
    /** 关闭预览(窗口销毁 → token 失效 → 一次性 partition 清空;幂等)。 */
    close: (previewId: string) => Promise<{ ok: boolean }>
    /** 存活性 + 被阻止资源清单(REQ-096 交付 7 供数;已关闭/未知 id 一律 ok:false)。 */
    status: (previewId: string) => Promise<HtmlPreviewStatus>
    /** 预览关闭/崩溃推送(用户直接关窗也会触发;返回退订函数)。 */
    onClosed: (cb: (e: HtmlPreviewClosedEvent) => void) => () => void
  }
  // REQ-108(#244):右栏文件查看器。workspaceFile = main-owned descriptor/有界读取
  // (fd 绑定、可取消、chunk 与累计双上限)与守卫化的诚实动作;railPreview = html/pdf 叠放载体
  // (WebContentsView,与隔离 HTML host 同一 deny 组)。renderer 只持 workspace 相对路径与
  // opaque id —— 绝对路径/fd/token 永不过 IPC。
  workspaceFile: {
    openRead: (directory: string, relPath: string) => Promise<WorkspaceFileOpenResult>
    readChunk: (readId: string, offset: number, length: number) => Promise<WorkspaceFileChunkResult>
    closeRead: (readId: string) => Promise<void>
    /** `kind: "text"`:代码 / 文本文件,按「打开文件用」交给编辑器;缺省 ⇒ 系统默认程序。 */
    openExternal: (directory: string, relPath: string, kind?: "text") => Promise<WorkspaceFileActionResult>
    reveal: (directory: string, relPath: string) => Promise<WorkspaceFileActionResult>
    saveCopy: (directory: string, relPath: string) => Promise<WorkspaceFileActionResult>
    /** 批量只查状态(与查看器打开同一个守卫;不读内容)。与入参同序同长。 */
    stat: (directory: string, relPaths: string[]) => Promise<WorkspaceFileStatResult[]>
    /** #1922:批量取当前内容摘要(同一守卫,只读、流式)。与入参同序同长。 */
    digest: (directory: string, relPaths: string[]) => Promise<WorkspaceFileDigestResult[]>
  }
  railPreview: {
    open: (
      directory: string,
      relPath: string,
      kind: RailPreviewKind,
      bounds: RailPreviewBounds,
    ) => Promise<RailPreviewOpenResult>
    /** design §4.3:按运行产物三元身份打开;main 解析 manifest 并全量 sha256 复核为 verified 才展示。 */
    openArtifact: (
      directory: string,
      runId: string,
      artifactId: string,
      kind: RailPreviewKind,
      bounds: RailPreviewBounds,
    ) => Promise<RailPreviewOpenResult | { ok: false; code: "artifact-error"; reason: string }>
    close: (previewId: string) => Promise<{ ok: boolean }>
    status: (previewId: string) => Promise<RailPreviewStatus>
    /** #1926:缩放这个已装载的原生视图;视图不在、还在装载、宿主页还没就绪 ⇒ { ok:false }。 */
    setZoom: (previewId: string, zoom: RailPreviewZoom) => Promise<{ ok: boolean }>
    onClosed: (cb: (e: RailPreviewClosedEvent) => void) => () => void
    /** #1936:状态变化由 main 推送(装载落定、Office 结局、拦截条目),renderer 收到再读一次 status。 */
    onStatusChanged: (cb: (e: RailPreviewStatusChangedEvent) => void) => () => void
    /** 预览里按下应用级快捷键(预览拿着键盘焦点时 renderer 收不到):由 renderer 的快捷键匹配器裁决。 */
    onKey: (cb: (e: RailPreviewKeyEvent) => void) => () => void
    /** 把键盘焦点交给窗口 renderer(host,如搜索框)或还给预览(preview,预览显示出来时生效)。 */
    focus: (previewId: string, target: RailPreviewFocusTarget) => Promise<{ ok: boolean }>
    /** #1964 design §4.12:PPTX 零成本计划(原生 / PDF,是否已缓存)。 */
    plan: (target: OfficePreviewTarget) => Promise<PptxPreviewPlan>
    /** 转换 → 校验 → 缓存 → 暂存一个隐藏、已就绪的 PDF 视图;认领它即换下当前预览。 */
    openHighFidelity: (target: OfficePreviewTarget, bounds: RailPreviewBounds) => Promise<HighFidelityOpenResult>
  }
  // 自动化定时任务(REQ-021 A1/ADR-022):CRUD + 全局暂停 + 登录时启动;调度/执行全在 main,
  // renderer 只读列表(含 nextFireAt/running 计算态)并订阅 automation-event 推送。
  automations: {
    connection: () => Promise<{ serverKey: string; url: string }>
    list: () => Promise<{
      tasks: (AutomationTask & { nextFireAt: number | null; running: boolean; runningSince?: number | null; activeRun?: { runId: string; progress: LocalAutomationRunProgress } | null })[]
      state: AutomationGlobalState
      loginItem: boolean
    }>
    /**
     * [#969] `code` = 拒绝的**结构槽**(平台分类码如 `schedule_limit_reached`,或桌面自铸的
     * kebab 本地/传输码)。只有云档腿会带它;本地落盘失败一类没有分类码,故可选。renderer
     * 据 `code` 选人话文案,`reason` 只是 main 拼的日志串,不许被解析。
     */
    save: (task: AutomationTask) => Promise<{ ok: true } | { ok: false; reason: string; code?: string; netLayer?: NetFailureLayer }>
    /** 任务详情一行的改动:main 叠到写盘这一刻的那条任务上再保存(返回同 save)。 */
    edit: (id: string, edit: AutomationEdit) => Promise<{ ok: true } | { ok: false; reason: string; code?: string; netLayer?: NetFailureLayer }>
    /** [#994] 云端删不掉 / 停不掉时带 `code`(同 save 的结构槽);本地失败一类没有。
     *  `#1572`:`code === "network"` 且认得出卡在哪一层时另带 `netLayer`。 */
    remove: (id: string) => Promise<{ ok: true } | { ok: false; reason: string; code?: string; netLayer?: NetFailureLayer }>
    toggle: (id: string, enabled: boolean) => Promise<{ ok: true } | { ok: false; reason: string; code?: string; netLayer?: NetFailureLayer }>
    /** U01:暂停 / 恢复同时推到云端定时任务;云端没改成时带 `code`(同 toggle),本机暂停态不变。
     *  `uncompensated`:已改了、却没能改回原状态的那几条云端定时任务(它们的真实开 / 停由清单回读显示)。 */
    pauseAll: (paused: boolean) => Promise<{ ok: true } | { ok: false; reason: string; code?: string; netLayer?: NetFailureLayer; uncompensated?: string[] }>
    /** A2:立即运行(不改 next-fire;占并发位;计日 cap)。 */
    /** [#1592] 被拒时带本地结构码 `code`(界面按它出文案);`reason` 只是日志串。 */
    runNow: (id: string) => Promise<{ ok: true } | { ok: false; code: AutomationRunNowErrorCode; reason: string }>
    /** 「停止本次」:停这条任务此刻在本机、runId 对得上的那一次运行;没在跑(或已是另一次)时带 `code`。 */
    stop: (id: string, runId: string) => Promise<{ ok: true } | { ok: false; code: AutomationStopErrorCode; reason: string }>
    /** 「重新查看」:按原 runId 只读补核这次运行,返回补核后的记录(不发新的提交)。 */
    recheck: (id: string, runId: string) => Promise<AutomationRecheckResult>
    /** A2:LLM 辅助解析(规则失败时用户显式触发;临时会话一次抽取即删)。 */
    nlLlm: (
      text: string,
      projectDir: string,
    ) => Promise<
      | { ok: true; name: string; schedule: AutomationSchedule; prompt: string }
      | { ok: false; code: AutomationParseErrorCode; reason: string }
    >
    /** A3:云侧状态回读(schedules=null 即离线)+ 错过 run 拉回。 */
    cloudSync: () => Promise<{
      schedules: Array<{ id: string; enabled: boolean; next_fire_at: number; disabled_reason: string | null }> | null
      pulled: { pulled: number } | { error: string }
    }>
    /** 读(无参)/写(带参)「登录时启动」。 */
    loginItem: (open?: boolean) => Promise<{ openAtLogin: boolean }>
    onEvent: (cb: (event: AutomationEvent) => void) => () => void
  }
  // alpha model catalog for the model picker. REQ-001:catalog = effective 视图(内置 snapshot 按
  // B 网关 edition 白名单收窄 + liveSync 来源标注;`#1555` 起平台段 = fork 前钉住的已应用目录)。
  feedback: { submit: (input: FeedbackSubmission) => Promise<FeedbackSubmissionResult> }
  models: {
    subscribeCatalog: (cb: () => void) => () => void
    catalog: () => Promise<EffectiveCatalog>
    /** #1084:最近一次目录刷新的失败结局,`#1556` 起两份目录各一格(`null` = 那一份最近一次成功)。
     *  启动那次刷新早于 renderer 挂载,所以出口必须同时提供「当前值」与「后续变化」两条。 */
    refreshHealth: () => Promise<CatalogRefreshHealth>
    subscribeRefreshHealth: (cb: (health: CatalogRefreshHealth) => void) => () => void
    /** #1557:手动请求一次目录刷新(单飞;结局经 refreshHealth 的推送回来)。 */
    refresh: () => Promise<void>
  }
  // custom provider add/test (writes codepuppy.jsonc provider[], respawns sidecar; 1-token probe).
  providers: {
    add: (input: ProviderInput) => Promise<ProviderResult>
    test: (input: ProviderTestInput) => Promise<ProviderTestResult>
    /** Probe a SAVED provider: main resolves its address and stored key by id (the renderer never supplies either). */
    testSaved: (id: string, model: string) => Promise<ProviderTestResult>
    /** User-added custom providers (definition only, never a key). */
    listCustom: () => Promise<CustomProviderSummary[]>
    /** Read-only BYOK key state per provider id (drives the picker's 需 Key / 已配置 gating). */
    keyStatus: () => Promise<ProviderKeyStatus>
    /** Store a catalog BYOK provider's key in alpha's encrypted keychain (codepuppy-byok-keys). */
    setKey: (id: string, key: string) => Promise<ProviderResult>
    /** Drop a catalog BYOK provider's key from alpha's keychain. */
    removeKey: (id: string) => Promise<ProviderResult>
    /** Remove an off-catalog custom provider's inline key/definition from opencode.jsonc (env untouched). */
    remove: (id: string) => Promise<ProviderResult>
  }
}
