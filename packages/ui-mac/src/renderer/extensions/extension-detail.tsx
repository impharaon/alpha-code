import { packageSecretKind, packageSupportTierKey } from "./ext-package-presentation"
// Extension detail page (REQ-019 T2) — the hub's second-level page, rendered in place of the list
// when a card is clicked. Back button + Escape pop back to the list (the hub owns the Esc chain:
// detail → list → close). Generic skeleton contract:
// header (icon/name/source/license/version/「待核实」) → 简介 → type-specific slot → 数据边界 →
// 运行时依赖 → 所需密钥 → 操作区. T3 fills the type-specific blocks (tools[]/SKILL.md/hooks…);
// T4 upgrades 数据边界/依赖 to live which-checks.

import { createEffect, createMemo, createResource, createSignal, For, on, onCleanup, Show, type Accessor, type JSX } from "solid-js"
import { t } from "../i18n"
import type { CatalogEntry, CloudPipelineSpec, McpInstallSpec, PluginInstallSpec, SkillInstallSpec } from "./catalog-types"
import type { InstallReceipt, ExtInventory, InstalledPackageV1 } from "../../preload/types"
import type { PackageAuthorizationItemV1 } from "../../shared/package-admission"
import { Button } from "../codepuppy-ui/Button"
import { CodePuppySettingsTools, createToolsView } from "../codepuppy-ui/settings-tools"
import "../codepuppy-ui/settings.css"
import { hubRowFor, hubStateView, type ExtensionsApi, type HubAgent } from "./use-extensions"
import { CloudFormBox } from "./cloud-form-box"
import { extensionError, catalogDescription, iconFor, iconForRow, PackageLogo, sourceLabel, typeLabel, Svg, LockIc, HubIc, RowStatus } from "./ext-presentation"
import { EXTENSION_STAGE_COPY, packageCopy } from "./package-copy"
import { ExtGrantedCapRow } from "./ext-authz"
import { inventoryRowFor, inventoryInstallRow, ownershipRows, trustRows, runtimeSurfaceLabelKey, supportTierLabelKey, type PresentRow } from "./ext-inventory-present"
import { derivePackFacts, formatPackBytes } from "./ext-pack-facts"
import { isCodePuppyOfficeCatalogId, officeAdvisoryFor, retiredCommunityOfficeFor, type OfficeAdvisory } from "../../shared/office-advisories"
import { receiptArtifactFacts } from "../../shared/receipt-artifact-facts"
// #397 PR-B:策展呈现(签名摘要真源;curated 整段切换,uncurated 走旧真源,两真源不混排)。
import { CAPABILITY_LABEL_KEYS, SHELF_CHIP_KEYS, curatedOf, foldDomains, isArchived, isExpired, isSessionGrant } from "./ext-curation-view"
import type { SessionToggleView } from "./ext-session-toggle"
import type { CurationStatus } from "../../shared/catalog-curation"
import type { CatalogPackageViewV1 } from "../../shared/catalog-package-view"
import { installedPackagePresentation, packagePresentation, packageRetainedReasonKey } from "./ext-package-presentation"
import { PackageApiKeyDialog, PackageOAuthDialog, packageKeyUrl, type PackageSettingItem } from "./package-account-dialog"
import { extIpc, extensionsIpc } from "./ext-ipc"
import { extensionStatusWord } from "./extension-status-word"
import { InlineNotice, KeyValueCard, Sparkline, StatusIndicator, Tabs, type KeyValue } from "../design-system"
import { PackageStageStatus, stageStatusRows, type StageAction, type StageCredential } from "./package-stage"
import { projectionFor } from "./extension-status-client"
import { recoverHostCode } from "./runtime-plugins"
import type { ConnectorAuthFailure } from "../../shared/extension-status-projection"
import type { NativeSourceRowV1 } from "../../shared/native-source-view"
import { PackageCapabilitiesSection } from "./package-capabilities"
import { ConnectorCallLog } from "./connector-call-log"
import { callDuration, callKey, callTime, connectorCallReader, connectorCallStats, recentWeek } from "./connector-calls"
import type { ToolPolicyInventoryV1 } from "../../shared/tool-policy-wire"
import type { EngineApi } from "../../shared/engine-types"

/** What the detail page shows: a legacy catalog entry, a host-projected package, an engine agent
 *  (no catalog identity), or the injected platform cloud connector. */
export type DetailTarget =
  | { kind: "entry"; entry: CatalogEntry }
  | {
      kind: "package"
      view: CatalogPackageViewV1
      source: "builtin" | "cache" | "remote"
    }
  | { kind: "agent"; agent: HubAgent }

/** The installed graph owns this page, including after an account dialog is closed. */
/**
 * D6 片 6b(活稿 `#hub-native-manage`):本机文件条目的管理页 —— 与包管理页同一副返回、头部与「关于」;
 * 来源写「本机文件」与完整路径,生效范围按目录写「我的所有项目」/「仅当前项目」,没有版本与账户;
 * 连接器另带现有的「权限」段(同一工具策略编辑入口)。头部「…」与列表同一个菜单。
 */
export function NativeSourceDetail(props: {
  row: NativeSourceRowV1
  label: string
  description: string
  status?: JSX.Element
  directory?: string
  menu: JSX.Element
  error?: string
  crumb?: string
  onBack: () => void
}) {
  const [editingPolicy, setEditingPolicy] = createSignal(false)
  const [policy] = createResource(
    () => (props.row.kind === "mcp" ? props.directory : undefined),
    (directory) => window.api.toolPolicy.inventory({ directory }),
  )
  const toolStates = () => {
    const result = policy()
    if (!result?.ok) return []
    return result.inventory.services
      .filter((service) => service.source === "mcp" && service.origin === props.row.entry)
      .flatMap((service) => service.tools.map((tool) => tool.effective.state))
  }
  const policyText = () => {
    const states = toolStates()
    if (!states.length) return t("codepuppy.ext.packagePolicyUnavailable")
    return [...new Set(states)]
      .map((state) => (state === "ask" ? t("codepuppy.ext.packageAskEachTime") : state === "enabled" ? t("codepuppy.settings.toolsStateEnabled") : t("codepuppy.settings.toolsStateDisabled")))
      .join(" · ")
  }
  return (
    <div class="codepuppy-ext-detail" data-native-detail={props.row.file}>
      <nav class="codepuppy-ext-crumbs">
        <button class="codepuppy-ext-crumb-link" onClick={props.onBack}>
          <HubIc name="left" size={14} />
          {props.crumb ?? t("codepuppy.ext.back")}
        </button>
      </nav>
      <header class="codepuppy-ext-dhead">
        <span class="codepuppy-ext-dhead-ic">{props.row.kind === "command" ? "/" : props.row.kind === "mcp" ? <HubIc name="db" size={18} /> : (props.row.entry[0] ?? "?").toUpperCase()}</span>
        <div class="codepuppy-ext-dhead-body">
          <div class="codepuppy-ext-dhead-t">
            <h2>{props.label}</h2>
          </div>
          <p class="codepuppy-ext-dabout">{props.description}</p>
        </div>
        {props.status}
        <div class="codepuppy-ext-dhead-act">{props.menu}</div>
      </header>
      <Show when={props.row.kind === "mcp"}>
        <section class="codepuppy-ext-kv-sec">
          <h3>{t("codepuppy.ext.packagePermissions")}</h3>
          <div class="codepuppy-ext-kv-row">
            <span class="k">{t("codepuppy.ext.packageUseTools")}</span>
            <span class="v">
              <Show when={toolStates().length} fallback={policyText()}>
                {t("codepuppy.settings.toolsServiceSummary", { count: toolStates().length })}
                <small>{policyText()}</small>
              </Show>
            </span>
            <span class="act">
              <button class="codepuppy-ext-add" data-variant="ghost" onClick={() => setEditingPolicy(!editingPolicy())}>
                {t("codepuppy.ext.packageChange")}
              </button>
            </span>
          </div>
          <Show when={editingPolicy()}>
            <CodePuppySettingsTools open active directory={props.directory} api={window.api.toolPolicy} />
          </Show>
        </section>
      </Show>
      <section class="codepuppy-ext-kv-sec">
        <h3>{t("codepuppy.ext.packageAbout")}</h3>
        <div class="codepuppy-ext-kv-row">
          <span class="k">{t("codepuppy.ext.packageIncludes")}</span>
          <span class="v">{t("codepuppy.ext.packageComponentCount", { count: 1, kind: typeLabel(props.row.kind) })}</span>
        </div>
        <div class="codepuppy-ext-kv-row">
          <span class="k">{t("codepuppy.ext.packageSource")}</span>
          <span class="v" data-native-source-path="">
            {t("codepuppy.ext.nativeSourceValue")}
            <small>{props.row.file}</small>
          </span>
        </div>
        <div class="codepuppy-ext-kv-row">
          <span class="k">{t("codepuppy.ext.packageEffect")}</span>
          <span class="v">{t(props.row.scope === "project" ? "codepuppy.ext.packageEffectProject" : "codepuppy.ext.packageEffectAll")}</span>
        </div>
      </section>
      <Show when={props.error}>
        <p role="alert">{props.error}</p>
      </Show>
    </div>
  )
}

