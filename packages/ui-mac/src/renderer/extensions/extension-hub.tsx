import { HostCodeConsentDialog, RuntimePluginRow, hostCodeErrorText, requestHostCodeConsent, useRuntimePlugins } from "./runtime-plugins"
import type { SourceInstallResult } from "./plugin-source-results"
import { useConnectorLaunchSnapshots } from "./connector-launch-client"
import { McpSkillConsents } from "../codepuppy-ui/mcp/mcp-skill-consents"
import { connectorLaunchPresentation } from "./connector-launch-presentation"
import { runConnectorLaunchAction } from "./connector-launch-actions"
import { loadDefaultWorkspaceDir } from "../codepuppy-ui/default-workspace"
// The Extension Hub (定制中心) — a full PAGE (not a modal) in the shell's main area: the extensions
// mode page (features/extensions/extensions-page.tsx) renders it in place, in the document flow
// (#1908: no Portal, no fixed positioning — the shell grid owns the page box). Only mounted while open,
// so it can never intercept background clicks. Browsable items come from the bundled catalog; install
// status + actions go through useExtensions (receipts ⨝ SDK truth + thin persist IPC).
//
// IA(`#1594`,REQ-236 批准稿 `docs/design/2026-10-30-req236-ux-config-pages/frame.html#hub`):横向三页
// 连接器 / 技能 / 助手。每页 = 标题 + 一行副标题 + 本页搜索 +「添加 ▾」;每页顶部「已安装」一组,
// 下面是可添加的条目(连接器按类别分组,另有扩展包 / Code Puppy 云 / 套件三组;技能与助手分「推荐 / 系统」)。
// 列表行 = 图标 + 名称 + 一行描述 + 一个动作。Clicking a row body opens the in-hub detail page
// (extension-detail.tsx) as a drill-down WITHIN the current tab (tab stays highlighted); Esc pops
// one level at a time (confirm dialog → detail → list → close).
//
// 「添加」三档分流 (Q1/Q2 approved): skill = direct install (no dialog); MCP/bundle = confirm
// dialog (key capture / fan-out list); plugin = detail-page-first (install from the page, with a
// risk line in its confirm dialog).

import { createEffect, createMemo, createResource, createSignal, For, Show, on, onCleanup, type Accessor, type JSX } from "solid-js"
import { useLocation } from "@solidjs/router"
import { t } from "../i18n"
import { activeSessionIdentity } from "../codepuppy-ui/active-session-directory"
import { settingsDirectoryOf } from "../codepuppy-ui/settings-directory"
import { parseRoute } from "../../shared/route-manifest"
import { initialDesiredState } from "../../shared/ext-install-policy"
import { projectLabel } from "../sidebar/route"
import { subscribeAuthState } from "../auth-recovery"
import { PluginSourceResults, PluginSourceChoices } from "./plugin-source-results"
import { PrerequisiteBadges } from "./package-capabilities"
import type { PreparedPluginSourceV1, PreparePluginSourceInputV1 } from "../../main/plugin-sources"
import type { PackageUpdateCheckV1 } from "../../shared/plugin-install"
import { BUILTIN_COMMANDS, BuiltinControlsPanel } from "./builtin-controls-panel"
import { catalog, catalogSource, entryVersion, refreshCatalog } from "./catalog-source"
import { installableCatalogEntries, installableCatalogPackages } from "./catalog-installable-view"
import { Dialog } from "../codepuppy-ui/Dialog"
import { Button } from "../codepuppy-ui/Button"
import { pushToast } from "../codepuppy-ui/Toast"
import { Tooltip } from "../codepuppy-ui/Tooltip"
import { NativeSourceDetail } from "./extension-detail"
import type { NativeSourceRowV1 } from "../../shared/native-source-view"
import { Banner } from "../codepuppy-ui/Banner"
import type { ServerInfo } from "../sidebar/use-projects"
import {
  DEFAULT_CATALOG_INSTALL_SCOPE,
  sdkMcpStatusForReceipt,
  nameOnlyLiveMcpIsUnambiguousGlobal,
  projectMcpStatusView,
  hubRowFor,
  hubStateView,
  useExtensions,
  isAuthzRequired,
  type ActionResult,
  type CatalogInstallScopeChoice,
  type HubAgent,
} from "./use-extensions"
import { ExtStandaloneAuthzDialog } from "./ext-authz"
import { createInstallConfirm, InstallConfirmBody, InstallConfirmFooter } from "./install-confirm"
import type { ProviderAddressRejection } from "../../shared/codepuppy-model-types"

/** `#1381`:远程连接器地址被拒的类别 → 文案键(类别本身来自 main,与出网围栏同一个函数)。 */
const MCP_ADDRESS_REJECTION_KEY = {
  "invalid-url": "codepuppy.ext.customMcpAddress.invalidUrl",
  "not-https": "codepuppy.ext.customMcpAddress.notHttps",
  loopback: "codepuppy.ext.customMcpAddress.loopback",
  "host-shape": "codepuppy.ext.customMcpAddress.hostShape",
  port: "codepuppy.ext.customMcpAddress.port",
} as const satisfies Record<ProviderAddressRejection, string>
import type { AuthorizationConfirmationWire, CapabilityDiffWire } from "../../shared/ext-capability-authorization"
import type { Catalog, CatalogEntry, InstalledState } from "./catalog-types"
import type { AuthState, InstallReceipt, InstallReceiptType, InstalledPackageV1 } from "../../preload/types"
import { hubNavigation, hubSection, installedRowKey, setHubSection, takeHubLocateTarget, takePackageManagementRequest, type HubSection, type PackageManagementTarget } from "./ext-hub-state"
import { findManagedPackage, isInternalAgent, isMultiComponentPackage, packageEntityCards, packageLabel, packageOwnerKey, packageOwners, packageScopeOf, packageSections, provenanceLabel, recommendedOnPage, sectionOfType, type PackageEntityCard } from "../features/extensions"
import { HubEntityDetail } from "./hub-entity-detail"
import type { HubEntityRefV1 } from "../../shared/hub-entity-detail"
import { sidebarCollapsed } from "../sidebar/sidebar-state"
import { parseFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { connectorAttemptCopy, extensionError, mcpFailureReason, catalogDescription, iconFor, iconForRow, MoreMenu, PackageLogo, typeLabel, Svg, HubIc, KitIc, lineIconFor, RowStatus, type MoreMenuItem } from "./ext-presentation"
import { EXTERNAL_IMPORT_COPY, packageCopy } from "./package-copy"
import { ACTION_LABEL, extensionStatusWord, rowToneOf } from "./extension-status-word"
import { Badge, Button as UiButton, Icon } from "../design-system"
import { PackageApiKeyDialog, PackageOAuthDialog, packageKeyUrl } from "./package-account-dialog"
import { ExternalImportSheet } from "./external-import-sheet"
import { projectionFor } from "./extension-status-client"
import { stageNextAction } from "./package-stage"
import type { ExtensionStatusProjectionV1 } from "../../shared/extension-status-projection"
import { inventoryInstallRow, healthPresentation } from "./ext-inventory-present"
import { ExtensionDetail, InstalledPackageDetail, type DetailTarget } from "./extension-detail"
import { officeAdvisoryFor, retiredCommunityOfficeFor } from "../../shared/office-advisories"
// #397 PR-B:四级货架与策展呈现(纯派生层;解码真源 = shared/catalog-curation,fail-closed)。
import { curatedOf, curationMapOf, curationOf, isArchived, isSessionGrant, splitBrowse } from "./ext-curation-view"
// #408 PR-C:会话开关纯派生层(状态机 / 拒绝码路由;真源 = main grant 登记 + 本地连接结果)。
import { findSessionGrant, sessionGrantKeyOf, sessionRefusalRoute, sessionToggleView } from "./ext-session-toggle"
import { curationActivationFacts, type Curation, type CurationStatus } from "../../shared/catalog-curation"
import type { CatalogPackageViewV1 } from "../../shared/catalog-package-view"
import { packageSupportTierKey, packageComponentEntries, pluginInstallFailureKey, installedPackagePresentation, packageRetainedReasonKey, pluginSourceLabelKey } from "./ext-package-presentation"
import { extIpc, extensionsIpc } from "./ext-ipc"
import { cloudAccessOfAuth } from "../../shared/cloud-native-bridge"
import "./extension-hub.css"


/** `#1691`:「查看」定位到的行高亮多久(样式同 hub 的聚焦态,随后经行上已有的过渡消退)。 */
const LOCATE_HIGHLIGHT_MS = 2_000

// A unified row in the 已安装 manage list (REQ-018 T6): any installed item, whatever its type.
type ManageRow = {
  key: string
  type: InstallReceiptType
  name: string
  displayName: string
  source?: CatalogEntry["source"]
  version?: string
  receipt: InstallReceipt
  entry?: CatalogEntry
  mcp?: InstalledState // MCP only — live connect/error status from the SDK
}

// `#1594`:三个页签(批准稿 `#hub-tabs`)。每页的副标题、搜索占位,以及「已安装」组收哪几类安装物。
const TABS: { key: HubSection; labelKey: string; searchKey: string }[] = [
  { key: "connectors", labelKey: "codepuppy.ext.tabConnectors", searchKey: "codepuppy.ext.searchConnectors" },
  { key: "skills", labelKey: "codepuppy.ext.tabSkills", searchKey: "codepuppy.ext.searchSkills" },
  { key: "agents", labelKey: "codepuppy.ext.tabAgents", searchKey: "codepuppy.ext.searchAgents" },
  { key: "packages", labelKey: "codepuppy.ext.tabPackages", searchKey: "codepuppy.ext.searchPackages" },
]
// Connector grouping order (catalog `category`). "other" catches anything unmapped.
const CAT_ORDER = ["dev", "office", "research", "china-office", "design", "other"] as const
function catLabel(cat: string): string {
  switch (cat) {
    case "dev":
      return t("codepuppy.ext.cat.dev")
    case "office":
      return t("codepuppy.ext.cat.office")
    case "research":
      return t("codepuppy.ext.cat.research")
    case "china-office":
      return t("codepuppy.ext.cat.china-office")
    case "design":
      return t("codepuppy.ext.cat.design")
    default:
      return t("codepuppy.ext.cat.other")
  }
}

// Numeric-aware version compare for catalog snapshot versions ("2026-07-03.1"): true if a < b.
function versionLess(a: string, b: string): boolean {
  const pa = a.split(/[^0-9]+/).filter(Boolean).map(Number)
  const pb = b.split(/[^0-9]+/).filter(Boolean).map(Number)
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const x = pa[i] ?? 0
    const y = pb[i] ?? 0
    if (x !== y) return x < y
  }
  return false
}