export function InstalledPackageDetail(props: {
  pack: InstalledPackageV1
  label: string
  /** 名称下那一行说明:与列表行同一来源(目录视图 → 目录条目 → 组成类型)。 */
  description?: string
  ext: ExtensionsApi
  directory?: string
  menu: JSX.Element
  error?: string
  /** 返回的去处(来源页签名),冻结稿 `#hub-manage` 的「‹ 连接器」。 */
  crumb?: string
  /** 云表单的放行与「为什么不能点」(与目录云条目同一条门控)。 */
  cloudReady?: boolean
  cloudRecovering?: boolean
  /** #1994 §4.3.3:刚装完、缺密钥 / 缺授权 ⇒ 进页即打开对应的对话框(一次)。 */
  stagePrompt?: "prompt_api_key" | "prompt_oauth"
  onStagePromptConsumed?: () => void
  onBack: () => void
  /** #2000「调用记录」页读引擎存着的工具调用。 */
  engine?: () => EngineApi | undefined
}) {
  const presentation = () => installedPackagePresentation(props.pack)
  // §4.5 / R8:目录视图只管说明(没有 = null);已安装的能力只读包账本(读不出 = null,退回目录视图)。
  const [catalogView] = createResource(
    () => props.pack.packageId,
    (packageId) => extIpc.packageDetail(packageId),
  )
  const [capabilities] = createResource(
    () => ({ packageId: props.pack.packageId, digest: props.pack.installedGraphDigest, scope: props.pack.effect ? { project: props.pack.effect.projectPath } : ("global" as const) }),
    (input) => extIpc.installedCapabilities(input.packageId, input.scope),
  )
  const view = () => (catalogView.error ? null : (catalogView() ?? null))
  const [authorization, { refetch }] = createResource(
    () => `${props.pack.packageId}:${JSON.stringify(props.ext.store.mcp)}`,
    () => extIpc.packageAuthorization(props.pack.packageId),
  )
  const items = () => {
    const value = authorization()
    return value?.ok ? value.items : []
  }
  const [editingPolicy, setEditingPolicy] = createSignal(false)
  const [policy] = createResource(
    () => props.directory,
    (directory) => window.api.toolPolicy.inventory({ directory }),
  )
  const toolStates = () => {
    const result = policy()
    if (!result?.ok) return []
    return result.inventory.services
      .filter((service) =>
        props.pack.components.some(
          (component) => component.kind === service.source && component.name === service.origin,
        ),
      )
      .flatMap((service) => service.tools.map((tool) => tool.effective.state))
  }
  const policyText = () => {
    const states = toolStates()
    if (!states.length) return t("codepuppy.ext.packagePolicyUnavailable")
    return [...new Set(states)]
      .map((state) =>
        state === "ask"
          ? t("codepuppy.ext.packageAskEachTime")
          : state === "enabled"
            ? t("codepuppy.settings.toolsStateEnabled")
            : t("codepuppy.settings.toolsStateDisabled"),
      )
      .join(" · ")
  }
  // ── #1994 §4.3.3:两行状态(账户 / 密钥 · 工具连接)与安装后的密钥 / 授权对话框,只读 main 的投影 ──
  const scopeKey = () => props.pack.effect?.projectPathHash ?? ""
  const stageStatus = () => projectionFor(props.ext.store.projections, props.pack.packageId, scopeKey())
  const credential = (): StageCredential =>
    items().some((item) => item.kind === "secret") ? "api_key" : items().some((item) => item.kind === "mcp-oauth") ? "oauth" : undefined
  const stageShown = () => { const status = stageStatus(); return !!status && stageStatusRows(status, credential()).length > 0 }
  // chain:安装后带出来的那一串 —— 存完 / 授权完再看投影,还缺就接着问下一个(用户取消即停)。
  type StageDialog =
    | { kind: "api_key"; prerequisite: boolean; componentId?: string; keys: readonly { id: string; label: string }[]; settings?: boolean; chain?: boolean }
    | { kind: "oauth"; componentId?: string; serviceName: string; failure?: ConnectorAuthFailure; chain?: boolean }
  const [stageDialog, setStageDialog] = createSignal<StageDialog | null>(null)
  const [stageBusy, setStageBusy] = createSignal<StageAction>()
  // 重连 / 重试没成:在两行状态下面说一句连接没成(#2000 UX-13),不说成授权失败。
  const [stageError, setStageError] = createSignal("")
  const stageKey = (componentId?: string) => ({ packageId: props.pack.packageId, scopeKey: scopeKey(), ...(componentId ? { componentId } : {}) })
  const openKeyDialog = (prerequisite: boolean, chain = false) => {
    const missing = stageStatus()?.components.find((component) => component.auth.kind === "needs_api_key")
    const keys = missing?.auth.kind === "needs_api_key" ? missing.auth.missingKeys : items().flatMap((item) => (item.kind === "secret" ? [{ id: item.prerequisiteId, label: item.label }] : []))
    if (keys.length) setStageDialog({ kind: "api_key", prerequisite, componentId: missing?.componentId, keys, ...(chain ? { chain } : {}) })
  }
  const openOAuthDialog = (options: { failure?: ConnectorAuthFailure; chain?: boolean } = {}) => {
    const oauth = items().filter((item) => item.kind === "mcp-oauth")
    const target = oauth.find((item) => item.kind === "mcp-oauth" && !item.authenticated) ?? oauth[0]
    if (target) return void setStageDialog({ kind: "oauth", componentId: target.componentId, serviceName: target.serviceName, ...options })
    // #2000:没在包里声明账户、连上时服务方才要求登录的远程连接器(如 blender-bridge):按投影里要授权的那个连接器走同一个对话框。
    const live = stageStatus()?.components.find((component) => component.kind === "mcp" && component.name && (component.auth.kind === "needs_auth" || component.auth.kind === "auth_expired" || component.auth.kind === "client_config_error"))
    if (live?.name) setStageDialog({ kind: "oauth", componentId: live.componentId, serviceName: live.name, ...options })
  }
  // #2000 UX-03:账户段的「填写 / 更换」「配置」「登录」打开与安装后、列表行上同一组对话框;设置与版本也经 main 同一个写口。
  const settingItems = () => items().filter((item): item is PackageSettingItem => item.kind === "option" || item.kind === "mcp-version")
  const openAccount = (item: PackageAuthorizationItemV1) => {
    if (item.kind === "secret")
      return void setStageDialog({ kind: "api_key", prerequisite: !item.saved && stageStatus()?.display.state === "needs_config", componentId: item.componentId, keys: [{ id: item.prerequisiteId, label: item.label }] })
    if (item.kind === "option" || item.kind === "mcp-version") return void setStageDialog({ kind: "api_key", prerequisite: false, keys: [], settings: true })
    if (item.kind === "mcp-oauth") setStageDialog({ kind: "oauth", componentId: item.componentId, serviceName: item.serviceName })
  }
  // 连接器版本建议、设置的当前值由 main 推来:开着的对话框跟着更新(用户动过的输入不被覆盖)。
  onCleanup(extIpc.onHubViewChanged(() => void refetch()))
  // R1 #12:这一串里已经处理过的组件(同一组件不在一串里问两遍,哪怕投影还没跟上)。
  const chainDone = new Set<string>()
  const continueChain = async (done: string) => {
    chainDone.add(done)
    const [fresh] = await Promise.all([extensionsIpc()?.status({ id: props.pack.packageId }).catch(() => undefined), refetch()])
    const status = fresh?.find((item) => item.packageId === props.pack.packageId && item.scopeKey === scopeKey())
    if (!status || stageDialog()) return
    const key = status.components.find((component) => component.auth.kind === "needs_api_key" && !chainDone.has(`api_key:${component.componentId}`))
    if (key?.auth.kind === "needs_api_key" && key.auth.missingKeys.length)
      return void setStageDialog({ kind: "api_key", prerequisite: true, componentId: key.componentId, keys: key.auth.missingKeys, chain: true })
    const oauth = status.components.find((component) => (component.auth.kind === "needs_auth" || component.auth.kind === "auth_expired") && !chainDone.has(`oauth:${component.componentId}`))
    const item = oauth ? items().find((entry) => entry.kind === "mcp-oauth" && entry.componentId === oauth.componentId) : undefined
    if (item?.kind === "mcp-oauth") setStageDialog({ kind: "oauth", componentId: item.componentId, serviceName: item.serviceName, chain: true })
    else if (oauth?.kind === "mcp" && oauth.name) setStageDialog({ kind: "oauth", componentId: oauth.componentId, serviceName: oauth.name, chain: true })
  }
  const clientFailure = (): ConnectorAuthFailure | undefined => {
    const failed = stageStatus()?.components.find((component) => component.auth.kind === "client_config_error")
    return failed?.auth.kind === "client_config_error" ? { code: failed.auth.code as ConnectorAuthFailure["code"], message: failed.auth.message } : undefined
  }
  const runStageAction = async (action: StageAction) => {
    if (stageBusy()) return
    if (action === "configure") return openKeyDialog(stageStatus()?.display.state === "needs_config")
    if (action === "authorize" || action === "reauthorize") return openOAuthDialog()
    if (action === "reset_auth") return openOAuthDialog({ failure: clientFailure() })
    if (action === "copy_diagnostic") {
      const failure = clientFailure()
      if (!failure || !navigator.clipboard) return false
      // 复制成功才在按钮上回一句「诊断码已复制」(#2000 UX-13)。
      return navigator.clipboard.writeText(`${failure.code}${failure.message ? `: ${failure.message}` : ""}`).then(() => true, () => false)
    }
    setStageBusy(action)
    setStageError("")
    try {
      const status = stageStatus()
      const isolatedPlugin = status?.components.some((component) => component.kind === "opencode-plugin" && component.loaded === "tripped")
      if (action === "retry" && isolatedPlugin) {
        const failure = await recoverHostCode({ packageId: props.pack.packageId, scopeKey: scopeKey(), projectPath: props.pack.effect?.projectPath }, "retry")
        if (failure) setStageError(failure)
      } else {
        const result = await extensionsIpc()?.reconnect(stageKey()).catch(() => undefined)
        if (!result?.ok) setStageError(t("codepuppy.ext.reconnectFailed"))
      }
    } finally {
      setStageBusy(undefined)
    }
  }
  // 刚装完:main 的投影已说缺密钥 / 缺授权 ⇒ 打开对应的对话框(只一次)。
  createEffect(
    on(
      () => [props.stagePrompt, stageStatus()?.revision, items().length] as const,
      ([prompt]) => {
        if (!prompt || stageDialog() || authorization.loading) return
        chainDone.clear()
        if (prompt === "prompt_api_key") openKeyDialog(true, true)
        else openOAuthDialog({ chain: true })
        if (stageDialog()) props.onStagePromptConsumed?.()
      },
    ),
  )
  // 有了两行状态,账户段里授权与「未填」的密钥交给它;已填的密钥、设置与版本仍在账户段里改。
  const accountItems = () => (stageShown() ? items().filter((item) => item.kind !== "mcp-oauth" && !(item.kind === "secret" && !item.saved)) : items())
  const headerWord = () => { const status = stageStatus(); return status ? extensionStatusWord(status) : undefined }
  const toolsView = createToolsView()
  createEffect(() => toolsView.setScope(props.pack.effect?.kind === "project" ? "location" : "user"))
  const [detailTab, setDetailTab] = createSignal<"tools" | "settings" | "calls">("tools")
  // 「测试连接」= 已启用且连着工具时的重连;点过之后在连接进行中一直转圈,落定后放下。
  const testable = () => { const status = stageStatus(); return !!status && status.display.state === "enabled" && status.display.actions.includes("reconnect") || testHeld() }
  const [testHeld, setTestHeld] = createSignal(false)
  const settling = () => { const status = stageStatus(); return !!status && (status.operation.kind !== "idle" || status.display.state === "connecting") }
  createEffect(() => { if (testHeld() && stageBusy() === undefined && !settling()) setTestHeld(false) })
  const hasTools = () => props.pack.components.some((component) => component.kind === "mcp")
  // #2000(样张 #shell-hub-detail):工具数、本周调用(总数、七天走势与每个工具)、平均用时、最近使用 —— 调用的数与「调用记录」
  // 同一份引擎调用记录,只读详情所在目录里本周(今天和之前六天)的对话,一次读完;离开详情就停。没有的数不显示。
  const callOrigins = createMemo(() => props.pack.components.filter((component) => component.kind === "mcp").map((component) => component.name), [], { equals: (a, b) => a.join("\n") === b.join("\n") })
  let statsReading: AbortController | undefined
  onCleanup(() => statsReading?.abort())
  createEffect(() => { if (detailTab() !== "calls") statsReading?.abort() })
  const [callStats] = createResource(
    () => {
      const api = props.engine?.()
      return detailTab() === "calls" && api && callOrigins().length > 0 ? { api, directory: props.directory, origins: callOrigins() } : undefined
    },
    async (input) => {
      statsReading?.abort()
      const own = (statsReading = new AbortController())
      const days = recentWeek(Date.now())
      const read = await connectorCallReader(input.api, { directory: input.directory, origins: new Set(input.origins) }).read({ since: days[0] }, own.signal).catch(() => undefined)
      return read ? connectorCallStats(read.calls, days) : undefined
    },
  )
  const callFigures = (): KeyValue[] => {
    const stats = callStats.latest
    const tools = toolCount()
    return [
      ...(tools !== undefined ? [{ label: t("codepuppy.ext.toolsCount"), value: <span class="num" data-detail-figure="tools">{tools}</span> }] : []),
      ...(!stats ? [] : figuresOf(stats)),
    ]
  }
  const figuresOf = (stats: ReturnType<typeof connectorCallStats>): KeyValue[] => {
    return [
      ...(stats.week > 0
        ? [{
            label: t("codepuppy.settings.toolsColumnWeekCalls"),
            value: (
              <>
                <span class="num" data-detail-figure="week">{stats.week}</span>
                <Sparkline values={stats.daily} width={64} height={18} label={t("codepuppy.ext.callsDaily", { values: stats.daily.join(" · ") })} />
              </>
            ),
          }]
        : []),
      ...(stats.averageMs !== undefined ? [{ label: t("codepuppy.ext.callsAverage"), value: <span class="num" data-detail-figure="average">{callDuration(stats.averageMs)}</span> }] : []),
      ...(stats.latest !== undefined ? [{ label: t("codepuppy.ext.callsLatest"), value: <span data-detail-figure="latest">{callTime(stats.latest)}</span> }] : []),
    ]
  }
  // 工具表的「本周调用」列:本周有调用才有这一列。
  const weeklyCalls = () => {
    const stats = callStats.latest
    return stats && stats.week > 0 ? (tool: { identity: { origin: string; name: string } }) => stats.byTool.get(callKey(tool.identity.origin, tool.identity.name)) ?? 0 : undefined
  }
  // 工具页读到清单时记下:这个连接器有几个工具(清单里还没有它的服务 ⇒ 不知道,不显示),以及服务端给的工具显示名(title),
  // 调用记录与工具表一致。
  const [toolTitles, setToolTitles] = createSignal<ReadonlyMap<string, string>>(new Map())
  const [toolCount, setToolCount] = createSignal<number | undefined>()
  const rememberInventory = (inventory: ToolPolicyInventoryV1) => {
    const own = inventory.services.filter((service) => props.pack.components.some((component) => component.kind === service.source && component.name === service.origin))
    setToolCount(own.length > 0 ? own.reduce((sum, service) => sum + service.tools.length, 0) : undefined)
    setToolTitles(new Map(inventory.services.flatMap((service) => service.tools.flatMap((tool) => (tool.title ? [[callKey(tool.identity.origin, tool.identity.name), tool.title] as const] : [])))))
  }
  const settingsPage = () => (
    <div data-detail-tab="settings">
      {/* 只有带账户 / 凭据的包才画账户段:本地连接器没有账户,读不到状态也无话可说(冻结稿 #hub-manage 不画)。 */}
      <Show when={!authorization.loading && accountItems().length > 0}>
        <section class="codepuppy-ext-kv-sec">
          <h3>{t("codepuppy.ext.packageAccounts")}</h3>
          <For each={accountItems()}>
            {(item) => (
              <div class="codepuppy-ext-kv-row">
                <span class="k">
                  {item.kind === "mcp-version" ? t("codepuppy.ext.packageVersion", { name: item.label }) : item.kind === "option" ? item.label : t(item.kind === "secret" ? (packageSecretKind(props.pack.packageId, item.prerequisiteId) === "sqlite" ? "codepuppy.ext.packageSqliteAddress" : "codepuppy.ext.packageToken") : "codepuppy.ext.packageAccount", {
                    name: props.label,
                  })}
                </span>
                <span class="v">
                  {item.kind === "mcp-version" ? item.value || item.token : item.kind === "option" ? item.configured ? String(item.value ?? "••••") : "—" : item.kind === "secret"
                    ? t(item.saved ? "codepuppy.ext.packageTokenSaved" : packageSecretKind(props.pack.packageId, item.prerequisiteId) === "sqlite" ? "codepuppy.ext.packagePendingSqliteAddress" : "codepuppy.ext.packagePendingToken")
                    : item.kind === "mcp-oauth"
                      ? t(item.authenticated ? "codepuppy.ext.packageAccountReady" : "codepuppy.ext.packagePendingLogin")
                      : t(item.ready ? "codepuppy.ext.packageAccountReady" : "codepuppy.ext.packagePendingLogin")}
                  <Show when={item.kind === "mcp-oauth" && !item.authenticated}>
                    <small>{t("codepuppy.ext.packageLoginBrowser", { name: props.label })}</small>
                  </Show>
                </span>
                <Show when={item.kind !== "connection"}>
                  <span class="act">
                    <button
                      class="codepuppy-ext-add"
                      data-package-secret={item.kind === "secret" ? "" : undefined}
                      data-package-login={item.kind === "mcp-oauth" ? "" : undefined}
                      onClick={() => openAccount(item)}
                    >
                      {item.kind === "option" || item.kind === "mcp-version" ? t("codepuppy.ext.packageConfigure") : item.kind === "secret"
                        ? t(item.saved ? "codepuppy.ext.packageChangeToken" : packageSecretKind(props.pack.packageId, item.prerequisiteId) === "sqlite" ? "codepuppy.ext.packageFillSqliteAddress" : "codepuppy.ext.packageFillToken")
                        : t(
                            item.kind === "mcp-oauth" && item.authenticated
                              ? "codepuppy.ext.packageRelogin"
                              : "codepuppy.ext.packageLogin",
                          )}
                    </button>
                  </span>
                </Show>
              </div>
            )}
          </For>
        </section>
      </Show>
      <Show when={!catalogView.loading && !capabilities.loading}>
        <PackageCapabilitiesSection
          packageId={props.pack.packageId}
          view={view()}
          catalogSourced={props.pack.source ? props.pack.source.kind === "catalog" : props.pack.origin === "catalog"}
          installed={capabilities.error ? undefined : (capabilities() ?? undefined)}
          inventory={(() => { const result = policy.error ? undefined : policy(); return result?.ok ? result.inventory : undefined })()}
          directory={props.directory}
          cloudReady={props.cloudReady ?? false}
          cloudRecovering={props.cloudRecovering ?? false}
        />
      </Show>
      <section class="codepuppy-ext-kv-sec">
        <h3>{t("codepuppy.ext.packageAbout")}</h3>
        <div class="codepuppy-ext-kv-row">
          <span class="k">{t("codepuppy.ext.packageSource")}</span>
          <span class="v">
            {t(presentation().sourceKey)}
            <Show when={presentation().sourceDetail}>{(detail) => <small>{detail()}</small>}</Show>
          </span>
        </div>
        <Show when={presentation().upstream}>
          {(upstream) => (
            <div class="codepuppy-ext-kv-row" data-package-upstream>
              <span class="k">{t("codepuppy.ext.packageUpstream")}</span>
              <span class="v">
                {t(upstream().key)}
                <Show when={upstream().detail}>{(detail) => <small>{detail()}</small>}</Show>
              </span>
            </div>
          )}
        </Show>
        <div class="codepuppy-ext-kv-row">
          <span class="k">{t("codepuppy.ext.detailVersion")}</span>
          <span class="v">{props.pack.version}</span>
        </div>
        <div class="codepuppy-ext-kv-row">
          <span class="k">{t("codepuppy.ext.packageEffect")}</span>
          <span class="v">{t(props.pack.effect ? "codepuppy.ext.packageEffectProject" : "codepuppy.ext.packageEffectAll")}</span>
        </div>
        <For each={presentation().notRunning}>
          {(item) => (
            <div class="codepuppy-ext-kv-row">
              <span class="k">{item.sourceName}</span>
              <span class="v">{t("codepuppy.ext.packageEnableFailed", { reason: t(item.reasonKey) })}</span>
            </div>
          )}
        </For>
      </section>
    </div>
  )
  return (
    <div class="codepuppy-ext-detail" data-package-detail={props.pack.packageId}>
      <nav class="codepuppy-ext-crumbs">
        <button class="codepuppy-ext-crumb-link" onClick={props.onBack}>
          <HubIc name="left" size={14} />
          {props.crumb ?? t("codepuppy.ext.back")}
        </button>
      </nav>
      {/* #2000(样张 #hub-stage-status):页头 = 图标、名称 + 状态词、主机与来源一行、「测试连接」与「⋯」。 */}
      <header class="codepuppy-ext-dhead">
        <span class="codepuppy-ext-dhead-ic">
          <PackageLogo fallback={props.label} />
        </span>
        <div class="codepuppy-ext-dhead-body">
          <div class="codepuppy-ext-dhead-t">
            {/* #1908:从左栏 / ⌘K 指向一个包时焦点落在这里(管理页的起点),读屏先读到包名。 */}
            <h2 tabindex="-1" data-manage-heading>{props.label}</h2>
            {/* #2000:名称旁的状态词与列表、左栏、问题入口同一张表,只读投影。 */}
            <Show when={headerWord()}>
              {(word) => (
                <span data-detail-status={word().state}>
                  <StatusIndicator status={word().tone} label={word().text} variant="pill" />
                </span>
              )}
            </Show>
          </div>
          <p class="codepuppy-ext-dabout" data-detail-sub="">
            <Show when={props.pack.remoteHosts?.[0]}>{(host) => <span data-detail-host="">{host()}</span>}</Show>
            <span>{t(presentation().sourceKey)}</span>
          </p>
          <p class="codepuppy-ext-dabout">{props.description ?? packageCopy(view()?.presentation ?? undefined)?.description}</p>
        </div>
        <div class="codepuppy-ext-dhead-act">
          <Show when={testable()}>
            <Button
              size="sm"
              variant="secondary"
              data-detail-test-connection=""
              loading={stageBusy() === "reconnect" || (testHeld() && settling())}
              onClick={() => {
                void runStageAction("reconnect")
                setTestHeld(true)
              }}
            >
              {EXTENSION_STAGE_COPY.testConnection}
            </Button>
          </Show>
          {props.menu}
        </div>
      </header>
      <Show when={stageStatus()}>
        {(status) => <PackageStageStatus status={status()} credential={credential()} busy={stageBusy()} onAction={(action) => runStageAction(action)} hideTest />}
      </Show>
      <Show when={stageError()}>{(message) => <div data-stage-error=""><InlineNotice tone="error">{message()}</InlineNotice></div>}</Show>
      {/* #2000(样张 #hub-stage-status / #hub-stage-enabled):「工具」「设置」「调用记录」三页,取代原来的账户 / 权限 / 能力 / 关于四段。
          包里没有工具(只有技能、助手)就没有「工具」页,直接是设置。 */}
      <Show when={hasTools()} fallback={settingsPage()}>
        <Show when={callFigures().length > 0}>
          <div data-detail-figures="">
            <KeyValueCard items={callFigures()} />
          </div>
        </Show>
        <Tabs
          label={props.label}
          value={detailTab()}
          onChange={setDetailTab}
          items={[
            {
              value: "tools",
              label: "工具",
              content: () => (
                <div data-detail-tab="tools">
                  <CodePuppySettingsTools
                    open
                    active={detailTab() === "tools"}
                    directory={props.directory}
                    api={window.api.toolPolicy}
                    view={toolsView}
                    onlyServices={(service) => props.pack.components.some((component) => component.kind === service.source && component.name === service.origin)}
                    onInventory={rememberInventory}
                    callsThisWeek={weeklyCalls()}
                  />
                </div>
              ),
            },
            { value: "settings", label: "设置", content: settingsPage },
            {
              value: "calls",
              label: t("codepuppy.ext.calls"),
              content: () => (
                <ConnectorCallLog
                  active={detailTab() === "calls"}
                  engine={() => props.engine?.()}
                  directory={props.directory}
                  origins={callOrigins()}
                  toolName={(origin, name) => toolTitles().get(callKey(origin, name)) ?? name}
                />
              ),
            },
          ]}
        />
      </Show>
      <Show when={props.error}>
        <p role="alert">{props.error}</p>
      </Show>
      {/* keyed:对话框拿到的是这一次的值,关掉之后不再回读(非 keyed 的访问器在 Show 落下后再读会抛 stale read)。 */}
      <Show when={stageDialog()?.kind === "api_key" ? (stageDialog() as Extract<StageDialog, { kind: "api_key" }>) : undefined} keyed>
        {(current) => { const dialog = () => current; return (
          <PackageApiKeyDialog
            open
            packageId={props.pack.packageId}
            scopeKey={scopeKey()}
            componentId={dialog().componentId}
            label={props.label}
            keys={dialog().keys}
            settings={dialog().settings ? settingItems() : undefined}
            getKeyUrl={packageKeyUrl(props.pack.packageId, props.pack.source, items())}
            prerequisite={dialog().prerequisite}
            onClose={() => setStageDialog(null)}
            onSaved={() => void (dialog().chain ? continueChain(`api_key:${dialog().componentId ?? ""}`) : refetch())}
          />
        )}}
      </Show>
      <Show when={stageDialog()?.kind === "oauth" ? (stageDialog() as Extract<StageDialog, { kind: "oauth" }>) : undefined} keyed>
        {(current) => { const dialog = () => current; return (
          <PackageOAuthDialog
            open
            packageId={props.pack.packageId}
            scopeKey={scopeKey()}
            componentId={dialog().componentId}
            label={props.label}
            serviceName={dialog().serviceName}
            failure={dialog().failure}
            authorize={props.ext.authorizeMcp}
            onClose={() => setStageDialog(null)}
            onAuthorized={() => void (dialog().chain ? continueChain(`oauth:${dialog().componentId ?? ""}`) : refetch())}
          />
        )}}
      </Show>
    </div>
  )
}

function mcpSpec(e: CatalogEntry): McpInstallSpec | undefined {
  return e.installSpec?.kind === "mcp" ? e.installSpec : undefined
}
function skillSpec(e: CatalogEntry): SkillInstallSpec | undefined {
  return e.installSpec?.kind === "skill" ? e.installSpec : undefined
}
function pluginSpec(e: CatalogEntry): PluginInstallSpec | undefined {
  return e.installSpec?.kind === "plugin" ? e.installSpec : undefined
}
function cloudSpec(e: CatalogEntry): CloudPipelineSpec | undefined {
  return e.installSpec?.kind === "cloud" ? e.installSpec : undefined
}
function verifyText(e: CatalogEntry): string | undefined {
  return e._verify ?? e.installSpec?._verify
}
/** REQ-105(#197):归档连接器 advisory(Word/PPT 上游 2026-03-03 归档)——详情页显式警示。 */
function advisoryOf(e: CatalogEntry): OfficeAdvisory | undefined {
  return officeAdvisoryFor({ id: e.id, name: e.name })
}
/** REQ-135:the stale signed snapshot may still expose this card; presentation must say retired. */
function isRetiredCommunityOffice(e: CatalogEntry): boolean {
  return retiredCommunityOfficeFor({ id: e.id, name: e.name }) !== undefined
}
function hostOf(url: string | undefined): string {
  if (!url) return ""
  try {
    return new URL(url).host
  } catch {
    return url
  }
}

const Section = (p: { title: string; children: JSX.Element }) => (
  <section class="codepuppy-ext-dsec">
    <h3 class="codepuppy-ext-dsec-t">{p.title}</h3>
    {p.children}
  </section>
)

/** #1595 AC2:目录里的秒数换算成「约 N 分钟」(至少 1 分钟)。 */
export function cloudMaxRunMinutes(seconds: number): number {
  return Math.max(1, Math.round(seconds / 60))
}

const FactRow = (p: { label: string; children: JSX.Element }) => (
  <div class="codepuppy-ext-dfact">
    <span class="codepuppy-ext-dfact-l">{p.label}</span>
    <span class="codepuppy-ext-dfact-v">{p.children}</span>
  </div>
)