export function ExtensionHub(props: {
  server: Accessor<ServerInfo | undefined>
  open: Accessor<boolean>
  onClose: () => void
  directories?: Accessor<readonly string[]>
}) {
  let hubAnchor: HTMLElement | undefined
  // REQ-099(#307)项目上下文 = 当前路由的项目目录(route-manifest parseRoute 先例;
  // 设计稿 Q1 采 A 案)。home/new-session 路由 = 无上下文 →「本项目」组不渲染。
  const loc = useLocation()
  const projectDir = createMemo((): string | undefined => {
    const r = parseRoute(loc.pathname)
    return settingsDirectoryOf(r, (id) => {
      const active = activeSessionIdentity()
      return active?.sessionID === id ? active.directory : undefined
    })
  })
  const [defaultDirectory] = createResource(() => props.open(), loadDefaultWorkspaceDir)
  const connectorLaunch = useConnectorLaunchSnapshots(() => props.open() ? projectDir() ?? defaultDirectory() : undefined, props.server)
  const ext = useExtensions(props.server, props.open, projectDir, props.directories)
  const runtimePlugins = useRuntimePlugins(projectDir, props.open)
  const refreshRuntimePlugins = async () => { await Promise.all([runtimePlugins.refresh(), refetchPackages(), refetchNative()]) }
  const section = hubSection
  // REQ-103(#195):governance 只读视图(逐扩展五维所有权 + availability/activation/health 三态)。
  // 唯一只读通道,零写面;keyed on open + 账本内容指纹 + 项目上下文(#307:传 projectDir 即出项目行)。
  // Codex r1 M1:指纹取逐收据 id/scope/version/installedAt 而非 length —— 扩权更新原地改写收据与
  // grants(数量不变),length key 会让详情页的「已授权能力」段停在旧授权集。详情页消费 ownership/
  // 来源签名/已授权能力,已安装 pane 消费 health 三态(按 (id,scope) join,AC5 同名并存各取各)。
  const receiptFingerprint = (rs: readonly InstallReceipt[]) =>
    rs.map((r) => `${r.id}@${r.scope}@${r.version ?? ""}@${r.installedAt}`).join("|")
  const [governance, { refetch: refetchGovernance }] = createResource(
    () =>
      props.open()
        ? `${receiptFingerprint(ext.store.receipts)}:${receiptFingerprint(ext.store.projectReceipts)}:${projectDir() ?? ""}`
        : null,
    () => extIpc.inventoryView(projectDir()),
  )
  // ── REQ-128 Phase 3 `#784` 第 6 跳:本机已装扩展包 ────────────────────────────────────────
  //
  // 在这条 resource 之前,已安装页对「包」是**结构上**看不见的:唯一能看到包的地方是目录条目
  // 详情页的 `kind === "package"` 分支,而它只能从远程目录进得去。本地导入的包没有目录条目
  // ⇒ 装完就再也找不到它,也没有任何地方能把它整个拿掉。
  //
  // key 里带账本指纹:装完/卸完 receipts 变了就自动重取。启停**不**改指纹(desiredState 不在
  // 指纹里),所以 `runStateToggle` 末尾显式 `refetchPackages()` —— 少这一行的后果是开关拨完
  // 包卡上的「未启用」不消失,用户以为没生效又去拨一次。
  // Re-entering any page re-reads the graph, so an unreadable ledger is shown truthfully.
  const [installedPackages, { refetch: refetchPackages }] = createResource(
    () => (props.open() ? `${section()}:${receiptFingerprint(ext.store.receipts)}:${ext.store.hubRows.map((row) => `${row.id}:${row.state}:${row.stateReason?.code}`).join("|")}` : null),
    () => ext.listInstalledPackages(),
  )
  /** 存量图缺少显示名时,先取同 id 的目录名称,再回退到根组件名。 */
  const packLabel = (pack: { packageId: string; displayName: string | null; rootComponentName: string }): string =>
    packageLabel(pack, packageCopy(catalog().packages?.find((view) => view.catalogId === pack.packageId)?.presentation)?.displayName)
  // ── D6 片 6b:本机文件条目(活稿 #hub-native)。行由 main 的安全视图给出;启停 / 移除 / 重新加入只经写闸通道,
  //    生效与否看引擎下一代(main 请一次 force 重载,视图变化事件到了就重读)。
  const [nativeRows, { refetch: refetchNative }] = createResource(
    () => (props.open() ? `${section()}:${projectDir() ?? ""}:${ext.store.hubRows.map((row) => `${row.id}:${row.state}:${row.stateReason?.code}`).join("|")}` : null),
    () => extIpc.nativeSources(projectDir()),
  )
  onCleanup(extIpc.onHubViewChanged(() => { void refetchNative() }))
  const NATIVE_PAGE: Record<HubSection, readonly NativeSourceRowV1["kind"][]> = { connectors: ["mcp", "plugin"], skills: ["skill", "command"], agents: ["agent"], packages: [] }
  const nativeKey = (row: NativeSourceRowV1) => JSON.stringify([row.file, row.kind, row.entry, row.target ?? null])
  const nativeAll = () => {
    const state = nativeRows()
    return state?.ok ? state.rows : []
  }
  const nativeOnPage = () => nativeAll().filter((row) => NATIVE_PAGE[section()].includes(row.kind) && !(row.kind === "plugin" && runtimePlugins.rows().some(item => item.sourceLabel === row.target && (row.scope === "global" ? item.scopeKey === "" : item.projectPath === projectDir()))))
  const nativeGlobal = () => nativeOnPage().filter((row) => !row.removed && row.scope === "global")
  const nativeProject = () => (projectDir() ? nativeOnPage().filter((row) => !row.removed && row.scope === "project") : [])
  const nativeRemoved = () => nativeOnPage().filter((row) => row.removed)
  const nativeName = (row: NativeSourceRowV1) => (row.kind === "command" ? `/${row.entry}` : row.kind === "plugin" ? row.entry.replace(/\.(js|ts)$/, "") : row.entry)
  const nativeDescription = (row: NativeSourceRowV1) => row.description ?? typeLabel(row.kind)
  const [nativeBusy, setNativeBusy] = createSignal<Record<string, boolean>>({})
  const [nativeErr, setNativeErr] = createSignal<Record<string, string>>({})
  const [managedNativeKey, setManagedNativeKey] = createSignal<string | null>(null)
  const managedNative = () => nativeAll().find((row) => nativeKey(row) === managedNativeKey())
  const runNative = async (row: NativeSourceRowV1, action: "enable" | "disable" | "remove" | "rejoin") => {
    const id = nativeKey(row)
    if (nativeBusy()[id]) return
    setNativeBusy((current) => ({ ...current, [id]: true }))
    setNativeErr((current) => ({ ...current, [id]: "" }))
    try {
      const result = await extIpc.setNativeSourceState({ ...(row.scope === "project" ? { projectDir: projectDir() } : {}), file: row.file, kind: row.kind, entry: row.entry, ...(row.target !== undefined ? { target: row.target } : {}), action })
      if (!result.ok && result.reason === "consent-required" && row.kind === "plugin" && (action === "enable" || action === "rejoin")) {
        const consent = await requestHostCodeConsent({ action: "enable", ref: { kind: "native", directory: projectDir() ?? defaultDirectory() ?? "", file: row.file, entry: row.entry }, scope: row.scope === "project" && projectDir() ? { kind: "project", directory: projectDir()! } : { kind: "global" } })
        if (consent.kind === "failed") setNativeErr(current => ({ ...current, [id]: hostCodeErrorText(consent.code) }))
        if (consent.kind === "confirmed") await refreshRuntimePlugins()
        return
      }
      if (!result.ok) {
        setNativeErr((current) => ({ ...current, [id]: extensionError(result.reason, "codepuppy.ext.error.toggle") }))
        return
      }
      if (action === "remove") {
        if (managedNativeKey() === id) setManagedNativeKey(null)
        if (entity()?.ref.source === "native") setEntity(null)
        pushToast({ kind: "success", title: t("codepuppy.ext.packageRemovedName", { name: nativeName(row) }), detail: t("codepuppy.ext.nativeRemovedHint") })
      }
      if (action === "rejoin") pushToast({ kind: "success", title: t("codepuppy.ext.nativeRejoined", { name: nativeName(row) }) })
      await refetchNative()
    } finally {
      setNativeBusy((current) => ({ ...current, [id]: false }))
    }
  }
  const nativeMenu = (row: NativeSourceRowV1): MoreMenuItem[] => [
    { key: "native-state", label: t("codepuppy.ext.turnOn"), checked: row.desiredState === "enabled", disabled: nativeBusy()[nativeKey(row)], onSelect: () => void runNative(row, row.desiredState === "enabled" ? "disable" : "enable") },
    { key: "manage", label: t("codepuppy.ext.packageManage"), onSelect: () => { setDetail(null); setEntity(null); setManagedPackageId(null); setManagedNativeKey(nativeKey(row)) } },
    { key: "remove-native", label: t("codepuppy.ext.remove"), danger: true, disabled: nativeBusy()[nativeKey(row)], onSelect: () => void runNative(row, "remove") },
  ]
  /** 名称旁的一个状态词:正在生效 → 项目两态 → 已关闭(已移除的行不写状态)。 */
  const NativeStatus = (cp: { row: NativeSourceRowV1 }) => (
    <Show when={!cp.row.removed}>
      <Show when={cp.row.applying} fallback={
        <Show when={cp.row.consent} fallback={<Show when={cp.row.desiredState === "disabled"}><RowStatus tone="off" text={t("codepuppy.ext.packageOff")} /></Show>}>
          {(consent) => <RowStatus tone={consent() === "consent-denied" ? "warn" : "off"} text={t(consent() === "consent-denied" ? "codepuppy.ext.nativeConsentDenied" : "codepuppy.ext.nativeAwaitingConsent")} />}
        </Show>
      }>
        <RowStatus tone="progress" text={t("codepuppy.ext.packageApplying")} />
      </Show>
    </Show>
  )
  /** 已装扩展包清单**读不出来**(与「一个都没装」是两件事)。 */
  const packagesUnreadable = () => {
    const state = installedPackages()
    return !!state && !state.ok
  }
  /** 一条安装物(作用域 + `kind:name`,键见 `packageOwnerKey`)属不属于某个可见的已装扩展包 —— 属于就不能被单独移除
   *  (第 8 跳)。真源是 main 的包图投影,**不是**从名字或 id 前缀猜的;归属与左栏、⌘K 同一份(#1973)。 */
  const packageOwnerOf = createMemo(() => {
    const state = installedPackages()
    const owners = new Map<string, { packageId: string; label: string }>()
    if (!state || !state.ok) return owners
    const packagesById = new Map(state.packages.map((pack) => [pack.packageId, pack]))
    for (const [key, owner] of packageOwners(state.packages, projectDir())) {
      const pack = packagesById.get(owner.packageId)
      owners.set(key, { packageId: owner.packageId, label: pack ? packLabel(pack) : owner.packageId })
    }
    return owners
  })
  // REQ-020 T2:云门控。subscribe 会立即回放当前态(preload 内置 getState),再跟增量推送。
  // 云可用 ⟺ 已登录且 platform 模式(mcp.cloud 由 sidecar 在该态注入,ADR-013/ADR-016)。
  const [authState, setAuthState] = createSignal<AuthState>({ status: "logged-out", mode: "byok" })
  onCleanup(subscribeAuthState(setAuthState))

  // `#1691`:「查看」定位到的行。高亮记在 hub 上而不是行上 —— 已安装列表重算时行会重建,高亮不能随之丢掉。
  const [locatedRow, setLocatedRow] = createSignal<string>()
  let locateTimer: ReturnType<typeof setTimeout> | undefined
  onCleanup(() => clearTimeout(locateTimer))
  /** 这一行是「查看」要定位的目标时,滚到可见并高亮约 2 秒;返回是否正在高亮。 */
  const locateRow = (key: string, element: () => HTMLElement | undefined): Accessor<boolean> => {
    createEffect(() => {
      if (!takeHubLocateTarget(key)) return
      element()?.scrollIntoView({ block: "nearest" })
      setLocatedRow(key)
      clearTimeout(locateTimer)
      locateTimer = setTimeout(() => setLocatedRow(undefined), LOCATE_HIGHLIGHT_MS)
    })
    return () => locatedRow() === key
  }
  // #1897(D-12,H2):云能力就绪只看 `CloudAccessState`(凭据与续期态),**与对话模型走平台还是自带密钥无关**;
  // 判定与主进程同一个函数(shared `cloudAccessOfAuth`)。连接器行随桌面云 MCP 一并退役(owner U-05),云页的
  // 条目与表单在这里取放行判据;某个云条目自己的可用态(`cloud_dispatch` 是否实例化)由主进程 hub-view 给出。
  //
  // `#624` 的 fail-close 理由仍然成立:`recovering` = 凭证尚未验证可用,而这个谓词放行的是云派发(ADR-021 的代码出境
  // + 平台计费)与 enableCloud;main 的派发只判 token 在不在,不看有效期,所以恢复中必须先在这里拦下。恢复中的
  // 文案走自己的一支(用户确实已登录,说「请登录」是假话)。
  const cloudAccess = () => cloudAccessOfAuth(authState())
  const cloudRecovering = () => cloudAccess() === "recovering"
  const cloudReady = () => cloudAccess() === "ready"
  const [query, setQuery] = createSignal("")
  const [busy, setBusy] = createSignal<string | null>(null)
  // #395(Codex r9 B3):启停唯一处理器 —— 行内开关(row)与详情页开关共用,保证详情页不再绕过
  // desired-state/advisory 通道直连 MCP。入参已由调用方按各自数据源解出(receipt/当前启用态/是否
  // live-unreceipted/mcp 连接态)。account:has-receipt → setInstallState(过 advisory + 账本 + config)
  // 后再切 live;live-unreceipted → 纯 live connect/disconnect。两路 disconnect/dispose 失败均如实
  // 提示待重载,advisory 拒(R14)走 error toast。
  // #397:复审过期的 enable 显式确认(main 闸 code=expired-review-confirmation-required 驱动;
  // 确认后携 confirmExpiredReview 重发 —— 覆盖一切 enable 路径,不只已装行 toggle)。
  // #408:会话启用同属 enable 路径 —— 同一对话框第二形态(mode 判别;确认后携标记重走 grant 通道)。
  const [expiredConfirm, setExpiredConfirm] = createSignal<
    | { mode: "persistent"; receipt: InstallReceipt; type: string; name: string }
    | { mode: "session"; catalogId: string; directory: string }
    | null
  >(null)
  const expiredConfirmDate = createMemo(() => {
    const pending = expiredConfirm()
    if (!pending) return ""
    const c = curatedOf(statusOf(pending.mode === "persistent" ? pending.receipt.id : pending.catalogId))
    return c ? c.review.reviewBefore.slice(0, 10) : ""
  })
  const finishEnable = async (args: { receipt: InstallReceipt; type: string; name: string }, r: ActionResult): Promise<void> => {
    if (!r.ok) {
      pushToast({ kind: "error", title: extensionError(r.reason, "codepuppy.ext.error.enable") })
      return
    }
    // I-11:有账本记录的 MCP 由 main 在同一次开关里收敛到引擎,渲染进程不再自己连断。
    if (r.reason === "reload-pending") pushToast({ kind: "info", title: t("codepuppy.ext.statePendingReload") })
    await refetchGovernance()
  }
  const proceedExpiredEnable = async (): Promise<void> => {
    const pending = expiredConfirm()
    if (!pending) return
    setExpiredConfirm(null)
    if (pending.mode === "session") {
      await finishSessionGrant(pending.catalogId, pending.directory, { confirmExpiredReview: true })
      return
    }
    await finishEnable(pending, await ext.setInstallState(pending.receipt, "enabled", { confirmExpiredReview: true }))
  }
  // ── #408:会话开关(实验室条目;行内与详情页共用一条通道,同 runStateToggle 纪律)────────────
  // directory = 当前路由的项目目录(引擎 instance 的 enforcement 空间);home/new-session 无
  // instance 上下文 → 开关禁用 + 如实提示(main 要求绝对路径,fail-closed)。
  const sessionDirectory = () => projectDir()
  const [sessionBusy, setSessionBusy] = createSignal<string | null>(null)
  const sessionViewFor = (catalogId: string) =>
    sessionToggleView(
      findSessionGrant(ext.store.sessionGrants, catalogId, sessionDirectory()),
      sessionDirectory() ? ext.store.sessionLink[sessionGrantKeyOf(catalogId, sessionDirectory()!)] : undefined,
    )
  const finishSessionGrant = async (catalogId: string, directory: string, opts?: { confirmExpiredReview?: boolean }): Promise<void> => {
    const r = await ext.grantSession(catalogId, directory, opts)
    if (!r.ok) {
      const route = sessionRefusalRoute(r.code)
      if (route.kind === "expired-confirm") {
        setExpiredConfirm({ mode: "session", catalogId, directory })
        return
      }
      pushToast({ kind: route.tone === "info" ? "info" : "error", title: t(route.textKey) })
      return
    }
    // grant ok ≠ 已连接:连接未成功如实提示(状态行同步 warn 态,可关闭后重试)。
    if (!r.connected) pushToast({ kind: "info", title: t("codepuppy.ext.sessionOnNoLink") })
  }
  const runSessionToggle = async (args: { catalogId: string; name: string; on: boolean }): Promise<void> => {
    const dir = sessionDirectory()
    if (!dir) {
      pushToast({ kind: "info", title: t("codepuppy.ext.sessionNeedsProject") })
      return
    }
    if (sessionBusy()) return
    setSessionBusy(args.catalogId)
    try {
      if (args.on) await finishSessionGrant(args.catalogId, dir)
      else await ext.revokeSession(args.catalogId, dir, args.name)
    } finally {
      setSessionBusy(null)
    }
  }
  // #408:会话结束事件(sidecar 停止/崩溃)→ 开关已由数据层归位,此处如实提示(v6:行保留、开关归位)。
  onCleanup(extIpc.onSessionGrantsEnded(() => pushToast({ kind: "info", title: t("codepuppy.ext.sessionEndedToast") })))
  const runStateToggle = async (args: {
    receipt: InstallReceipt
    type: string
    name: string
    currentlyOn: boolean
    liveUnreceipted: boolean
    mcpConnected: boolean
  }): Promise<void> => {
    if (args.liveUnreceipted && args.type === "mcp") {
      const mc = await ext.setMcpConnected(args.name, !args.mcpConnected)
      if (mc.reason === "reload-pending") pushToast({ kind: "info", title: t("codepuppy.ext.statePendingReload") })
      return
    }
    const next = args.currentlyOn ? "disabled" : "enabled"
    const r = await ext.setInstallState(args.receipt, next)
    if (!r.ok) {
      // #397:main enable 闸的机器码路由(不解析 reason;用户语言文案,零开发术语)。
      const code = "code" in r ? r.code : undefined
      if (code === "expired-review-confirmation-required") {
        setExpiredConfirm({ mode: "persistent", receipt: args.receipt, type: args.type, name: args.name })
        return
      }
      if (code === "session-grant-persistent-enable") {
        pushToast({ kind: "info", title: t("codepuppy.ext.sessionOnlyRefused") })
        return
      }
      if (code === "curation-unverifiable") {
        pushToast({ kind: "error", title: t("codepuppy.ext.curationUnverifiable") })
        return
      }
      pushToast({ kind: "error", title: extensionError(r.reason, "codepuppy.ext.error.toggle") })
      return
    }
    // I-11:有账本记录的 MCP 由 main 在同一次开关里收敛到引擎(含拒掉它自己的待答审批),渲染进程不再自己连断。
    if (r.reason === "reload-pending") pushToast({ kind: "info", title: t("codepuppy.ext.statePendingReload") })
    await refetchGovernance()
    // `#784`:包卡上的「未启用」由包图投影的 `desiredState` 画出,而它不在 governance 的
    // 指纹里 —— 不显式重取,开关拨完包卡不变,用户会以为没生效。
    await refetchPackages()
  }
  // T7/T9:安装阶段(粗粒度状态机:checking→installing)与逐条行内错误(B11:失败不裸 toast)。
  const [stage, setStage] = createSignal<Record<string, "checking" | "installing">>({})
  const [cardErr, setCardErr] = createSignal<Record<string, string>>({})
  const [packageResults, setPackageResults] = createSignal<Record<string, CatalogPackageViewV1>>({})
  const currentPackageView = (view: CatalogPackageViewV1) => packageResults()[view.catalogId] ?? view
  const rememberPackageView = (view: CatalogPackageViewV1) =>
    setPackageResults((current) => ({ ...current, [view.catalogId]: view }))
  const setStageFor = (id: string, s: "checking" | "installing" | null) =>
    setStage((prev) => {
      const next = { ...prev }
      if (s) next[id] = s
      else delete next[id]
      return next
    })
  // #2000(样张 #hub-stage-install):目录卡只有图标、名称、一行说明与一个动作 —— 安装失败说一次(提示条),不钉在卡上;
  // 详情页仍在原处说明。
  const setErrFor = (id: string, msg: string | null) => {
    if (msg && cardErr()[id] !== msg) pushToast({ kind: "error", title: msg })
    setCardErr((prev) => {
      const next = { ...prev }
      if (msg) next[id] = msg
      else delete next[id]
      return next
    })
  }
  /** 正在安装的那一张卡:按钮的位置换成「正在安装」,只有这一张。 */
  const InstallingPill = (cp: { text: string }) => (
    <span class="codepuppy-ext-act-status" data-installing="">
      <span class="ui-status pill running">
        <Icon name="loader" size={12} class="spin" />
        <span class="lbl">{cp.text}</span>
      </span>
    </span>
  )
  // REQ-019 T2:详情页目标(catalog 条目或引擎 agent)。非空 = 当前 tab 内下钻显示详情页。
  const [detail, setDetail] = createSignal<DetailTarget | null>(null)
  // 0.3.7 r2:技能详情 / 助手详情(频道卡片、扩展包详情的「技能 / 助手」页签、预载技能都开这一页)。
  // `fromPackage`:从扩展包详情点进来 —— 返回回到那个扩展包。
  const [entity, setEntity] = createSignal<{ ref: HubEntityRefV1; fromPackage?: boolean } | null>(null)
  // 管理页的目标:包 id 加作用域(#1908:同一个包装在全局与本项目时两份分得清;只知道 id 的入口不带作用域)。
  const [managedTarget, setManagedTarget] = createSignal<PackageManagementTarget | null>(null)
  const managedPackageId = () => managedTarget()?.packageId ?? null
  const setManagedPackageId = (packageId: string | null) => setManagedTarget(packageId === null ? null : { packageId })
  /** 从一行已装包打开它的管理页:带上这一份的作用域。 */
  const managePackage = (pack: InstalledPackageV1, stage?: "prompt_api_key" | "prompt_oauth") => {
    setManagedTarget({ packageId: pack.packageId, scope: packageScopeOf(pack) })
    if (stage) setStagePrompt({ packageId: pack.packageId, action: stage })
  }
  // 管理页名称下的说明:与列表行同一来源(目录视图 → 目录条目 → 组成类型)。
  const managedDescription = (pack: InstalledPackageV1) => {
    const entry = installableEntries().find((candidate) => candidate.id === pack.packageId)
    return (
      packageCopy(catalog().packages?.find((view) => view.catalogId === pack.packageId)?.presentation)?.description ??
      (entry ? catalogDescription(entry) : undefined) ??
      pack.description ??
      packageComponentEntries(pack.components).map((component) => typeLabel(component.kind as InstallReceipt["type"])).join(" · ")
    )
  }
  const managedPackage = () => {
    const state = installedPackages()
    const target = managedTarget()
    return state?.ok && target ? findManagedPackage(state.packages, target) : undefined
  }
  // 导航指向一个包时,它的管理页出现就把焦点交给标题(只这一次;导航效果在下面,分段声明之后)。
  const [focusManaged, setFocusManaged] = createSignal(false)
  createEffect(() => {
    if (!focusManaged() || !managedPackage()) return
    setFocusManaged(false)
    queueMicrotask(() => hubAnchor?.querySelector<HTMLElement>("[data-manage-heading]")?.focus())
  })
  createEffect(() => {
    const state = installedPackages()
    if (managedPackageId() && !installedPackages.loading && state?.ok && !managedPackage()) {
      // 指向的包已不在:回到列表,这次指向的焦点也作废(之后从列表里点开别的包不被它抢走焦点)。
      setManagedPackageId(null)
      setFocusManaged(false)
    }
  })
  // 安装确认框 + #348 capability 授权两阶段状态机 —— REQ-234 `#1531` 起住在 install-confirm.tsx,与 agent 安装守望者共用
  // 同一份(这里是定制中心那一个实例)。Skill 在这里直装(Q1),plugin 只从详情页进确认框(Q2)。
  // 解构只为让本文件的既有调用点一字不动(这些名字从前就是本组件的局部 signal)。
  const confirm = createInstallConfirm({
    install: (entry, secrets, authorization, scope, selectedProjectDir) => onAdd(entry, secrets, authorization, scope, selectedProjectDir),
    update: (entry, authorization) => runUpdateRedrive(entry, authorization),
    projectDir,
    // `#810`:包确认屏那一趟经数据层出站(引擎重扫与账本刷新在那一层);落定之后的呈现留在定制中心。
    installPackage: (intent) => ext.installCatalogIntent(intent),
    onPackageSettled: async (pending, result) => {
      if (!result) {
        setErrFor(pending.view.catalogId, t("codepuppy.ext.error.installUnknown"))
        return pending.view
      }
      if (!result.ok) {
        if ("package" in result) rememberPackageView(result.package)
        setErrFor(pending.view.catalogId, extensionError(result.reason, "codepuppy.ext.error.confirmPackage"))
        return "package" in result ? result.package : pending.view
      }
      // `#698` 在这里手写过一行 warning 呈现 —— `#765` 之后它归 `extIpc`(IPC 包装层),对任何具名 warning 默认生效。
      // `#810`:引擎重扫失败是**另一件事**,`extIpc` 不知道它 —— 如实说「要重载」。
      if (result.reloadPending) flash(t("codepuppy.ext.addedPendingReload"))
      const latest = await extIpc.packageDetail(pending.view.catalogId)
      if (latest) rememberPackageView(latest)
      return latest ?? pending.view
    },
  })
  const { confirming, openInstallConfirmation, authz, setAuthz, confirmBusy, authzBusy, cancelAuthz, confirmAuthz, closePackageAuthz } = confirm
  // REQ-036:创建表单已移除(创建走技能:skill-creator/agent-creator 出厂注入),原表单 state 随之下线。
  // T3:存量迁移候选(旧 XDG 根里、名字匹配 catalog 的 alpha 安装物)。仅当主进程门控开启
  // (CODEPUPPY_MIGRATE_ENABLE=1,A6 真机验证后)且有候选时显示迁移条。
  // T6:导入状态。importDialog = git 输入弹窗;importBusy/importErr 行内反馈(B11)。
  // ADR-040(`#825`):npm 插件导入这一档随「扩展安装不得写引擎 plugin[]」整档撤下。
  const [importDialog, setImportDialog] = createSignal<"git" | null>(null)
  // REQ-033:自定义连接器(catalog 外任意 MCP)+ agent 导入(两段式:预览映射 → 确认)
  const [customMcpOpen, setCustomMcpOpen] = createSignal(false)
  // #1994 §4.3.4:外部导入只在用户点「添加 ▾ → 从本机其他工具导入」时出现,启动不弹。
  const [externalImportOpen, setExternalImportOpen] = createSignal(false)
  const [stagePrompt, setStagePrompt] = createSignal<{ packageId: string; action: "prompt_api_key" | "prompt_oauth" }>()
  // #2000(样张 #hub-stage-api-key / #hub-stage-oauth):装完缺密钥 / 缺授权,或在列表行上点「填写密钥 / 去授权」——
  // 对话框就开在当前列表之上,不跳到管理页;取消即落在「待配置 / 待授权」,入口留在原处。下一步只读 main 的投影。
  type HubStage =
    | { kind: "api_key"; packageId: string; scopeKey: string; label: string; componentId?: string; keys: readonly { id: string; label: string }[]; chain: boolean }
    | { kind: "oauth"; packageId: string; scopeKey: string; label: string; componentId?: string; serviceName: string; chain: boolean }
  const [hubStage, setHubStage] = createSignal<HubStage | null>(null)
  const stageOf = (item: ExtensionStatusProjectionV1, label: string, want: "prompt_api_key" | "prompt_oauth" | "any", chain: boolean): HubStage | undefined => {
    const base = { packageId: item.packageId, scopeKey: item.scopeKey, label, chain }
    const key = want !== "prompt_oauth" ? item.components.find((component) => component.auth.kind === "needs_api_key") : undefined
    if (key?.auth.kind === "needs_api_key" && key.auth.missingKeys.length) return { ...base, kind: "api_key", componentId: key.componentId, keys: key.auth.missingKeys }
    const account = want !== "prompt_api_key" ? item.components.find((component) => component.kind === "mcp" && component.name && (component.auth.kind === "needs_auth" || component.auth.kind === "auth_expired" || component.auth.kind === "client_config_error")) : undefined
    if (account?.name) return { ...base, kind: "oauth", componentId: account.componentId, serviceName: account.name }
    return undefined
  }
  /** 打开一个包的下一步(缺密钥先于缺授权);没有要做的就什么都不开。`scopeKey` 是那一行的安装范围("" = 所有项目):
   *  同一个包装在全局又装在本项目时,问的是当前文件夹下的状态,取的是那一份(Codex 审查 #2000-2)。 */
  const openHubStage = async (packageId: string, scopeKey: string, label: string, want: "prompt_api_key" | "prompt_oauth" | "any", chain: boolean) => {
    const directory = projectDir()
    const fresh = await extensionsIpc()?.status(directory ? { id: packageId, directory } : { id: packageId }).catch(() => undefined)
    const same = (entry: ExtensionStatusProjectionV1) => entry.packageId === packageId && entry.scopeKey === scopeKey
    const item = fresh?.find(same) ?? ext.store.projections?.find(same)
    const next = item ? stageOf(item, label, want, chain) : undefined
    if (next) setHubStage(next)
    return next !== undefined
  }
  const [cmType, setCmType] = createSignal<"local" | "remote">("local")
  const [cmName, setCmName] = createSignal("")
  const [cmCommand, setCmCommand] = createSignal("")
  const [cmUrl, setCmUrl] = createSignal("")
  const [cmEnv, setCmEnv] = createSignal("")
  const [cmSecrets, setCmSecrets] = createSignal("")
  const [cmBusy, setCmBusy] = createSignal(false)
  const [cmErr, setCmErr] = createSignal("")
  const [agentPreview, setAgentPreview] = createSignal<{ previewId: string; name: string; format: string; mapping: Array<{ source: string; value: string; target: string | null; note: string }>; composed: string } | null>(null)
  const [agentBusy, setAgentBusy] = createSignal(false)
  const [agentErr, setAgentErr] = createSignal("")
  const [importInput, setImportInput] = createSignal("")
  const [importBusy, setImportBusy] = createSignal(false)
  const [importErr, setImportErr] = createSignal("")
  const [marketplace, setMarketplace] = createSignal<Extract<PreparedPluginSourceV1, { kind: "marketplace" }> | null>(null)
  /** Keep the newly added package visible in the existing installed group. */
  const [highlightPackage, setHighlightPackage] = createSignal<string | null>(null)
  // I-11:按包记忙(一组 ID)—— 只为不让同一行在请求未回时再次发起;正确性在 main 的按名收敛。
  const [busyPackages, setBusyPackages] = createSignal<ReadonlySet<string>>(new Set())
  const packBusy = (packageId: string) => busyPackages().has(packageId)
  const markPackBusy = (packageId: string, busy: boolean) =>
    setBusyPackages((current) => {
      const next = new Set(current)
      if (busy) next.add(packageId)
      else next.delete(packageId)
      return next
    })
  type HeldRowAction = { action: { label: string; kind: "authorize" | "configure" | "reconnect" | "retry" | "view" }; inFlight: boolean }
  const [heldRowActions, setHeldRowActions] = createSignal<Record<string, HeldRowAction>>({})
  const [packErr, setPackErrSignal] = createSignal<Record<string, string>>({})
  // #2000:包操作的失败说一次(提示条),不再钉在卡上;详情页照旧在原处说明。
  const setPackErr = (next: (current: Record<string, string>) => Record<string, string>) =>
    setPackErrSignal((current) => {
      const value = next(current)
      for (const [id, text] of Object.entries(value)) if (text && current[id] !== text) pushToast({ kind: "error", title: text })
      return value
    })
  /** 上一次整包移除**留下了什么、为什么**。
   *
   *  它**不能**挂在包卡里:移除成功之后那张卡当场就没了(包图没了),挂在卡里的解释会跟着
   *  一起消失 —— 用户看见技能还在,却再也拿不到原因。所以它是一条**区块级**的结果,
   *  由用户自己关掉。 */
  const [packRemoval, setPackRemoval] = createSignal<{
    packageId: string
    label: string
    retained: Array<{ kind: string; name: string; reasonCode: string | null }>
  } | null>(null)
  /** 第 8 跳:对属于扩展包的单个组件点了「移除」之后的**拒绝**呈现(逐行,key = `kind:name`)。
   *  这条必须留在行上,不能只发一条 toast:用户要的是「那我该怎么办」,而答案是「移除整个包」。 */
  const [rowRefusal, setRowRefusal] = createSignal<Record<string, string>>({})

  const installSourceChoice = async (candidate: { id: string; source?: string }): Promise<SourceInstallResult> => {
    // 安装前先看一眼包里要启动的程序本机有没有;缺了只提醒、不拦 —— 装好以后补上程序即可。
    if (candidate.source !== "catalog") {
      const missing = await Promise.resolve().then(() => extIpc.preflightPackageSource(candidate.id)).catch(() => [] as string[])
      if (missing.length > 0) flash(t("codepuppy.ext.preflightMissing", { programs: missing.join("、") }), "info")
    }
    const result = await ext.installFromSource({ requestId: "hub_" + crypto.randomUUID(), source: candidate.source === "catalog" ? { kind: "catalog", catalogId: candidate.id } : { kind: "candidate", candidateId: candidate.id }, effect: { kind: "all-projects" }, via: "hub" })
    if (!result.ok && result.code === "consent-required") {
      const consent = await requestHostCodeConsent({ action: "install", ref: candidate.source === "catalog" ? { kind: "catalog", catalogId: candidate.id } : { kind: "candidate", candidateId: candidate.id }, scope: { kind: "global" } })
      if (consent.kind === "cancelled") return
      if (consent.kind === "failed") return { ...result, message: hostCodeErrorText(consent.code) }
      setHighlightPackage(consent.packageId)
      await refreshRuntimePlugins()
      return { ok: true, packageId: consent.packageId, displayName: consent.name }
    }
    if (result.ok) {
      setHighlightPackage(result.packageId)
      await refetchPackages()
      // #2000 UX-02:市场 / 来源装上的包走同一条分步流程 —— 缺密钥或要授权就当场打开对话框。
      void openHubStage(result.packageId, "", result.displayName ?? result.packageId, "any", true)
    }
    return result
  }
  // I-07: a failed install names the reason the installer (or the IPC call) reported, after the localised sentence.
  const withReason = (text: string, detail?: string) => (detail ? text + " " + t("codepuppy.ext.sourceFailureDetail", { detail }) : text)
  const installFailureText = (result: Extract<SourceInstallResult, { ok: false }>) => result.message ?? withReason(t(pluginInstallFailureKey(result.code)), result.detail)
  const runPrepareSource = async (input: PreparePluginSourceInputV1) => {
    if (importBusy()) return
    setImportErr("")
    setImportBusy(true)
    try {
      const result = await extIpc.preparePluginSource(input)
      if (!result.ok) {
        if (!result.canceled) setImportErr(withReason(t(input.kind === "git" ? "codepuppy.ext.sourceGitFailed" : "codepuppy.ext.sourceFolderFailed"), result.detail))
        return
      }
      if (result.prepared.kind === "marketplace") {
        setImportDialog(null)
        setMarketplace(result.prepared)
        return
      }
      const installed = await installSourceChoice({ id: result.prepared.candidateId })
      if (!installed) return
      if (!installed.ok) {
        setImportErr(installFailureText(installed))
        return
      }
      setImportDialog(null)
      flash(t("codepuppy.ext.packageAddedName", { name: installed.displayName }), "success")
    } catch (error) {
      setImportErr(withReason(t("codepuppy.ext.sourceInstallFailed"), error instanceof Error ? error.message.replace(/^Error invoking remote method '[^']*': (?:Error: )?/, "") : undefined))
    } finally {
      setImportBusy(false)
    }
  }
  const sourceInstalledMenu = (packageId: string) => {
    const state = installedPackages()
    const pack = state?.ok ? state.packages.find(pack => pack.packageId === packageId) : undefined
    if (pack) return <InstalledPackageRow pack={pack} />
    const row = installedAll().find(row => row.receipt.scope === "global" && row.receipt.id === packageId)
    return row ? <InstalledRow row={row} /> : <p class="codepuppy-ext-dnote">{t("codepuppy.ext.sourceInstallReadPending")}</p>
  }
  const runImportFolder = () => runPrepareSource({ kind: "folder" })
  // ── I-07:检查更新 / 一键更新 ───────────────────────────────────────────────────────────────
  // main 逐包对照来源(目录版本 / 仓库提交 / 注册表最新版 / 文件夹内容)给出结果;「有更新」的行直接带着安装它的入口,
  // 一键更新就是走既有安装通道装那个更新 —— 不另开写通道。检查结果只在这次打开期间有效,更新后重新检查才有新结果。
  const [updateChecks, setUpdateChecks] = createSignal<Record<string, PackageUpdateCheckV1>>({})
  const [checkingUpdates, setCheckingUpdates] = createSignal(false)
  // #2000:单行「⋯ → 检查更新」在那一行上原地转圈,查完换成结果。
  const [checkingPackage, setCheckingPackage] = createSignal<string>()
  const runCheckUpdates = async (packageId?: string) => {
    if (checkingUpdates()) return
    setCheckingUpdates(true)
    setCheckingPackage(packageId)
    try {
      const rows = await extIpc.checkPackageUpdates(packageId)
      setUpdateChecks((current) => ({ ...current, ...Object.fromEntries(rows.map((row) => [row.packageId, row])) }))
      const available = rows.filter((row) => row.status === "available").length
      const unreachable = rows.filter((row) => row.status === "unknown" && row.reason === "unreachable").length
      // §4.7:目录里已经没有的包没有可比的新版本 —— 说它下架了,不说「已是最新」。
      const delisted = rows.filter((row) => row.status === "unknown" && row.reason === "not-listed").length
      flash(
        available > 0
          ? t("codepuppy.ext.updatesAvailable", { count: String(available) })
          : unreachable > 0
            ? t("codepuppy.ext.updatesUnreachable", { count: String(unreachable) })
            : delisted > 0
              ? t("codepuppy.ext.updatesNotListed", { count: String(delisted) })
              : t("codepuppy.ext.updatesNone"),
        available > 0 ? "info" : unreachable > 0 ? "error" : delisted > 0 ? "info" : "success",
      )
    } catch {
      flash(t("codepuppy.ext.updatesCheckFailed"), "error")
    } finally {
      setCheckingUpdates(false)
      setCheckingPackage(undefined)
    }
  }
  const runUpgradePackage = async (packageId: string) => {
    const check = updateChecks()[packageId]
    if (check?.status !== "available" || packBusy(packageId)) return
    const state = installedPackages()
    const target = state && state.ok ? state.packages.find((pack) => pack.packageId === packageId) : undefined
    markPackBusy(packageId, true)
    setPackErr((prev) => ({ ...prev, [packageId]: "" }))
    try {
      const failure = check.upgrade.kind === "catalog"
        ? await installCatalogPackage(check.upgrade.catalogId).then((result) => !result || result.ok ? undefined : "message" in result && typeof result.message === "string" ? result.message : extensionError(result.reason, "codepuppy.ext.error.installPackage"))
        : await installSourceChoice({ id: check.upgrade.candidateId }).then((result) => !result || result.ok ? undefined : installFailureText(result))
      if (failure) {
        setPackErr((prev) => ({ ...prev, [packageId]: failure }))
        return
      }
      setUpdateChecks((current) => Object.fromEntries(Object.entries(current).filter(([id]) => id !== packageId)))
      await refetchPackages()
      flash(t("codepuppy.ext.packageUpdatedName", { name: target ? packLabel(target) : packageId }), "success")
    } catch {
      setPackErr((prev) => ({ ...prev, [packageId]: t("codepuppy.ext.error.installUnknown") }))
    } finally {
      markPackBusy(packageId, false)
    }
  }
  // ── `#784` 第 7 跳:整包移除 ─────────────────────────────────────────────────────────────
  const runRemovePackage = async (packageId: string): Promise<void> => {
    if (packBusy(packageId)) return
    // 名字要在**移除之前**取:成功之后这个包就从投影里消失了,再取只能拿到空。
    const state = installedPackages()
    const target = state && state.ok ? state.packages.find((pack) => pack.packageId === packageId) : undefined
    const label = target ? packLabel(target) : packageId
    markPackBusy(packageId, true)
    setPackErr((prev) => ({ ...prev, [packageId]: "" }))
    try {
      const r = await ext.uninstallPackage(packageId)
      if (!r.ok) {
        // AC:移除失败**必须显示失败**。`ok` 之外的任何东西都不许被读成「已移除」——
        // 包**仍然留在列表里**,错误就在卡上。
        setPackErr((prev) => ({ ...prev, [packageId]: extensionError(r.reason, "codepuppy.ext.error.removePackage") }))
        return
      }
      // 留下来的部件必须说得出理由:用户点了移除却发现某个技能还在、而系统说不出为什么,
      // 那和一个缺陷没有区别。**落在区块级结果上**,因为包卡马上就要消失了。
      const retained = r.retained.map((entry) => ({ kind: entry.kind, name: entry.name, reasonCode: entry.reasonCode }))
      setPackRemoval(retained.length > 0 ? { packageId, label, retained } : null)
      setManagedPackageId(null)
      await refetchPackages()
      flash(t("codepuppy.ext.packageRemovedName", { name: label }), "success")
    } finally {
      markPackBusy(packageId, false)
    }
  }
  const runImportDialog = () => runPrepareSource({ kind: "git", url: importInput().trim() })

  // Tab navigation always leaves the detail page (a detail is a drill-down of its tab).
  // `#1594`:搜索是本页的(占位写「搜索连接器 / 技能 / 助手」),换页就清空,分段回到「推荐」。
  const gotoSection = (key: HubSection) => {
    setDetail(null)
    setManagedPackageId(null)
    setManagedNativeKey(null)
    setQuery("")
    setEntity(null)
    setHubSection(key)
  }
  // #1908 F03:每一次从外面进入定制中心或切换分类(左栏、⌘K、页签、「查看」……都经 ext-hub-state 计一次导航)都离开
  // 旧的详情 / 管理页,与页签一样清掉本页搜索、分段回到「推荐」(侧栏展开时没有页签,换分类只走这里);
  // 导航带着包就停在那个包(按作用域)的管理页,并在它出现时把焦点交给标题。
  createEffect(
    on([hubNavigation, () => props.open()], ([, open]) => {
      if (!open) return
      setDetail(null)
      setManagedPackageId(null)
      setManagedNativeKey(null)
      setQuery("")
      setEntity(null)
      setFocusManaged(false)
      const target = takePackageManagementRequest()
      if (!target) return
      setManagedTarget(target)
      if (target.stage) setStagePrompt({ packageId: target.packageId, action: target.stage })
      setFocusManaged(true)
    }),
  )
  const openEntryDetail = (e: CatalogEntry) => setDetail({ kind: "entry", entry: e })
  const openPackageDetail = (view: CatalogPackageViewV1) =>
    setDetail({ kind: "package", view: currentPackageView(view), source: catalogSource() })
  const openAgentDetail = (a: HubAgent) => setDetail({ kind: "agent", agent: a })
  const installCatalogPackage = async (packageId: string) => {
    const result = await ext.installPackage(packageId)
    if (result.ok || result.reason !== "consent-required") return result
    const consent = await requestHostCodeConsent({ action: "install", ref: { kind: "catalog", catalogId: packageId }, scope: { kind: "global" } })
    if (consent.kind === "cancelled") return
    if (consent.kind === "failed") return { ok: false as const, reason: consent.code, message: hostCodeErrorText(consent.code) }
    await refreshRuntimePlugins()
    return { ok: true as const }
  }
  const runPackageAction = async (input: CatalogPackageViewV1) => {
    const view = currentPackageView(input)
    if (!view.action.enabled || busy() === view.catalogId) return view
    setErrFor(view.catalogId, null)
    setBusy(view.catalogId)
    try {
      if (view.verdict !== "compatible") {
        if (view.action.kind === "update-codepuppy") await window.api.updater.check()
        const latest = await extIpc.packageDetail(view.catalogId)
        if (latest) rememberPackageView(latest)
        return latest ?? view
      }
      if (view.action.kind !== "install" && view.action.kind !== "resolve-prerequisite") return view
      const result = await installCatalogPackage(view.catalogId)
      if (!result) return view
      if (!result.ok) setErrFor(view.catalogId, "message" in result && typeof result.message === "string" ? result.message : extensionError(result.reason, "codepuppy.ext.error.installPackage"))
      if (result.ok) {
        await refetchPackages()
        // #1994 §4.3.3:装完缺密钥 / 缺授权 ⇒ 立即打开对应的对话框(在它的管理页上);下一步只读 main 的投影。
        const installed = await extensionsIpc()?.status({ id: view.catalogId }).catch(() => undefined)
        const next = stageNextAction(installed?.find((item) => item.packageId === view.catalogId && item.scopeKey === ""))
        if (detail()?.kind === "package") { setDetail(null); setManagedPackageId(view.catalogId) }
        if (next !== "none") void openHubStage(view.catalogId, "", packageCopy(view.presentation).displayName, next, true)
        flash(t("codepuppy.ext.packageAddedName", { name: packageCopy(view.presentation).displayName }), "success")
      }
      const latest = await extIpc.packageDetail(view.catalogId)
      if (latest) rememberPackageView(latest)
      return latest ?? view
    } catch (error) {
      setErrFor(view.catalogId, t("codepuppy.ext.error.installUnknown"))
      return view
    } finally {
      setBusy(null)
    }
  }
  const sectionLabel = () => {
    const tab = TABS.find((x) => x.key === section())
    return tab ? t(tab.labelKey as never) : t("codepuppy.ext.hub")
  }

  // The component stays mounted across open/close (only the page content is gated), so
  // component-local signals survive a close. 分区记忆是故意的(session 内);详情页与搜索词不是 ——
  // 关闭时重置,重开回到当前分区的列表(review 发现:详情页上点 ✕ 关闭再开会残留 stale 详情)。
  createEffect(() => {
    if (!props.open()) {
      closePackageAuthz()
      setDetail(null)
      setEntity(null)
      setManagedPackageId(null)
      setManagedNativeKey(null)
      setQuery("")
    } else {
      // REQ-032:进 hub 时刷新远端 catalog(main 侧 ETag 304 零成本;失败回退缓存/内置,B20 永不空白)
      void refreshCatalog()
    }
  })

  const parseEnvLines = (text: string): Record<string, string> => {
    const out: Record<string, string> = {}
    for (const line of text.split("\n")) {
      const i = line.indexOf("=")
      if (i > 0) out[line.slice(0, i).trim()] = line.slice(i + 1).trim()
    }
    return out
  }
  async function runAddCustomMcp() {
    if (cmBusy()) return
    setCmBusy(true)
    setCmErr("")
    try {
      const input =
        cmType() === "remote"
          ? { mcpType: "remote" as const, url: cmUrl().trim() }
          : { mcpType: "local" as const, command: cmCommand().trim().split(/\s+/).filter(Boolean) }
      const r = await ext.addCustomMcp(cmName().trim(), input, parseEnvLines(cmEnv()), parseEnvLines(cmSecrets()))
      if (!r.ok) {
        // `#1381`:地址被拒(main 与出网围栏同一个判据)时按类别用用户的语言说;其余原样。
        const addressCode = "addressCode" in r ? r.addressCode : undefined
        setCmErr(addressCode ? t(MCP_ADDRESS_REJECTION_KEY[addressCode]) : extensionError(r.reason, "codepuppy.ext.error.addConnector"))
        return
      }
      setCustomMcpOpen(false)
      setCmName(""); setCmCommand(""); setCmUrl(""); setCmEnv(""); setCmSecrets("")
      // #395(Codex r10 M5):重加已 disabled 的自定义 MCP —— 落盘成功但不激活连接,如实提示。
      flash(
        r.reason === "installed-disabled" ? t("codepuppy.ext.installedDisabled") : r.reason === "reload-pending" ? t("codepuppy.ext.statePendingReload") : t("codepuppy.ext.customMcpDone"),
        "success",
      )
    } finally {
      setCmBusy(false)
    }
  }
  async function runPickAgentFile() {
    setAgentErr("")
    // openFilePicker 返回 { token, files }(授权注册表);preview 经 token 读(codex H1/M2)
    const picked = await window.api.openFilePicker({ title: t("codepuppy.ext.importAgentPick"), extensions: ["md"] })
    if (!picked || !picked.files?.length) return
    setAgentBusy(true)
    try {
      const r = await extIpc.importAgentPreview(picked.token, picked.files[0].path)
      if (!r.ok) {
        setAgentErr(extensionError(r.reason, "codepuppy.ext.error.previewAgent"))
        return
      }
      setAgentPreview(r)
    } finally {
      setAgentBusy(false)
    }
  }
  async function runConfirmAgentImport() {
    const pv = agentPreview()
    if (!pv || agentBusy()) return
    setAgentBusy(true)
    try {
      const r = await extIpc.importAgentConfirm(pv.previewId)
      if (!r.ok) {
        setAgentErr(extensionError(r.reason, "codepuppy.ext.error.importAgent"))
        return
      }
      setAgentPreview(null)
      // DESIGN-v033-core-reliability §4.4(#1919):导入的 agent 落账本后经热层生效,不另请重载。
      void ext.reloadAgents()
      flash(t("codepuppy.ext.importAgentDone", { name: pv.name }), "success")
    } finally {
      setAgentBusy(false)
    }
  }

  // Esc pops ONE level per press (REQ-019 T2): confirm dialog (owned by alpha Dialog) → detail → the
  // hub's top level, where it stops: Esc never drops the user out of 定制中心 back to chat (#2000 11h).
  // While the confirm dialog is up, Dialog's own listener closes it — the hub must not also act.
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !props.open()) return
    // #348(review Major 1):授权框在场(独立宿主)或驱动/重驱进行中,hub 层绝不消费 Esc ——
    // 否则外层先关掉整个 hub,Dialog 的 dismissible=false 拦不住,IPC 会在隐藏状态下提交。
    if (confirming() || authz() || confirmBusy() || authzBusy()) return
    if (document.querySelector("[role=dialog]")) return
    if (managedPackageId()) { setManagedPackageId(null); return }
    if (managedNativeKey()) { setManagedNativeKey(null); return }
    if (detail()) setDetail(null)
  }
  document.addEventListener("keydown", onKey)
  onCleanup(() => document.removeEventListener("keydown", onKey))

  // Agent search: match name/description against the shared query.
  const matchesAgent = (a: { name: string; description?: string }) => {
    const q = query().trim().toLowerCase()
    if (!q) return true
    return a.name.toLowerCase().includes(q) || (a.description ?? "").toLowerCase().includes(q)
  }

  const matches = (e: CatalogEntry) => {
    const q = query().trim().toLowerCase()
    if (!q) return true
    return `${e.displayName} ${e.name} ${e.description}`.toLowerCase().includes(q)
  }
  const matchesPackage = (view: CatalogPackageViewV1) => {
    const q = query().trim().toLowerCase()
    if (!q) return true
    const copy = packageCopy(view.presentation)
    return `${copy.displayName} ${copy.description} ${view.presentation.displayName} ${view.catalogId} ${view.presentation.description} ${view.ownership?.authored ?? ""}`
      .toLowerCase()
      .includes(q)
  }
  // 公示阻断事实(main 派生已验公示 LKG + 随包基线;advisory 永远赢,§1)—— 每次打开刷新。
  // r1-1(Major):**不可判定 ≠ 空集** —— 加载中 / IPC 失败 / 公示不新鲜(fresh=false:冷启动、
  // 过期 LKG)时,renderer 无法证明条目未被公示阻断,推荐面必须保守(不建货架,诚实降级文案),
  // 与 main 闸「advisories 不可验即拒激活」同向 fail-closed。fetcher 自吞异常归一为不可判定态。
  const [advisoryFacts] = createResource(
    () => (props.open() ? "open" : null),
    () => extIpc.advisoryActive().catch((): { ids: string[]; fresh: boolean } => ({ ids: [], fresh: false })),
  )
  const advisoryBlocked = createMemo(() => new Set(advisoryFacts()?.ids ?? []))
  // REQ-135:the signed snapshot remains byte-honest for installed-item identity, while every surface
  // that can lead to installation consumes this installable view, including verified advisory blocks.
  const installableEntries = createMemo(() => installableCatalogEntries(catalog().entries, advisoryBlocked()))
  const installablePackages = createMemo(() =>
    installableCatalogPackages(catalog().packages ?? [], catalog().entries, advisoryBlocked()),
  )
  // REQ-235:root 档案为 cloud@1 的签名包(main 投影了表单描述)与 legacy 云条目同列在「云能力」分区。
  const cloudPackages = createMemo(() => installablePackages().filter((view) => view.cloud))
  const byType = (type: CatalogEntry["type"]) => installableEntries().filter((e) => e.type === type)
  // Full-catalog lookup is intentional: an installed retired connector still needs honest name,
  // provenance, and retirement guidance until boot teardown has completed.
  const byId = (id: string) => catalog().entries.find((e) => e.id === id)

  // REQ-079 curation:引擎原生内置(build/plan/general/…)不进浏览面 —— 它们在助手页「系统」分段的内置治理面板里。
  const ownAgents = createMemo(() => ext.store.agents.filter((a) => !a.native))
  const searching = () => query().trim().length > 0

  // ── #397 PR-B:策展视图(解码一次/目录;fail-closed —— invalid 与未策展同呈现)────────────────
  const curationById = createMemo(() => curationMapOf(catalog()))
  const statusOf = (id: string): CurationStatus => curationOf(curationById(), id)
  // 复审期限比较的时钟:每次打开 hub 取一次(合同:消费端时钟仅用于此比较)。
  const nowIso = createMemo(() => (props.open(), new Date().toISOString()))
  // `#1594`:可添加的 = 目录里还没装的(已装的在本页顶部「已安装」组);出厂内置技能在技能页「系统」分段。
  // 每组内已分级的排前(批准稿:精选排前);未分级的照样可装,装上默认关闭(行为在安装层,不在这里)。
  const browsable = (type: CatalogEntry["type"]) => {
    const items = byType(type).filter(
      (e) => matches(e) && !ext.isInstalled(e) && !(type === "skill" && ext.factorySkills().includes(e.name)),
    )
    const split = splitBrowse(items, curationById())
    return [...split.graded, ...split.ungraded]
  }
  // 按目录 `category` 分组(固定序);插件目录今天 0 条,有了也和连接器同组。
  const categoryOf = (category: string | undefined): string => (category && (CAT_ORDER as readonly string[]).includes(category) ? category : "other")
  const groupByCategory = (items: CatalogEntry[]) => {
    const map = new Map<string, CatalogEntry[]>()
    for (const e of items) {
      const k = categoryOf(e.category)
      map.set(k, [...(map.get(k) ?? []), e])
    }
    return CAT_ORDER.filter((c) => map.has(c)).map((c) => ({ cat: c as string, items: map.get(c)! }))
  }
  const packageIsInstalled = (view: CatalogPackageViewV1) => { const state = installedPackages(); return (state?.ok && state.packages.some((pack) => pack.packageId === view.catalogId)) || ext.isInstalled(view) }
  // 0.3.7 r2:连接器 / 技能 / 助手频道(推荐、页内搜索)只放单组件的目录包;含不止一个组件的包只在「扩展包」频道。
  const browsableKitPackages = createMemo(() => installablePackages().filter((view) => !view.cloud && !packageIsInstalled(view) && matchesPackage(view)))
  const browsablePackagesOn = (page: HubSection) => browsableKitPackages().filter((view) => recommendedOnPage(view, page))
  const browsablePackages = createMemo(() => browsablePackagesOn("connectors"))
  const browsableAgentPackages = createMemo(() => browsablePackagesOn("agents"))
  // 技能页「推荐」:目录条目与扩展包按同一份目录分类成组,一个分类只出一个组头。
  const skillGroups = createMemo(() => {
    const entries = new Map(groupByCategory(browsable("skill")).map((g) => [g.cat, g.items] as const))
    const packages = new Map<string, CatalogPackageViewV1[]>()
    for (const view of browsablePackagesOn("skills")) {
      const k = categoryOf(view.presentation.category)
      packages.set(k, [...(packages.get(k) ?? []), view])
    }
    return CAT_ORDER.filter((c) => entries.has(c) || packages.has(c)).map((c) => ({ cat: c as string, items: entries.get(c) ?? [], packages: packages.get(c) ?? [] }))
  })
  const browsableCloud = createMemo(() => browsable("cloud"))
  const browsableCloudPackages = createMemo(() => cloudPackages().filter((view) => !packageIsInstalled(view) && matchesPackage(view)))

  // 已安装 = 全类型统一视图(REQ-018 T6):receipts(skill/agent/plugin/mcp)⨝ SDK 的 MCP 实时
  // 状态(connected/error)。live-but-unrecorded 的 MCP(手动加/迁移前)也并入,合成最小 receipt
  // 以支持卸载。MCP 有开关(connected 真相取 SDK);fs/plugin 只有卸载。
  const installedAll = createMemo((): ManageRow[] => {
    const mcpByName = new Map(catalog().entries.filter((e) => e.type === "mcp").map((e) => [e.name, e] as const))
    const rows: ManageRow[] = []
    const seenMcp = new Set<string>()
    for (const r of ext.store.receipts) {
      const entry = byId(r.id) ?? (r.type === "mcp" ? mcpByName.get(r.name) : undefined)
      if (r.type === "mcp") seenMcp.add(r.name)
      rows.push({
        key: `${r.type}:${r.name}`,
        type: r.type,
        name: r.name,
        displayName: entry?.displayName ?? packageCopy(catalog().packages?.find((view) => view.components.some((component) => component.role === "root" && component.componentId === r.id))?.presentation)?.displayName ?? r.name,
        source: entry?.source,
        version: r.version,
        receipt: r,
        entry,
        mcp: r.type === "mcp" ? sdkMcpStatusForReceipt(r, ext.store.mcp) : undefined,
      })
    }
    // live MCP the SDK knows but we have no receipt for (manual / pre-migration) — allow uninstall.
    // `#1594`:平台云连接器在连接器页有自己的一行(状态、登录、去授权都在那一行),不再重复成一条已装行。
    for (const s of Object.values(ext.store.mcp)) {
      if (s.name === "codepuppy" || seenMcp.has(s.name) || !nameOnlyLiveMcpIsUnambiguousGlobal(s.name, ext.store.projectReceipts))
        continue
      const entry = mcpByName.get(s.name)
      rows.push({
        key: `mcp:${s.name}`,
        type: "mcp",
        name: s.name,
        displayName: entry?.displayName ?? s.name,
        source: entry?.source,
        receipt: { id: entry?.id ?? `user:${s.name}`, name: s.name, type: "mcp", scope: "global", installedAt: "", origin: "created" },
        entry,
        mcp: s,
      })
    }
    // REQ-099/136 项目账本行(scope=project:导入/收编与合规 MCP 安装)。无 live MCP join ——
    // project MCP 只消费 main 的 D-scoped verdict;key 加 scope 后缀,AC5 同名并存不撞。
    for (const r of ext.store.projectReceipts) {
      const entry = byId(r.id)
      rows.push({
        key: `${r.type}:${r.name}:project`,
        type: r.type,
        name: r.name,
        displayName: entry?.displayName ?? r.name,
        source: entry?.source,
        version: r.version,
        receipt: r,
        entry,
      })
    }
    return rows
  })

  // REQ-103(#195,AC5)已安装按 scope 分组:全局 / 本项目;同名可并存,各自独立操作(receipt.scope 即真源;
  // project 行仅当传入项目目录后才出现)。`#1594`:分到所属那一页的「已安装」组,并吃本页搜索。
  const installedFor = (page: HubSection) => {
    const q = query().trim().toLowerCase()
    const rows = installedAll().filter(
      (row) =>
        sectionOfType(row.type) === page &&
        !packageOwnerOf().has(packageOwnerKey(row.receipt.scope, row.type, row.name)) &&
        (!q || `${row.displayName} ${row.name} ${row.entry?.description ?? ""}`.toLowerCase().includes(q)),
    )
    return {
      global: rows.filter((row) => row.receipt.scope !== "project"),
      project: rows.filter((row) => row.receipt.scope === "project"),
    }
  }

  // 有更新(REQ-019 T1:已安装 tab 角标 + 列表顶部分组;T5 接更新动作):receipt 记录的 catalog
  // 快照版本落后于当前 catalog,且条目仍在目录中。created/imported 无版本概念,不参与。
  // REQ-105(#197):归档连接器(上游不再维护)禁自动更新 —— 不进角标/更新组;处置只剩
  // 禁用/卸载(advisory 分组如实呈现,不静默删除)。
  const updatable = createMemo(() =>
    ext.store.receipts.filter(
      // REQ-032:条目级更新判定(receipt.version vs entry.version;X7:非 catalog 来源不参与角标)
      // #307/REQ-136:updatable 只扫 global receipts;project 行没有 name-only 受管更新入口。
      (r) =>
        r.scope !== "project" &&
        r.origin !== "imported" &&
        r.origin !== "created" &&
        !officeAdvisoryFor({ id: r.id, name: r.name }) &&
        !retiredCommunityOfficeFor({ id: r.id, name: r.name }) &&
        !!r.version &&
        !!byId(r.id) &&
        versionLess(r.version, entryVersion(byId(r.id))),
    ),
  )

  // B11:收编进全局 pushToast(一处定义,各处复用)—— toast 只报成功,失败走行内。
  const flash = (msg: string, kind: "info" | "success" | "error" = "info") => pushToast({ kind, title: msg })
  const comingSoon = () => flash(t("codepuppy.ext.comingSoon"))

  // ── `#733`(REQ-130):`needs_auth` 的用户可见补救入口 ───────────────────────────────────
  //
  // 引擎的 MCP 状态是**五臂**判别联合,而此前 renderer 只认 connected / disabled ——
  // `needs_auth` 被折成「未连接」,用户看到一行灰字、**没有任何可点的东西**。
  // 这里补的不是文案,是一个动作:调引擎现成的 `POST /mcp/:name/auth/authenticate`
  //(开系统浏览器 + 等本地回调,一步到位)。授权流的每一步都在引擎侧,renderer 不实现其中任何一步。
  //
  // 出口**只有这一个定义**,两个呈现点(已安装行 / 云连接器卡)共用它 —— 逐点各写一份的
  // 形态在本文件里已经栽过三次(`#765` 的 warning 呈现是同一个故事):枚举对新呈现点默认放行,
  // 而这里"放行"的具体后果是用户在那个入口下依然点不动。
  const [authBusy, setAuthBusy] = createSignal<string | null>(null)
  const McpNeedsAuthAction = (cp: { name: string }) => (
    <button
      class="codepuppy-ext-updbtn"
      data-mcp-authorize={cp.name}
      disabled={authBusy() === cp.name}
      onClick={(ev) => {
        ev.stopPropagation()
        if (authBusy()) return
        setAuthBusy(cp.name)
        void ext
          .authenticateMcp(cp.name)
          // 成败都如实说:`authenticateMcp` 已经在数据层复查过重读回来的状态,
          // 「HTTP 调通了」不算成功。
          .then((r) => flash(r.ok ? t("codepuppy.ext.mcpAuthDone") : t("codepuppy.ext.mcpAuthFailed"), r.ok ? "success" : "error"))
          .finally(() => setAuthBusy(null))
      }}
    >
      {authBusy() === cp.name ? t("codepuppy.ext.mcpAuthorizing") : t("codepuppy.ext.mcpAuthorize")}
    </button>
  )

  // REQ-019 T5:更新执行状态(busy = receipt id;失败行内呈现,不裸 toast)。
  const [updBusy, setUpdBusy] = createSignal<string | null>(null)
  const [updErr, setUpdErr] = createSignal<Record<string, string>>({})
  // #348(review Major 2):更新路径单飞 + 模态互斥 —— 任何进行中的更新/确认框/授权框在场时,
  // 单行更新与「全部更新」一律 no-op;批量循环遇到任何弹框(authorize / MCP 确认)立即停止。
  // 否则并发 setAuthz 互相覆盖 diff、单值 updBusy 被先完成者错误清空、双模态同屏。
  const [updFlight, setUpdFlight] = createSignal(false)
  const updateBlocked = () => updFlight() || !!confirming() || !!authz() || confirmBusy() || authzBusy()
  const runUpdateOne = async (r: InstallReceipt): Promise<"authz" | "mcp-confirm" | undefined> => {
    const target = byId(r.id)
    if (!target) return
    setUpdErr((prev) => ({ ...prev, [r.id]: "" }))
    // MCP:persistMcp 为覆盖写,静默重装会丢 {file:} 密钥引用 → 走确认框重装(密钥可重填)。
    if (target.type === "mcp") {
      openInstallConfirmation(target)
      return "mcp-confirm"
    }
    setUpdBusy(r.id)
    try {
      const res = await ext.updateEntry(target)
      // `#765`:具名 warning 不在这里呈现 —— `extIpc` 在 IPC 包装层已经呈现过。
      if (res.ok) flash(t("codepuppy.ext.updated"), "success")
      else if (isAuthzRequired(res)) {
        // #348:扩权 → 授权框(mode=update,场景化文案);调用方据返回值中止批量循环。
        setAuthz({ entry: target, mode: "update", host: "standalone", diffs: res.authorization })
        return "authz"
      } else setUpdErr((prev) => ({ ...prev, [r.id]: extensionError(res.reason, "codepuppy.ext.error.update") }))
    } finally {
      setUpdBusy(null)
    }
  }
  const runUpdate = async (r: InstallReceipt) => {
    if (updateBlocked()) return
    setUpdFlight(true)
    try {
      await runUpdateOne(r)
    } finally {
      setUpdFlight(false)
    }
  }
  /** #348:授权确认后的更新重驱(与 runUpdate 同反馈面;再次 authorize 返回最新 diff 原地刷新)。
   *  由 confirmAuthz 持 authzBusy 调用,天然被 updateBlocked 与其它入口互斥。 */
  const runUpdateRedrive = async (target: CatalogEntry, authorization: AuthorizationConfirmationWire): Promise<CapabilityDiffWire[] | null> => {
    setUpdBusy(target.id)
    try {
      const res = await ext.updateEntry(target, authorization)
      if (res.ok) {
        // `#765`:同 runUpdateOne —— warning 归 `extIpc`,这里只报「已更新」。
        flash(t("codepuppy.ext.updated"), "success")
        return null
      }
      if (isAuthzRequired(res)) return res.authorization
      setUpdErr((prev) => ({ ...prev, [target.id]: extensionError(res.reason, "codepuppy.ext.error.update") }))
      return null
    } finally {
      setUpdBusy(null)
    }
  }
  const runUpdateAll = async () => {
    // #348(Codex 裁决 D2 + review Major 2):遇任何弹框(authorize / MCP 确认)必须停 ——
    // 不能一边开着弹框一边继续更新其它条目;整个批量持 updFlight 单飞。
    // `#1594`:「全部更新」挂在每页「已安装」组上,只更新这一页的条目(与它显不显示同一判据)。
    if (updateBlocked()) return
    setUpdFlight(true)
    try {
      for (const r of updatable().filter((r) => sectionOfType(r.type) === section()))
        if ((await runUpdateOne(r)) !== undefined) break
      // #2000:「检查更新」查出有新版的包同样在这里更新 —— 两个按钮读同一份结果。
      for (const pack of pageUpgradablePackages()) await runUpgradePackage(pack.packageId)
    } finally {
      setUpdFlight(false)
    }
  }

  const addMcpEntry = async (
    e: CatalogEntry,
    secrets?: Record<string, string>,
    skipCheck?: boolean, // onAdd 已做「检查中」阶段时跳过重复 which
    authorization?: AuthorizationConfirmationWire,
    scope: CatalogInstallScopeChoice = DEFAULT_CATALOG_INSTALL_SCOPE,
    selectedProjectDir?: string,
  ): Promise<ActionResult> => {
    if (!skipCheck) {
      const rc = await ext.checkRuntime(e)
      if (!rc.ok) return { ok: false, reason: "reason" in rc ? rc.reason : t("codepuppy.ext.runtimeMissing", { tool: rc.missing }) }
    }
    return ext.addMcp(e, undefined, secrets, authorization, scope, selectedProjectDir)
  }

  // Bundle = codepuppy-defined manifest: fan out to install each referenced entry by its own type
  // (ADR-014 §2). Required items count toward failure; optional ones don't.
  const installBundle = async (e: CatalogEntry, authorization?: AuthorizationConfirmationWire): Promise<ActionResult> => {
    // REQ-100 #311:bundle = 一次 main-owned 原子事务(required 全提交或全回滚),renderer 只发一次
    // 请求。归档连接器/不支持子项的跳过决策由 main planner 落 skipped(带审计);此处只呈现结果。
    // #348:一次展示、一次授权、一次 commit —— authorize 失败原样上抛给 onAdd 统一拦截。
    // `#810`:同 `runPackageAction` —— 经数据层出站,引擎重扫在那一层接一次。
    // 套件成员里有 skill / agent / plugin 时,不重扫 = 装完在下一条消息里仍然不存在。
    const r = await ext.installCatalogIntent({ catalogId: e.id, ...(authorization ? { authorization } : {}) })
    if (!r.ok) return r
    const okCount = r.installed?.length ?? 0
    const skippedCount = r.skipped?.length ?? 0
    if (skippedCount > 0) setErrFor(e.id, t("codepuppy.ext.bundlePartialFail", { ok: okCount, fail: skippedCount }))
    // `#810`:重扫没成功就**不许**说「已添加」——同一句成功行改说「要重载」。
    else if (r.reloadPending) flash(t("codepuppy.ext.metaItems", { count: okCount }) + " · " + t("codepuppy.ext.addedPendingReload"), "success")
    else flash(t("codepuppy.ext.metaItems", { count: okCount }) + " · " + t("codepuppy.ext.added"), "success")
    // 具名 warning 原样带出去(数据保真);**呈现**已由 `extIpc` 在上面那次调用里做完(`#765`)。
    return { ok: true, ...(r.reloadPending ? { reason: "reload-pending" } : {}), ...(r.warning ? { warning: r.warning } : {}) }
  }

  // T7(B11)+T9:失败一律行内(卡片错误行 / 详情页同款),toast 只报成功;安装阶段粗状态机
  // (MCP:检查中→安装中;其余:安装中)反映在按钮文案上。
  // #348:返回值 = stage="authorize" 时的逐 item diff(调用方开授权框;null = 已按 B11 反馈完毕)。
  // authorization = 授权确认后的重驱决定,原样进 install intent(引擎整集覆盖判定)。
  const onAdd = async (
    e: CatalogEntry,
    secrets?: Record<string, string>,
    authorization?: AuthorizationConfirmationWire,
    scope: CatalogInstallScopeChoice = DEFAULT_CATALOG_INSTALL_SCOPE,
    selectedProjectDir?: string,
  ): Promise<CapabilityDiffWire[] | null> => {
    setBusy(e.id)
    setErrFor(e.id, null)
    // authorize 拦截:diff 上抛给授权框;其余失败保持行内(B11)。
    const failOr = (res: ActionResult): CapabilityDiffWire[] | null => {
      if (isAuthzRequired(res)) return res.authorization
      setErrFor(e.id, extensionError(res.reason, "codepuppy.ext.error.install"))
      return null
    }
    // #395:第三方 fresh 安装默认关 —— 成功文案如实说「已安装但未启用」,不暗示立即可用
    // (分类与 main 落账同一 shared 真源;已装条目的重装/更新不改既有状态,不换文案)。
    // #397:有效 curation 的声明进同一分类器(default-enabled 核心 = 装完即用;session-grant/过期 = 关)。
    const willBeDisabled =
      !ext.isInstalled(e) &&
      initialDesiredState({
        origin: "catalog",
        source: e.source,
        kind: e.type,
        ...curationActivationFacts(statusOf(e.id), nowIso()),
      }) === "disabled"
    const addedFlash = (fallbackKey: "codepuppy.ext.added" | "codepuppy.ext.addedLive" | "codepuppy.ext.pluginRestart") =>
      flash(willBeDisabled ? t("codepuppy.ext.addedDisabled") : t(fallbackKey), "success")
    try {
      if (scope === "project" && e.type !== "mcp")
        return failOr({ ok: false, reason: "project-scope-mcp-only" })
      // `#765`:这里**不再**有 warning 呈现。`#698` 把它收成本函数的单点出口,但那只覆盖一个
      // 函数 —— 详情页装 package 走确认屏,压根不经过这里。现在呈现在 `extIpc`(IPC 包装层),
      // 对**任何**返回具名 warning 的调用默认生效,不必逐入口登记。
      if (e.type === "mcp") {
        setStageFor(e.id, "checking")
        const rc = await ext.checkRuntime(e)
        if (!rc.ok) {
          setErrFor(e.id, "reason" in rc ? t("codepuppy.ext.officeRuntimeMissing") : t("codepuppy.ext.runtimeMissing", { tool: rc.missing }))
          return null
        }
        setStageFor(e.id, "installing")
        const res = await addMcpEntry(e, secrets, true, authorization, scope, selectedProjectDir)
        if (!res.ok) {
          // hook 返回稳定 reason code,文案在这一层映射(hook 不持有 i18n)。
          if (res.reason === "connect-failed") {
            setErrFor(e.id, t("codepuppy.ext.mcpConnectFailed"))
            return null
          }
          if (res.reason?.startsWith("project-scope-")) {
            setErrFor(
              e.id,
              t(
                res.reason === "project-scope-missing-current-project" ||
                  res.reason === "project-scope-current-project-changed"
                  ? "codepuppy.ext.installScopeProjectLost"
                  : "codepuppy.ext.installScopeProjectUnavailable",
              ),
            )
            return null
          }
          return failOr(res)
        }
        if (res.projectMcpState) {
          const state = projectMcpStatusView(res.projectMcpState)
          flash(t(state.textKey), state.connected ? "success" : "info")
          return null
        }
        // #395(Codex r8 M4):第三方 MCP 默认关 —— 装成功但未激活连接,如实提示「已装未启用」。
        if (res.reason === "installed-disabled") flash(t("codepuppy.ext.installedDisabled"))
        // #696:main 侧引擎重载有上界(5s/5s/10s),超时落 reload-pending —— 如实说"要重启",
        // 不要报"已添加"。skill/agent 分支早有这条映射,catalog MCP 此前走不到该状态。
        else if (res.reason === "reload-pending") flash(t("codepuppy.ext.addedPendingReload"))
        else if (res.reason === "slow") flash(t("codepuppy.ext.installSlow"))
        else addedFlash("codepuppy.ext.added")
      } else if (e.type === "skill") {
        setStageFor(e.id, "installing")
        const res = await ext.installSkill(e, authorization)
        if (!res.ok) return failOr(res)
        // REQ-234 `#1529`:重载交给 ext 调度器(等会话空闲),「可以使用」只在该行显示可用之后才成立 —— 这里只说已添加。
        if (res.reason === "reload-pending") flash(t("codepuppy.ext.addedPendingReload"))
        else addedFlash("codepuppy.ext.added")
      } else if (e.type === "agent") {
        setStageFor(e.id, "installing")
        const res = await ext.installAgentEntry(e, authorization)
        if (!res.ok) return failOr(res)
        if (res.reason === "reload-pending") flash(t("codepuppy.ext.addedPendingReload"))
        else addedFlash("codepuppy.ext.added")
      } else if (e.type === "plugin") {
        setStageFor(e.id, "installing")
        const res = await ext.installPlugin(e, authorization)
        if (!res.ok) return failOr(res)
        addedFlash("codepuppy.ext.pluginRestart")
      } else if (e.type === "bundle") {
        setStageFor(e.id, "installing")
        const res = await installBundle(e, authorization)
        if (!res.ok) return failOr(res)
      } else if (e.type === "cloud") {
        // REQ-020 T4:「启用」= receipts-only(账本可用列表);门控在按钮层(!cloudReady 禁用)。
        setStageFor(e.id, "installing")
        const res = await ext.enableCloud(e, authorization)
        if (!res.ok) return failOr(res)
        flash(t("codepuppy.ext.cloudEnabled"), "success")
      }
      return null
    } finally {
      setBusy(null)
      setStageFor(e.id, null)
    }
  }

  // #348:授权框动作与包确认屏(closeAuthz / cancelAuthz / confirmAuthz / closePackageAuthz / confirmPackageAuthz)在 install-confirm.tsx。
  /** skill 直装(无确认框)路径:authorize → 独立授权框。 */
  const addDirect = async (e: CatalogEntry) => {
    const diffs = await onAdd(e)
    if (diffs) setAuthz({ entry: e, mode: "install", host: "standalone", diffs })
  }
  const addManagedEntry = async (entry: CatalogEntry) => {
    if (busy() === entry.id) return
    setBusy(entry.id)
    setErrFor(entry.id, null)
    setStageFor(entry.id, "installing")
    try {
      const result = await installCatalogPackage(entry.id)
      if (!result) return
      if (!result.ok) { setErrFor(entry.id, "message" in result && typeof result.message === "string" ? result.message : extensionError(result.reason, "codepuppy.ext.error.installPackage")); return }
      await refetchPackages()
      flash(t("codepuppy.ext.packageAddedName", { name: entry.displayName }), "success")
      // #2000 UX-02:目录条目的「+」与扩展包同一条分步流程 —— 缺密钥或要授权就当场打开对话框。
      void openHubStage(entry.id, "", entry.displayName, "any", true)
    } catch {
      setErrFor(entry.id, t("codepuppy.ext.error.installUnknown"))
    } finally {
      setBusy(null)
      setStageFor(entry.id, null)
    }
  }
  // New connector/bundle installs use the same managed entry as source search.
  const stageInstall = (e: CatalogEntry) => {
    if (retiredCommunityOfficeFor({ id: e.id, name: e.name })) {
      setErrFor(e.id, t("codepuppy.ext.retiredCommunityNoInstallHint"))
      return
    }
    if (e.type === "mcp" || e.type === "bundle") return void addManagedEntry(e)
    if (e.type === "skill") return void addDirect(e)
    // plugin(引擎进程内运行)/ agent(带权限档)/ cloud(数据出境,上行明细在详情页)=
    // 详情页先行档:先看清楚再启用。
    if (e.type === "plugin" || e.type === "agent" || e.type === "cloud") return openEntryDetail(e)
    openInstallConfirmation(e)
  }
  // Install action coming FROM the detail page: plugin now goes to its risk confirm dialog
  // (the user has just seen the hooks/risk sections); skill stays direct; the rest confirm.
  const stageInstallFromDetail = (e: CatalogEntry) => {
    if (retiredCommunityOfficeFor({ id: e.id, name: e.name })) {
      setErrFor(e.id, t("codepuppy.ext.retiredCommunityNoInstallHint"))
      return
    }
    // Existing executable-plugin policy remains here; connector/bundle content is managed by main.
    if (e.type === "mcp" || e.type === "bundle") return void addManagedEntry(e)
    if (e.type === "skill" || e.type === "agent" || e.type === "cloud") return void addDirect(e)
    openInstallConfirmation(e)
  }

  const onUninstall = async (receipt: InstallReceipt) => {
    const rowKey = `${receipt.type}:${receipt.name}`
    setRowRefusal((prev) => {
      const next = { ...prev }
      delete next[rowKey]
      return next
    })
    const res = await ext.uninstall(receipt)
    // `#784` 第 8 跳:这一条属于某个扩展包 ⇒ main 的 `directUninstallVerdict` 会在**删任何实物
    // 之前**响亮拒绝。那条拒绝的原文是给开发者看的英文(`… is owned by bundle:… — uninstall the
    // package instead`),用户读不了也做不出动作,所以行上说人话并给出**正确的下一步**。
    // 判据是「main 拒了 **且** 这一条在某个包图里」——**不解析 reason 的文字**,
    // 那样一改措辞这条分支就静默失效了。
    const owner = packageOwnerOf().get(packageOwnerKey(receipt.scope, receipt.type, receipt.name))
    if (!res.ok && owner) {
      setRowRefusal((prev) => ({ ...prev, [rowKey]: owner.packageId }))
      flash(t("codepuppy.ext.componentOwnedByPackage", { pack: owner.label }), "error")
      return
    }
    flash(
      res.ok
        ? res.reason === "reload-pending"
          ? t("codepuppy.ext.statePendingReload")
          : t("codepuppy.ext.removed")
        : extensionError(res.reason, "codepuppy.ext.error.remove"),
      res.ok ? (res.reason === "reload-pending" ? "info" : "success") : "error",
    )
    if (res.ok) await refetchPackages()
    // `#706` 的「它还属于某个扩展包 —— 只移除了你的独立安装,文件保留」正是走这条 warning;
    // `#765` 之后它由 `extIpc` 在 uninstallV2 返回时呈现,这里不再重复(重复会出两条同样的 toast)。
  }

  // ── reusable pieces ─────────────────────────────────────────────────────────────────────────
  // 分组(冻结稿 `.grp-h`):与侧栏「项目」同一种安静小标题 —— 箭头 + 名称 + 数量,点标题收起 / 展开(本次打开期间记住)。
  const [closedGroups, setClosedGroups] = createSignal<Record<string, boolean>>({})
  const Group = (cp: { id: string; label: string; count?: number; aside?: JSX.Element; actionLabel?: string; onAction?: () => void; children: JSX.Element }) => {
    // 「已移除」平时收起(活稿 #hub-native-skills),其余组默认展开。
    const open = () => !(closedGroups()[cp.id] ?? cp.id === "native-removed")
    return (
      <section class="codepuppy-ext-grp" data-group-id={cp.id} data-open={open() ? "" : undefined}>
        <div class="codepuppy-ext-grp-h">
          <button
            class="codepuppy-ext-grp-toggle"
            aria-expanded={open()}
            onClick={() => setClosedGroups((current) => ({ ...current, [cp.id]: open() }))}
          >
            <HubIc name={open() ? "down" : "right"} size={12} />
            {cp.label}
            <Show when={cp.count !== undefined}>
              <span class="codepuppy-ext-grp-n">{cp.count}</span>
            </Show>
          </button>
          {cp.aside}
          <Show when={cp.actionLabel && cp.onAction}>
            <button class="codepuppy-ext-link" onClick={() => cp.onAction!()}>
              {cp.actionLabel}
            </button>
          </Show>
        </div>
        <Show when={open()}>{cp.children}</Show>
      </section>
    )
  }

  // `#1594` 列表行(批准稿 `#hub-connectors`):图标 + 名称 + 一行描述 + 一个动作,双列排布。来源、版本、
  // 兼容、运行位置都只在详情页;点行进详情页。行上的动作仍走既有的分流(stageInstall)。
  const EntryRow = (cp: { e: CatalogEntry; dim?: boolean }) => {
    const e = cp.e
    const ic = iconFor(e)
    const isBusy = () => busy() === e.id
    // #397/REQ-135:archived 与 retired 都不可新装,文案各自说;已分级的动作是主按钮,未分级是次按钮(装上默认关闭)。
    const cst = createMemo(() => statusOf(e.id))
    const archivedNow = () => isArchived(cst())
    const retiredNow = () => retiredCommunityOfficeFor({ id: e.id, name: e.name }) !== undefined
    const installingNow = () => stage()[e.id] === "checking" || stage()[e.id] === "installing" || isBusy()
    return (
      <div
        class="codepuppy-ext-kit codepuppy-ext-card"
        data-clickable=""
        data-entry={e.id}
        data-dim={cp.dim ? "" : undefined}
        data-busy={installingNow() ? "" : undefined}
        onClick={() => openEntryDetail(e)}
      >
        <span class="codepuppy-ext-kit-ic"><KitIc id={e.id} glyph={ic.glyph} /></span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b title={e.name}>{e.displayName}</b>
          </div>
          <div class="codepuppy-ext-kit-desc">{catalogDescription(e)}</div>
        </div>
        <Act>
        <Show when={!installingNow()} fallback={<InstallingPill text={stage()[e.id] === "checking" ? t("codepuppy.ext.stageChecking") : "正在安装"} />}>
        <Show
          when={!archivedNow() && !retiredNow()}
          fallback={
            <button
              class="codepuppy-ext-add"
              disabled
              title={t(retiredNow() ? "codepuppy.ext.retiredCommunityNoInstallHint" : "codepuppy.ext.archivedNoInstallHint")}
              onClick={(ev) => ev.stopPropagation()}
            >
              {t(retiredNow() ? "codepuppy.ext.retiredCommunityNoInstall" : "codepuppy.ext.archivedNoInstall")}
            </button>
          }
        >
          {/* 目录条目与扩展包一样:「+」就是安装(BR-06),名称写进 aria-label。 */}
          <button
            class="codepuppy-ext-add"
            data-iact=""
            aria-label={e.type === "cloud" ? `${t("codepuppy.ext.enableCloud")} ${e.displayName}` : t("codepuppy.ext.packageInstallName", { name: e.displayName })}
            disabled={isBusy()}
            onClick={(ev) => {
              ev.stopPropagation()
              stageInstall(e)
            }}
          >
            <HubIc name="plus" />
          </button>
        </Show>
        </Show>
        </Act>
      </div>
    )
  }

  // #2000:连接器页上已装的目录条目原位显示它的已安装卡(见 placedPack / placedRow);其余是目录卡。
  const Grid = (cp: { items: CatalogEntry[]; group: string }) => (
    <div class="codepuppy-ext-grid" data-group={cp.group}>
      <For each={cp.items}>
        {(e) => (
          <Show when={placedPack(e.id)} keyed fallback={<Show when={placedRow(e.id)} keyed fallback={<EntryRow e={e} />}>{(row) => <InstalledRow row={row} />}</Show>}>
            {(pack) => <InstalledPackageRow pack={pack} />}
          </Show>
        )}
      </For>
    </div>
  )

  // The package content is installed directly; account actions stay on its management page.
  const PackageRow = (cp: { view: CatalogPackageViewV1; dim?: boolean }) => {
    const view = () => currentPackageView(cp.view)
    const installed = () => ext.isInstalled(view())
    const needsSetup = () => view().action.kind === "resolve-prerequisite"
    const installingNow = () => busy() === view().catalogId
    return (
      <div
        class="codepuppy-ext-kit"
        data-clickable=""
        data-package-card={view().catalogId}
        data-prerequisite={view().prerequisites.status}
        data-dim={cp.dim ? "" : undefined}
        data-busy={installingNow() ? "" : undefined}
        onClick={() => openPackageDetail(view())}
      >
        {/* `#1287`:发布者签名的 logo;缺就是首字母(底色一律是中性的 --a-monogram-bg,冻结稿 `#hub-connectors`)。 */}
        <span class="codepuppy-ext-kit-ic">
          <Show when={lineIconFor(view().catalogId)} fallback={<PackageLogo fallback={packageCopy(view().presentation).displayName} />}>
            {(name) => <HubIc name={name()} size={18} />}
          </Show>
        </span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b>{packageCopy(view().presentation).displayName}</b>
            <Show when={view().verdict === "update-required"}><small>{t("codepuppy.ext.packageVerdictUpdateRequired")}</small></Show>
          </div>
          {/* #2000(样张 #hub-stage-install):卡上只说它是做什么的;前提、发布者与分类 · 许可在详情页。 */}
          <div class="codepuppy-ext-kit-desc" data-package-need={needsSetup() ? "" : undefined}>
            {packageCopy(view().presentation).description}
          </div>
        </div>
        <Act>
        <Show when={!installingNow()} fallback={<InstallingPill text="正在安装" />}>
        <button
          class="codepuppy-ext-add"
          data-iact=""
          aria-label={view().verdict === "update-required" ? t("codepuppy.ext.packageVerdictUpdateRequired") : t("codepuppy.ext.packageInstallName", { name: packageCopy(view().presentation).displayName })}
          disabled={installed() || !view().action.enabled || busy() === view().catalogId}
          onClick={(event) => {
            event.stopPropagation()
            void runPackageAction(view())
          }}
        >
          <Show when={view().action.kind === "update-codepuppy"} fallback={<HubIc name="plus" />}>{t("codepuppy.ext.packageActionUpdateCodePuppy")}</Show>
        </button>
        </Show>
        </Act>
      </div>
    )
  }

  // 自己在对话里建的助手(没有安装记录)。来源说明只在详情页(批准稿 `#hub-agents`)。
  const AgentRow = (cp: { a: HubAgent }) => {
    const a = cp.a
    const ic = iconForRow(undefined, "agent", a.name)
    return (
      <div class="codepuppy-ext-kit" data-clickable="" data-own-agent={a.name} onClick={() => openAgentDetail(a)}>
        <span class="codepuppy-ext-kit-ic">{ic.glyph}</span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b title={a.name}>{a.name}</b>
            <Src text="本机全局" kind="global" />
          </div>
          <div class="codepuppy-ext-kit-desc">{a.description ?? t("codepuppy.ext.agentNoDesc")}</div>
        </div>
        <Act>
          <MoreMenu id={`agent:${a.name}`} label={`本机全局 ${a.name} ${t("codepuppy.ext.more")}`} items={[{ key: "settings", label: "查看详情", onSelect: () => openAgentDetail(a) }]} />
        </Act>
      </div>
    )
  }

  // 出厂内置技能的显示名:应用自己起的名字用中文,id 只留在悬停提示与技术详情里。
  const FACTORY_NAME_KEYS = {
    "plugin-helper": "codepuppy.ext.pluginHelperName",
    "agent-creator": "codepuppy.ext.factoryName.agent-creator",
    "customize-codepuppy": "codepuppy.ext.factoryName.customize-codepuppy",
    "integrate-project": "codepuppy.ext.factoryName.integrate-project",
    "codepuppy-workspace": "codepuppy.ext.factoryName.codepuppy-workspace",
    "cloud-capabilities": "codepuppy.ext.factoryName.cloud-capabilities",
    "office-docs": "codepuppy.ext.factoryName.office-docs",
    "codepuppy-diagnostics": "codepuppy.ext.factoryName.codepuppy-diagnostics",
    "skill-creator": "codepuppy.ext.factoryName.skill-creator",
  } as const
  const factoryDisplayName = (id: string) => (id in FACTORY_NAME_KEYS ? t(FACTORY_NAME_KEYS[id as keyof typeof FACTORY_NAME_KEYS]) : id)
  // 出厂内置技能(skill-creator 等):技能页「系统」分段。有目录条目的可进详情页。
  const FactorySkillRow = (cp: { name: string }) => {
    const entry = () => installableEntries().find((e) => e.type === "skill" && e.name === cp.name)
    const ic = iconForRow(entry(), "skill", cp.name)
    return (
      <div
        class="codepuppy-ext-kit"
        data-clickable={entry() ? "" : undefined}
        data-factory-skill={cp.name}
        onClick={() => entry() && openEntryDetail(entry()!)}
      >
        <span class="codepuppy-ext-kit-ic"><KitIc id={cp.name === "plugin-helper" ? cp.name : entry()?.id} glyph={ic.glyph} /></span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b title={cp.name}>{entry()?.displayName ?? factoryDisplayName(cp.name)}</b>
            <Src text="系统内置" kind="builtin" />
          </div>
          <div class="codepuppy-ext-kit-desc">{entry() ? catalogDescription(entry()!) : t(cp.name === "plugin-helper" ? "codepuppy.ext.pluginHelperDescription" : "codepuppy.ext.factoryBuiltin")}</div>
        </div>
        <Act>
          <Show when={entry()}>
            {(e) => <MoreMenu id={`factory:${cp.name}`} items={[{ key: "settings", label: "查看详情", onSelect: () => openEntryDetail(e()) }]} />}
          </Show>
        </Act>
      </div>
    )
  }

  const EmptyState = (cp: { title: string; sub?: string; action?: JSX.Element }) => (
    <div class="codepuppy-ext-empty-state">
      <span class="codepuppy-ext-empty-ic">
        <svg class="codepuppy-ic" viewBox="0 0 24 24" fill="none" aria-hidden="true" style={{ width: "24px", height: "24px" }}>
          <rect x="3" y="7" width="18" height="13" rx="2" stroke="currentColor" stroke-width="1.6" />
          <path d="M8 7V5a4 4 0 0 1 8 0v2" stroke="currentColor" stroke-width="1.6" />
        </svg>
      </span>
      <b>{cp.title}</b>
      <Show when={cp.sub}>
        <p>{cp.sub}</p>
      </Show>
      {cp.action}
    </div>
  )

  // ── REQ-128 Phase 3 `#784`:已装扩展包 ─────────────────────────────────────────────────────
  //
  // The graph owns each installed row and all component state actions.
  const orderedPackages = createMemo(() => {
    const s = installedPackages()
    if (!s || !s.ok) return []
    const q = query().trim().toLowerCase()
    const top = highlightPackage()
    // 刚装完的排最前(裁决 B 之下,不这么做用户按完确认「什么都看不到」)。
    return s.packages
      .filter((pack) => (section() === "packages" || packageSections(pack).includes(section())) && (!q || packLabel(pack).toLowerCase().includes(q)))
      .sort((a, b) => (a.packageId === top ? -1 : b.packageId === top ? 1 : packLabel(a) < packLabel(b) ? -1 : 1))
  })
  // 扩展包频道:全局的一组、当前项目的一组;别的项目的包不出现。
  const globalPackages = () => orderedPackages().filter((pack) => !pack.effect)
  const projectPackages = () => orderedPackages().filter((pack) => !!pack.effect && pack.effect.projectPath === projectDir())
  /** 页内搜索里成整张包卡的:扩展包频道全部;连接器频道只含一个连接器的;技能 / 助手频道一张都没有(它们列条目)。 */
  const searchPackageRows = () =>
    section() === "packages" ? orderedPackages() : section() === "connectors" ? orderedPackages().filter((pack) => !isMultiComponentPackage(pack)) : []
  const localSearchPackages = createMemo(() => {
    const state = installedPackages()
    return state?.ok ? state.packages.filter(pack =>
      (pack.source?.kind === "local-folder" || pack.source?.kind === "created" || pack.source?.kind === "git") &&
      matchesAgent({ name: packLabel(pack), description: pack.components.map(component => component.name).join(" ") }),
    ) : []
  })
  const packageMenu = (pack: InstalledPackageV1): MoreMenuItem[] => [
    {
      key: "package-state",
      label: t("codepuppy.ext.turnOn"),
      checked: pack.desiredState === "enabled",
      disabled: packBusy(pack.packageId),
      onSelect: () => void runPackageToggle(pack),
    },
    {
      key: "check-update",
      label: t("codepuppy.ext.checkUpdates"),
      disabled: checkingUpdates() || packBusy(pack.packageId),
      onSelect: () => void runCheckUpdates(pack.packageId),
    },
    {
      key: "manage",
      label: t("codepuppy.ext.packageManage"),
      onSelect: () => {
        setDetail(null)
        managePackage(pack)
      },
    },
    {
      key: "remove-package",
      label: t("codepuppy.ext.remove"),
      danger: true,
      disabled: packBusy(pack.packageId),
      onSelect: () => void runRemovePackage(pack.packageId),
    },
  ]
  const runPackageToggle = async (pack: InstalledPackageV1) => {
    if (packBusy(pack.packageId)) return
    markPackBusy(pack.packageId, true)
    setPackErr((current) => ({ ...current, [pack.packageId]: "" }))
    try {
      const result = await ext.setPackageState({
        packageId: pack.packageId,
        state: pack.desiredState === "enabled" ? "disabled" : "enabled",
      })
      if (!result.ok)
        setPackErr((current) => ({
          ...current,
          [pack.packageId]: "message" in result && typeof result.message === "string" ? result.message : extensionError(result.reason, "codepuppy.ext.error.installPackage"),
        }))
      await refetchPackages()
    } finally {
      markPackBusy(pack.packageId, false)
    }
  }
  const InstalledPackageRow = (cp: { pack: InstalledPackageV1 }) => {
    const pack = () => cp.pack
    const presentation = () => installedPackagePresentation(pack())
    const view = () => catalog().packages?.find((entry) => entry.catalogId === pack().packageId)
    const rootHub = () =>
      hubStateView(
        hubRowFor(
          ext.store.hubRows,
          pack().components.find((component) => component.name === pack().rootComponentName)?.componentId ?? "",
          "global",
        ),
      )
    // 冻结稿 `#hub-connectors`:状态是名称旁的一个词(只读投影),说明行写这个包是干什么的。
    // Design v3.4 R-l: enabled packages also show each language server's latest runtime state on the same line.
    const languageServers = () => pack().desiredState === "enabled" ? presentation().languageServers : []
    const notRunning = () => [
      ...presentation().notRunning.map((item) => `${item.sourceName} · ${t(item.reasonKey)}`),
      ...languageServers().map((item) => `${item.sourceName} · ${t(item.reasonKey, { detail: item.detail })}`),
    ].join("；")
    // 冻结稿 `#hub-row-menu`:待授权 / 待配置时,菜单第一项就是那个动作 —— 与名称旁的状态词同一个投影(#2000)。
    const accountItem = (): MoreMenuItem[] => {
      const item = projection()
      const problem = item ? extensionStatusWord(item)?.problem : undefined
      if (problem?.action.kind === "authorize")
        return [{ key: "login", label: problem.action.label, separatorAfter: true, onSelect: () => void openHubStage(pack().packageId, packScope(), packLabel(pack()), "prompt_oauth", false) }]
      if (problem?.action.kind === "configure")
        return [{ key: "token", label: problem.action.label, separatorAfter: true, onSelect: () => void openHubStage(pack().packageId, packScope(), packLabel(pack()), "prompt_api_key", false) }]
      return []
    }
    // 说明行只有一行;非目录来源(本地文件夹、我的插件、市场)把来源接在后面,同名的包才分得清。
    const withSource = (text: string) =>
      pack().source && presentation().sourceKey !== pluginSourceLabelKey("catalog") ? `${text} · ${t(presentation().sourceKey)}` : text
    const description = () => withSource(baseDescription())
    const baseDescription = () => {
      if (presentation().notRunning.length > 0 || languageServers().length > 0) return notRunning()
      const state = rootHub()
      if (pack().components.some((component) => component.kind === "cloud") && state && state.state !== "available")
        return state.reasonKey ? `${t(state.textKey)} · ${t(state.reasonKey)}` : t(state.textKey)
      const entry = installableEntries().find((candidate) => candidate.id === pack().packageId)
      return (
        packageCopy(view()?.presentation)?.description ??
        (entry ? catalogDescription(entry) : undefined) ??
        // #2000:目录里没有时用包自己写的那句说明。
        pack().description ??
        pack()
          .components.map((component) => typeLabel(component.kind as InstallReceipt["type"]))
          .join(" · ")
      )
    }
    // #1994 §2.2-D / #2000:行状态只读 main 的唯一投影,词只取 `extension-status-word.ts` 那一张表;
    // 只有本包自己的操作在跑才转圈。没有投影 = 不写状态,不按别的来源另推一遍。
    const packScope = () => pack().effect?.projectPathHash ?? ""
    const projection = () => projectionFor(ext.store.projections, pack().packageId, packScope())
    const status = () => {
      if (checkingPackage() === pack().packageId) return { tone: "progress" as const, text: "正在检查更新", state: "checking" }
      if (packBusy(pack().packageId)) return { tone: "progress" as const, text: t("codepuppy.ext.packageApplying"), state: "applying" }
      const item = projection()
      const word = item ? extensionStatusWord(item) : undefined
      return word && !word.quiet ? { tone: rowToneOf(word), text: word.text, state: word.state } : undefined
    }
    const ic = () => iconForRow(undefined, "bundle", packLabel(pack()))
    const availableUpdate = () => {
      const check = updateChecks()[pack().packageId]
      return check?.status === "available" ? check : undefined
    }
    return (
      <Show when={runtimePlugins.rows().find(item => item.packageId === pack().packageId && item.scopeKey === (pack().effect?.projectPathHash ?? ""))} fallback={<DeclarativePackageRow />}>
        {item => <RuntimePluginRow item={item()} status={projection()} changed={refreshRuntimePlugins} manage={() => managePackage(pack())} />}
      </Show>
    )
    function DeclarativePackageRow() { return (
      <div
        class="codepuppy-ext-kit"
        data-installed-package={pack().packageId}
        data-package-origin={pack().origin ?? ""}
        data-clickable=""
        onClick={() => managePackage(pack())}
      >
        <span class="codepuppy-ext-kit-ic">
          <Show when={lineIconFor(pack().packageId)} fallback={
            <Show when={view()} fallback={ic().glyph}>
              {(entry) => <PackageLogo fallback={packLabel(pack())} />}
            </Show>
          }>
            {(name) => <HubIc name={name()} size={18} />}
          </Show>
        </span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b data-package-label={pack().packageId}>{packLabel(pack())}</b>
            <Show when={view()?.cloud}>
              <span class="codepuppy-ext-type-pill">{typeLabel("cloud")}</span>
            </Show>
            <Show when={status()}>
              {(current) => (
                <RowStatus
                  tone={current().tone}
                  text={current().text}
                  attrs={{ "data-status-word": current().state, "data-prerequisite": current().tone === "warn" ? "required-action" : undefined }}
                />
              )}
            </Show>
          </div>
          {/* #2000(样张 #hub-stage-install):已安装卡只有名称、状态词与一行说明;原因与原文在详情页与问题入口里。 */}
          <div class="codepuppy-ext-kit-desc">{description()}</div>
        </div>
        <Act>
        <Show when={availableUpdate()}>
          {(update) => (
            <button
              class="codepuppy-ext-updbtn"
              data-package-upgrade={pack().packageId}
              disabled={packBusy(pack().packageId)}
              onClick={(event) => {
                event.stopPropagation()
                void runUpgradePackage(pack().packageId)
              }}
            >
              {packBusy(pack().packageId) ? t("codepuppy.ext.adding") : t("codepuppy.ext.upgradeTo", { version: update().latest })}
            </button>
          )}
        </Show>
        {/* #2000(样张 #hub-api-key-cancelled / #hub-oauth-cancelled):待配置 / 待授权时动作就在卡上,对话框开在列表之上。 */}
        <Show when={(() => { const item = projection(); const kind = item ? extensionStatusWord(item)?.problem?.action : undefined; return kind && (kind.kind === "configure" || kind.kind === "authorize") ? kind : undefined })()}>
          {(action) => (
            <Button
              size="sm"
              variant="secondary"
              data-package-stage-action={action().kind}
              onClick={(event: MouseEvent) => {
                event.stopPropagation()
                void openHubStage(pack().packageId, packScope(), packLabel(pack()), action().kind === "configure" ? "prompt_api_key" : "prompt_oauth", false)
              }}
            >
              {action().label}
            </Button>
          )}
        </Show>
        <MoreMenu
          id={`package:${pack().packageId}`}
          label={t("codepuppy.ext.packageManageName", { name: packLabel(pack()) })}
          items={[...accountItem(), ...packageMenu(pack())]}
        />
        </Act>
      </div>
    )
    }
  }
  // D6 片 6b(活稿 #hub-native-skills / -connectors / -removed):本机文件条目一行 —— 与包同一种行、同一个「…」菜单;
  // 名称后是目录小字(无圆点状态小字,悬停看完整路径);已移除的行只有「+」重新加入。
  const NativeRow = (cp: { row: NativeSourceRowV1 }) => {
    const row = () => cp.row
    const id = () => nativeKey(row())
    return (
      <div
        class="codepuppy-ext-kit"
        data-native-source={row().file}
        data-native-kind={row().kind}
        data-native-entry={row().entry}
        data-clickable={row().removed ? undefined : ""}
        onClick={() => openNativeRow(row())}
      >
        <span class="codepuppy-ext-kit-ic">
          <Show when={row().kind !== "mcp"} fallback={<HubIc name="db" size={18} />}>
            {row().kind === "command" ? "/" : (row().entry[0] ?? "?").toUpperCase()}
          </Show>
        </span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b data-native-name="">{nativeName(row())}</b>
            {/* 0.3.7 r2:来源标签写「本机全局 / 当前项目」,不写安装目录;完整路径在悬停提示与详情页里。 */}
            <Tooltip label={row().file}>
              <span class="ui-badge src" data-provenance={row().scope} data-native-directory={row().directoryLabel}>{row().scope === "project" ? "当前项目" : "本机全局"}</span>
            </Tooltip>
            <NativeStatus row={row()} />
          </div>
          <div class="codepuppy-ext-kit-desc">{nativeDescription(row())}</div>
          <Show when={nativeErr()[id()]}>
            {(error) => <p class="codepuppy-ext-card-err" role="alert">{error()}</p>}
          </Show>
        </div>
        <Act>
        <Show
          when={row().removed}
          fallback={
            <Show
              when={row().consent === "awaiting-consent" && !row().applying}
              fallback={<MoreMenu id={`native:${id()}`} label={t("codepuppy.ext.packageManageName", { name: nativeName(row()) })} items={nativeMenu(row())} />}
            >
              <UiButton
                size="sm"
                variant="secondary"
                data-native-allow=""
                loading={allowing()}
                onClick={(event: MouseEvent) => {
                  event.stopPropagation()
                  void allowProject()
                }}
              >
                允许
              </UiButton>
            </Show>
          }
        >
          <Tooltip label={t("codepuppy.ext.nativeRejoin")}>
            <button
              class="codepuppy-ext-add"
              data-iact=""
              data-native-rejoin=""
              aria-label={t("codepuppy.ext.nativeRejoinName", { name: nativeName(row()) })}
              disabled={nativeBusy()[id()]}
              onClick={(event) => {
                event.stopPropagation()
                void runNative(row(), "rejoin")
              }}
            >
              <HubIc name="plus" />
            </button>
          </Tooltip>
        </Show>
        </Act>
      </div>
    )
  }
  /** 收起的「已移除 N」组:排在「本项目」之后、目录类别之前;没有移除项时整组不出现。 */
  const NativeRemovedGroup = () => (
    <Show when={nativeRemoved().length > 0}>
      <Group id="native-removed" label={t("codepuppy.ext.nativeRemovedGroup")} count={nativeRemoved().length}>
        <div class="codepuppy-ext-grid" data-group="native-removed">
          <For each={nativeRemoved()}>{(row) => <NativeRow row={row} />}</For>
        </div>
      </Group>
    </Show>
  )
  // 整包移除的结果与「读不出」—— 区块级,**故意放在包行之外**:行会随着包图消失,解释不能跟着走;
  // 「读不出」与「没装」**永远分开**,折叠成一句「暂无扩展包」会让用户以为东西丢了而去重装。
  const PackageFeedback = () => (
    <>
      <Show when={packRemoval()}>
        {(removal) => (
          <div class="codepuppy-ext-verify-note" data-package-removal={removal().packageId} role="status">
            <b>{t("codepuppy.ext.packageRemovedWithRetained", { pack: removal().label, count: String(removal().retained.length) })}</b>
            <ul class="codepuppy-ext-package-retained">
              <For each={removal().retained}>
                {(entry) => (
                  <li data-package-retained={`${entry.kind}:${entry.name}`} data-retained-reason={entry.reasonCode ?? ""}>
                    <code>{entry.name}</code>
                    <span>{entry.reasonCode ? (t(packageRetainedReasonKey(entry.reasonCode) as never) as string) : ""}</span>
                  </li>
                )}
              </For>
            </ul>
            <button class="codepuppy-ext-updbtn" data-dismiss-removal="" onClick={() => setPackRemoval(null)}>
              {t("codepuppy.ext.gotIt")}
            </button>
          </div>
        )}
      </Show>
      <Show when={packagesUnreadable()}>
        <div class="codepuppy-ext-verify-note" data-packages-unreadable="" role="alert">
          <b>{t("codepuppy.ext.packagesUnreadableTitle")}</b>
          <p>{(installedPackages() as { reason: string }).reason}</p>
          <button class="codepuppy-ext-updbtn" onClick={() => void refetchPackages()}>
            {t("codepuppy.ext.retry")}
          </button>
        </div>
      </Show>
    </>
  )

  // REQ-103(#195)→ `#1594` 已安装行:图标 + 名称 + 一行状态 + 一个动作。三态正交的事实(健康 = governance、
  // 启用 = 账本 desiredState、生效 = main 三档)仍各从原数据源读,只是合成一行、取最要紧的那一件说。
  // 没有要处理的事时描述照常,动作是「…」(停用 / 移除 / 设置);有要处理的事(去授权 / 开启 / 立即生效 /
  // 审查更新 / 会话开关)时那颗按钮就是动作 —— 停用、移除在详情页;进不了详情页的行(项目行、手动加的连接器、
  // 本地导入的技能)「…」照样留在旁边,移除入口一个不少。
  const InstalledRow = (cp: { row: ManageRow }) => {
    const row = cp.row
    const rowKey = installedRowKey(row.type, row.name)
    let rowElement: HTMLDivElement | undefined
    const located = locateRow(rowKey, () => rowElement)
    const ic = iconForRow(row.entry, row.type, row.name)
    const openRow = () => {
      if (row.entry) {
        openEntryDetail(row.entry)
        return
      }
      if (row.type === "agent") {
        const a = ext.store.agents.find((x) => x.name === row.name)
        if (a) openAgentDetail(a)
      }
    }
    // Codex r1 B1:project 行不下钻详情 —— 详情页的收据解析是 global 语义面(receipt memo 只查
    // global 账本),legacy 项目账本若存 catalog-id 记录,下钻后「卸载」会误落同 id 的 global 安装。
    // project 行的独立移除动作已完备,详情留给 global/目录语义。
    const clickable = () =>
      row.receipt.scope !== "project" &&
      (!!row.entry || (row.type === "agent" && ext.store.agents.some((x) => x.name === row.name)))
    // health 三态:governance 只读真源按 (id,scope) join。
    const gov = () => inventoryInstallRow(governance(), row.receipt.id, row.receipt.scope)
    const health = () => {
      const g = gov()
      return g ? healthPresentation(g.health) : undefined
    }
    // #395:启用真源 = governance activation(账本 desiredState 的读投影);无 governance 行
    // (live-unreceipted MCP 合成收据)按启用处理(其启停走 live 语义,见 toggleState)。
    const desiredOn = () => gov()?.activation !== "disabled"
    const stateBusy = createSignal(false)
    const toggleState = async () => {
      if (stateBusy[0]()) return // Codex r1 Minor 1:busy 门提前 —— 防双击并发。
      stateBusy[1](true)
      try {
        // 启停逻辑统一进 runStateToggle(Codex r9 B3:与详情页共用一条通道)。
        await runStateToggle({
          receipt: row.receipt,
          type: row.type,
          name: row.name,
          currentlyOn: desiredOn(),
          liveUnreceipted: row.receipt.installedAt === "",
          mcpConnected: row.receipt.installedAt === "" ? isOn() : !!row.mcp?.connected,
        })
      } finally {
        stateBusy[1](false)
      }
    }
    // #397 策展身份 → #408 PR-C:labs(session-grant)行的真实会话开关 —— 状态机真源 = main grant
    // 登记 + 本地连接结果(sessionViewFor);非 mcp 的 labs 行无引擎瞬态激活面,不给开关(假开关禁止)。
    const rowCst = createMemo(() => statusOf(row.receipt.id))
    const rowSessionGrant = () => isSessionGrant(rowCst())
    const rowSessionView = createMemo(() => sessionViewFor(row.receipt.id))
    const projectMcpView = createMemo(() =>
      row.type === "mcp" && row.receipt.scope === "project"
        ? projectMcpStatusView(row.receipt.projectMcpState)
        : undefined,
    )
    const activationText = () => {
      if (row.type !== "mcp") return desiredOn() ? t("codepuppy.ext.installed") : t("codepuppy.ext.notOn")
      return row.mcp?.connected ? t("codepuppy.ext.enabledLive") : t("codepuppy.ext.disabled")
    }
    const isUpdatable = () =>
      updatable().some((r) => r.id === row.receipt.id && r.name === row.name && r.scope === row.receipt.scope)
    // REQ-234 `#1529`:三档状态(main 对当前目录即时算出,agent 读同一份)。合成的 live-only 行没有账本身份 ⇒ 不显示。
    const hubState = createMemo(() => hubStateView(hubRowFor(ext.store.hubRows, row.receipt.id, row.receipt.scope), row.mcp))
    const [reloadBusy, setReloadBusy] = createSignal(false)
    const reloadNow = async () => {
      if (reloadBusy()) return
      setReloadBusy(true)
      try {
        const ok = await ext.refreshEngine(row.receipt.scope === "project" ? projectDir() : undefined)
        if (!ok) flash(t("codepuppy.ext.hubReloadNowRefused"), "error")
      } finally {
        setReloadBusy(false)
      }
    }
    // #395:开关只给**有禁用生效面**的类型 —— mcp/agent(主权注入)、plugin(codepuppy.jsonc plugin[])、skill(允许集)。
    // Codex r12 Major3:command/bundle 无生效面,cloud 无本地运行面;project 收据只读(Codex r1 M2 + #307);
    // #397:session-grant 行不给持久开关(main 闸拒持久启用)。
    const hasToggle = () =>
      (row.type === "mcp" || row.type === "agent" || row.type === "plugin" || row.type === "skill") &&
      row.receipt.scope !== "project" &&
      !rowSessionGrant()
    const isOn = () => (row.type === "mcp" && row.receipt.installedAt === "" ? (launch() ? launch()!.state.phase !== "disabled" : !!row.mcp?.connected) : desiredOn())

    const launch = () => row.type === "mcp" && (row.receipt.scope === "project" || nameOnlyLiveMcpIsUnambiguousGlobal(row.name, ext.store.projectReceipts))
      ? connectorLaunch().find((snapshot) => snapshot.identity.server === row.name)
      : undefined
    const launchPresentation = () => { const snapshot = launch(); return snapshot && connectorLaunchPresentation(snapshot.state) }
    const [launchDetails, setLaunchDetails] = createSignal<string>()
    createEffect(() => { launch()?.identity.attempt; setLaunchDetails(undefined) })
    const readLaunchDetails = async () => {
      const snapshot = launch()
      if (!snapshot) return
      const result = await window.api.connectorLaunch.diagnostic(snapshot.identity)
      const current = launch()
      if (!current || current.identity.directory !== snapshot.identity.directory || current.identity.server !== snapshot.identity.server || current.identity.attempt !== snapshot.identity.attempt || current.sidecarGeneration !== snapshot.sidecarGeneration) return
      if (!result.ok) { setLaunchDetails(t("codepuppy.connectorLaunch.detailsUnavailable")); return }
      setLaunchDetails(JSON.stringify(result.value, null, 2))
    }
    const launchAction = async () => {
      const snapshot = launch()
      const action = launchPresentation()?.action
      if (!snapshot || !action) return
      try { await runConnectorLaunchAction(snapshot, action.kind, (name) => ext.authenticateMcp(name)) }
      catch (error) { flash(error instanceof Error ? error.message : String(error), "error") }
    }
    // #2000:归某个已装包(含原生单条连接器,如 Git)的连接器 —— 状态只读 main 的投影、词只取那一张表;
    // 启动快照、引擎原文与三档状态都不再在行上另推一遍。
    const managed = createMemo(() =>
      row.type === "mcp"
        ? ext.store.projections?.find(
            (item) =>
              (row.receipt.scope === "project" ? item.scopeKey !== "" : item.scopeKey === "") &&
              item.components.some((component) => component.kind === "mcp" && component.name === row.name),
          )
        : undefined,
    )
    const managedWord = () => { const item = managed(); return item ? extensionStatusWord(item) : undefined }
    // 点过的动作:请求在途或投影还在连接时一直留在原处转圈;两者都落定后才放下。记在定制中心这一层 ——
    // 列表重读会重建这一行,点过的动作不能跟着丢。
    const inFlight = () => heldRowActions()[rowKey]?.inFlight ?? false
    const setInFlight = (value: boolean) => setHeldRowActions((current) => (current[rowKey] ? { ...current, [rowKey]: { ...current[rowKey]!, inFlight: value } } : current))
    const heldAction = () => heldRowActions()[rowKey]?.action
    const setHeldAction = (action: HeldRowAction["action"] | undefined) =>
      setHeldRowActions((current) => {
        const next = { ...current }
        if (action) next[rowKey] = { action, inFlight: current[rowKey]?.inFlight ?? true }
        else delete next[rowKey]
        return next
      })
    const actionBusy = () => heldAction() !== undefined
    // 没有详情可看的行(自己加的连接器)上,「查看」点了什么也不会发生:改给投影自己的「重试 / 重连」(Codex 审查 #2000-3)。
    const rowAction = (): HeldRowAction["action"] | undefined => {
      const action = managedWord()?.problem?.action
      if (action?.kind !== "view" || row.entry || row.type === "agent") return action
      const offered = managed()?.display.actions ?? []
      const kind = offered.includes("retry") ? "retry" : offered.includes("reconnect") ? "reconnect" : undefined
      return kind ? { label: ACTION_LABEL[kind], kind } : undefined
    }
    const shownAction = () => heldAction() ?? rowAction()
    const managedSettling = () => { const item = managed(); return !!item && (item.operation.kind !== "idle" || item.display.state === "connecting") }
    createEffect(() => { if (heldAction() && !inFlight() && !managedSettling()) setHeldAction(undefined) })
    const runManagedAction = async (kind: "authorize" | "configure" | "reconnect" | "retry" | "view") => {
      const item = managed()
      if (!item || actionBusy()) return
      if (kind === "view" || kind === "configure") return openRow()
      // #2000 UX-03:「登录」打开与安装后同一个登录对话框(样张 #hub-stage-oauth),由它说进度、原因与重试。
      if (kind === "authorize" && (await openHubStage(item.packageId, item.scopeKey, item.displayName ?? row.displayName, "prompt_oauth", false))) return
      setHeldAction(shownAction())
      try {
        if (kind === "authorize") {
          const result = await ext.authenticateMcp(row.name)
          if (!result.ok) flash(t("codepuppy.ext.mcpAuthFailed"), "error")
        } else {
          const result = await extensionsIpc()?.reconnect({ packageId: item.packageId, scopeKey: item.scopeKey }).catch(() => undefined)
          if (!result?.ok) flash(t("codepuppy.ext.reconnectFailed"), "error")
          // C2 / AC-12:这一次重连的结果(同一次收敛);失败优先说,没有可归属的结果就是未确认。
          else {
            const attempts = result.attempts ?? []
            const attempt = attempts.find((item) => item.outcome === "failed") ?? (attempts.length && attempts.every((item) => item.outcome === "connected") ? attempts[0] : undefined) ?? { componentId: "", outcome: "unconfirmed" as const }
            const copy = connectorAttemptCopy(attempt)
            flash(copy.detail ? `${copy.text}（${copy.detail}）` : copy.text, attempt.outcome === "failed" ? "error" : attempt.outcome === "connected" ? "success" : "info")
          }
        }
      } finally {
        // 连接还在进行时按钮留在原处转圈,投影落定后才放下(见上面的 effect)。
        setInFlight(false)
      }
    }
    // 一行状态:取最要紧的那一件。
    const line = (): { text: string; err?: boolean; hub?: string; detail?: string } => {
      if (managed()) return { text: row.entry ? catalogDescription(row.entry) : activationText() }
      const presentation = launchPresentation()
      if (presentation) return { text: launch()?.state.phase === "preparing" && presentation.detail ? `${presentation.reason} · ${presentation.detail}` : presentation.reason, err: presentation.problem, detail: presentation.detail }
      if (row.type === "mcp" && row.mcp?.error && !row.mcp.pending)
        return { text: row.mcp.repair === "reinstall-app" ? t("codepuppy.ext.officeRuntimeMissing") : mcpFailureReason(row.mcp.code, row.mcp.error), err: true, detail: row.mcp.error }
      // `#733`:`needs_auth` 不是「未连接」——它是一个用户能自己修好的状态。
      if (row.type === "mcp" && row.mcp?.needsAuth) return { text: t("codepuppy.ext.mcpNeedsAuth") }
      if (rowSessionGrant())
        return { text: row.type === "mcp" ? t(rowSessionView().textKey) : t("codepuppy.ext.sessionKindUnsupportedRow") }
      const hs = hubState()
      const hubText = hs ? (hs.reasonKey ? `${t(hs.textKey)} · ${t(hs.reasonKey)}` : t(hs.textKey)) : ""
      // #395:账本 disabled 的诚实呈现(未完成审核的扩展装上默认关闭)。`#1529`:停用也要一次重载才生效 ——
      // 还没生效时两件事一起说,「立即生效」照给。
      if (!desiredOn())
        return hs && hs.reloadNow
          ? { text: `${t("codepuppy.ext.notOn")} · ${hubText}`, hub: hs.state, detail: hs.detail }
          : { text: t("codepuppy.ext.notOn") }
      if (hs && hs.state !== "available") return { text: hubText, hub: hs.state, detail: hs.detail }
      const hp = health()
      if (hp && hp.tone === "warn") return { text: t(hp.textKey) }
      // REQ-105:上游归档(禁自动更新);REQ-135:已退役的社区 Office 连接器。
      if (officeAdvisoryFor({ id: row.receipt.id, name: row.name })) return { text: t("codepuppy.ext.advArchivedUnsupported") }
      if (retiredCommunityOfficeFor({ id: row.receipt.id, name: row.name })) return { text: t("codepuppy.ext.retiredCommunityChip") }
      if (row.entry) return { text: catalogDescription(row.entry), hub: hs?.state }
      return { text: hs ? t(hs.textKey) : activationText(), hub: hs?.state }
    }
    const attention = (): "auth" | "session" | "enable" | "reload" | "update" | undefined => {
      if (managed()) return isUpdatable() ? "update" : undefined
      if (!launch() && row.type === "mcp" && row.mcp?.needsAuth) return "auth"
      if (row.type === "mcp" && row.receipt.scope !== "project" && rowSessionGrant()) return "session"
      if (hubState()?.reloadNow) return "reload"
      if (hasToggle() && !isOn()) return "enable"
      if (isUpdatable()) return "update"
      return undefined
    }
    // 「开启」已经是行上的那颗按钮时,菜单里不再重复一遍(移除、设置照常在菜单里)。
    const menuItems = () => [
      ...(hasToggle() && attention() !== "enable"
        ? [{ key: isOn() ? "disable" : "enable", label: isOn() ? t("codepuppy.ext.turnOff") : t("codepuppy.ext.turnOn"), disabled: stateBusy[0](), onSelect: () => void toggleState() }]
        : []),
      { key: "remove", label: t("codepuppy.ext.remove"), danger: true, onSelect: () => void onUninstall(row.receipt) },
      ...(clickable() ? [{ key: "settings", label: t("codepuppy.ext.rowSetup"), onSelect: openRow }] : []),
    ]
    return (
      <div
        ref={rowElement}
        class="codepuppy-ext-kit"
        data-installed-row={rowKey}
        data-located={located() ? "" : undefined}
        data-clickable={clickable() ? "" : undefined}
        onClick={() => clickable() && openRow()}
      >
        <span class="codepuppy-ext-kit-ic"><KitIc id={row.receipt.id} glyph={ic.glyph} /></span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b title={managed() ? undefined : row.name}>{managed()?.displayName ?? row.displayName}</b>
            <Show when={row.type === "skill" || row.type === "command" || row.type === "agent"}>
              <Src text={row.receipt.scope === "project" ? "当前项目" : "本机全局"} kind={row.receipt.scope === "project" ? "project" : "global"} />
            </Show>
            <Show when={managedWord()} fallback={
              <Show when={!projectMcpView() && !launchPresentation() && line().err}>
                <RowStatus tone="err" text={t("codepuppy.ext.statusFailed")} />
              </Show>
            }>
              {(word) => (
                <Show when={!word().quiet}>
                  <RowStatus tone={actionBusy() ? "progress" : rowToneOf(word())} text={word().text} attrs={{ "data-status-word": word().state }} />
                </Show>
              )}
            </Show>
          </div>
          {/* REQ-136:项目行的状态只消费 main 给的项目范围判定(name-only 的全局实时状态不许串进来)。 */}
          <Show
            when={!managed() && !launchPresentation() && projectMcpView()}
            fallback={
              <div class="codepuppy-ext-kit-desc" data-err={line().err ? "" : undefined} data-hub-state={line().hub} title={row.type === "cloud" ? undefined : line().detail}>
                {line().text}
              </div>
            }
          >
            {(project) => (
              <div class="codepuppy-ext-kit-desc" data-project-mcp-state={project().state}>
                {t(project().textKey)}
              </div>
            )}
          </Show>
          <Show when={!managed() && launch()?.state.phase === "failed"}>
            <details class="codepuppy-ext-dprompt" onClick={(event) => event.stopPropagation()} onToggle={(event) => { if (event.currentTarget.open) void readLaunchDetails().catch(() => setLaunchDetails(t("codepuppy.connectorLaunch.detailsUnavailable"))) }}>
              <summary>{t("codepuppy.timeline.devDetails")}</summary>
              <pre>{launchDetails() ?? launchPresentation()?.detail}</pre>
            </details>
          </Show>
          <Show when={row.type === "cloud" && hubState()?.detail}>
            {(detail) => (
              <details class="codepuppy-ext-dprompt" onClick={(event) => event.stopPropagation()}>
                <summary>{t("codepuppy.timeline.devDetails")}</summary>
                <pre>{detail()}</pre>
              </details>
            )}
          </Show>
          <Show when={updErr()[row.receipt.id]}>
            <p class="codepuppy-ext-card-err">{updErr()[row.receipt.id]}</p>
          </Show>
          {/* `#784` 第 8 跳:单独移除被拒 ⇒ **明确拒绝 + 指向正确动作**(移除整个扩展包,在连接器页)。
              单独**停用**仍然合法,不能单独**移除**而已。 */}
          <Show when={rowRefusal()[rowKey]}>
            {(packageId) => (
              <div class="codepuppy-ext-man-refusal" data-row-refusal={rowKey} role="alert">
                <div class="codepuppy-ext-man-st" data-err="">
                  {t("codepuppy.ext.componentOwnedByPackage", { pack: packageOwnerOf().get(packageOwnerKey(row.receipt.scope, row.type, row.name))?.label ?? packageId() })}
                </div>
                <button
                  class="codepuppy-ext-updbtn"
                  data-goto-package={packageId()}
                  onClick={(ev) => {
                    ev.stopPropagation()
                    setHighlightPackage(packageId())
                    gotoSection("connectors")
                  }}
                >
                  {t("codepuppy.ext.removeWholePackage")}
                </button>
              </div>
            )}
          </Show>
          {/* MCP 2026 §4.9:这个连接器列出、等用户决定的远端技能;条内点击不触发整行。 */}
          <Show when={row.type === "mcp"}>
            <div onClick={(event) => event.stopPropagation()}>
              <McpSkillConsents serverName={row.name} />
            </div>
          </Show>
        </div>
        {/* #2000:投影给出的那一个动作;点过之后在连接进行中留在原处转圈,落定后换成结果。 */}
        <Show when={shownAction()}>
          {(action) => (
            <Button
              size="sm"
              variant="secondary"
              loading={actionBusy()}
              data-managed-action={action().kind}
              onClick={(event: MouseEvent) => { event.stopPropagation(); void runManagedAction(action().kind) }}
            >
              {action().label}
            </Button>
          )}
        </Show>
        <Show when={!managed() && launchPresentation()?.action}>
          {(action) => <button class="codepuppy-ext-updbtn" onClick={(event) => { event.stopPropagation(); void launchAction() }}>{action().label}</button>}
        </Show>
        <Show when={(managed() || !launchPresentation()?.action) && attention()}>
          {(kind) => (
            <>
              {/* `#733`:MCP 走 OAuth 且当前没令牌 ⇒ 一颗能点的「去授权」,与状态「需要重新登录」是同一个事实的两半。 */}
              <Show when={kind() === "auth"}>
                <McpNeedsAuthAction name={row.name} />
              </Show>
              {/* #408 PR-C:labs mcp 行的会话开关 —— 开 = grant + 同 directory 热连,关 = 撤销 + 断连;会话结束自动归位。
                  home/new-session 无 instance 上下文 → 禁用 + 如实提示(main 要求绝对 directory,fail-closed)。 */}
              <Show when={kind() === "session"}>
                <button
                  class="codepuppy-ext-add"
                  data-session-toggle={rowSessionView().on ? "on" : "off"}
                  disabled={sessionBusy() === row.receipt.id || !sessionDirectory()}
                  title={!sessionDirectory() ? t("codepuppy.ext.sessionNeedsProject") : undefined}
                  onClick={(ev) => {
                    ev.stopPropagation()
                    void runSessionToggle({ catalogId: row.receipt.id, name: row.name, on: !rowSessionView().on })
                  }}
                >
                  {rowSessionView().on ? t("codepuppy.ext.close") : t("codepuppy.ext.turnOn")}
                </button>
              </Show>
              <Show when={kind() === "enable"}>
                <button
                  class="codepuppy-ext-add"
                  data-enable-row={rowKey}
                  disabled={stateBusy[0]()}
                  onClick={(ev) => {
                    ev.stopPropagation()
                    void toggleState()
                  }}
                >
                  {t("codepuppy.ext.turnOn")}
                </button>
              </Show>
              {/* REQ-234 `#1529`:待生效的行给一个显式「立即生效」—— 唯一会跳过「等对话空闲」的入口,悬停说清代价。 */}
              <Show when={kind() === "reload"}>
                <button
                  class="codepuppy-ext-add"
                  data-hub-reload-now=""
                  title={t("codepuppy.ext.hubReloadNowHint")}
                  disabled={reloadBusy()}
                  onClick={(ev) => {
                    ev.stopPropagation()
                    void reloadNow()
                  }}
                >
                  {t("codepuppy.ext.hubReloadNow")}
                </button>
              </Show>
              {/* REQ-103:审查更新(复用既有 runUpdate —— MCP 走确认框重装,其余原子更新) */}
              <Show when={kind() === "update"}>
                <button
                  class="codepuppy-ext-add"
                  data-update-row={rowKey}
                  disabled={updBusy() === row.receipt.id}
                  onClick={(ev) => {
                    ev.stopPropagation()
                    void runUpdate(row.receipt)
                  }}
                >
                  {updBusy() === row.receipt.id ? t("codepuppy.ext.adding") : t("codepuppy.ext.reviewUpdate")}
                </button>
              </Show>
            </>
          )}
        </Show>
        <Show when={!attention() || !clickable()}>
          <MoreMenu id={`installed:${rowKey}:${row.receipt.scope ?? "global"}`} items={menuItems()} />
        </Show>
      </div>
    )
  }

  // ── 页 ───────────────────────────────────────────────────────────────────────────────────
  const currentTab = () => TABS.find((x) => x.key === section()) ?? TABS[0]!
  const installedPage = createMemo(() => installedFor(section()))
  // #2000(样张 #hub-stage-install / #shell-hub):连接器页只有目录分组 —— 目录里列着的已装项留在目录里它原来的位置
  // (名称、状态词、⋯),装上之后不挪走;目录里没有位置的(自己添加的、本机导入的、目录已不再提供的)才在「已安装」组里。
  const placedPack = (catalogId: string) => (section() === "connectors" ? orderedPackages().find((pack) => pack.packageId === catalogId && !pack.effect && !isMultiComponentPackage(pack)) : undefined)
  const placedRow = (catalogId: string) => (section() === "connectors" && !placedPack(catalogId) ? installedPage().global.find((row) => row.receipt.id === catalogId) : undefined)
  const connectorPackageViews = createMemo(() =>
    installablePackages().filter((view) => !view.cloud && matchesPackage(view) && (packageIsInstalled(view) ? !!placedPack(view.catalogId) : recommendedOnPage(view, "connectors"))),
  )
  const connectorEntries = (type: CatalogEntry["type"]) => {
    // 同一个 id 既是目录条目又是扩展包视图时,已装的那张只在扩展包视图的位置出现一次。
    const viewIds = new Set(connectorPackageViews().map((view) => view.catalogId))
    const items = byType(type).filter((e) => matches(e) && (viewIds.has(e.id) ? !placedPack(e.id) && !ext.isInstalled(e) : ext.isInstalled(e) ? !!placedPack(e.id) || !!placedRow(e.id) : true))
    const split = splitBrowse(items, curationById())
    return [...split.graded, ...split.ungraded]
  }
  const connectorGroups = createMemo(() => groupByCategory([...connectorEntries("mcp"), ...connectorEntries("plugin")]))
  const placedIds = createMemo(() => new Set(section() === "connectors" ? [...connectorGroups().flatMap((group) => group.items.map((e) => e.id)), ...connectorPackageViews().map((view) => view.catalogId)] : []))
  const unplacedPackages = () => orderedPackages().filter((pack) => !isMultiComponentPackage(pack) && !(placedIds().has(pack.packageId) && placedPack(pack.packageId) === pack))
  const unplacedRows = () => installedPage().global.filter((row) => !(placedIds().has(row.receipt.id) && placedRow(row.receipt.id) === row))
  const unplacedCount = () => unplacedPackages().length + entityCards().length + unplacedRows().length + nativeGlobal().length
  const pageUpgradablePackages = () => orderedPackages().filter((pack) => updateChecks()[pack.packageId]?.status === "available")
  const pageHasUpdates = () => updatable().some((r) => sectionOfType(r.type) === section()) || pageUpgradablePackages().length > 0
  const ownAgentsUnreceipted = createMemo(() => {
    const q = query().trim().toLowerCase()
    // 包里的助手与本机文件里的助手各有自己的卡(带来源),这里不再列第二遍;内部档位助手不列。
    const state = installedPackages()
    const packaged = new Set(state?.ok ? state.packages.flatMap((pack) => pack.components.filter((item) => item.kind === "agent").map((item) => item.name)) : [])
    const nativeAgents = new Set(nativeAll().filter((row) => row.kind === "agent").map((row) => row.entry))
    return ownAgents().filter(
      (a) => !isInternalAgent(a.name) && !packaged.has(a.name) && !nativeAgents.has(a.name) && !ext.store.receipts.some((r) => r.type === "agent" && r.name === a.name) && (!q || matchesAgent(a)),
    )
  })
  // 出厂技能按显示名也能搜到(UX-13/UX-01:中文名是用户看到的那个)。
  const factorySkillNames = createMemo(() => ext.factorySkills().filter((name) => matchesAgent({ name: `${name} ${factoryDisplayName(name)}` })))
  // #2000(Gemini UX-01,冻结稿 #shell-hub):搜索先列本页的 —— 已安装、目录里的、「系统」里应用自带的(技能、命令、助手);
  // 别的页的本机 / 自建包与自建助手、各来源的搜索结果照旧接在下面(一个搜索框跨页找,不重复列同一行)。
  const searchMatchesNative = (row: NativeSourceRowV1) => matchesAgent({ name: nativeName(row), description: nativeDescription(row) })
  const pageSearchNative = () => [...nativeGlobal(), ...nativeProject()].filter(searchMatchesNative)
  const pageSearchFactory = () => (section() === "skills" ? factorySkillNames() : [])
  const pageSearchAgents = () => (section() === "agents" ? ownAgentsUnreceipted() : [])
  const pageSearchCatalog = (): { entries: CatalogEntry[]; packages: CatalogPackageViewV1[] } => {
    switch (section()) {
      case "connectors":
        return { entries: [...browsable("mcp"), ...browsable("plugin"), ...browsableCloud(), ...browsable("bundle")], packages: [...browsablePackages(), ...browsableCloudPackages()] }
      case "skills":
        return { entries: browsable("skill"), packages: browsablePackagesOn("skills") }
      case "agents":
        return { entries: browsable("agent"), packages: browsableAgentPackages() }
      default:
        return { entries: [], packages: browsablePackagesOn("packages") }
    }
  }
  const searchMatchesBuiltin = (name: string) => name.toLowerCase().includes(query().trim().toLowerCase())
  const pageSearchBuiltinCount = () =>
    section() === "skills"
      ? BUILTIN_COMMANDS.filter((name) => searchMatchesBuiltin(`/${name}`)).length
      : section() === "agents"
        ? ext.store.agents.filter((agent) => agent.native !== false && !isInternalAgent(agent.name) && searchMatchesBuiltin(agent.name)).length
        : 0
  const pageSearchCount = () =>
    searchPackageRows().length + entityCards().length + installedPage().global.length + installedPage().project.length + pageSearchNative().length + pageSearchFactory().length + pageSearchAgents().length +
    pageSearchCatalog().entries.length + pageSearchCatalog().packages.length + pageSearchBuiltinCount()
  const crossSearchPackages = () => localSearchPackages().filter((pack) => !orderedPackages().some((shown) => shown.packageId === pack.packageId))
  const crossSearchAgents = () => (section() === "agents" ? [] : ownAgentsUnreceipted())
  // 「添加 ▾」(批准稿 `#hub-add`,取代「导入」页签):每一项打开的都是原来那个导入窗口,窗口本身不改。
  // 0.3.7 r2(样张 #hub-skills-list / #hub-agents-list):菜单跟着当前频道 —— 技能频道导入技能文件夹 / Git,
  // 助手频道导入助手文件 / Git,连接器频道多一个自定义连接器,扩展包频道是整包的来源。
  const ADD_ON_PAGE: Record<HubSection, readonly string[]> = {
    connectors: ["custom-connector", "folder", "git", "external"],
    skills: ["folder", "git", "external"],
    agents: ["agent", "git", "external"],
    packages: ["folder", "git", "external"],
  }
  const addItems = (): MoreMenuItem[] => {
    const all = allAddItems()
    return ADD_ON_PAGE[section()].flatMap((key) => all.filter((item) => item.key === key))
  }
  const allAddItems = (): MoreMenuItem[] => [
    { key: "folder", label: t("codepuppy.ext.importFolder"), disabled: importBusy(), onSelect: () => void runImportFolder() },
    {
      key: "git",
      label: t("codepuppy.ext.importGit"),
      disabled: importBusy(),
      onSelect: () => {
        setImportErr("")
        setImportInput("")
        setImportDialog("git")
      },
    },
    {
      key: "custom-connector",
      label: t("codepuppy.ext.customMcp"),
      disabled: cmBusy(),
      onSelect: () => {
        setCmErr("")
        setCustomMcpOpen(true)
      },
    },
    { key: "agent", label: t("codepuppy.ext.importAgent"), disabled: agentBusy(), onSelect: () => void runPickAgentFile() },
    { key: "external", label: EXTERNAL_IMPORT_COPY.menu, onSelect: () => setExternalImportOpen(true) },
  ]
  // ── 0.3.7 r2 四频道(已批样张 `2026-12-10-037-ux-frames/frames.html#hub-skills-list` / `#hub-agents-list`)──────────
  // 连接器 / 技能 / 助手频道只列单个条目:包里的条目各成一张卡,卡上写它从哪来(来自 包名 / 本机全局 / 当前项目 / 系统内置);
  // 整包只在「扩展包」频道。点卡片开技能详情 / 助手详情,包里的连接器开它所在扩展包的详情。
  const packOf = (packageId: string, scopeKey: string) => {
    const state = installedPackages()
    return state?.ok ? state.packages.find((pack) => pack.packageId === packageId && (pack.effect?.projectPathHash ?? "") === scopeKey) : undefined
  }
  const entityCards = createMemo((): PackageEntityCard[] => {
    const state = installedPackages()
    const page = section()
    if (!state?.ok || page === "packages") return []
    // 连接器频道:只含一个连接器的包就是那个连接器,照旧一张包卡;包里不止一个条目时按连接器展开。
    const packs = page === "connectors" ? state.packages.filter(isMultiComponentPackage) : state.packages
    const cards = packageEntityCards(packs, page, ext.store.projections, (pack) => packLabel(pack), projectDir())
    const q = query().trim().toLowerCase()
    return q ? cards.filter((card) => `${card.displayName} ${card.name} ${card.shortDescription ?? ""}`.toLowerCase().includes(q)) : cards
  })
  /** 连接器服务名 → 状态投影里的展示名(详情页工具表的组头)。 */
  const connectorLabel = (name: string) =>
    ext.store.projections?.flatMap((item) => item.components).find((component) => component.kind === "mcp" && component.name === name)?.displayName
  const nativeRef = (row: NativeSourceRowV1): HubEntityRefV1 | undefined =>
    row.kind === "skill" || row.kind === "command" || row.kind === "agent"
      ? { source: "native", kind: row.kind, file: row.file, entry: row.entry, ...(row.scope === "project" && projectDir() ? { projectDir: projectDir()! } : {}) }
      : undefined
  const openNativeRow = (row: NativeSourceRowV1) => {
    if (row.removed) return
    setDetail(null)
    setManagedPackageId(null)
    const ref = nativeRef(row)
    if (ref) setEntity({ ref })
    else setManagedNativeKey(nativeKey(row))
  }
  const cardRef = (card: PackageEntityCard): HubEntityRefV1 | undefined =>
    card.kind === "skill" || card.kind === "agent" ? { source: "package", kind: card.kind, packageId: card.provenance.packageId, scopeKey: card.provenance.scopeKey, name: card.name } : undefined
  const openCardPackage = (card: PackageEntityCard) => {
    const pack = packOf(card.provenance.packageId, card.provenance.scopeKey)
    if (!pack) return
    setDetail(null)
    setEntity(null)
    managePackage(pack)
  }
  const openCard = (card: PackageEntityCard) => {
    const ref = cardRef(card)
    if (!ref) return openCardPackage(card)
    setDetail(null)
    setEntity({ ref })
  }
  const [componentBusy, setComponentBusy] = createSignal<Record<string, boolean>>({})
  const componentKey = (pack: InstalledPackageV1, kind: string, name: string) => `${pack.packageId}:${pack.effect?.projectPathHash ?? ""}:${kind}:${name}`
  /** 包里一个条目的启停(与扩展包详情里连接器的开关同一条写闸)。 */
  const runComponentToggle = async (pack: InstalledPackageV1, kind: InstallReceiptType, name: string, enabled: boolean) => {
    const key = componentKey(pack, kind, name)
    if (componentBusy()[key]) return
    setComponentBusy((current) => ({ ...current, [key]: true }))
    try {
      const result = await extIpc.setInstallState({ type: kind, name, ...(pack.effect ? { scope: "project" as const, projectDir: pack.effect.projectPath } : { scope: "global" as const }), state: enabled ? "enabled" : "disabled" })
      if (!result.ok) flash(extensionError(result.reason, "codepuppy.ext.error.toggle"), "error")
      await refetchPackages()
      void ext.refresh()
    } finally {
      setComponentBusy((current) => ({ ...current, [key]: false }))
    }
  }
  const CARD_ICON: Record<PackageEntityCard["kind"], "plug" | "zap" | "bot" | "terminal"> = { mcp: "plug", skill: "zap", command: "terminal", agent: "bot" }
  /** 卡片右侧定宽 72 的动作位(样张 r2 第 4 条):已安装是「⋯」,项目里待允许的是「允许」,推荐的是「+」。 */
  const Act = (cp: { children: JSX.Element }) => <span class="codepuppy-ext-kit-act">{cp.children}</span>
  /** 来源标签:来自 包名 / 本机全局 / 当前项目 / 系统内置;永不写安装路径。 */
  const Src = (cp: { text: string; kind: string }) => <span class="ui-badge src" data-provenance={cp.kind}>{cp.text}</span>
  const EntityCardRow = (cp: { card: PackageEntityCard }) => {
    const card = () => cp.card
    const pack = () => packOf(card().provenance.packageId, card().provenance.scopeKey)
    const busyNow = () => { const owner = pack(); return owner ? !!componentBusy()[componentKey(owner, card().kind, card().name)] : false }
    return (
      <div
        class="codepuppy-ext-kit"
        data-clickable=""
        data-entity-card={card().kind}
        data-entity-name={card().name}
        data-entity-package={card().provenance.packageId}
        data-off={card().enabled ? undefined : ""}
        onClick={() => openCard(card())}
      >
        <span class="codepuppy-ext-kit-ic"><Icon name={CARD_ICON[card().kind]} size={18} /></span>
        <div class="codepuppy-ext-kit-body">
          <div class="codepuppy-ext-kit-ttl">
            <b>{card().displayName}</b>
            <Src text={provenanceLabel(card().provenance)} kind="package" />
            <Show when={!card().enabled}><RowStatus tone="off" text="已停用" /></Show>
          </div>
          <div class="codepuppy-ext-kit-desc">{card().shortDescription ?? (card().displayName === card().name ? "" : card().name)}</div>
        </div>
        <Act>
          <MoreMenu
            id={`entity:${card().key}`}
            label={`${card().displayName} 更多操作`}
            items={[
              ...(cardRef(card()) ? [{ key: "view", label: "查看详情", onSelect: () => openCard(card()) }] : []),
              {
                key: "state",
                label: card().enabled ? "停用" : "启用",
                disabled: busyNow() || !pack(),
                separatorAfter: true,
                onSelect: () => { const owner = pack(); if (owner) void runComponentToggle(owner, card().kind, card().name, !card().enabled) },
              },
              { key: "package", label: "查看所属扩展包", onSelect: () => openCardPackage(card()) },
            ]}
          />
        </Act>
      </div>
    )
  }
  /** 技能详情 / 助手详情的页面:开关、⋯ 与「来自扩展包」的去处由这里接上。 */
  const EntityPage = (cp: { current: { ref: HubEntityRefV1; fromPackage?: boolean } }) => {
    const ref = cp.current.ref
    const pack = () => (ref.source === "package" ? packOf(ref.packageId, ref.scopeKey) : undefined)
    const component = () => (ref.source === "package" ? pack()?.components.find((item) => item.kind === ref.kind && item.name === ref.name) : undefined)
    const native = () => (ref.source === "native" ? nativeAll().find((row) => row.file === ref.file && row.kind === ref.kind && row.entry === ref.entry) : undefined)
    const crumb = () => (cp.current.fromPackage && pack() ? packLabel(pack()!) : sectionLabel())
    const openPackage = () => {
      const owner = pack()
      if (!owner) return
      setEntity(null)
      if (!cp.current.fromPackage) managePackage(owner)
    }
    const toggle = () => {
      const owner = pack()
      const item = component()
      if (owner && item) {
        const checked = owner.desiredState !== "disabled" && item.desiredState !== "disabled"
        return { checked, busy: !!componentBusy()[componentKey(owner, item.kind, item.name)], onChange: (on: boolean) => void runComponentToggle(owner, item.kind as InstallReceiptType, item.name, on) }
      }
      const row = native()
      if (row) return { checked: row.desiredState === "enabled", busy: !!nativeBusy()[nativeKey(row)], onChange: (on: boolean) => void runNative(row, on ? "enable" : "disable") }
      return undefined
    }
    const menu = () => {
      const row = native()
      if (row) return <MoreMenu id={`entity-native:${nativeKey(row)}`} label={`${nativeName(row)} 更多操作`} items={nativeMenu(row).filter((item) => item.key !== "native-state")} />
      if (!pack()) return undefined
      return <MoreMenu id={`entity-package:${ref.source === "package" ? ref.packageId : ""}`} label="更多操作" items={[{ key: "package", label: "查看所属扩展包", onSelect: openPackage }]} />
    }
    // 预载技能可以在别的包里或是本机文件(plugin-package-invocation 允许跨包):先找本包,再找可见的已装包,再找本机条目。
    const isSkill = (kind: string) => kind === "skill" || kind === "command"
    const skillTarget = (name: string): { ref: HubEntityRefV1; fromPackage?: boolean } | undefined => {
      const own = pack()
      if (ref.source === "package" && own?.components.some((item) => isSkill(item.kind) && item.name === name))
        return { ref: { source: "package", kind: "skill", packageId: ref.packageId, scopeKey: ref.scopeKey, name }, fromPackage: cp.current.fromPackage }
      const state = installedPackages()
      const owner = state?.ok
        ? state.packages.find((item) => (!item.effect || item.effect.projectPath === projectDir()) && item.components.some((c) => isSkill(c.kind) && c.name === name))
        : undefined
      if (owner) return { ref: { source: "package", kind: "skill", packageId: owner.packageId, scopeKey: owner.effect?.projectPathHash ?? "", name } }
      const row = nativeAll().find((item) => isSkill(item.kind) && item.entry === name && !item.removed)
      const target = row ? nativeRef(row) : undefined
      return target ? { ref: target } : undefined
    }
    const openSkill = (name: string) => {
      const target = skillTarget(name)
      return target ? () => setEntity(target) : undefined
    }
    return (
      <HubEntityDetail
        target={ref}
        crumb={crumb()}
        onBack={() => setEntity(null)}
        onOpenPackage={pack() ? openPackage : undefined}
        packageName={pack() ? packLabel(pack()!) : undefined}
        openSkill={openSkill}
        connectorLabel={connectorLabel}
        toggle={toggle()}
        menu={menu()}
      />
    )
  }
  // 项目里等待同意的本机条目:卡上就是「允许」(与打开项目时同一个项目同意确认框,由 main 记录这一项目的决定)。
  const [allowing, setAllowing] = createSignal(false)
  const allowProject = async () => {
    const directory = projectDir()
    if (!directory || allowing()) return
    setAllowing(true)
    try {
      const result = await extIpc.trustCheck(directory, "hub-allow")
      if (result.persistError) {
        pushToast({ kind: "error", title: t("codepuppy.ext.trustPersistFailed"), detail: t("codepuppy.ext.trustPersistDetail") })
        return
      }
      if (result.granted) {
        await extIpc.reloadRequest({ origin: "ledger-commit", scope: "global", items: [], reason: "project trusted" }).catch(() => null)
        pushToast({ kind: "success", title: t("codepuppy.ext.trustGranted") })
      }
      await refetchNative()
    } catch {
      flash(t("codepuppy.ext.trustPersistFailed"), "error")
    } finally {
      setAllowing(false)
    }
  }
  // 频道里的「已安装」一组:项目里的与全局的同在一组,靠来源标签区分(样张 r2 第 12 条)。
  const builtinCount = () =>
    section() === "skills" ? BUILTIN_COMMANDS.length : section() === "agents" ? ext.store.agents.filter((agent) => agent.native !== false && !isInternalAgent(agent.name)).length : 0
  const channelInstalledCount = () =>
    entityCards().length + installedPage().global.length + installedPage().project.length + nativeGlobal().length + nativeProject().length +
    (section() === "skills" ? factorySkillNames().length : 0) + (section() === "agents" ? ownAgentsUnreceipted().length : 0) + builtinCount()
  const recommendedEntries = () => (section() === "skills" ? browsable("skill") : section() === "agents" ? browsable("agent") : [])
  const recommendedPackages = () => browsablePackagesOn(section())
  const RECOMMENDED_LABEL: Record<HubSection, string> = { connectors: "推荐连接器", skills: "推荐技能", agents: "推荐助手", packages: "推荐扩展包" }
  /** 推荐组:只在有未安装的推荐时出现,带计数;推荐都已安装时整组不出现。 */
  const RecommendedGroup = () => (
    <Show when={recommendedEntries().length + recommendedPackages().length > 0}>
      <Group id="recommended" label={RECOMMENDED_LABEL[section()]} count={recommendedEntries().length + recommendedPackages().length}>
        <div class="codepuppy-ext-grid" data-group="recommended">
          <For each={recommendedEntries()}>{(e) => <EntryRow e={e} />}</For>
          <For each={recommendedPackages()}>{(view) => <PackageRow view={view} />}</For>
        </div>
      </Group>
    </Show>
  )
  /** 技能 / 助手频道的「已安装」:包里的条目、单独装的、本机文件(全局与当前项目)、自己建的助手、系统内置。 */
  const ChannelInstalled = (cp: { part: "commands" | "agents" }) => (
    <Show
      when={channelInstalledCount() > 0}
      fallback={
        <Show when={ext.store.ready}>
          <p class="codepuppy-ext-man-empty">{t("codepuppy.ext.empty")}</p>
        </Show>
      }
    >
      <InstalledGroup count={channelInstalledCount()}>
        <div class="codepuppy-ext-grid" data-group="installed" data-hub-list={section() === "skills" ? "skill" : "agent"}>
          <For each={entityCards()}>{(card) => <EntityCardRow card={card} />}</For>
          <For each={installedPage().global}>{(row) => <InstalledRow row={row} />}</For>
          <For each={installedPage().project}>{(row) => <InstalledRow row={row} />}</For>
          <For each={nativeProject()}>{(row) => <NativeRow row={row} />}</For>
          <For each={nativeGlobal()}>{(row) => <NativeRow row={row} />}</For>
          <Show when={section() === "agents"}>
            <For each={ownAgentsUnreceipted()}>{(a) => <AgentRow a={a} />}</For>
          </Show>
          <Show when={section() === "skills"}>
            <For each={factorySkillNames()}>{(name) => <FactorySkillRow name={name} />}</For>
          </Show>
          <BuiltinControlsPanel
            part={cp.part}
            embedded
            agents={ext.store.agents}
            requestReload={() => ext.requestEngineReload("built-in policy changed")}
            reloadAgents={ext.reloadAgents}
            flash={flash}
          />
        </div>
      </InstalledGroup>
    </Show>
  )
  // 「检查更新」「全部更新」在页头(0.3.7 r2:四个频道同一处),这一组只列卡片;计数等于卡片数。
  const InstalledGroup = (cp: { id?: string; label?: string; count?: number; children: JSX.Element }) => (
    <Group id={cp.id ?? "installed"} label={cp.label ?? t("codepuppy.ext.tabInstalled")} count={cp.count}>
      {cp.children}
    </Group>
  )
  const ProjectGroup = () => (
    <>
      <Show when={projectDir() && installedPage().project.length + nativeProject().length > 0}>
        <div class="codepuppy-ext-scopeh">
          {t("codepuppy.ext.scopeProjectGroup")} · {projectLabel(projectDir()!)}
        </div>
        <div class="codepuppy-ext-grid" data-group="project">
          <For each={installedPage().project}>{(row) => <InstalledRow row={row} />}</For>
          <For each={nativeProject()}>{(row) => <NativeRow row={row} />}</For>
        </div>
      </Show>
      <NativeRemovedGroup />
    </>
  )
  const Skeleton = () => (
    <Show when={!ext.store.ready && installedAll().length === 0}>
      <div class="codepuppy-ext-grid" aria-hidden="true">
        <div class="codepuppy-ext-skel-row" />
        <div class="codepuppy-ext-skel-row" />
      </div>
    </Show>
  )
  const NoMatches = (cp: { when: boolean }) => (
    <Show when={searching() && cp.when}>
      <EmptyState title={t("codepuppy.ext.noResults")} />
    </Show>
  )

  return (
    <Show when={props.open()}>
      <>
        {/* 顶级页面容器:外壳主区宿主(`.ui-feature-host[data-feature="extensions"]`)的直接子节点,随文档流铺满主区(#1908)。 */}
        <div class="a-ui codepuppy-page codepuppy-ext-page" role="region" aria-label={t("codepuppy.ext.hub")} data-top-level-page="hub" tabindex="-1" ref={(element) => (hubAnchor = element)}>
          <div class="codepuppy-ext-scroll">
            <div class="codepuppy-ext-center">
              {/* 列表页页头(冻结稿 `.phd`):页签 + 本页搜索 +「添加 ▾」。#2000(样张 #hub-stage-status):详情 / 管理页
                  不带这条工具条,只有面包屑回到列表。 */}
              <Show when={!detail() && !managedPackageId() && !managedNative() && !entity()}>
              <header class="codepuppy-ext-pagehd">
                {/* #1908:侧栏展开时分类由左栏切换,主区不再给第二套入口;收起侧栏时页签回来。按宽度的临时收起只在对话模式里
                    生效(#2000),定制中心的左栏只看用户自己收没收。 */}
                <Show when={sidebarCollapsed(false)}>
                  <nav class="codepuppy-ext-tabs" role="tablist">
                    <For each={TABS}>
                      {(item) => (
                        <button
                          class="codepuppy-ext-tab"
                          role="tab"
                          data-tab={item.key}
                          data-active={section() === item.key ? "" : undefined}
                          aria-selected={section() === item.key}
                          onClick={() => gotoSection(item.key)}
                        >
                          {t(item.labelKey as never)}
                        </button>
                      )}
                    </For>
                  </nav>
                </Show>
                <label class="codepuppy-ext-search">
                  <HubIc name="search" size={14} />
                  <input
                    type="search"
                    placeholder={t(currentTab().searchKey as never)}
                    value={query()}
                    onInput={(ev) => {
                      setQuery(ev.currentTarget.value)
                      // 搜索结果在列表页;在管理页 / 详情页里开始搜就回到列表。
                      if (ev.currentTarget.value.trim()) {
                        setDetail(null)
                        setEntity(null)
                        setManagedPackageId(null)
                        setManagedNativeKey(null)
                      }
                    }}
                  />
                </label>
                {/* #2000(裁决)/ 0.3.7 r2:四个频道的「检查更新」「全部更新」(AC5)都在页头,位置一致。 */}
                <Show when={!searching() && (orderedPackages().length > 0 || pageHasUpdates())}>
                  <span class="codepuppy-ext-pagehd-acts">
                    <Show when={orderedPackages().length > 0}>
                      <UiButton variant="ghost" size="sm" data-check-updates="" disabled={checkingUpdates()} onClick={() => void runCheckUpdates()}>
                        {checkingUpdates() ? t("codepuppy.ext.checkingUpdates") : t("codepuppy.ext.checkUpdates")}
                      </UiButton>
                    </Show>
                    <Show when={pageHasUpdates()}>
                      <UiButton variant="ghost" size="sm" data-update-all="" onClick={() => void runUpdateAll()}>
                        {t("codepuppy.ext.updateAll")}
                      </UiButton>
                    </Show>
                  </span>
                </Show>
                <MoreMenu id="add" trigger={t("codepuppy.ext.add")} items={addItems()} />
              </header>
              </Show>
              <Show when={ext.store.hubWarnings.length || governance()?.warnings.length || governance()?.error}>
                <Banner kind="warning" title={t("codepuppy.ext.warning.incomplete")} />
              </Show>
              {/* B11:mcp.status 整表读取失败此前静默空白(per-row error ≠ 整表失败) */}
              <Show when={ext.store.error}>
                <Banner
                  kind="error"
                  title={t("codepuppy.ext.loadFailed")}
                  detail={t("codepuppy.ext.loadFailedDetail")}
                  action={{ label: t("codepuppy.ext.retry"), onClick: () => void ext.refresh() }}
                />
              </Show>

              <Show
                when={!detail() && !managedPackageId() && !managedNative() && !entity()}
                fallback={
                  <Show when={entity()} keyed fallback={<Show when={!managedNative()} fallback={<Show when={managedNative()}>{(row) => <NativeSourceDetail
                    row={row()}
                    label={nativeName(row())}
                    description={nativeDescription(row())}
                    status={<NativeStatus row={row()} />}
                    directory={projectDir()}
                    crumb={sectionLabel()}
                    error={nativeErr()[nativeKey(row())]}
                    menu={<MoreMenu id={`native-manage:${nativeKey(row())}`} label={t("codepuppy.ext.packageManageName", { name: nativeName(row()) })} items={nativeMenu(row())} />}
                    onBack={() => setManagedNativeKey(null)}
                  />}</Show>}>
                  <Show when={managedPackage()} fallback={<Show when={detail()}>{(target) => <ExtensionDetail
                    target={target()}
                    ext={ext}
                    catalogVersion={catalog().version}
                    byId={byId}
                    busy={busy}
                    crumb={sectionLabel()}
                    errorFor={(id) => cardErr()[id]}
                    onBack={() => setDetail(null)}
                    onInstall={(e) => stageInstallFromDetail(e)}
                    onPackageAction={runPackageAction}
                    onUninstall={(r) => void onUninstall(r)}
                    onOpenEntry={(e) => openEntryDetail(e)}
                    cloudReady={cloudReady}
                    cloudRecovering={cloudRecovering}
                    onLogin={authState().status !== "logged-in" ? () => void window.api.auth.start() : undefined}
                    governance={governance}
                    onToggleState={runStateToggle}
                    curationStatus={statusOf}
                    nowIso={nowIso}
                    sessionViewFor={sessionViewFor}
                    sessionAvailable={() => !!sessionDirectory()}
                    sessionBusyFor={(id) => sessionBusy() === id}
                    onSessionToggle={runSessionToggle}
                  />}</Show>}>
                    {(pack) => <><Show when={runtimePlugins.rows().find(item => item.packageId === pack().packageId && item.scopeKey === (pack().effect?.projectPathHash ?? ""))}>{item => <RuntimePluginRow item={item()} status={projectionFor(ext.store.projections, item().packageId, item().scopeKey)} changed={refreshRuntimePlugins} />}</Show><InstalledPackageDetail pack={pack()} label={packLabel(pack())} crumb={sectionLabel()} cloudReady={cloudReady()} cloudRecovering={cloudRecovering()} description={managedDescription(pack())} ext={ext} directory={projectDir()} menu={<MoreMenu id={`manage:${pack().packageId}`} label={t("codepuppy.ext.packageManageName", { name: packLabel(pack()) })} items={packageMenu(pack())} />} error={packErr()[pack().packageId]} stagePrompt={stagePrompt()?.packageId === pack().packageId ? stagePrompt()!.action : undefined} onStagePromptConsumed={() => setStagePrompt(undefined)} onBack={() => setManagedPackageId(null)} onOpenEntity={(kind, name) => setEntity({ ref: { source: "package", kind, packageId: pack().packageId, scopeKey: pack().effect?.projectPathHash ?? "", name }, fromPackage: true })} engine={() => props.server()?.client.api} /></>}
                  </Show>
                  </Show>}>
                    {(current) => <EntityPage current={current} />}
                  </Show>
                }
              >
                {/* B11:导入失败行内呈现(文件夹 / 助手文件走这里;Git 与自定义连接器的失败落在各自窗口内) */}
                <Show when={importErr() && !importDialog()}>
                  <p class="codepuppy-ext-import-err">{importErr()}</p>
                </Show>
                <Show when={agentErr() && !agentPreview()}>
                  <p class="codepuppy-ext-import-err">{agentErr()}</p>
                </Show>
                <Show when={importBusy() && !importDialog()}>
                  <p class="codepuppy-ext-dnote">{t("codepuppy.ext.importing")}</p>
                </Show>

                <Show when={searching()} fallback={<>
                {/* ░░ 连接器 ░░ */}
                <Show when={section() === "connectors"}>
                  <PackageFeedback />
                  <Show when={runtimePlugins.error()}><p role="alert" class="codepuppy-ext-import-err">无法读取运行代码插件的状态，请重新打开定制中心。</p></Show>
                  <For each={runtimePlugins.rows().filter(item => !orderedPackages().some(pack => pack.packageId === item.packageId && (pack.effect?.projectPathHash ?? "") === item.scopeKey) && (!query().trim() || item.name.toLowerCase().includes(query().trim().toLowerCase())))}>{item => <RuntimePluginRow item={item} status={projectionFor(ext.store.projections, item.packageId, item.scopeKey)} changed={refreshRuntimePlugins} />}</For>
                  <Skeleton />
                  <Show when={unplacedCount() > 0}>
                  <InstalledGroup count={unplacedCount()}>
                    <div class="codepuppy-ext-grid" data-group="installed">
                      <For each={unplacedPackages()}>{(pack) => <InstalledPackageRow pack={pack} />}</For>
                      <For each={entityCards()}>{(card) => <EntityCardRow card={card} />}</For>
                      <For each={unplacedRows()}>{(row) => <InstalledRow row={row} />}</For>
                      <For each={nativeGlobal()}>{(row) => <NativeRow row={row} />}</For>
                    </div>
                  </InstalledGroup>
                  </Show>
                  {/* `#784` R1 Major:扩展包清单读不出时**不许**同时说「还没有安装」—— 两条互相矛盾的信息摆在一起,
                      用户会当成东西丢了而去重装,而重装会撞上同名拒绝。 */}
                  <Show
                    when={
                      ext.store.ready &&
                      !searching() &&
                      !packagesUnreadable() &&
                      runtimePlugins.rows().length === 0 &&
                      orderedPackages().length === 0 &&
                      installedPage().global.length === 0 &&
                      installedPage().project.length === 0 &&
                      nativeOnPage().length === 0
                    }
                  >
                    <p class="codepuppy-ext-man-empty">{t("codepuppy.ext.empty")}</p>
                  </Show>
                  <ProjectGroup />
                  <For each={connectorGroups()}>
                    {(g) => (
                      <Group id={g.cat} label={catLabel(g.cat)} count={g.items.length}>
                        <Grid items={g.items} group={g.cat} />
                      </Group>
                    )}
                  </For>
                  <Show when={connectorPackageViews().length > 0}>
                    <Group id="packages" label={t("codepuppy.ext.packageType")} count={connectorPackageViews().length}>
                      <div class="codepuppy-ext-grid" data-group="packages">
                        <For each={connectorPackageViews()}>
                          {(view) => (
                            <Show when={placedPack(view.catalogId)} keyed fallback={<PackageRow view={view} />}>
                              {(pack) => <InstalledPackageRow pack={pack} />}
                            </Show>
                          )}
                        </For>
                      </div>
                    </Group>
                  </Show>
                  {/* Code Puppy 云(原「云能力」页):灰显 ≠ 隐藏 —— 未登录 / 自带 Key 时可浏览,启用与发送被门控。 */}
                  <Show
                    when={browsableCloud().length > 0 || browsableCloudPackages().length > 0}
                  >
                    <Group
                      id="cloud"
                      label={t("codepuppy.ext.cat.cloud")}
                      count={browsableCloud().length + browsableCloudPackages().length}
                      aside={
                        <Show when={!cloudReady() && authState().status !== "logged-in"}>
                          <span class="codepuppy-ext-grp-aside">
                            {t("codepuppy.ext.cloudNeedAccount")}
                            <button class="codepuppy-ext-link" onClick={() => void window.api.auth.start()}>
                              {t("codepuppy.ext.packageLogin")}
                            </button>
                          </span>
                        </Show>
                      }
                    >
                      <div class="codepuppy-ext-grid" data-group="cloud">
                        <For each={browsableCloud()}>{(e) => <EntryRow e={e} dim={!cloudReady()} />}</For>
                        <For each={browsableCloudPackages()}>{(view) => <PackageRow view={view} dim={!cloudReady()} />}</For>
                      </div>
                    </Group>
                  </Show>
                  <Show when={browsable("bundle").length > 0}>
                    <Group id="bundles" label={t("codepuppy.ext.tabBundles")} count={browsable("bundle").length}>
                      <Grid items={browsable("bundle")} group="bundles" />
                    </Group>
                  </Show>
                  <NoMatches
                    when={
                      installedPage().global.length === 0 &&
                      installedPage().project.length === 0 &&
                      orderedPackages().length === 0 &&
                      connectorGroups().length === 0 &&
                      connectorPackageViews().length === 0 &&
                      browsableCloud().length === 0 &&
                      browsableCloudPackages().length === 0 &&
                      browsable("bundle").length === 0
                    }
                  />
                </Show>

                {/* ░░ 技能 ░░(0.3.7 r2 样张 #hub-skills-list):已安装 N(单个技能,项目的与全局的同组,来源标签区分)+ 推荐技能 N。 */}
                <Show when={section() === "skills"}>
                  <Skeleton />
                  <ChannelInstalled part="commands" />
                  <NativeRemovedGroup />
                  <RecommendedGroup />
                </Show>

                {/* ░░ 扩展包(#2000,样张 #shell-hub 第四类)░░ 整包只在这里:已安装(全局 / 当前项目)在上,推荐扩展包在下。 */}
                <Show when={section() === "packages"}>
                  <PackageFeedback />
                  {/* AC-12:扩展包清单还没读完 —— 说正在读取,不显示「0 个」也不说「还没有安装」。 */}
                  <Show when={installedPackages.loading && installedPackages() === undefined}>
                    <Group id="installed" label={t("codepuppy.ext.tabInstalled")} aside={<Badge tone="info"><Icon name="loader" size={12} />{t("codepuppy.ext.packagesReading")}</Badge>}>
                      <div class="codepuppy-ext-grid" data-packages-loading="" aria-busy="true" aria-label={t("codepuppy.ext.packagesReadingLabel")}>
                        <div class="codepuppy-ext-skel-row" />
                        <div class="codepuppy-ext-skel-row" />
                        <div class="codepuppy-ext-skel-row" />
                      </div>
                    </Group>
                  </Show>
                  <Show when={globalPackages().length > 0}>
                    <InstalledGroup count={globalPackages().length}>
                      <div class="codepuppy-ext-grid" data-group="installed">
                        <For each={globalPackages()}>{(pack) => <InstalledPackageRow pack={pack} />}</For>
                      </div>
                    </InstalledGroup>
                  </Show>
                  <Show when={projectDir() && projectPackages().length > 0}>
                    <InstalledGroup id="installed-project" label={`${t("codepuppy.ext.scopeProjectGroup")} · ${projectLabel(projectDir()!)}`} count={projectPackages().length}>
                      <div class="codepuppy-ext-grid" data-group="project">
                        <For each={projectPackages()}>{(pack) => <InstalledPackageRow pack={pack} />}</For>
                      </div>
                    </InstalledGroup>
                  </Show>
                  <RecommendedGroup />
                  <Show when={ext.store.ready && installedPackages()?.ok === true && globalPackages().length + projectPackages().length + recommendedPackages().length === 0}>
                    <p class="codepuppy-ext-man-empty">{t("codepuppy.ext.empty")}</p>
                  </Show>
                </Show>

                {/* ░░ 助手 ░░(样张 #hub-agents-list):已安装 N(单个助手;系统内置的标「系统内置」,不列内部档位助手)+ 推荐助手 N。 */}
                <Show when={section() === "agents"}>
                  <Skeleton />
                  <ChannelInstalled part="agents" />
                  <NativeRemovedGroup />
                  <RecommendedGroup />
                </Show>
                </>}>
                  <Show when={pageSearchCount() > 0}>
                    <div class="codepuppy-ext-grid" data-page-search-results={section()}>
                      <For each={searchPackageRows()}>{(pack) => <InstalledPackageRow pack={pack} />}</For>
                      <For each={entityCards()}>{(card) => <EntityCardRow card={card} />}</For>
                      <For each={installedPage().global}>{(row) => <InstalledRow row={row} />}</For>
                      <For each={installedPage().project}>{(row) => <InstalledRow row={row} />}</For>
                      <For each={pageSearchNative()}>{(row) => <NativeRow row={row} />}</For>
                      <For each={pageSearchAgents()}>{(agent) => <AgentRow a={agent} />}</For>
                      <For each={pageSearchCatalog().entries}>{(e) => <EntryRow e={e} dim={e.type === "cloud" && !cloudReady()} />}</For>
                      <For each={pageSearchCatalog().packages}>{(view) => <PackageRow view={view} dim={view.cloud && !cloudReady()} />}</For>
                      <For each={pageSearchFactory()}>{(name) => <FactorySkillRow name={name} />}</For>
                    </div>
                  </Show>
                  <Show when={section() === "skills" || section() === "agents"}>
                    <BuiltinControlsPanel
                      part={section() === "skills" ? "commands" : "agents"}
                      query={query()}
                      agents={ext.store.agents}
                      requestReload={() => ext.requestEngineReload("built-in policy changed")}
                      reloadAgents={ext.reloadAgents}
                      flash={flash}
                    />
                  </Show>
                  <Show when={crossSearchPackages().length || crossSearchAgents().length}>
                    <div class="codepuppy-ext-grid" data-local-search-results="">
                      <For each={crossSearchPackages()}>{pack => <InstalledPackageRow pack={pack} />}</For>
                      <For each={crossSearchAgents()}>{agent => <AgentRow a={agent} />}</For>
                    </div>
                  </Show>
                  <PluginSourceResults query={query().trim()}
                    localPackageIds={localSearchPackages().map(pack => pack.packageId)}
                    shownIds={pageSearchCatalog().packages.map((view) => view.catalogId)}
                    localMatchCount={pageSearchCount() + crossSearchPackages().length + crossSearchAgents().length} search={(value, progress) => {
                    const requestId = crypto.randomUUID()
                    const off = extIpc.onSourcesSearchProgress((id, result) => { if (id === requestId) progress?.(result) })
                    return extIpc.sourcesSearch(value, requestId).finally(off)
                  }}
                    install={installSourceChoice}
                    installedMenu={sourceInstalledMenu} />
                </Show>
              </Show>
            </div>
          </div>
        </div>

        {/* Install confirmation — staged by MCP/bundle 添加 or the plugin detail page. Backdrop/
            Escape cancel (alpha Dialog). Plugin confirms carry an explicit risk line (Q2). */}
        {/* #397:复审过期的启用显式确认(v6 稿态二;main 闸 code 驱动,确认后携标记重发 ——
            已装已启用不动,时钟仅用于该比较;取消 = 不启用,零副作用)。 */}
        <Dialog
          open={!!expiredConfirm()}
          onClose={() => setExpiredConfirm(null)}
          besideSidebar
          size="sm"
          title={t("codepuppy.ext.expiredConfirmTitle")}
          restoreFocus={() => hubAnchor}
          description={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.expiredConfirmBody", { date: expiredConfirmDate() })}</p>}
          footer={
            <>
              <Button variant="ghost" autofocus onClick={() => setExpiredConfirm(null)}>
                {t("codepuppy.ext.cancel")}
              </Button>
              <Button variant="primary" onClick={() => void proceedExpiredEnable()}>
                {t("codepuppy.ext.expiredConfirmGo")}
              </Button>
            </>
          }
        />
        <Dialog
          open={confirm.open()}
          onClose={confirm.close}
          dismissible={!confirmBusy() && !authzBusy()}
          busy={confirmBusy() || authzBusy()}
          besideSidebar
          size="sm"
          title={confirm.title()}
          restoreFocus={() => hubAnchor}
          footer={<InstallConfirmFooter confirm={confirm} />}
        >
          <InstallConfirmBody confirm={confirm} />
        </Dialog>

        {/* #348:独立授权框 —— skill 直装 / 更新扩权(无前置确认框的宿主)。busy 期间不可关
            (dismissible=false:IPC 无取消能力);取消零权威副作用、静默。 */}
        <ExtStandaloneAuthzDialog
          state={
            authz()?.host === "standalone"
              ? {
                  name: authz()!.entry.displayName,
                  isBundle: authz()!.entry.type === "bundle",
                  mode: authz()!.mode,
                  diffs: authz()!.diffs,
                }
              : null
          }
          busy={authzBusy()}
          onCancel={cancelAuthz}
          onConfirm={() => void confirmAuthz()}
          restoreFocus={() => hubAnchor}
        />

        {/* T6:导入输入弹窗(Git URL)。失败行内呈现于弹窗内(B11),成功 toast。 */}
        <Dialog
          open={!!importDialog()}
          onClose={() => {
            setImportDialog(null)
            setImportErr("")
          }}
          besideSidebar
          size="sm"
          title={t("codepuppy.ext.importGitTitle")}
          restoreFocus={() => hubAnchor}
          footer={
            <>
              <Button variant="ghost" onClick={() => setImportDialog(null)}>
                {t("codepuppy.ext.cancel")}
              </Button>
              <Button variant="primary" disabled={importBusy() || !importInput().trim()} onClick={() => void runImportDialog()}>
                {importBusy() ? t("codepuppy.ext.importing") : t("codepuppy.ext.importGo")}
              </Button>
            </>
          }
        >
          <div class="codepuppy-ext-confirm">
            <p class="codepuppy-ext-confirm-desc">
              {t("codepuppy.ext.importGitHint")}
            </p>
            <input
              class="codepuppy-ext-input codepuppy-mono"
              placeholder="https://github.com/owner/plugin-repository"
              value={importInput()}
              onInput={(ev) => setImportInput(ev.currentTarget.value)}
              onKeyDown={(ev) => {
                if (ev.key === "Enter" && importInput().trim() && !importBusy()) void runImportDialog()
              }}
            />
            <Show when={importErr()}>
              <p class="codepuppy-ext-import-err">{importErr()}</p>
            </Show>
          </div>
        </Dialog>

        {/* REQ-033:自定义连接器表单(校验主体在 main:命令/URL 白名单、env 值校验、密钥 file 化) */}
        <Dialog
          open={customMcpOpen()}
          onClose={() => setCustomMcpOpen(false)}
          besideSidebar
          size="sm"
          title={t("codepuppy.ext.customMcpTitle")}
          restoreFocus={() => hubAnchor}
          footer={
            <>
              <Button variant="ghost" onClick={() => setCustomMcpOpen(false)}>
                {t("codepuppy.ext.cancel")}
              </Button>
              <Button variant="primary" disabled={cmBusy() || !cmName().trim()} onClick={() => void runAddCustomMcp()}>
                {cmBusy() ? t("codepuppy.ext.importing") : t("codepuppy.ext.customMcpAdd")}
              </Button>
            </>
          }
        >
          <div class="codepuppy-ext-confirm">
            <p class="codepuppy-ext-confirm-desc">{t("codepuppy.ext.customMcpHint")}</p>
            <label class="codepuppy-ext-flabel">{t("codepuppy.ext.customMcpName")}
              <input class="codepuppy-ext-input codepuppy-mono" value={cmName()} onInput={(e) => setCmName(e.currentTarget.value)} placeholder="my-connector" />
            </label>
            <div class="codepuppy-gov-mode" style={{ margin: "8px 0" }}>
              <button data-on={cmType() === "local" ? "" : undefined} onClick={() => setCmType("local")}>{t("codepuppy.ext.customMcpTypeLocal")}</button>
              <button data-on={cmType() === "remote" ? "" : undefined} onClick={() => setCmType("remote")}>{t("codepuppy.ext.customMcpTypeRemote")}</button>
            </div>
            <Show when={cmType() === "local"} fallback={
              <label class="codepuppy-ext-flabel">{t("codepuppy.ext.customMcpUrl")}
                <input class="codepuppy-ext-input codepuppy-mono" value={cmUrl()} onInput={(e) => setCmUrl(e.currentTarget.value)} placeholder="https://mcp.example.com/sse" />
              </label>
            }>
              <label class="codepuppy-ext-flabel">{t("codepuppy.ext.customMcpCommand")}
                <input class="codepuppy-ext-input codepuppy-mono" value={cmCommand()} onInput={(e) => setCmCommand(e.currentTarget.value)} placeholder="npx -y @some/mcp-server@1.0.0" />
              </label>
            </Show>
            <label class="codepuppy-ext-flabel">{t("codepuppy.ext.customMcpEnv")}
              <textarea class="codepuppy-ext-input codepuppy-ext-textarea codepuppy-mono" rows="2" value={cmEnv()} onInput={(e) => setCmEnv(e.currentTarget.value)} />
            </label>
            <label class="codepuppy-ext-flabel">{t("codepuppy.ext.customMcpSecrets")}
              <textarea class="codepuppy-ext-input codepuppy-ext-textarea codepuppy-mono" rows="2" value={cmSecrets()} onInput={(e) => setCmSecrets(e.currentTarget.value)} />
            </label>
            <Show when={cmErr()}>
              <p class="codepuppy-ext-import-err">{cmErr()}</p>
            </Show>
          </div>
        </Dialog>

        <Dialog open={!!marketplace()} onClose={() => setMarketplace(null)} besideSidebar size="lg" title={t("codepuppy.ext.sourceMarketplaceTitle")} restoreFocus={() => hubAnchor}>
          <PluginSourceChoices candidates={marketplace()?.entries ?? []} install={installSourceChoice} installedMenu={sourceInstalledMenu} />
        </Dialog>

        {/* REQ-033:agent 导入映射预览(显式逐字段;不支持项 loud,确认才写入) */}
        <Dialog
          open={!!agentPreview()}
          onClose={() => setAgentPreview(null)}
          besideSidebar
          size="md"
          title={t("codepuppy.ext.importAgentTitle")}
          restoreFocus={() => hubAnchor}
          footer={
            <>
              <Button variant="ghost" onClick={() => setAgentPreview(null)}>
                {t("codepuppy.ext.cancel")}
              </Button>
              <Button variant="primary" disabled={agentBusy()} onClick={() => void runConfirmAgentImport()}>
                {agentBusy() ? t("codepuppy.ext.importing") : t("codepuppy.ext.importAgentConfirm")}
              </Button>
            </>
          }
        >
          <Show when={agentPreview()}>
            {(pv) => (
              <div class="codepuppy-ext-confirm">
                <p class="codepuppy-ext-confirm-desc">
                  <b>{pv().name}</b> · {t("codepuppy.ext.importAgentFormat")}:{pv().format}
                </p>
                <div class="codepuppy-ext-manage">
                  <For each={pv().mapping}>
                    {(m) => (
                      <div class="codepuppy-ext-man">
                        <span class="codepuppy-ext-man-name">
                          {m.source}
                          <span class="codepuppy-ext-chip">{m.target ?? t("codepuppy.ext.mapping.notMapped")}</span>
                        </span>
                        <small style={{ "margin-left": "auto", opacity: 0.7, "max-width": "60%" }}>{m.note}</small>
                      </div>
                    )}
                  </For>
                </div>
                <p class="codepuppy-ext-key-hint">{t("codepuppy.ext.importAgentMapNote")}</p>
                <Show when={agentErr()}>
                  <p class="codepuppy-ext-import-err">{agentErr()}</p>
                </Show>
              </div>
            )}
          </Show>
        </Dialog>
        <HostCodeConsentDialog />
        {/* keyed:关掉之后不再回读这一次的值(非 keyed 访问器在 Show 落下后再读会抛 stale read)。 */}
        <Show when={hubStage()?.kind === "api_key" ? (hubStage() as Extract<HubStage, { kind: "api_key" }>) : undefined} keyed>
          {(current) => { const stage = () => current; return (
            <PackageApiKeyDialog
              open
              packageId={stage().packageId}
              scopeKey={stage().scopeKey}
              componentId={stage().componentId}
              label={stage().label}
              keys={stage().keys}
              getKeyUrl={packageKeyUrl(stage().packageId, undefined, [])}
              prerequisite
              onClose={() => setHubStage(null)}
              onSaved={() => {
                const done = stage()
                setHubStage(null)
                // 一串里还缺授权就接着问(用户取消即停)。
                if (done.chain) void openHubStage(done.packageId, done.scopeKey, done.label, "prompt_oauth", true)
              }}
            />
          )}}
        </Show>
        <Show when={hubStage()?.kind === "oauth" ? (hubStage() as Extract<HubStage, { kind: "oauth" }>) : undefined} keyed>
          {(current) => { const stage = () => current; return (
            <PackageOAuthDialog
              open
              packageId={stage().packageId}
              scopeKey={stage().scopeKey}
              componentId={stage().componentId}
              label={stage().label}
              serviceName={stage().serviceName}
              authorize={ext.authorizeMcp}
              onClose={() => setHubStage(null)}
              onAuthorized={() => setHubStage(null)}
            />
          )}}
        </Show>
        <ExternalImportSheet
          open={externalImportOpen()}
          onOpenChange={setExternalImportOpen}
          scope={{ kind: "global" }}
          imported={() => void ext.refresh()}
        />
      </>
    </Show>
  )
}