export function ExtensionDetail(props: {
  target: DetailTarget
  ext: ExtensionsApi
  catalogVersion: string
  byId: (id: string) => CatalogEntry | undefined
  busy: Accessor<string | null>
  /** Breadcrumb root = the section (tab) this detail was opened from; clicking it goes back. */
  crumb: string
  /** B11:安装失败的行内错误(hub 持有,与卡片同源)。 */
  errorFor?: (id: string) => string | undefined
  onBack: () => void
  /** Stage the entry in the hub's install-confirm dialog (same flow as the card 添加). */
  onInstall: (e: CatalogEntry) => void
  /** Execute only the host-supplied package action; install/resolve intents contain catalogId+scope. */
  onPackageAction: (view: CatalogPackageViewV1) => Promise<CatalogPackageViewV1 | undefined>
  onUninstall: (receipt: InstallReceipt) => void
  /** Navigate the detail page to another entry (bundle item click). */
  onOpenEntry: (e: CatalogEntry) => void
  /** REQ-020 T2:云门控。#1897 起 = 云能力就绪态 `ready`(登录且凭证可用,与对话模型走平台还是自带密钥无关)。
   *  cloud 条目「启用」与表单据此禁用;恢复中一律 fail-close(判断依据见 extension-hub.tsx)。 */
  cloudReady?: Accessor<boolean>
  /** `#624`:已登录但凭证恢复中。**只驱动文案**,不参与放行(放行看 cloudReady)。
   *  分出这一支是因为此时说「需登录平台模式」是假话 —— 用户已经登录了。 */
  cloudRecovering?: Accessor<boolean>
  /** 未登录时云页的登录 CTA(window.api.auth.start,hub 持有)。 */
  onLogin?: () => void
  /** REQ-103(#195):governance 只读真源(逐扩展五维所有权 + 三态);详情页所有权/来源签名段据此渲染。 */
  governance?: Accessor<ExtInventory | undefined>
  /** #397:策展采信结果(hub 解码一次;fail-closed —— invalid 与未策展同保守面)。 */
  curationStatus: (id: string) => CurationStatus
  /** #397:复审期限比较的时钟(hub 每次打开取一次;合同:消费端时钟仅用于此比较)。 */
  nowIso: Accessor<string>
  /** #395(Codex r9 B3 / r10 minor):启停唯一处理器(hub 持有,与行内开关共用)—— 详情页 MCP 开关据此
   *  走 desired-state/advisory 通道。**必填**(r10:可选 + fallback 直连会让新增 caller 漏传时绕过闸门)。 */
  onToggleState: (args: {
    receipt: InstallReceipt
    type: string
    name: string
    currentlyOn: boolean
    liveUnreceipted: boolean
    mcpConnected: boolean
  }) => Promise<void>
  /** #408 PR-C:会话开关(labs mcp)—— 与已装行共用 hub 的状态机与唯一处理器。**必填**同 r10 纪律
   *  (可选 + 漏传 = 详情页静默丢开关)。sessionAvailable=false(home/new-session 无 instance
   *  上下文)时开关禁用 + 如实提示。 */
  sessionViewFor: (catalogId: string) => SessionToggleView
  sessionAvailable: () => boolean
  sessionBusyFor: (catalogId: string) => boolean
  onSessionToggle: (args: { catalogId: string; name: string; on: boolean }) => Promise<void>
}) {
  if (props.target.kind === "package") {
    const initial = props.target.view
    const source = props.target.source
    const [packageDetail, { mutate: setPackageDetail }] = createResource(
      () => initial.catalogId,
      (catalogId) => extIpc.packageDetail(catalogId),
    )
    const view = () => packageDetail() ?? initial
    const presentation = () => packagePresentation(view())
    const sourceKey =
      source === "remote"
        ? "codepuppy.ext.packageSourceRemote"
        : source === "cache"
          ? "codepuppy.ext.packageSourceCache"
          : "codepuppy.ext.packageSourceBuiltin"
    // `#698`:这个包在本机装没装 —— main 从**它自己的账本图**回答;renderer 不推断、不缓存。
    const [installed, { refetch: refetchInstalled }] = createResource(
      () => initial.catalogId,
      (catalogId) => extIpc.packageInstalled(catalogId),
    )
    const [removing, setRemoving] = createSignal(false)
    const [packageError, setPackageError] = createSignal<string | undefined>()
    const [retained, setRetained] = createSignal<
      Array<{ kind: string; name: string; reasonCode: string | null }>
    >([])
    const removePackage = async () => {
      setRemoving(true)
      setPackageError(undefined)
      try {
        // `#784` G20:走 `ext.uninstallPackage` 而不是 `extIpc.uninstallPackage` —— 数据层在成功之后刷新账本视图;
        // 引擎侧的收敛由 main 在账本提交时按差集发起(DESIGN-v033-core-reliability §4.4)。
        const result = await props.ext.uninstallPackage(view().catalogId)
        if (!result.ok) {
          // 失败就说失败。`ok` 之外的任何东西都不许被读成「已移除」——「空操作 + ok」正是
          // `#706` review 抓到的那种谎报(Hub 只看 ok)。
          setPackageError(extensionError(result.reason, "codepuppy.ext.error.removePackage"))
          return
        }
        setRetained(result.retained.map((entry) => ({ kind: entry.kind, name: entry.name, reasonCode: entry.reasonCode })))
        // 成功但带具名 warning(连接绑定没释放掉、残留没清干净等)的呈现归 `extIpc`(`#765`):
        // 上面那次调用返回时就已经推了 toast,这里不再往行内错误位塞一份。
        await refetchInstalled()
      } finally {
        setRemoving(false)
      }
    }
    const runAction = async () => {
      const latest = await props.onPackageAction(view())
      if (latest) setPackageDetail(latest)
      // `#698`:装完之后「移除此扩展包」必须当场出现。不重新问一次 main,用户就得退出再进来
      // 才看得到它 —— 而「装完就删不掉」正是本票要消灭的那条死路。
      await refetchInstalled()
    }

    return (
      <div class="codepuppy-ext-detail" data-package-detail={view().catalogId}>
        <nav class="codepuppy-ext-crumbs" aria-label={t("codepuppy.ext.back")}>
          <button class="codepuppy-ext-crumb-link" onClick={() => props.onBack()}>
            <Svg class="codepuppy-ic codepuppy-ic-sm" d="M14 6l-6 6 6 6" />
            {props.crumb}
          </button>
          <span class="codepuppy-ext-crumb-sep">/</span>
          <span class="codepuppy-ext-crumb-cur">{packageCopy(view().presentation).displayName}</span>
        </nav>

        <header class="codepuppy-ext-dhead">
          {/* `#1287`:发布者签名的 logo 与品牌色。两者都缺时回落到原来的首字母 + 主题色 ——
              **回落是常态**,已发布的条目一个 listing 都没有。 */}
          <span class="codepuppy-ext-dhead-ic">
            <PackageLogo fallback={packageCopy(view().presentation).displayName} />
          </span>
          <div class="codepuppy-ext-dhead-body">
            <div class="codepuppy-ext-dhead-t">
              <h2>{packageCopy(view().presentation).displayName}</h2>
              <span class="codepuppy-ext-chip" data-source="codepuppy">{t(sourceKey)}</span>
              <span class="codepuppy-ext-type-pill">{t("codepuppy.ext.packageType")}</span>
            </div>
            <div class="codepuppy-ext-dhead-meta">
              <code class="codepuppy-ext-dhead-id">{view().catalogId}</code>
              <span>
                {t("codepuppy.ext.detailVersion")} {view().presentation.version}
              </span>
              <Show when={view().ownership?.authored}>
                {(developer) => (
                  <span data-package-developer="">
                    {t("codepuppy.ext.packageDeveloper")} {developer()}
                  </span>
                )}
              </Show>
              <Show when={view().presentation.category}>
                {(category) => (
                  <span data-package-category="">
                    {t("codepuppy.ext.packageCategory")} {category()}
                  </span>
                )}
              </Show>
            </div>
          </div>
        </header>

        <Section title={t("codepuppy.ext.detailAbout")}>
          <p class="codepuppy-ext-dabout">{packageCopy(view().presentation).description}</p>

        </Section>

        <Show when={view().presentation.license}><FactRow label={t("codepuppy.ext.detailLicense")}>{view().presentation.license}</FactRow></Show>
        <Show when={view().presentation.runtimeDep}><FactRow label={t("codepuppy.ext.detailRuntime")}>{view().presentation.runtimeDep}</FactRow></Show>
        <Show when={view().presentation.tools?.length}><FactRow label={t("codepuppy.ext.detailTools")}>{view().presentation.tools?.join(", ")}</FactRow></Show>
        <Show when={view().ownership}>{(ownership) => <FactRow label={t("codepuppy.ext.packageSourceHub")}>{ownership().authored} · {ownership().distributed} · {t(packageSupportTierKey(ownership().supportTier))} · {ownership().curated ? t("codepuppy.ext.curatedCodePuppy") : t("codepuppy.ext.sourceCommunity")}</FactRow>}</Show>

        <Section title={t("codepuppy.ext.packageInstallability")}>
          <FactRow label={t("codepuppy.ext.packageInstallability")}>
            <span class="codepuppy-ext-package-state" data-verdict={view().verdict}>
              {t(presentation().verdictKey)}
            </span>
          </FactRow>
        </Section>

        {/* §4.5:安装前与已安装是同一个能力视图组件;这里的数据只来自目录视图。 */}
        <PackageCapabilitiesSection
          packageId={view().catalogId}
          view={view()}
          cloudReady={props.cloudReady?.() ?? false}
          cloudRecovering={props.cloudRecovering?.() ?? false}
        />

        <Section title={t("codepuppy.ext.packageReasonTitle")}>
          <p class="codepuppy-ext-dboundary">{t(presentation().reasonKey)}</p>
        </Section>

        <Section title={t("codepuppy.ext.packageActions")}>
          <div class="codepuppy-ext-dsub">
            <button
              class="codepuppy-ext-add"
              data-variant={view().action.kind === "install" ? "primary" : undefined}
              data-size="lg"
              disabled={!view().action.enabled || props.busy() === view().catalogId}
              onClick={() => void runAction()}
            >
              {t(presentation().actionKey)}
            </button>
            {/* `#698`:装过之后,这里是把整个扩展包拿掉的**唯一**入口。`#706` 起,属于扩展包的
                单个部件被单独移除会被响亮拒绝(「它还属于这个包」)—— 在这颗按钮之前,那句拒绝
                指向的地方并不存在,用户装完一个扩展包就再也删不掉它。 */}
            <Show when={(() => { const state = installed(); return !!state && "installed" in state && state.installed })()}>
              <button
                class="codepuppy-ext-add"
                data-variant="danger"
                data-size="lg"
                data-package-uninstall={view().catalogId}
                disabled={removing()}
                onClick={() => void removePackage()}
              >
                {t("codepuppy.ext.packageActionUninstall")}
              </button>
            </Show>
            {/* 「留下来的部件」必须说得出理由 —— 用户点了「移除」却发现某个技能还在,而系统
                说不出为什么,那和一个 bug 没有区别。 */}
            <Show when={retained().length > 0}>
              <ul class="codepuppy-ext-package-retained">
                <For each={retained()}>
                  {(entry) => (
                    <li data-package-retained={`${entry.kind}:${entry.name}`} data-retained-reason={entry.reasonCode ?? ""}>
                      <code>{`${entry.kind}:${entry.name}`}</code>
                      <span>{entry.reasonCode ? (t(packageRetainedReasonKey(entry.reasonCode) as never) as string) : ""}</span>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={packageError()}>
              {(error) => <p class="codepuppy-ext-card-err" role="alert">{error()}</p>}
            </Show>
            <Show when={props.errorFor?.(view().catalogId)}>
              {(error) => <p class="codepuppy-ext-card-err" role="alert">{error()}</p>}
            </Show>
          </div>
        </Section>
      </div>
    )
  }

  const entry = () => (props.target.kind === "entry" ? props.target.entry : undefined)
  const agent = () => (props.target.kind === "agent" ? props.target.agent : undefined)
  const cloudReady = () => props.cloudReady?.() ?? false
  const cloudRecovering = () => props.cloudRecovering?.() ?? false

  // Receipt truth for the shown entry — receipts ⨝ SDK (mirror of the manage list, ADR-014 v3).
  // Live-but-unreceipted MCP gets a synthetic receipt so uninstall still works.
  const receipt = createMemo((): InstallReceipt | undefined => {
    const e = entry()
    if (e) {
      const byIdMatch = props.ext.store.receipts.find((r) => r.id === e.id)
      if (byIdMatch) return byIdMatch
      if (e.type === "mcp" && e.name in props.ext.store.mcp)
        return { id: e.id, name: e.name, type: "mcp", scope: "global", installedAt: "", origin: "created" }
      return undefined
    }
    const a = agent()
    if (a) return props.ext.store.receipts.find((r) => r.type === "agent" && r.name === a.name)
    return undefined
  })
  const installed = createMemo(() => {
    const e = entry()
    if (e) return props.ext.isInstalled(e)
    return !!receipt()
  })
  // REQ-105(#319):安装后头部同时说两件事 —— 卡片版本(receipt 记的那个,不是 catalog 当前的)
  // 与**执行物**内容地址。digest 只来自 receipt;renderer 不推导、不回退 catalog、不自算。
  const artifactFacts = createMemo(() => receiptArtifactFacts(receipt()))
  const mcpLive = () => {
    const e = entry()
    return e?.type === "mcp" ? props.ext.store.mcp[e.name] : undefined
  }
  // REQ-234 `#1529`:与已安装列表同一份三档状态(详情页只呈现 global 安装,与上面 receipt 的口径一致)。
  const hubState = createMemo(() => {
    const r = receipt()
    return hubStateView(r && r.installedAt !== "" ? hubRowFor(props.ext.store.hubRows, r.id, r.scope) : undefined, mcpLive())
  })
  const [reloadBusy, setReloadBusy] = createSignal(false)
  const [reloadRefused, setReloadRefused] = createSignal(false)

  // REQ-019 T3:技能详情渲染 SKILL.md 全文。只有 builtin 资产可读(主进程只读 IPC,键校验 +
  // 256KB 帽);未打包的诚实显示原因,不占位。
  const [skillDoc] = createResource(
    () => {
      const e = entry()
      if (!e) return undefined
      const spec = e.installSpec
      // skill 的 SKILL.md 与 agent 的 md 资产共用只读预览通道(REQ-023)。
      if (spec?.kind === "skill") return spec.builtinAssetKey || undefined
      if (spec?.kind === "agent") return spec.builtinAssetKey || undefined
      return undefined
    },
    (key) => extIpc.readBuiltinSkill(key),
  )

  // ── #397:策展采信(整段真源切换的判定;fail-closed —— invalid 走未策展保守面 + 一行上报)──
  const cst = createMemo<CurationStatus>(() => {
    const e = entry()
    return e ? props.curationStatus(e.id) : { kind: "uncurated" }
  })
  const curated = () => curatedOf(cst())
  const archivedNow = () => isArchived(cst())
  const retiredNow = () => {
    const e = entry()
    return e ? isRetiredCommunityOffice(e) : false
  }
  const expiredNow = () => isExpired(cst(), props.nowIso())
  const sessionGrantNow = () => isSessionGrant(cst())
  // 组件清单 / 来源快照:进详情页即拉(v6 稿 Q5=A;main 全量采信前置,失败逐行 loud + 重试;
  // 拉取失败不影响本页其余判定 —— 摘要已内联随 payload 签名)。
  const [sbomBlob, { refetch: refetchSbom }] = createResource(
    () => {
      const e = entry()
      return e && curated() ? e.id : undefined
    },
    (id) => extIpc.curationBlob(id, "sbom"),
  )
  const [provBlob, { refetch: refetchProv }] = createResource(
    () => {
      const e = entry()
      return e && curated() ? e.id : undefined
    },
    (id) => extIpc.curationBlob(id, "provenance"),
  )
  const sbomComponents = createMemo((): { name: string; version: string }[] => {
    const r = sbomBlob()
    if (!r?.ok) return []
    const comps = (r.data as { components?: unknown[] }).components ?? []
    return comps
      .filter((c): c is { name: string; version: string } => !!c && typeof c === "object")
      .map((c) => ({ name: String(c.name ?? ""), version: String(c.version ?? "") }))
  })
  const [sbomOpen, setSbomOpen] = createSignal(false)
  const provFacts = createMemo((): { locator: string; resolved: string } | null => {
    const r = provBlob()
    if (!r?.ok) return null
    const p = r.data as { source?: { locator?: unknown; resolved?: unknown } }
    return { locator: String(p.source?.locator ?? ""), resolved: String(p.source?.resolved ?? "") }
  })

  // #397:所有权段并入评审事实(甄选值 = 审核于日期;支持改读 review.supportTier,替换按来源猜的
  // 旧口径;上游状态仅异常态出行;复审期限追加行)。uncurated 原样。
  const detailOwnershipRows = (ownership: Parameters<typeof ownershipRows>[0]): PresentRow[] => {
    const base = ownershipRows(ownership)
    const c = curated()
    if (!c) return base
    const supportKey =
      c.review.supportTier === "full"
        ? ("codepuppy.ext.supportFull" as const)
        : c.review.supportTier === "best-effort"
          ? ("codepuppy.ext.supportBestEffort" as const)
          : c.review.supportTier === "community"
            ? ("codepuppy.ext.supportCommunity" as const)
            : ("codepuppy.ext.supportNone" as const)
    const out: PresentRow[] = []
    for (const r of base) {
      if (r.labelKey === "codepuppy.ext.ownCurated") {
        out.push({ labelKey: "codepuppy.ext.ownCurated", value: t("codepuppy.ext.ownCuratedReviewed", { date: c.review.reviewedAt.slice(0, 10) }) })
        if (c.review.upstreamStatus === "archived") out.push({ labelKey: "codepuppy.ext.ownUpstream", valueKeys: ["codepuppy.ext.upstreamArchived"] })
        else if (c.review.upstreamStatus === "unmaintained")
          out.push({ labelKey: "codepuppy.ext.ownUpstream", valueKeys: ["codepuppy.ext.upstreamUnmaintained"] })
      } else if (r.labelKey === "codepuppy.ext.ownSupport") {
        out.push({ labelKey: "codepuppy.ext.ownSupport", valueKeys: [supportKey] })
      } else {
        out.push(r)
      }
    }
    out.push({ labelKey: "codepuppy.ext.ownReviewBefore", value: t("codepuppy.ext.reviewValidUntil", { date: c.review.reviewBefore.slice(0, 10) }) })
    return out
  }

  // REQ-019 T4:进详情页即实时 which 检测运行时依赖(复用 ext.checkRuntime),不再等点「添加」
  // 才发现缺依赖;缺失的给安装指引。source 串上 entry id,切换条目即重测。
  // #397:curated 条目的依赖供集改读甄选摘要(需要什么 = 签名真源;有没有 = 本地 which 实测)。
  // #1564 AC3:四个第一方 Office 条目的运行环境随应用自带 —— 读 main 的随包运行时事实,不读卡片 / 甄选
  // 摘要里的 runtimeDep(uv)。
  const officeEntry = createMemo(() => isCodePuppyOfficeCatalogId(entry()?.id))
  const [officeRuntime] = createResource(() => (officeEntry() ? entry()!.id : undefined), () => extIpc.officeRuntime())
  const officeRuntimeState = () => (officeRuntime.loading || !officeRuntime() ? "checking" : officeRuntime()!.ok ? "ok" : "missing")
  const runtimeDepList = createMemo((): string[] => {
    const e = entry()
    if (!e || officeEntry()) return []
    const c = curated()
    if (c) return c.summaries.runtimeDependencies
    return mcpSpec(e)?.runtimeDep ?? []
  })
  const [depCheck] = createResource(
    () => {
      const e = entry()
      const deps = runtimeDepList()
      return e && deps.length ? { id: e.id, deps, command: mcpSpec(e)?.command } : undefined
    },
    async (src) => {
      const results: { dep: string; ok: boolean }[] = []
      for (const dep of src.deps) {
        const r = await extIpc.checkRuntime(dep, src.command)
        results.push({ dep, ok: r.ok })
      }
      return results
    },
  )
  // 缺失依赖的安装指引(mac,homebrew 优先;uv 官方脚本备选)。
  const DEP_GUIDE: Record<string, string> = {
    uv: "brew install uv",
    node: "brew install node",
    git: "xcode-select --install",
    python: "brew install python",
    bun: "brew install oven-sh/bun/bun",
  }

  const header = createMemo(() => {
    const e = entry()
    if (e) {
      const ic = iconFor(e)
      return {
        ic,
        title: e.displayName,
        name: e.name,
        source: e.source,
        type: e.type as string,
        license: e.license,
        desc: catalogDescription(e),
      }
    }
    const a = agent()!
    return {
      ic: iconForRow(undefined, "agent", a.name),
      title: a.name,
      name: a.name,
      source: undefined,
      type: "agent",
      license: undefined,
      desc: a.description ?? t("codepuppy.ext.agentNoDesc"),
    }
  })

  // REQ-103(#195):本条目的 governance 行(同 id 优先已安装行,否则浏览行)——所有权/来源签名段的真源。
  // 仅 catalog 条目有 governance 身份;agent(引擎原生)无 id → 两段不渲染(不造)。
  const govRow = createMemo(() => inventoryRowFor(props.governance?.(), entry()?.id ?? ""))

  // #396(REQ-104):套件整包事实(体积/密钥/运行面/支持等级 + 能力并集)—— 纯读派生自已解析
  // 子项(ext-pack-facts,能力与 #348 确认框同一真源)。非 bundle 恒 undefined,段不渲染。
  // Codex r1 Major:子项解析缺失(catalog 引用悬空)不静默过滤 —— 密钥/运行面/能力同样未知,
  // 部分聚合会误导(planner 侧同一场景会拒装);missing>0 时整段替换为「数据不完整」诚实提示。
  const packFacts = createMemo(() => {
    const e = entry()
    if (!e || e.type !== "bundle") return undefined
    const items = (e.bundleItems ?? []).slice().sort((a, b) => a.installOrder - b.installOrder)
    const children = items.map((it) => props.byId(it.catalogEntryId)).filter((x): x is CatalogEntry => !!x)
    return { missing: items.length - children.length, facts: derivePackFacts(children) }
  })
  // 能力来源标注:≤2 个子项列名(连接符走 i18n,Codex r1 Minor),更多收敛为计数。
  const packFromLabel = (names: string[]) =>
    names.length > 2 ? t("codepuppy.ext.packCapFromMany", { n: names.length }) : names.join(t("codepuppy.ext.packCapFromSep"))

  // PresentRow[] → FactRow 列表(值为 i18n key 数组则逐个 t() 后「 · 」拼接,或字面值直出)。
  const FactRows = (p: { rows: PresentRow[] }) => (
    <For each={p.rows}>
      {(r) => (
        <FactRow label={t(r.labelKey)}>
          {r.valueKeys ? r.valueKeys.map((k) => t(k)).join(" · ") : r.value}
        </FactRow>
      )}
    </For>
  )

  return (
    <div class="codepuppy-ext-detail">
      {/* 面包屑(横向层级,用户拍板取代返回键/左栏):类目 / 条目名;首级可点 = 返回列表 */}
      <nav class="codepuppy-ext-crumbs" aria-label={t("codepuppy.ext.back")}>
        <button class="codepuppy-ext-crumb-link" onClick={() => props.onBack()}>
          <Svg class="codepuppy-ic codepuppy-ic-sm" d="M14 6l-6 6 6 6" />
          {props.crumb}
        </button>
        <span class="codepuppy-ext-crumb-sep">/</span>
        <span class="codepuppy-ext-crumb-cur">{header().title}</span>
      </nav>

      {/* ── generic header:icon · 名称 · 来源 · 类型 · 许可证 · 版本 · 待核实 ── */}
      <header class="codepuppy-ext-dhead">
        <span class="codepuppy-ext-dhead-ic">
          {header().ic.glyph}
        </span>
        <div class="codepuppy-ext-dhead-body">
          <div class="codepuppy-ext-dhead-t">
            <h2>{header().title}</h2>
            {/* #397:分级 chip(四色货架,与列表同词) + 归档/过期事实 chip */}
            <Show when={curated()}>
              {(c) => (
                <span class="codepuppy-ext-chip" data-shelf={c().tier}>
                  {t(SHELF_CHIP_KEYS[c().tier] as never)}
                </span>
              )}
            </Show>
            <Show when={header().source}>
              <span class="codepuppy-ext-chip" data-source={header().source}>
                {sourceLabel(header().source!)}
              </span>
            </Show>
            <span class="codepuppy-ext-type-pill">{typeLabel(header().type as CatalogEntry["type"])}</span>
            <Show when={archivedNow()}>
              <span class="codepuppy-ext-verify-chip" data-archived="">{t("codepuppy.ext.shelfArchivedChip")}</span>
            </Show>
            <Show when={expiredNow()}>
              <span class="codepuppy-ext-verify-chip" data-archived="">{t("codepuppy.ext.reviewExpiredChip")}</span>
            </Show>
            <Show when={entry() && verifyText(entry()!)}>
              <span class="codepuppy-ext-verify-chip">{t("codepuppy.ext.verifyPending")}</span>
            </Show>
            <Show when={!archivedNow() && entry() && advisoryOf(entry()!)}>
              <span class="codepuppy-ext-verify-chip" data-archived="">{t("codepuppy.ext.advArchivedUnsupported")}</span>
            </Show>
            <Show when={retiredNow()}>
              <span class="codepuppy-ext-verify-chip" data-archived="">{t("codepuppy.ext.retiredCommunityChip")}</span>
            </Show>
          </div>
          <div class="codepuppy-ext-dhead-meta">
            <code class="codepuppy-ext-dhead-id">{header().name}</code>
            <Show when={header().license}>
              <span>
                {t("codepuppy.ext.detailLicense")} {header().license}
              </span>
            </Show>
            <Show when={entry()}>
              <span>
                {t("codepuppy.ext.detailVersion")} {receipt()?.version ?? props.catalogVersion}
              </span>
            </Show>
            {/* REQ-105(#319):已安装项必须能说出它执行的是哪一份字节。没记就说「未记录」——
                空着或拿 catalog 的数字顶上,就是把未验证的东西说成已审计(AC5)。 */}
            <Show when={installed()}>
              <span data-artifact-digest={artifactFacts().digest ?? ""}>
                {t("codepuppy.ext.detailArtifactDigest")}{" "}
                <code class="codepuppy-ext-dhead-id" title={artifactFacts().digest ?? undefined}>
                  {artifactFacts().digestShort ?? t("codepuppy.ext.detailArtifactDigestUnrecorded")}
                </code>
              </span>
            </Show>
            <Show when={installed()}>
              <span class="codepuppy-ext-dhead-installed">✓ {t("codepuppy.ext.installed")}</span>
            </Show>
            <Show when={mcpLive()?.pending && mcpLive()?.error}>
              {(error) => <span class="codepuppy-ext-card-err">{error()}</span>}
            </Show>
            <Show when={hubState()}>
              {(hs) => (
                <span data-hub-state={hs().state} title={hs().detail}>
                  {t(hs().textKey)}
                  <Show when={hs().reasonKey}>{(key) => <> · {t(key())}</>}</Show>
                </span>
              )}
            </Show>
          </div>
        </div>
        {/* 主操作在头部右侧(2026-07-04 定稿,参照 ChatGPT 插件详情页模式);
            plugin 的安装从这里过风险确认框(Q2),skill 直装(Q1),其余确认框。 */}
        <div class="codepuppy-ext-dhead-act">
          <Show when={entry()}>
            {(e) => (
              <>
                <Show when={!installed()}>
                  {/* #397/REQ-135:archived and retired connectors are both unavailable, but their
                      reasons and existing-install semantics remain distinct. */}
                  <Show
                    when={!archivedNow() && !retiredNow()}
                    fallback={
                      <button
                        class="codepuppy-ext-add"
                        data-size="lg"
                        disabled
                        title={t(retiredNow() ? "codepuppy.ext.retiredCommunityNoInstallHint" : "codepuppy.ext.archivedNoInstallHint")}
                      >
                        {t(retiredNow() ? "codepuppy.ext.retiredCommunityNoInstall" : "codepuppy.ext.archivedNoInstall")}
                      </button>
                    }
                  >
                    <button
                      class="codepuppy-ext-add"
                      data-variant="primary"
                      data-size="lg"
                      disabled={props.busy() === e().id || (e().type === "cloud" && !cloudReady())}
                      onClick={() => props.onInstall(e())}
                    >
                      {props.busy() === e().id
                        ? t("codepuppy.ext.adding")
                        : e().type === "plugin"
                          ? t("codepuppy.ext.installPluginBtn")
                          : e().type === "cloud"
                            ? t("codepuppy.ext.enableCloud")
                            : t("codepuppy.ext.add")}
                    </button>
                  </Show>
                </Show>
                {/* r1-2(Major):session-grant 条目详情页不渲染**持久**开关(main 闸拒持久启用)——
                    #408 PR-C 起改渲染真实**会话开关**(琥珀;与已装行同一状态机与处理器,见下方)。 */}
                <Show when={e().type === "mcp" && installed() && sessionGrantNow()}>
                  <button
                    class="codepuppy-ext-sw"
                    data-session=""
                    data-on={props.sessionViewFor(e().id).on ? "" : undefined}
                    disabled={props.sessionBusyFor(e().id) || !props.sessionAvailable()}
                    title={!props.sessionAvailable() ? t("codepuppy.ext.sessionNeedsProject") : undefined}
                    aria-label={props.sessionViewFor(e().id).on ? t("codepuppy.ext.sessionOnRow") : t("codepuppy.ext.sessionOffRow")}
                    onClick={() =>
                      void props.onSessionToggle({ catalogId: e().id, name: e().name, on: !props.sessionViewFor(e().id).on })
                    }
                  />
                </Show>
                <Show when={e().type === "mcp" && installed() && !sessionGrantNow()}>
                  {(() => {
                    // #395(Codex r9 B3):启用真源 = governance activation(账本 desiredState 投影);无
                    // governance 行(live-unreceipted 合成收据)按 live 连接态。开关走 hub 的
                    // onToggleState 统一通道(过 advisory + 账本 + config),不再直连绕过闸门。
                    const rc = receipt()
                    const govActivation = () =>
                      rc ? inventoryInstallRow(props.governance?.(), rc.id, rc.scope)?.activation : undefined
                    const liveUnreceipted = () => !rc || rc.installedAt === ""
                    const on = () => (liveUnreceipted() ? !!mcpLive()?.connected : govActivation() !== "disabled")
                    return (
                      <button
                        class="codepuppy-ext-sw"
                        data-on={on() ? "" : undefined}
                        aria-label={on() ? t("codepuppy.ext.enabled") : t("codepuppy.ext.disabled")}
                        disabled={!rc}
                        onClick={() =>
                          rc &&
                          void props.onToggleState({
                            receipt: rc,
                            type: e().type,
                            name: e().name,
                            currentlyOn: on(),
                            liveUnreceipted: liveUnreceipted(),
                            mcpConnected: !!mcpLive()?.connected,
                          })
                        }
                      />
                    )
                  })()}
                </Show>
              </>
            )}
          </Show>
          <Show when={hubState()?.reloadNow}>
            <button
              class="codepuppy-ext-add"
              data-hub-reload-now=""
              title={t("codepuppy.ext.hubReloadNowHint")}
              disabled={reloadBusy()}
              onClick={async () => {
                setReloadBusy(true)
                try {
                  // global 安装 ⇒ 重载全部(详情页只呈现 global 收据)
                  if (!(await props.ext.refreshEngine())) setReloadRefused(true)
                } finally {
                  setReloadBusy(false)
                }
              }}
            >
              {t("codepuppy.ext.hubReloadNow")}
            </button>
          </Show>
          <Show when={installed() && receipt()}>
            <button class="codepuppy-ext-add" data-variant="danger" onClick={() => props.onUninstall(receipt()!)}>
              {t("codepuppy.ext.remove")}
            </button>
          </Show>
        </div>
      </header>
      <Show when={reloadRefused()}>
        <p class="codepuppy-ext-card-err" role="alert">{t("codepuppy.ext.hubReloadNowRefused")}</p>
      </Show>

      {/* B11:安装失败行内(与卡片错误同源),不裸 toast */}
      <Show when={entry() && props.errorFor?.(entry()!.id)}>
        <p class="codepuppy-ext-card-err">{props.errorFor!(entry()!.id)}</p>
      </Show>

      {/* #397:归档 / 复审过期的如实警示(v6 稿;已装不强拆,时钟仅用于过期比较) */}
      <Show when={archivedNow()}>
        <div class="codepuppy-ext-verify-note" data-archived="" role="alert">
          <p>{t("codepuppy.ext.archivedDetailWarn")}</p>
        </div>
      </Show>
      <Show when={!archivedNow() && expiredNow()}>
        <div class="codepuppy-ext-verify-note" data-archived="" role="alert">
          <p>{t("codepuppy.ext.expiredDetailWarn", { date: curated()!.review.reviewBefore.slice(0, 10) })}</p>
        </div>
      </Show>

      {/* ── 简介 ── */}
      <Section title={t("codepuppy.ext.detailAbout")}>
        {/* #1595 AC2:云端任务的描述就是首屏「做什么」那一行,这里不再重复。 */}
        <Show when={!(entry() && cloudSpec(entry()!))}>
          <p class="codepuppy-ext-dabout">{header().desc}</p>
        </Show>
        {/* REQ-105(#197):归档警示 —— 已装用户的诚实处置指引(禁用/卸载/替代);永不静默删除。 */}
        <Show when={entry() && advisoryOf(entry()!)}>
          {(adv) => (
            <div class="codepuppy-ext-verify-note" data-archived="" role="alert">
              <b>{t("codepuppy.ext.advArchivedTitle")}</b>
              <p>{t("codepuppy.ext.advArchivedDetail", { date: adv().archivedAt })}</p>
            </div>
          )}
        </Show>
        <Show when={retiredNow()}>
          <div class="codepuppy-ext-verify-note" data-archived="" role="alert">
            <b>{t("codepuppy.ext.retiredCommunityTitle")}</b>
            <p>{t("codepuppy.ext.retiredCommunityBody")}</p>
          </div>
        </Show>
        <Show when={entry() && verifyText(entry()!)}>
          <div class="codepuppy-ext-verify-note">
            <b>{t("codepuppy.ext.verifyNoteTitle")}</b>
            <p>{verifyText(entry()!)}</p>
          </div>
        </Show>
      </Section>

      {/* ── #396(REQ-104)套件整包事实:装前看整体代价。位置 = 简介之后、子项列表之前(已批
          设计稿 v5 Q2);体积「≥ 已知 + N 项未知」诚实口径(Q3);能力并集行复用 #392 被动行,
          subtitle 标注来源子项。 ── */}
      <Show when={packFacts()}>
        {(pack) => (
          <Section title={t("codepuppy.ext.packFactsTitle")}>
            <Show
              when={pack().missing === 0}
              fallback={
                <p class="codepuppy-ext-dnote" data-err="">
                  {t("codepuppy.ext.packFactsIncomplete", { n: pack().missing })}
                </p>
              }
            >
              {(() => {
                const pf = () => pack().facts
                return (
                  <>
                    <FactRow label={t("codepuppy.ext.packSize")}>
                      <Show when={pf().unknownSizeCount > 0} fallback={formatPackBytes(pf().knownBytes)}>
                        ≥ {formatPackBytes(pf().knownBytes)}{" "}
                        <span class="codepuppy-ext-type-pill">
                          {pf().unknownSizeCount === 1 ? t("codepuppy.ext.packSizeUnknownOne") : t("codepuppy.ext.packSizeUnknown", { n: pf().unknownSizeCount })}
                        </span>
                      </Show>
                    </FactRow>
                    <FactRow label={t("codepuppy.ext.packSecrets")}>
                      <Show when={pf().secrets.length > 0} fallback={t("codepuppy.ext.packNoSecrets")}>
                        <span class="codepuppy-ext-dcode">{pf().secrets.join(" · ")}</span>
                        <Show when={pf().secretFreeCount > 0}>
                          {" · "}
                          {pf().secretFreeCount === 1 ? t("codepuppy.ext.packSecretsRestOne") : t("codepuppy.ext.packSecretsRest", { n: pf().secretFreeCount })}
                        </Show>
                      </Show>
                    </FactRow>
                    <FactRow label={t("codepuppy.ext.packSurfaces")}>
                      {pf().surfaces.map((s) => t(runtimeSurfaceLabelKey(s))).join(" · ")}
                    </FactRow>
                    <FactRow label={t("codepuppy.ext.packSupport")}>
                      {t("codepuppy.ext.packSupportLowest", { tier: t(supportTierLabelKey(pf().lowestTier)) })}
                    </FactRow>
                    <p class="codepuppy-ext-dsec-t" style={{ margin: "12px 0 8px" }}>
                      {t("codepuppy.ext.packCapsTitle")}
                    </p>
                    <div class="codepuppy-ext-authz-box">
                      <For each={pf().caps}>
                        {(row) => <ExtGrantedCapRow cap={row.cap} subtitle={t("codepuppy.ext.packCapFrom", { names: packFromLabel(row.from) })} />}
                      </For>
                    </div>
                    <p class="codepuppy-ext-dnote">{t("codepuppy.ext.packFactsNote")}</p>
                  </>
                )
              })()}
            </Show>
          </Section>
        )}
      </Show>

      {/* ── 类型专属槽(T2 骨架:已有事实;T3 填 tools[]/SKILL.md/hooks/权限档) ── */}
      <Section title={typeLabel(header().type as CatalogEntry["type"])}>
        <Show when={entry()}>
          {(e) => (
            <>
              {/* MCP:transport/命令/范围 + 精选工具列表(T3,catalog tools[];引擎无查询路由) */}
              <Show when={mcpSpec(e())}>
                {(spec) => (
                  <>
                    <FactRow label={t("codepuppy.ext.detailTransport")}>
                      {spec().mcpType === "remote" ? t("codepuppy.ext.transportRemote") : t("codepuppy.ext.transportLocal")}
                    </FactRow>
                    <Show when={spec().command?.length}>
                      <FactRow label={t("codepuppy.ext.detailCommand")}>
                        <code class="codepuppy-ext-dcode">{spec().command!.join(" ")}</code>
                      </FactRow>
                    </Show>
                    <Show when={spec().url}>
                      <FactRow label={t("codepuppy.ext.detailEndpoint")}>
                        <code class="codepuppy-ext-dcode">{spec().url}</code>
                      </FactRow>
                    </Show>
                    <FactRow label={t("codepuppy.ext.detailScope")}>{t("codepuppy.ext.scopeGlobal")}</FactRow>
                    <Show when={(e().tools ?? []).length > 0}>
                      <div class="codepuppy-ext-dsub">
                        <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.detailTools")}</div>
                        <div class="codepuppy-ext-dtools">
                          <For each={e().tools}>
                            {(tool) => (
                              <div class="codepuppy-ext-dtool">
                                <code>{tool.name}</code>
                                <span>{tool.description}</span>
                              </div>
                            )}
                          </For>
                        </div>
                        <p class="codepuppy-ext-dnote">{t("codepuppy.ext.toolsHint")}</p>
                      </div>
                    </Show>
                  </>
                )}
              </Show>
              {/* Skill:安装位置 + SKILL.md 全文(T3,builtin 资产只读预览) */}
              <Show when={skillSpec(e())}>
                {(spec) => (
                  <>
                    <FactRow label={t("codepuppy.ext.detailInstallDir")}>{t("codepuppy.ext.scopeGlobal")}</FactRow>
                    <FactRow label={t("codepuppy.ext.detailTrigger")}>{catalogDescription(e())}</FactRow>
                    <Show when={spec().builtinAssetKey} fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.skillDocMissing")}</p>}>
                      <div class="codepuppy-ext-dsub">
                        <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.detailSkillDoc")}</div>
                        <Show when={!skillDoc.loading} fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.loading")}</p>}>
                          <Show
                            when={skillDoc()?.ok && skillDoc()}
                            fallback={
                              <p class="codepuppy-ext-dnote" data-err="">
                                {t((skillDoc() as { reason?: string } | undefined)?.reason === "技能内容未随此版本打包" ? "codepuppy.ext.skillDocMissing" : "codepuppy.ext.skillDocReadFailed")}
                              </p>
                            }
                          >
                            {(doc) => <pre class="codepuppy-ext-ddoc">{(doc() as { content: string }).content}</pre>}
                          </Show>
                        </Show>
                      </div>
                    </Show>
                  </>
                )}
              </Show>
              {/* Plugin:npm 包 + hooks 清单 + D4 澄清 + 风险与生效方式(T3) */}
              <Show when={pluginSpec(e())}>
                {(spec) => (
                  <>
                    <FactRow label={t("codepuppy.ext.detailPackage")}>
                      <code class="codepuppy-ext-dcode">
                        {spec().package}
                        {spec().version ? `@${spec().version}` : ""}
                      </code>
                    </FactRow>
                    <Show when={(e().hooks ?? []).length > 0}>
                      <div class="codepuppy-ext-dsub">
                        <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.detailHooks")}</div>
                        <div class="codepuppy-ext-dtools">
                          <For each={e().hooks}>
                            {(h) => (
                              <div class="codepuppy-ext-dtool">
                                <code>{h.name}</code>
                                <span>{h.description}</span>
                              </div>
                            )}
                          </For>
                        </div>
                      </div>
                    </Show>
                    <div class="codepuppy-ext-dsub">
                      <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.detailRisk")}</div>
                      <p class="codepuppy-ext-dboundary">{t("codepuppy.ext.pluginRisk")}</p>
                      <p class="codepuppy-ext-dnote">{t("codepuppy.ext.pluginEffect")}</p>
                    </div>
                    {/* D4 拍板:「插件 ≠ 套件」澄清 */}
                    <div class="codepuppy-ext-verify-note" data-info="">
                      <b>{t("codepuppy.ext.pluginVsBundleTitle")}</b>
                      <p>{t("codepuppy.ext.pluginVsBundle")}</p>
                    </div>
                  </>
                )}
              </Show>
              {/* Agent 条目(REQ-023):安装位置 + md 资产预览(含权限档 frontmatter,详情页先行档) */}
              <Show when={e().installSpec?.kind === "agent"}>
                <FactRow label={t("codepuppy.ext.detailInstallDir")}>{t("codepuppy.ext.scopeGlobal")}</FactRow>
                <div class="codepuppy-ext-dsub">
                  <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.detailAgentDoc")}</div>
                  <Show when={!skillDoc.loading} fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.loading")}</p>}>
                    <Show
                      when={skillDoc()?.ok && skillDoc()}
                      fallback={
                        <p class="codepuppy-ext-dnote" data-err="">
                          {t(!skillDoc() || (skillDoc() as { reason?: string }).reason === "技能内容未随此版本打包" ? "codepuppy.ext.agentDocMissing" : "codepuppy.ext.agentDocReadFailed")}
                        </p>
                      }
                    >
                      {(doc) => <pre class="codepuppy-ext-ddoc">{(doc() as { content: string }).content}</pre>}
                    </Show>
                  </Show>
                </div>
              </Show>
              {/* 云 pipeline:#1595 AC2 首屏只说最长运行 / 发送内容 / 结果 / 费用;任务类型、运行环境、
                  轮次与 token 额度、输入字段收进「开发者详情」。 */}
              <Show when={cloudSpec(e())}>
                {(spec) => {
                  const fmtBudget = (b: { max_iter: number; max_tokens: number; max_wall_clock_sec: number }) =>
                    `${b.max_iter} iter · ${b.max_tokens.toLocaleString()} tokens · ${b.max_wall_clock_sec}s`
                  return (
                    <>
                      <div data-codepuppy-cloud-task-facts>
                        <FactRow label={t("codepuppy.ext.cloudWhat")}>{catalogDescription(e())}</FactRow>
                        <FactRow label={t("codepuppy.ext.cloudMaxRun")}>
                          {t("codepuppy.ext.cloudMaxRunValue", { min: cloudMaxRunMinutes(spec().budgetDefaults.max_wall_clock_sec) })}
                        </FactRow>
                        <FactRow label={t("codepuppy.ext.cloudSends")}>
                          <ul class="codepuppy-ext-dlist">
                            <For each={spec().upstreamData}>{(line) => <li>{line}</li>}</For>
                          </ul>
                        </FactRow>
                        <FactRow label={t("codepuppy.ext.cloudResult")}>{t("codepuppy.ext.cloudResultValue")}</FactRow>
                        <FactRow label={t("codepuppy.ext.cloudCost")}>{t("codepuppy.ext.cloudCostValue")}</FactRow>
                      </div>
                      <details class="codepuppy-ext-dprompt" data-codepuppy-cloud-task-dev>
                        <summary>{t("codepuppy.timeline.devDetails")}</summary>
                        <FactRow label={t("codepuppy.ext.cloudPipelineKind")}>
                          <code class="codepuppy-ext-dcode">{spec().pipelineKind}</code>
                        </FactRow>
                        <FactRow label={t("codepuppy.ext.cloudTier")}>{spec().tier}</FactRow>
                        <FactRow label={t("codepuppy.ext.cloudBudget")}>{fmtBudget(spec().budgetDefaults)}</FactRow>
                        <FactRow label={t("codepuppy.ext.cloudBudgetLimits")}>{fmtBudget(spec().budgetLimits)}</FactRow>
                        <div class="codepuppy-ext-dsub">
                          <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.cloudInputContract")}</div>
                          <div class="codepuppy-ext-dtools">
                            <For each={spec().inputContract}>
                              {(f) => (
                                <div class="codepuppy-ext-dtool">
                                  <code>
                                    {f.field}
                                    {f.required ? " *" : ""}
                                  </code>
                                  <span>{f.description}</span>
                                </div>
                              )}
                            </For>
                          </div>
                        </div>
                      </details>
                      <p class="codepuppy-ext-dnote">{t("codepuppy.ext.cloudEnableNote")}</p>
                      {/* `#624`:恢复中也禁用,但理由不同 —— 不能说「需登录」。 */}
                      <Show when={!cloudReady()}>
                        <p class="codepuppy-ext-dnote" data-err="">
                          {cloudRecovering()
                            ? t("codepuppy.ext.cloudRecoveringNote")
                            : t("codepuppy.ext.cloudNeedPlatformNote")}
                        </p>
                      </Show>
                      <CloudFormBox entryId={e().id} spec={spec()} ready={cloudReady()} recovering={cloudRecovering()} />
                    </>
                  )
                }}
              </Show>
              {/* 套件:组合清单(序号 + 逐项状态 + 未装项行内安装 = 逐项重试,T3) */}
              <Show when={e().type === "bundle"}>
                <div class="codepuppy-ext-dbundle">
                  <For each={(e().bundleItems ?? []).slice().sort((a, b) => a.installOrder - b.installOrder)}>
                    {(it, idx) => {
                      const sub = props.byId(it.catalogEntryId)
                      if (!sub) return null
                      const ic = iconFor(sub)
                      const subInstalled = () => props.ext.isInstalled(sub)
                      const subRetired = () => isRetiredCommunityOffice(sub)
                      return (
                        <div
                          class="codepuppy-ext-dbundle-row"
                          role="button"
                          tabindex="0"
                          onClick={() => props.onOpenEntry(sub)}
                          onKeyDown={(ev) => {
                            if (ev.key === "Enter" || ev.key === " ") {
                              ev.preventDefault()
                              props.onOpenEntry(sub)
                            }
                          }}
                        >
                          <span class="codepuppy-ext-dbundle-n">{idx() + 1}</span>
                          <span class="codepuppy-ext-install-ic" style={{ background: ic.color }}>
                            {ic.glyph}
                          </span>
                          <span class="codepuppy-ext-install-nm">{sub.displayName}</span>
                          <Show when={it.optional}>
                            <span class="codepuppy-ext-install-opt">{t("codepuppy.ext.optional")}</span>
                          </Show>
                          <span class="codepuppy-ext-install-k">{typeLabel(sub.type)}</span>
                          <Show
                            when={subInstalled()}
                            fallback={
                              <button
                                class="codepuppy-ext-add"
                                disabled={props.busy() === sub.id || subRetired()}
                                title={subRetired() ? t("codepuppy.ext.retiredCommunityNoInstallHint") : undefined}
                                onClick={(ev) => {
                                  ev.stopPropagation()
                                  props.onInstall(sub)
                                }}
                              >
                                {subRetired()
                                  ? t("codepuppy.ext.retiredCommunityNoInstall")
                                  : props.busy() === sub.id
                                    ? t("codepuppy.ext.adding")
                                    : t("codepuppy.ext.add")}
                              </button>
                            }
                          >
                            <span class="codepuppy-ext-dhead-installed">✓</span>
                          </Show>
                        </div>
                      )
                    }}
                  </For>
                </div>
              </Show>
            </>
          )}
        </Show>
        {/* Agent:mode/来源/model/variant + 系统提示预览(折叠)+ 权限档摘要(T3) */}
        <Show when={agent()}>
          {(a) => (
            <>
              <FactRow label={t("codepuppy.ext.detailMode")}>{t(`codepuppy.ext.agentMode.${a().mode}` as const)}</FactRow>
              <FactRow label={t("codepuppy.ext.detailSource")}>
                {a().native ? t("codepuppy.ext.agentBuiltinNote") : t("codepuppy.ext.agentSelf")}
              </FactRow>
              <Show when={a().model}>
                <FactRow label={t("codepuppy.ext.detailModel")}>
                  <code class="codepuppy-ext-dcode">
                    {a().model!.providerID}/{a().model!.modelID}
                  </code>
                </FactRow>
              </Show>
              <Show when={a().variant}>
                <FactRow label={t("codepuppy.ext.detailVariant")}>{a().variant}</FactRow>
              </Show>
              <div class="codepuppy-ext-dsub">
                <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.detailPermission")}</div>
                {/* v2 SDK PermissionRuleset = Array<PermissionRule>(运行时已证);Array.isArray
                    防御 v1/未来形状漂移 —— 形状不符时诚实落到「随引擎默认」而非崩。 */}
                <Show
                  when={Array.isArray(a().permission) && (a().permission ?? []).length > 0}
                  fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.permissionDefault")}</p>}
                >
                  <div class="codepuppy-ext-dtools">
                    <For each={(a().permission ?? []).slice(0, 10)}>
                      {(rule) => (
                        <div class="codepuppy-ext-dtool">
                          <code>
                            {rule.permission}
                            {rule.pattern && rule.pattern !== "*" ? ` (${rule.pattern})` : ""}
                          </code>
                          <span data-action={rule.action}>
                            {rule.action === "allow" ? t("codepuppy.ext.ruleAllow") : rule.action === "ask" ? t("codepuppy.ext.packageAskEachTime") : rule.action === "deny" ? t("codepuppy.ext.ruleDeny") : rule.action}
                          </span>
                        </div>
                      )}
                    </For>
                  </div>
                  <Show when={(a().permission ?? []).length > 10}>
                    <p class="codepuppy-ext-dnote">+{(a().permission ?? []).length - 10}</p>
                  </Show>
                </Show>
              </div>
              <Show when={a().prompt}>
                <details class="codepuppy-ext-dprompt">
                  <summary>{t("codepuppy.ext.detailPrompt")}</summary>
                  <pre class="codepuppy-ext-ddoc">{a().prompt}</pre>
                </details>
              </Show>
            </>
          )}
        </Show>
      </Section>

      {/* ── 数据边界(T2 基线:remote=目的 host,local=仅本机;REQ-020:云条目/连接器引 ADR-021)
          #397:curated 整段真源切换 —— 能力面(用户语言 pills,未知 token 原样)+ 域名清单
          (≤6 全列,>6 折叠);签名摘要是展示真源,不重算替换。uncurated 走旧真源不混排。 ── */}
      <Section title={t("codepuppy.ext.detailBoundary")}>
        <Show
          when={curated()}
          fallback={
            <p class="codepuppy-ext-dboundary">
              <Show
                when={entry()}
                fallback={t("codepuppy.ext.boundaryLocalOnly")}
              >
                {(e) => {
                  const spec = mcpSpec(e())
                  if (spec?.mcpType === "remote") return t("codepuppy.ext.boundaryRemote", { host: hostOf(spec.url) })
                  // 本地命令型 MCP 不等于「不出网」——进程在本机跑,但可能按其功能访问外部服务
                  // (如 GitHub 连接器访问 github.com)。逐条目的地列举归 T4;这里只做诚实概述。
                  if (spec) return t("codepuppy.ext.boundaryLocalCmd")
                  if (e().type === "plugin") return t("codepuppy.ext.boundaryPluginProc")
                  if (e().type === "bundle") return t("codepuppy.ext.boundaryBundle")
                  if (e().type === "cloud") return t("codepuppy.ext.boundaryCloud")
                  return t("codepuppy.ext.boundaryLocalOnly")
                }}
              </Show>
            </p>
          }
        >
          {(c) => {
            const domains = () => foldDomains(c().summaries.networkDomains)
            const [domainsOpen, setDomainsOpen] = createSignal(false)
            return (
              <>
                <Show
                  when={c().summaries.capabilities.length > 0 || c().summaries.networkDomains.length > 0}
                  fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.boundaryNone")}</p>}
                >
                  <Show when={c().summaries.capabilities.length > 0}>
                    <div class="codepuppy-ext-dpills">
                      <For each={c().summaries.capabilities}>
                        {(cap) => {
                          const key = CAPABILITY_LABEL_KEYS[cap]
                          return <span class="codepuppy-ext-meta">{key ? t(key as never) : <code>{cap}</code>}</span>
                        }}
                      </For>
                    </div>
                  </Show>
                  <Show when={c().summaries.networkDomains.length > 0}>
                    <p class="codepuppy-ext-dnote">{t("codepuppy.ext.boundaryDomainsIntro", { count: String(c().summaries.networkDomains.length) })}</p>
                    <div class="codepuppy-ext-domlist">
                      {(domainsOpen() ? c().summaries.networkDomains : domains().shown).join(" · ")}
                      <Show when={domains().folded && !domainsOpen()}>
                        {" "}
                        <button class="codepuppy-ext-ghostbtn" onClick={() => setDomainsOpen(true)}>
                          {t("codepuppy.ext.domainsShowAll", { count: String(domains().total) })}
                        </button>
                      </Show>
                    </div>
                  </Show>
                  <p class="codepuppy-ext-dnote">{t("codepuppy.ext.boundaryDomainsNote")}</p>
                </Show>
              </>
            )
          }}
        </Show>
      </Section>

      {/* ── 运行时依赖(T4:进页即实时 which 检测;缺失给安装指引,不等点「添加」才发现) ── */}
      <Show when={entry()}>
        <Section title={t("codepuppy.ext.detailRuntime")}>
          {/* #397:curated 供集 = 甄选摘要(需要什么);✓/✗ 仍是本地 which 实测(有没有)。 */}
          <Show
            when={runtimeDepList().length > 0}
            fallback={
              <Show when={officeEntry()} fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.noRuntimeDeps")}</p>}>
                <div class="codepuppy-ext-dpills">
                  <span class="codepuppy-ext-meta" data-dep={officeRuntimeState()}>
                    {t("codepuppy.ext.officeRuntime")}
                    {officeRuntimeState() === "checking" ? ` · ${t("codepuppy.ext.depChecking")}` : officeRuntimeState() === "ok" ? " ✓" : ` ✗ ${t("codepuppy.ext.depMissing")}`}
                  </span>
                </div>
                <Show when={officeRuntimeState() === "missing"}>
                  <div class="codepuppy-ext-verify-note">
                    <p>{t("codepuppy.ext.officeRuntimeMissing")}</p>
                  </div>
                </Show>
              </Show>
            }
          >
            <div class="codepuppy-ext-dpills">
              <For each={runtimeDepList()}>
                {(dep) => {
                  const state = () => {
                    if (depCheck.loading || !depCheck()) return "checking"
                    const hit = depCheck()!.find((r) => r.dep === dep)
                    return hit ? (hit.ok ? "ok" : "missing") : "checking"
                  }
                  return (
                    <span class="codepuppy-ext-meta" data-dep={state()}>
                      {dep}
                      {state() === "checking" ? ` · ${t("codepuppy.ext.depChecking")}` : state() === "ok" ? " ✓" : ` ✗ ${t("codepuppy.ext.depMissing")}`}
                    </span>
                  )
                }}
              </For>
            </div>
            <Show when={!depCheck.loading && (depCheck() ?? []).some((r) => !r.ok)}>
              <div class="codepuppy-ext-verify-note">
                <b>{t("codepuppy.ext.depMissingTitle")}</b>
                <For each={(depCheck() ?? []).filter((r) => !r.ok)}>
                  {(r) => (
                    <p>
                      {t("codepuppy.ext.depGuide", { dep: r.dep })} <code class="codepuppy-ext-dcode">{DEP_GUIDE[r.dep] ?? `brew install ${r.dep}`}</code>
                    </p>
                  )}
                </For>
              </div>
            </Show>
          </Show>
          <Show when={entry()?.id === "mcp:playwright"}>
            <div class="codepuppy-ext-verify-note" data-info="">
              <p>{t("codepuppy.ext.playwrightRuntimeNote")}</p>
            </div>
          </Show>
        </Section>

        {/* ── 所需密钥(#397:curated 改读甄选摘要 —— 名称 + 来源标注;永不显示值)── */}
        <Section title={t("codepuppy.ext.detailSecrets")}>
          <Show
            when={curated()}
            fallback={
              <Show
                when={(mcpSpec(entry()!)?.requiredEnvVars ?? []).length > 0}
                fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.noSecrets")}</p>}
              >
                <div class="codepuppy-ext-dpills">
                  <For each={mcpSpec(entry()!)!.requiredEnvVars}>
                    {(v) => (
                      <span class="codepuppy-ext-meta">
                        <LockIc />
                        {v}
                      </span>
                    )}
                  </For>
                </div>
                <p class="codepuppy-ext-dnote">{t("codepuppy.ext.keyHint")}</p>
              </Show>
            }
          >
            {(c) => {
              // r1-3(Minor):按来源分组如实标注 —— 合同允许同条目混合 environment/connection,
              // 整组归为环境变量会把 connection 密钥的来源说错;逐组各配各的说明。
              const envSecrets = () => c().summaries.requiredSecrets.filter((s) => s.source === "environment")
              const connSecrets = () => c().summaries.requiredSecrets.filter((s) => s.source === "connection")
              return (
                <Show
                  when={c().summaries.requiredSecrets.length > 0}
                  fallback={<p class="codepuppy-ext-dnote">{t("codepuppy.ext.noSecrets")}</p>}
                >
                  <Show when={envSecrets().length > 0}>
                    <div class="codepuppy-ext-dpills">
                      <For each={envSecrets()}>
                        {(s) => (
                          <span class="codepuppy-ext-meta">
                            <LockIc />
                            {s.name}
                          </span>
                        )}
                      </For>
                    </div>
                    <p class="codepuppy-ext-dnote">{t("codepuppy.ext.secretsFromEnvNote")}</p>
                  </Show>
                  <Show when={connSecrets().length > 0}>
                    <div class="codepuppy-ext-dpills">
                      <For each={connSecrets()}>
                        {(s) => (
                          <span class="codepuppy-ext-meta">
                            <LockIc />
                            {s.name}
                          </span>
                        )}
                      </For>
                    </div>
                    <p class="codepuppy-ext-dnote">{t("codepuppy.ext.secretsFromConnNote")}</p>
                  </Show>
                </Show>
              )
            }}
          </Show>
        </Section>

        {/* ── #397:fail-closed 的一行如实上报(仅 invalid 态渲染;无 curation = 正常未分级,零说明)── */}
        <Show when={cst().kind === "invalid"}>
          <Section title={t("codepuppy.ext.gradeFailTitle")}>
            <p class="codepuppy-ext-dnote">{t("codepuppy.ext.gradeFailBody")}</p>
          </Section>
        </Show>

        {/* ── #397→#408:实验室条目的「启用方式」(session-grant 语义讲人话;会话开关已落地,
            文案改为现实 —— 已装态还给当前会话状态一行,与开关状态机同真源)── */}
        <Show when={sessionGrantNow()}>
          <Section title={t("codepuppy.ext.labsHowTitle")}>
            <p class="codepuppy-ext-dnote">{t("codepuppy.ext.labsHowBody")}</p>
            <Show when={entry() && entry()!.type === "mcp" && installed()}>
              <p class="codepuppy-ext-dnote">{t(props.sessionViewFor(entry()!.id).textKey)}</p>
            </Show>
          </Section>
        </Show>
      </Show>

      {/* ── REQ-103(#195)所有权段(AC1:作者与甄选分开陈述,永不塌缩成「Code Puppy 出品」)──
          能力授权总账和信任链不该是独立页面 —— 就在「你正在看的这个扩展」里。段顺序 = 已批设计稿
          (2026-07-17):所有权 → 已授权能力 → 来源与签名。 */}
      <Show when={govRow()}>
        {(row) => (
          <>
            <Section title={t("codepuppy.ext.ownTitle")}>
              <FactRows rows={detailOwnershipRows(row().ownership)} />
              <p class="codepuppy-ext-dnote">{t(row().ownership.curated === "codepuppy" ? "codepuppy.ext.ownNote" : "codepuppy.ext.ownNoteSelfAdded")}</p>
            </Section>
            {/* ── #392 已授权能力段:#348 授权账(ext-store/<key>/grants.json)的被动查询面。对安装行渲染
                (grant 只随 committed 安装存在);无记录 = 如实空态,绝不回填按类型派生的"本应请求"
                集(未经确认的猜测不进总账);capabilities=[](未策展导入)如实说明未请求任何能力。
                Codex r1 m1 + r2 修正:live-but-unreceipted MCP(governance 里是 scope=null 浏览行,
                但本页按合成收据视为已安装)同样出段 —— 显示「没有授权记录」空态,而不是整段消失。
                门精确到 mcp:bundle 的 installed() 是"必选子项全装"的派生真(自身无账本行),授权
                记录属于各子项,bundle 详情不得冒出误导性的"无授权记录"。 ── */}
            <Show when={row().scope !== null || (entry()?.type === "mcp" && installed())}>
              <Section title={t("codepuppy.ext.grantedTitle")}>
                <Show
                  when={row().granted}
                  fallback={
                    <div class="codepuppy-ext-authz-box">
                      <p class="codepuppy-ext-authz-empty">{t("codepuppy.ext.grantedEmpty")}</p>
                    </div>
                  }
                >
                  {(g) => (
                    <>
                      <div class="codepuppy-ext-authz-box">
                        <Show
                          when={g().capabilities.length > 0}
                          fallback={<p class="codepuppy-ext-authz-empty">{t("codepuppy.ext.grantedNone")}</p>}
                        >
                          <For each={g().capabilities}>{(cap) => <ExtGrantedCapRow cap={cap} />}</For>
                        </Show>
                      </div>
                      <p class="codepuppy-ext-dnote">
                        {t("codepuppy.ext.grantedMeta", { date: g().grantedAt.slice(0, 10) })}
                      </p>
                    </>
                  )}
                </Show>
              </Section>
            </Show>
            {/* ── 来源与签名段:信任链就近呈现(签名通道 + 分发 + 目录版本;发布钥不在读面 → 省略)── */}
            <Section title={t("codepuppy.ext.trustTitle")}>
              <FactRows
                rows={trustRows(
                  row().ownership,
                  props.governance?.()?.catalogChannel ?? null,
                  props.governance?.()?.catalogVersion ?? null,
                )}
              />
              <p class="codepuppy-ext-dnote">{t("codepuppy.ext.trustNote")}</p>
            </Section>
          </>
        )}
      </Show>

      {/* ── #397 改动三:「组件与来源」段(置段尾:数据按需拉取、不参与任何判定,合同 §7.3)——
          逐 blob 独立校验态 + 失败 loud + 重试;绝不整段消失或静默留白。 ── */}
      <Show when={curated()}>
        <Section title={t("codepuppy.ext.sbomTitle")}>
          <div class="codepuppy-ext-sbomrow">
            <span class="codepuppy-ext-sbomst" data-tone={sbomBlob.loading ? undefined : sbomBlob()?.ok ? "ok" : "err"}>
              {sbomBlob.loading ? "…" : sbomBlob()?.ok ? "✓" : "!"}
            </span>
            <div class="codepuppy-ext-sbombd">
              <Show when={!sbomBlob.loading} fallback={<b>{t("codepuppy.ext.blobLoading")}</b>}>
                <Show
                  when={sbomBlob()?.ok}
                  fallback={
                    <>
                      <b>{t("codepuppy.ext.sbomLoadFail")}</b>
                      <small>{t("codepuppy.ext.blobFailNote")}</small>
                    </>
                  }
                >
                  <b>
                    {t("codepuppy.ext.sbomRowComponents")} · {t("codepuppy.ext.sbomComponentsCount", { count: String(sbomComponents().length) })} ·{" "}
                    {t("codepuppy.ext.sbomVerified")}
                  </b>
                  <Show when={sbomComponents().length > 0}>
                    <small>
                      {(sbomOpen() ? sbomComponents() : sbomComponents().slice(0, 3)).map((c) => `${c.name}@${c.version}`).join(" · ")}
                    </small>
                  </Show>
                </Show>
              </Show>
            </div>
            <Show
              when={!sbomBlob.loading && sbomBlob()?.ok && sbomComponents().length > 3}
              fallback={
                <Show when={!sbomBlob.loading && sbomBlob() && !sbomBlob()!.ok}>
                  <button class="codepuppy-ext-ghostbtn" onClick={() => void refetchSbom()}>
                    {t("codepuppy.ext.blobRetry")}
                  </button>
                </Show>
              }
            >
              <button class="codepuppy-ext-ghostbtn" onClick={() => setSbomOpen(!sbomOpen())}>
                {sbomOpen() ? t("codepuppy.ext.sbomCollapse") : t("codepuppy.ext.sbomExpand")}
              </button>
            </Show>
          </div>
          <div class="codepuppy-ext-sbomrow">
            <span class="codepuppy-ext-sbomst" data-tone={provBlob.loading ? undefined : provBlob()?.ok ? "ok" : "err"}>
              {provBlob.loading ? "…" : provBlob()?.ok ? "✓" : "!"}
            </span>
            <div class="codepuppy-ext-sbombd">
              <Show when={!provBlob.loading} fallback={<b>{t("codepuppy.ext.blobLoading")}</b>}>
                <Show
                  when={provFacts()}
                  fallback={
                    <>
                      <b>{t("codepuppy.ext.provLoadFail")}</b>
                      <small>{t("codepuppy.ext.blobFailNote")}</small>
                    </>
                  }
                >
                  {(p) => (
                    <>
                      <b>
                        {t("codepuppy.ext.provRowTitle")} · {t("codepuppy.ext.sbomVerified")}
                      </b>
                      <small class="codepuppy-ext-sbommono">
                        {p().locator} · {p().resolved.length > 24 ? `${p().resolved.slice(0, 24)}…` : p().resolved}
                      </small>
                    </>
                  )}
                </Show>
              </Show>
            </div>
            <Show when={!provBlob.loading && provBlob() && !provBlob()!.ok}>
              <button class="codepuppy-ext-ghostbtn" onClick={() => void refetchProv()}>
                {t("codepuppy.ext.blobRetry")}
              </button>
            </Show>
          </div>
          <p class="codepuppy-ext-dnote">{t("codepuppy.ext.sbomNote")}</p>
        </Section>
      </Show>

    </div>
  )
}
