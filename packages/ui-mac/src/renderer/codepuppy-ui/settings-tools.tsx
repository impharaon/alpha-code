// REQ-131 / #1130 —— Settings「工具与网络」的工具清单:按来源分组,每个工具一行、一个选择框。
// 视觉基线:#1994 冻结稿 docs/design/2026-12-07-1994-ux-convergence/frames.html#perm-settings(紧凑行 = 图标 + 工具名 + 一个选择框;
// 吸顶页头放范围切换与搜索,由设置页画,状态在 ToolsView 里)。
//
// 这一面只消费引擎的 live inventory(#1129 `CodePuppyToolInventory.list()` 经 #1130 的 HTTP 出口 → main → IPC),
// 不建第二份工具名单、不做任何授权判决:
//   · 选择框的触发器写**生效值**(resolver 终值);展开后勾选的是**用户 override**,没有 override 时勾在「跟随整类(当前:X)」;
//   · 选「跟随整类」= 删掉这一层的 override(以前的 ↺ 按钮);
//   · 只有被锁住(设备管理 / 套餐 / 安全开关 / 来源无法确认)或服务变更后需要重新启用的行,才多一行小字说明原因。
// 逐条即写、无草稿、无整页保存键:每次写完重读 inventory,控件永远显示权威值;写失败不做乐观更新,
// 行上标红并给重试(「写失败 ⇒ 回退到权威值」的实现就是「从不离开权威值」)。
// 收紧畅通,放宽有闸:询问 / 停用一选即存;class / service 层「启用」先弹行内确认(broad intent 明示
// 未来成员),service / tool 层的启用写入携带 inventory 给出的**当前** bindingDigest,class 层不带 ——
// 这条由 wire schema 在引擎侧再执行一次(400),本文件不是最后一道。
// 横幅、确认条与开发者详情的样式随本组件导入(以前只由扩展详情导入,设置页靠它碰巧被打包)。
import type { ExtensionComponentStatus } from "../../../../ext/host/shared/extension-status-projection"
import type { JSX } from "solid-js"
import "./settings.css"
import { createEffect, createMemo, createResource, createSignal, createUniqueId, For, on, onCleanup, Show } from "solid-js"
import {
  TOOL_POLICY_CHANGED_EVENT,
  USER_GLOBAL_WORKSPACE,
  type CapabilityRuleEntry,
  type CapabilityScopeRules,
  type ToolPolicyChangedDetail,
  type ToolPolicyScope,
} from "../../../../ext/host/shared/tool-policy-wire"
import type {
  EffectiveToolPolicyV1,
  ToolClass,
  ToolPolicyApi,
  ToolPolicyInventoryServiceV1,
  ToolPolicyInventoryToolV1,
  ToolPolicyInventoryV1,
  ToolPolicyReadFailureCode,
  ToolPolicyRecord,
  ToolPolicySelector,
  ToolPolicyState,
  ToolPolicyWriteFailureCode,
  ToolPolicyWriteResult,
} from "../../../../ext/host/shared/tool-policy-wire"
import { Button } from "./Button"
import {
  Badge,
  Button as DSButton,
  DataTable,
  Icon,
  IconButton,
  RiskTag,
  SearchInput,
  SegmentedControl,
  Select,
  Select as DSSelect,
  SettingGroup,
  SettingRow,
  Skeleton,
  type IconName,
  type RiskLevel,
  type SelectOption,
} from "../design-system"
import { actionVerbKey } from "./permission-verbs"
import { loadDefaultWorkspaceDir } from "./default-workspace"
import { t } from "../i18n"

type I18nKey = Parameters<typeof t>[0]

// #1578 AC3:`codepuppy-bundled` = 经随包清单核验成立的文档工具(「Code Puppy 文档工具」组)。
const CLASS_ORDER: readonly ToolClass[] = ["builtin", "codepuppy-bundled", "codepuppy-cloud", "third-party-mcp", "plugin"]
const STATES: readonly ToolPolicyState[] = ["enabled", "ask", "disabled"]

const classLabel = (cls: ToolClass) => {
  if (cls === "builtin") return t("codepuppy.settings.toolsClassBuiltin")
  if (cls === "codepuppy-bundled") return t("codepuppy.settings.toolsClassBundled")
  if (cls === "codepuppy-cloud") return t("codepuppy.settings.toolsClassCloud")
  if (cls === "third-party-mcp") return t("codepuppy.settings.toolsClassMcp")
  return t("codepuppy.settings.toolsClassPlugin")
}
const stateLabel = (state: ToolPolicyState) => {
  if (state === "enabled") return t("codepuppy.settings.toolsStateEnabled")
  if (state === "ask") return t("codepuppy.settings.toolsStateAsk")
  return t("codepuppy.settings.toolsStateDisabled")
}
const effectiveLabel = (state: ToolPolicyState) => {
  if (state === "enabled") return t("codepuppy.settings.toolsEffectiveEnabled")
  if (state === "ask") return t("codepuppy.settings.toolsEffectiveAsk")
  return t("codepuppy.settings.toolsEffectiveDisabled")
}
/** 没有任何用户设置时整类的默认值:本地工具启用,其余询问(与引擎 resolver 的 default 一致)。 */
const classDefault = (cls: ToolClass): ToolPolicyState => (cls === "builtin" ? "enabled" : "ask")

/** 本地工具的可读名与图标(引擎内建工具的 identity.name;新旧名同一行)。未登记的工具照原名显示。 */
const BUILTIN_TOOLS: Readonly<Record<string, { key: I18nKey; icon: IconName }>> = {
  read: { key: "codepuppy.settings.toolName.read", icon: "file-text" },
  write: { key: "codepuppy.settings.toolName.write", icon: "pencil" },
  edit: { key: "codepuppy.settings.toolName.edit", icon: "file-code" },
  patch: { key: "codepuppy.settings.toolName.patch", icon: "git-compare" },
  apply_patch: { key: "codepuppy.settings.toolName.patch", icon: "git-compare" },
  glob: { key: "codepuppy.settings.toolName.glob", icon: "search" },
  grep: { key: "codepuppy.settings.toolName.grep", icon: "search" },
  list: { key: "codepuppy.settings.toolName.list", icon: "folder" },
  shell: { key: "codepuppy.settings.toolName.shell", icon: "terminal" },
  bash: { key: "codepuppy.settings.toolName.shell", icon: "terminal" },
  webfetch: { key: "codepuppy.settings.toolName.webfetch", icon: "globe" },
  websearch: { key: "codepuppy.settings.toolName.websearch", icon: "compass" },
  todowrite: { key: "codepuppy.settings.toolName.todo", icon: "list-tree" },
  question: { key: "codepuppy.settings.toolName.question", icon: "circle-help" },
  subagent: { key: "codepuppy.settings.toolName.subagent", icon: "bot" },
  task: { key: "codepuppy.settings.toolName.subagent", icon: "bot" },
  skill: { key: "codepuppy.settings.toolName.skill", icon: "wrench" },
  models: { key: "codepuppy.settings.toolName.models", icon: "cpu" },
  list_mcp_resources: { key: "codepuppy.settings.toolName.mcpResources", icon: "layers" },
  read_mcp_resource: { key: "codepuppy.settings.toolName.mcpResource", icon: "layers" },
}
/** 技能 / 助手文件里写的内置工具名(`Read`、`Bash`、`WebSearch`…)→ 与工具设置里同一个可读名;不认得返回 undefined。 */
export const builtinToolTitle = (name: string): string | undefined => {
  const key = name.toLowerCase()
  return Object.hasOwn(BUILTIN_TOOLS, key) ? t(BUILTIN_TOOLS[key]!.key) : undefined
}
const builtinTool = (tool: ToolPolicyInventoryToolV1) =>
  tool.identity.source === "builtin" && Object.hasOwn(BUILTIN_TOOLS, tool.identity.name) ? BUILTIN_TOOLS[tool.identity.name] : undefined

/**
 * I-26(#2018 B3):引擎与 Code Puppy 自带、还没有词条的工具,按内部名给中文名(词条表归另一条车道,这里直接写中文)。
 * 只认引擎内建 / 宿主工具与 Code Puppy 自己证明过来源的插件工具(云能力、随包扩展);第三方连接器与插件里同名的工具照原名显示。
 */
const INTERNAL_TOOL_TITLES: Readonly<Record<string, string>> = {
  execute: "代码模式",
  session_rename: "重命名对话",
  session_move: "移动对话",
  worktree_create: "新建工作树",
  worktree_list: "列出工作树",
  worktree_remove: "删除工作树",
  artifact_create: "新建产物",
  artifact_read: "读取产物",
  artifact_update: "更新产物",
  artifact_delete: "删除产物",
  schedule: "定时任务",
  schedule_create: "新建定时任务",
  schedule_list: "列出定时任务",
  schedule_pause: "暂停定时任务",
  schedule_resume: "恢复定时任务",
  schedule_delete: "删除定时任务",
  experimental_image_generate: "生成图片",
  codepuppy_reload: "重新载入扩展",
  codepuppy_document: "读写办公文档",
  codepuppy_access: "查看云端可用状态",
  codepuppy_diagnostics: "扩展诊断",
  codepuppy_hub_search: "搜索定制中心",
  codepuppy_hub_install: "从定制中心安装",
  codepuppy_hub_create: "创建扩展",
  codepuppy_hub_status: "查看扩展状态",
  cloud_web_search: "云端搜索网页",
  cloud_web_fetch: "云端读取网页",
  cloud_vision: "云端识图",
  cloud_image_generate: "云端生成图片",
  cloud_video_understand: "云端理解视频",
  cloud_decide: "云端决策",
  cloud_account_status: "云端账户状态",
  cloud_dispatch: "派发云端任务",
  cloud_status: "云端任务状态",
  cloud_cancel: "取消云端任务",
}
const internalToolTitle = (tool: ToolPolicyInventoryToolV1) => {
  const { source, name } = tool.identity
  const ours = source === "builtin" || source === "builtin-v2" || source === "host" || (source === "plugin" && tool.authority.kind !== "not-asserted")
  return ours && Object.hasOwn(INTERNAL_TOOL_TITLES, name) ? INTERNAL_TOOL_TITLES[name] : undefined
}
const toolTitle = (tool: ToolPolicyInventoryToolV1) => {
  const known = builtinTool(tool)
  return known ? t(known.key) : (internalToolTitle(tool) ?? tool.identity.name)
}

/** 9 型 reason 逐型文案(exhaustive switch:resolver 加第 10 型,这里当场红)。 */
function reasonCopy(reason: EffectiveToolPolicyV1["reason"]): string {
  switch (reason.kind) {
    case "default":
      return reason.class === "builtin"
        ? t("codepuppy.settings.toolsReasonDefaultBuiltin")
        : t("codepuppy.settings.toolsReasonDefault")
    case "user":
      if (reason.level === "class") return t("codepuppy.settings.toolsReasonUserClass")
      if (reason.level === "service") return t("codepuppy.settings.toolsReasonUserService")
      return t("codepuppy.settings.toolsReasonUserTool")
    case "binding-changed":
      return t("codepuppy.settings.toolsReasonBindingChanged")
    case "cap-managed":
      return t("codepuppy.settings.toolsReasonManaged")
    case "cap-managed-unreadable":
      return t("codepuppy.settings.toolsReasonManagedUnreadable")
    case "cap-entitlement":
      return t("codepuppy.settings.toolsReasonEntitlement")
    case "cap-hard-deny":
      return t("codepuppy.settings.toolsReasonHardDeny")
    case "quarantine":
      return t("codepuppy.settings.toolsReasonQuarantine")
    case "invalid-identity":
      return t("codepuppy.settings.toolsReasonInvalid")
  }
}

/**
 * #2000(样张 #hub-stage-enabled 的「风险」列):只看服务端给工具的提示 —— 明说破坏性 ⇒ 高;明说只读 ⇒ 低;
 * 明说不是破坏性 ⇒ 中;什么都没说 ⇒ 不标。这只是显示,授权判决不读它。
 */
export function toolRiskLevel(annotations: ToolPolicyInventoryToolV1["annotations"]): Exclude<RiskLevel, "unknown"> | undefined {
  if (annotations?.destructiveHint === true) return "high"
  if (annotations?.readOnlyHint === true) return "low"
  if (annotations?.destructiveHint === false) return "mid"
  return undefined
}
/** #2000:工具的显示名 —— 服务端给了 title 就用它,否则用原名。 */
export const toolDisplayName = (tool: ToolPolicyInventoryToolV1) => tool.title ?? tool.identity.name
const riskWord = (level: Exclude<RiskLevel, "unknown">) =>
  level === "high" ? t("codepuppy.settings.toolsRiskHigh") : level === "mid" ? t("codepuppy.settings.toolsRiskMid") : t("codepuppy.settings.toolsRiskLow")

/** cap 永远压住用户层:这些原因下控件锁定(§4)。 */
function lockedBy(reason: EffectiveToolPolicyV1["reason"]) {
  return (
    reason.kind === "cap-managed" ||
    reason.kind === "cap-managed-unreadable" ||
    reason.kind === "cap-entitlement" ||
    reason.kind === "cap-hard-deny" ||
    reason.kind === "quarantine" ||
    reason.kind === "invalid-identity"
  )
}

/** UI 侧的行键(只用于 pending / failure / confirm / 折叠状态的索引,不是策略 selector 的匹配)。 */
function keyOf(selector: ToolPolicySelector): string {
  if (selector.level === "class") return `class:${selector.class}`
  if (selector.level === "service") return `service:${selector.source}:${selector.origin}`
  return `tool:${selector.canonical}`
}
const serviceSelector = (service: ToolPolicyInventoryServiceV1): ToolPolicySelector => ({
  level: "service",
  source: service.source,
  origin: service.origin,
})
const shortDigest = (digest: string | undefined) =>
  digest ? `${digest.slice(0, 11)}…${digest.slice(-4)}` : t("codepuppy.settings.toolsDevNoBinding")

type LoadState =
  | { state: "idle" }
  | { state: "loading" }
  | { state: "ready" }
  | { state: "failed"; code: ToolPolicyReadFailureCode }

type Failure = { code: ToolPolicyWriteFailureCode; retry: () => void }
type Confirm = { key: string; level: "class" | "service"; record: ToolPolicyRecord }
type Group = {
  cls: ToolClass
  services: ToolPolicyInventoryServiceV1[]
  record: ToolPolicyRecord | undefined
  toolCount: number
  verified: boolean
}
/** 选择框的一项:三态之一,或「跟随上级」(= 删掉这一层的 override)。 */
type Choice = ToolPolicyState | "inherit"

/**
 * 设置页吸顶页头上的范围切换与搜索(#1994 #perm-settings)。页头由设置页画,清单由本节画,两边读写同一份状态。
 * `locationWorkspace` 是当前位置自己的分区,清单按位置读回后由本节写入;是项目分区时页头才给「全局 | 项目」切换。
 */
export type ToolsView = {
  scope: () => "location" | "user"
  setScope: (scope: "location" | "user") => void
  query: () => string
  setQuery: (query: string) => void
  locationWorkspace: () => string | undefined
  setLocationWorkspace: (workspace: string | undefined) => void
}

export function createToolsView(): ToolsView {
  const [scope, setScope] = createSignal<"location" | "user">("location")
  const [query, setQuery] = createSignal("")
  const [locationWorkspace, setLocationWorkspace] = createSignal<string>()
  return { scope, setScope, query, setQuery, locationWorkspace, setLocationWorkspace }
}

const projectNameOf = (directory: string | undefined) => (directory ?? "").split(/[\\/]/).filter(Boolean).pop() ?? ""

/** 页头操作:「全局 | 项目」(只在项目里出现)+ 搜索工具。 */
export function ToolsHeader(props: { view: ToolsView; directory: string | undefined }) {
  const projectScoped = () => {
    const workspace = props.view.locationWorkspace()
    return Boolean(props.directory) && workspace !== undefined && workspace !== USER_GLOBAL_WORKSPACE
  }
  return (
    <>
      <Show when={projectScoped()}>
        <SegmentedControl
          label={t("codepuppy.settings.scopeLabel")}
          size="sm"
          value={props.view.scope()}
          onChange={(value) => props.view.setScope(value)}
          items={[
            { value: "user", label: t("codepuppy.settings.scopeGlobal") },
            { value: "location", label: projectNameOf(props.directory) },
          ]}
        />
      </Show>
      <SearchInput
        class="codepuppy-tools-search"
        label={t("codepuppy.settings.toolsSearch")}
        placeholder={t("codepuppy.settings.toolsSearchPlaceholder")}
        value={props.view.query()}
        onChange={props.view.setQuery}
      />
    </>
  )
}

export function CodePuppySettingsTools(props: {
  open: boolean
  active: boolean
  directory: string | undefined
  api: ToolPolicyApi
  /**
   * #1994 (DESIGN §4.5.1, orchestrator ruling r1):设置「工具与网络」—— 全局 / 当前项目切换,以及「已允许的文件夹与命令」。
   * 扩展详情里的嵌入不带它(只看那一个扩展的工具)。
   */
  scoped?: boolean
  /** 设置页页头上的范围与搜索;不给(扩展详情里的嵌入)= 按位置读、不筛选。 */
  view?: ToolsView
  /** #2000(样张 #hub-stage-status 的「工具」页):扩展详情里只列这个扩展自己的服务与工具,不带整类的总开关。 */
  onlyServices?: (service: ToolPolicyInventoryServiceV1) => boolean
  /** #2000:给了就多一列「本周调用」(这个工具本周被调用的次数)。 */
  callsThisWeek?: (tool: ToolPolicyInventoryToolV1) => number
  /** 读到清单时告诉嵌入方(扩展详情用它把调用记录里的工具名换成显示名)。 */
  onInventory?: (inventory: ToolPolicyInventoryV1) => void
  connectors?: readonly ExtensionComponentStatus[]
  connectorAction?: (connector: ExtensionComponentStatus) => JSX.Element
}) {
  const view = props.view ?? createToolsView()
  const [load, setLoad] = createSignal<LoadState>({ state: "idle" })
  const [inventory, setInventory] = createSignal<ToolPolicyInventoryV1 | null>(null)
  const [pending, setPending] = createSignal<ReadonlySet<string>>(new Set())
  const [failures, setFailures] = createSignal<ReadonlyMap<string, Failure>>(new Map())
  const [confirm, setConfirm] = createSignal<Confirm | null>(null)
  const [collapsed, setCollapsed] = createSignal<ReadonlySet<string>>(new Set())
  const [live, setLive] = createSignal("")
  const [resetting, setResetting] = createSignal(false)
  const [capabilities, setCapabilities] = createSignal<readonly CapabilityScopeRules[]>([])
  // 首页(没有打开项目)也能管全局:请求经默认对话目录路由到引擎,读写用户全局分区。
  const [defaultDirectory, { refetch: refetchDefaultDirectory }] = createResource(() => (props.directory ? false : true), () => loadDefaultWorkspaceDir())
  const routeDirectory = () => props.directory ?? (defaultDirectory.loading ? undefined : defaultDirectory())
  /** 「全局」= 用户全局分区;「当前项目」= 这个目录所在的分区(git 项目按项目,其余就是全局)。没有项目 ⇒ 只有全局。 */
  const scopeKind = (): "location" | "user" => (props.directory ? view.scope() : "user")
  const scope = (): ToolPolicyScope | undefined => (scopeKind() === "user" ? { kind: "user" } : undefined)
  let run = 0
  let loadedFor: string | undefined
  let alertToFocus: HTMLElement | undefined
  let banner: HTMLDivElement | undefined
  let bannerFocused = false

  const reload = (silent: boolean) => {
    const directory = routeDirectory()
    if (!directory) return
    const current = ++run
    if (!silent) setLoad({ state: "loading" })
    const kind = scopeKind()
    void props.api.inventory(scope() ? { directory, scope: scope() } : { directory }).then(
      (result) => {
        if (current !== run || !props.open) return
        if (result.ok) {
          setInventory(result.inventory)
          props.onInventory?.(result.inventory)
          setCapabilities(result.capabilities ?? [])
          if (kind === "location") view.setLocationWorkspace(result.inventory.partition.workspace)
          setLoad({ state: "ready" })
          return
        }
        setInventory(null)
        setLoad({ state: "failed", code: result.code })
      },
      () => {
        if (current !== run || !props.open) return
        setInventory(null)
        setLoad({ state: "failed", code: "request-failed" })
      },
    )
  }

  // 首次进入本节(或项目目录、范围变了)才读;关闭整页时作废在途读取,下次打开重读。
  createEffect(
    on(
      () => [props.open, props.active, routeDirectory(), scopeKind(), !props.directory && defaultDirectory.loading] as const,
      ([open, active, directory, kind, resolving]) => {
        if (!open) {
          run += 1
          loadedFor = undefined
          setInventory(null)
          setLoad({ state: "idle" })
          setFailures(new Map())
          setConfirm(null)
          setCollapsed(new Set<string>())
          bannerFocused = false
          return
        }
        if (!active) return
        if (!directory) {
          loadedFor = undefined
          setInventory(null)
          // 默认对话目录还在解析 ⇒ 读取中;解析不出来 ⇒ 与读取失败同一张卡(带重试)。
          setLoad(resolving ? { state: "loading" } : { state: "failed", code: "request-failed" })
          return
        }
        if (loadedFor === `${kind}\u0000${directory}`) return
        loadedFor = `${kind}\u0000${directory}`
        setFailures(new Map())
        setConfirm(null)
        setCollapsed(new Set<string>())
        bannerFocused = false
        reload(false)
      },
    ),
  )

  // #1994:审批卡的「始终允许」(或另一个设置面)写成功后,打开着的这一面马上重读;自己发的不重复读。
  // 没在看这一节时只作废缓存,下次进来再读。
  const origin = `settings-tools:${createUniqueId()}`
  const announce = () => window.dispatchEvent(new CustomEvent<ToolPolicyChangedDetail>(TOOL_POLICY_CHANGED_EVENT, { detail: { origin } }))
  createEffect(() => {
    if (!props.open) return
    const changed = (event: Event) => {
      if ((event as CustomEvent<ToolPolicyChangedDetail>).detail?.origin === origin) return
      if (props.active && routeDirectory() && loadedFor !== undefined) reload(true)
      else loadedFor = undefined
    }
    window.addEventListener(TOOL_POLICY_CHANGED_EVENT, changed)
    onCleanup(() => window.removeEventListener(TOOL_POLICY_CHANGED_EVENT, changed))
  })

  const quarantined = () => inventory()?.user.status === "quarantined"
  const managedUnreadable = () => inventory()?.managed.status === "unreadable"
  const readOnly = () => quarantined() || managedUnreadable() || resetting()

  // 损坏 / 管理策略不可读:整节横幅接管焦点(一次)。
  createEffect(() => {
    if (!(quarantined() || managedUnreadable()) || bannerFocused) return
    bannerFocused = true
    queueMicrotask(() => banner?.focus())
  })
  createEffect(() => {
    if (!quarantined() && !managedUnreadable()) bannerFocused = false
  })

  onCleanup(() => {
    run += 1
  })

  const groups = createMemo((): Group[] => {
    const inv = inventory()
    if (!inv) return []
    return CLASS_ORDER.map((cls) => {
      const services = inv.services.filter((service) => service.class === cls && (!props.onlyServices || props.onlyServices(service)))
      const record = inv.classRecords.find((item) => item.selector.level === "class" && item.selector.class === cls)
      return {
        cls,
        services,
        record,
        toolCount: services.reduce((sum, service) => sum + service.tools.length, 0),
        verified: services.length > 0 && services.every((service) => service.authority.kind === "codepuppy-cloud"),
      }
    }).filter((group) => !props.onlyServices || group.services.length > 0)
  })

  // 搜索:按显示名、原名与服务名包含匹配(不分大小写);服务名命中 ⇒ 整个服务都在。
  const needle = () => view.query().trim().toLowerCase()
  const toolMatches = (tool: ToolPolicyInventoryToolV1) => {
    const q = needle()
    return !q || toolTitle(tool).toLowerCase().includes(q) || tool.identity.name.toLowerCase().includes(q)
  }
  const serviceTools = (service: ToolPolicyInventoryServiceV1) =>
    needle() && !service.origin.toLowerCase().includes(needle()) ? service.tools.filter(toolMatches) : service.tools
  const visibleServices = (group: Group) => group.services.filter((service) => serviceTools(service).length > 0)
  const visibleGroups = () => groups().filter((group) => group.services.length > 0 && (!needle() || visibleServices(group).length > 0))

  const isPending = (key: string) => pending().has(key)
  const failureFor = (key: string) => failures().get(key)

  const write = (key: string, op: () => Promise<ToolPolicyWriteResult>) => {
    if (isPending(key) || readOnly()) return
    const attempt = () => {
      setFailures((current) => {
        const next = new Map(current)
        next.delete(key)
        return next
      })
      setPending((current) => new Set(current).add(key))
      setLive("")
      void op()
        .then(
          (result) => result,
          (): ToolPolicyWriteResult => ({ ok: false, code: "request-failed" }),
        )
        .then((result) => {
          setPending((current) => {
            const next = new Set(current)
            next.delete(key)
            return next
          })
          if (result.ok) announce()
          if (!props.open) return
          if (result.ok) {
            setLive(t("codepuppy.settings.toolsSaved"))
            reload(true)
            return
          }
          setFailures((current) => new Map(current).set(key, { code: result.code, retry: attempt }))
          // 409 = 文档在我们读完清单之后进了 quarantine:横幅与「重置」只在 inventory 说 quarantined 时才渲染,
          // 不重读的话提示「先在上方重置」而上方没有按钮 —— 重读让横幅出现,重试才有路可走。
          if (result.code === "quarantined") reload(true)
          queueMicrotask(() => alertToFocus?.focus())
        })
    }
    attempt()
  }

  const target = () => ({ directory: routeDirectory() ?? "", ...(scope() ? { scope: scope() } : {}) })
  const setRecord = (record: ToolPolicyRecord) => write(keyOf(record.selector), () => props.api.setRecord({ ...target(), record }))
  const removeRecord = (selector: ToolPolicySelector) => write(keyOf(selector), () => props.api.removeRecord({ ...target(), selector }))
  // DataTable rows carry display cells only; the rule and its scope are looked up by the row key.
  const capabilityTargets = new Map<string, { scope: CapabilityScopeRules["scope"]; action: string; resource: string }>()
  const removeCapability = (key: string) => {
    const target = capabilityTargets.get(key)
    if (!target) return
    write(key, () => props.api.removeRecord({ capabilityScope: target.scope, rule: { action: target.action, resource: target.resource, effect: "allow" } }))
  }

  type CapabilityRow = { key: string; kind: string; content: string; scopeLabel: string; at: string; added: string }
  const capabilityRows = createMemo((): CapabilityRow[] => {
    capabilityTargets.clear()
    return capabilities().flatMap((group) =>
      group.rules.map((rule: CapabilityRuleEntry) => {
        const key = `capability:${group.scope.workspaceKey}:${rule.action}:${rule.resource}`
        capabilityTargets.set(key, { scope: group.scope, action: rule.action, resource: rule.resource })
        return {
          key,
          kind: capabilityKind(rule.action),
          content: capabilityContent(rule.action, rule.resource),
          scopeLabel: group.scope.kind === "user" ? t("codepuppy.settings.scopeGlobal") : projectNameOf(props.directory),
          at: rule.at,
          added: new Date(rule.at).toLocaleDateString(),
        }
      }),
    )
  })

  /**
   * 选择框落值(§4):收紧一选即存;class / service 层启用先确认;service / tool 层启用带当前 digest;
   * 「跟随上级」= 删掉这一层的 override。没有可核验的 digest 时「启用」那一项本身是禁用的,这里不再判。
   */
  const choose = (selector: ToolPolicySelector, choice: Choice, digest: string | undefined, current?: ToolPolicyState) => {
    setConfirm(null)
    if (choice === "inherit") {
      if (current !== undefined) removeRecord(selector)
      return
    }
    if (choice === current) return
    if (choice !== "enabled") {
      setRecord({ selector, state: choice })
      return
    }
    if (selector.level === "class") {
      setConfirm({ key: keyOf(selector), level: "class", record: { selector, state: choice } })
      return
    }
    if (digest === undefined) return
    const record: ToolPolicyRecord = { selector, state: choice, bindingDigest: digest }
    if (selector.level === "service") {
      setConfirm({ key: keyOf(selector), level: "service", record })
      return
    }
    setRecord(record)
  }

  const reset = () => {
    const directory = routeDirectory()
    if (!directory || resetting()) return
    setResetting(true)
    setLive("")
    void props.api
      .reset(scope() ? { directory, scope: scope() } : { directory })
      .then(
        (result) => result,
        () => ({ ok: false as const, code: "request-failed" as const }),
      )
      .then((result) => {
        setResetting(false)
        if (result.ok) announce()
        if (!props.open) return
        if (result.ok) {
          setLive(t("codepuppy.settings.toolsSaved"))
          reload(true)
          return
        }
        setFailures((current) => new Map(current).set("reset", { code: result.code, retry: reset }))
        queueMicrotask(() => alertToFocus?.focus())
      })
  }

  const toggleService = (key: string) =>
    setCollapsed((current) => {
      const next = new Set(current)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
  // 默认:每组第一个服务展开,其余折叠;用户点过之后按点的来;搜索时命中的服务都展开。
  const expanded = (service: ToolPolicyInventoryServiceV1, index: number) => {
    if (needle()) return true
    const key = keyOf(serviceSelector(service))
    return collapsed().has(key) ? index !== 0 : index === 0
  }

  const loadTitle = (code: ToolPolicyReadFailureCode) => {
    if (code === "engine-unavailable") return t("codepuppy.settings.toolsLoadEngine")
    if (code === "not-wired") return t("codepuppy.settings.toolsLoadNotWired")
    return t("codepuppy.settings.toolsLoadFailed")
  }
  const failureDetail = (failure: Failure) =>
    failure.code === "quarantined"
      ? t("codepuppy.settings.toolsSaveFailedQuarantined")
      : t("codepuppy.settings.toolsSaveFailed")
  /** 行尾的保存状态:写入中转圈,失败标红并给重试(重试 = 同一条记录再写一次)。 */
  const rowStatus = (key: string) => (isPending(key) ? "saving" : failureFor(key) ? "error" : undefined)

  // ── 子组件 ─────────────────────────────────────────────────────────────────
  /** 一个选择框:触发器写生效值,展开后勾在用户 override 上(没有就勾「跟随上级」)。 */
  const Choose = (choose: {
    label: string
    record: ToolPolicyState | undefined
    shown: ToolPolicyState
    inherit: string
    disabled: boolean
    enableBlocked: boolean
    onChoose: (choice: Choice) => void
  }) => {
    const options = (): SelectOption<Choice>[] => [
      { value: "enabled", label: stateLabel("enabled"), disabled: choose.enableBlocked },
      { value: "ask", label: stateLabel("ask") },
      { value: "disabled", label: stateLabel("disabled") },
      { value: "inherit", label: choose.inherit },
    ]
    return (
      <Select<Choice>
        label={choose.label}
        hideLabel
        size="sm"
        value={choose.record ?? "inherit"}
        display={stateLabel(choose.shown)}
        options={options()}
        disabled={choose.disabled}
        onChange={choose.onChoose}
      />
    )
  }

  // 扩展详情「工具」页那张表(HubToolsTable)的写入失败:表格行里放不下设置行的就地报错,在表上方给一条。
  const RowAlert = (alert: { failureKey: string }) => (
    <Show when={failureFor(alert.failureKey)}>
      {(failure) => (
        <div ref={(element) => (alertToFocus = element)} class="codepuppy-tools-banner err" role="alert" tabIndex={-1} data-tools-row-alert>
          <span class="codepuppy-tools-dot" aria-hidden="true" />
          <div>
            <b>{t("codepuppy.settings.toolsSaveFailed")}</b>
            {failureDetail(failure())}
            <div class="codepuppy-tools-act">
              <Button size="sm" data-tools-retry onClick={() => failure().retry()}>
                {t("codepuppy.common.retry")}
              </Button>
            </div>
          </div>
        </div>
      )}
    </Show>
  )

  const ConfirmBar = (bar: { forKey: string }) => (
    <Show when={confirm()?.key === bar.forKey ? confirm() : null}>
      {(item) => (
        <div
          class="codepuppy-tools-confirm"
          role="alertdialog"
          aria-label={
            item().level === "class"
              ? t("codepuppy.settings.toolsConfirmClassTitle")
              : t("codepuppy.settings.toolsConfirmServiceTitle")
          }
          data-tools-confirm
        >
          <span>
            <b>
              {item().level === "class"
                ? t("codepuppy.settings.toolsConfirmClassTitle")
                : t("codepuppy.settings.toolsConfirmServiceTitle")}
            </b>{" "}
            {item().level === "class"
              ? t("codepuppy.settings.toolsConfirmClassDetail")
              : t("codepuppy.settings.toolsConfirmServiceDetail")}
          </span>
          <span class="codepuppy-tools-sp" />
          <Button
            size="sm"
            variant="primary"
            data-tools-confirm-accept
            onClick={() => {
              const record = item().record
              setConfirm(null)
              setRecord(record)
            }}
          >
            {t("codepuppy.settings.toolsConfirm")}
          </Button>
          <Button size="sm" variant="ghost" data-tools-cancel onClick={() => setConfirm(null)}>
            {t("codepuppy.settings.toolsCancel")}
          </Button>
        </div>
      )}
    </Show>
  )

  const DevDetails = (dev: { tools: readonly ToolPolicyInventoryToolV1[] }) => (
    <details class="codepuppy-tools-dev" data-tools-dev>
      <summary>{t("codepuppy.settings.toolsDevDetails")}</summary>
      <div>
        <For each={dev.tools}>
          {(item) => (
            <div>
              {item.canonical} · {item.technicalId} · {t("codepuppy.settings.toolsDevBinding", { digest: shortDigest(item.bindingDigest) })}
            </div>
          )}
        </For>
      </div>
    </details>
  )

  /** 整类那一行:「全部本地工具」+ 选择框(默认 = 本类的出厂值)。 */
  const ClassRow = (cr: { group: Group }) => {
    const selector = (): ToolPolicySelector => ({ level: "class", class: cr.group.cls })
    const key = () => keyOf(selector())
    const current = () => cr.group.record?.state
    return (
      <>
        <div data-tools-class-row={cr.group.cls}>
          <SettingRow
            compact
            title={t("codepuppy.settings.toolsClassRow", { name: classLabel(cr.group.cls) })}
            status={rowStatus(key())}
            error={failureFor(key()) ? failureDetail(failureFor(key())!) : undefined}
            onRetry={() => failureFor(key())?.retry()}
            control={
              <Choose
                label={t("codepuppy.settings.toolsGroupLabel", { name: classLabel(cr.group.cls) })}
                record={current()}
                shown={current() ?? classDefault(cr.group.cls)}
                inherit={t("codepuppy.settings.toolsClassDefault", { state: effectiveLabel(classDefault(cr.group.cls)) })}
                disabled={readOnly() || isPending(key())}
                enableBlocked={false}
                onChoose={(choice) => choose(selector(), choice, undefined, current())}
              />
            }
          />
        </div>
        <ConfirmBar forKey={key()} />
      </>
    )
  }

  const ToolRow = (tr: { tool: ToolPolicyInventoryToolV1; group: Group; service: ToolPolicyInventoryServiceV1; nested: boolean }) => {
    const selector = (): ToolPolicySelector => ({ level: "tool", canonical: tr.tool.canonical })
    const key = () => keyOf(selector())
    const reason = () => tr.tool.effective.reason
    const locked = () => lockedBy(reason())
    const rebind = () => reason().kind === "binding-changed"
    // 失效的记录在哪一层:tool 层 ⇒ 本行给「重新启用」;service 层 ⇒ 服务行给,本行只显示原因。
    const rebindLevel = () => {
      const r = reason()
      return r.kind === "binding-changed" ? r.level : undefined
    }
    const classValue = () => tr.group.record?.state ?? classDefault(tr.group.cls)
    // 「跟随上级」时它会是什么:服务层有设置就跟服务,否则跟整类。
    const inherited = () => tr.service.record?.state ?? classValue()
    const inheritLabel = () =>
      tr.nested
        ? t("codepuppy.settings.toolsFollowService", { name: tr.service.origin, state: effectiveLabel(inherited()) })
        : t("codepuppy.settings.toolsFollowClass", { state: effectiveLabel(inherited()) })
    // #1593 AC5:只有真有计费数据的工具才挂徽标。
    const billing = () =>
      (tr.group.cls === "codepuppy-cloud" || tr.group.cls === "third-party-mcp") && tr.tool.billing
        ? t("codepuppy.settings.toolsBilling", { value: tr.tool.billing.class })
        : undefined
    // 重新启用:以**当前** digest 重写 enabled 记录,层级 = 失效的那条记录所在层(§3)。
    const reenable = () => {
      const r = reason()
      if (r.kind !== "binding-changed") return
      const digest = tr.tool.bindingDigest
      if (digest === undefined) return
      if (r.level === "tool") setRecord({ selector: selector(), state: "enabled", bindingDigest: digest })
    }
    return (
      <div data-tools-row={tr.tool.canonical} data-locked={locked() ? "" : undefined}>
        <SettingRow
          compact
          nested={tr.nested}
          icon={builtinTool(tr.tool)?.icon}
          title={toolTitle(tr.tool)}
          badge={
            <>
              <Show when={tr.tool.newlyDiscovered}>
                <Badge tone="info">{t("codepuppy.settings.toolsNew")}</Badge>
              </Show>
              <Show when={billing()}>{(value) => <Badge>{value()}</Badge>}</Show>
            </>
          }
          description={
            // 只有被锁住或需要重新启用的行才说原因;其余行的生效值就写在选择框上。
            locked() || rebind() ? (
              <span class="codepuppy-tools-why">
                <Show when={locked()}>
                  <Icon name="lock" size={12} label={t("codepuppy.settings.toolsLocked")} />
                </Show>
                {reasonCopy(reason())}
              </span>
            ) : undefined
          }
          status={rowStatus(key())}
          error={failureFor(key()) ? failureDetail(failureFor(key())!) : undefined}
          onRetry={() => failureFor(key())?.retry()}
          control={
            <>
              <Show when={rebindLevel() === "tool"}>
                <DSButton size="sm" data-tools-reenable disabled={readOnly() || isPending(key()) || tr.tool.bindingDigest === undefined} onClick={reenable}>
                  {t("codepuppy.settings.toolsReenable")}
                </DSButton>
              </Show>
              <Choose
                label={toolTitle(tr.tool)}
                record={tr.tool.record?.state}
                shown={tr.tool.effective.state}
                inherit={inheritLabel()}
                disabled={locked() || readOnly() || isPending(key())}
                enableBlocked={tr.tool.bindingDigest === undefined}
                onChoose={(choice) => choose(selector(), choice, tr.tool.bindingDigest, tr.tool.record?.state)}
              />
            </>
          }
        />
      </div>
    )
  }

  // ── #2000 连接器详情的「工具」页(样张 #hub-stage-enabled):一张表 —— 工具 / 风险 / 权限;
  // 表头搜索工具与「全部工具」(服务层设置),表尾「n / m 项」。写入走与设置页同一条 choose / setRecord。
  const [toolQuery, setToolQuery] = createSignal("")
  const [connectorFilter, setConnectorFilter] = createSignal("all")
  const stateOptions = (enableBlocked: boolean) =>
    STATES.map((state) => ({ value: state, label: stateLabel(state), disabled: state === "enabled" && enableBlocked }))
  const hubServices = createMemo(() => groups().flatMap((group) => group.services.map((service) => ({ service, group }))))
  const hubTools = createMemo(() => hubServices().flatMap(({ service }) => service.tools))
  const hubToolRows = createMemo(() => {
    const query = toolQuery().trim().toLowerCase()
    return hubTools()
      .filter((item) => !query || `${toolDisplayName(item)} ${item.identity.name}`.toLowerCase().includes(query))
      .map((item) => ({ key: item.canonical, name: toolDisplayName(item), calls: props.callsThisWeek?.(item) ?? 0 }))
  })
  const hubTool = (canonical: string) => hubTools().find((item) => item.canonical === canonical)

  const ToolPermission = (cell: { tool: ToolPolicyInventoryToolV1 }) => {
    const selector = (): ToolPolicySelector => ({ level: "tool", canonical: cell.tool.canonical })
    const reason = () => cell.tool.effective.reason
    const rebindLevel = () => {
      const r = reason()
      return r.kind === "binding-changed" ? r.level : undefined
    }
    return (
      <Show
        when={rebindLevel() === undefined}
        fallback={
          <Show when={rebindLevel() === "tool"}>
            <DSButton
              size="xs"
              variant="secondary"
              data-tools-reenable
              disabled={readOnly() || isPending(keyOf(selector())) || cell.tool.bindingDigest === undefined}
              onClick={() => cell.tool.bindingDigest !== undefined && setRecord({ selector: selector(), state: "enabled", bindingDigest: cell.tool.bindingDigest })}
            >
              {t("codepuppy.settings.toolsReenable")}
            </DSButton>
          </Show>
        }
      >
        <DSSelect
          width={props.connectors ? 128 : undefined}
          size="sm"
          hideLabel
          label={toolDisplayName(cell.tool)}
          value={props.connectors ? cell.tool.record?.state ?? "inherit" : cell.tool.record?.state ?? cell.tool.effective.state}
          options={props.connectors ? [{ value: "inherit", label: "跟随默认" }, ...stateOptions(cell.tool.bindingDigest === undefined).map(item => ({ ...item, label: item.value === "enabled" ? "始终启用" : item.value === "ask" ? "每次询问" : "停用" }))] : stateOptions(cell.tool.bindingDigest === undefined)}
          disabled={lockedBy(reason()) || readOnly() || isPending(keyOf(selector()))}
          onChange={(state) => choose(selector(), state, cell.tool.bindingDigest, cell.tool.record?.state)}
        />
      </Show>
    )
  }

  const ServicePermission = (cell: { service: ToolPolicyInventoryServiceV1; group: Group; named: boolean }) => {
    const selector = () => serviceSelector(cell.service)
    const rebind = () => cell.service.tools.some((item) => item.effective.reason.kind === "binding-changed" && item.effective.reason.level === "service")
    const inherited = (): ToolPolicyState => cell.group.record?.state ?? (cell.group.cls === "builtin" ? "enabled" : "ask")
    return (
      <span data-tools-service={`${cell.service.source}:${cell.service.origin}`}>
        <span class="faint">{props.connectors ? "整组默认" : cell.named ? cell.service.origin : t("codepuppy.settings.toolsAll")}</span>
        <Show
          when={!rebind()}
          fallback={
            <DSButton
              size="xs"
              variant="secondary"
              data-tools-reenable
              disabled={readOnly() || isPending(keyOf(selector())) || cell.service.bindingDigest === undefined}
              onClick={() => cell.service.bindingDigest !== undefined && setRecord({ selector: selector(), state: "enabled", bindingDigest: cell.service.bindingDigest })}
            >
              {t("codepuppy.settings.toolsReenable")}
            </DSButton>
          }
        >
          <DSSelect
            width={props.connectors ? 128 : undefined}
            size="sm"
            hideLabel
            label={t("codepuppy.settings.toolsServiceLabel", { name: cell.service.origin })}
            value={props.connectors ? cell.service.record?.state ?? "inherit" : cell.service.record?.state ?? inherited()}
            options={props.connectors ? [{ value: "inherit", label: `默认（${inherited() === "enabled" ? "免问" : inherited() === "ask" ? "询问" : "停用"}）` }, ...stateOptions(cell.service.bindingDigest === undefined).map(item => ({ ...item, label: item.value === "enabled" ? "始终启用" : item.value === "ask" ? "每次询问" : "停用" }))] : stateOptions(cell.service.bindingDigest === undefined)}
            disabled={readOnly() || isPending(keyOf(selector()))}
            onChange={(state) => choose(selector(), state, cell.service.bindingDigest, cell.service.record?.state)}
          />
        </Show>
      </span>
    )
  }

  const groupedRows = createMemo(() => (props.connectors ?? []).filter(connector => connectorFilter() === "all" || connector.componentId === connectorFilter()).flatMap(connector => {
    const service = hubServices().find(item => item.service.origin === connector.name)
    const ready = connector.enabled && connector.connection.kind === "connected" && (connector.auth.kind === "not_required" || connector.auth.kind === "authenticated")
    const query = toolQuery().trim().toLowerCase()
    const tools = ready ? (service?.service.tools ?? []).filter(tool => {
      const copy = connector.tools?.find(item => item.name === tool.identity.name)
      return !query || `${copy?.title ?? tool.title ?? ""} ${tool.identity.name} ${copy?.description ?? ""}`.toLowerCase().includes(query)
    }) : []
    if (query && !tools.length && !(connector.displayName ?? connector.name ?? "").toLowerCase().includes(query)) return []
    return [{ key: "group:" + connector.componentId, name: connector.displayName ?? connector.name ?? "连接器", connector: connector.componentId, group: true }, ...tools.map(tool => ({ key: tool.canonical, name: connector.tools?.find(item => item.name === tool.identity.name)?.title ?? tool.title ?? tool.identity.name, connector: connector.componentId, group: false }))]
  }))
  const GroupedToolsTable = () => (
    <div class="package-tools" data-tools-table>
      <For each={hubServices()}>{({ service }) => <><ConfirmBar forKey={keyOf(serviceSelector(service))} /><RowAlert failureKey={keyOf(serviceSelector(service))} /></>}</For>
      <For each={hubTools()}>{tool => <RowAlert failureKey={keyOf({ level: "tool", canonical: tool.canonical })} />}</For>
      <DataTable label="工具" dense rows={groupedRows()} rowKey={row => row.key} rowClass={row => row.group ? "grp" : undefined}
        title={<span class="package-tools-search"><SearchInput label="搜索工具" placeholder="搜索工具" value={toolQuery()} onChange={setToolQuery} /><Show when={(props.connectors?.length ?? 0) > 1}><DSSelect hideLabel size="sm" label="筛选连接器" value={connectorFilter()} onChange={setConnectorFilter} options={[{ value: "all", label: "全部连接器" }, ...(props.connectors ?? []).map(item => ({ value: item.componentId, label: item.displayName ?? item.name ?? "连接器" }))]} /></Show></span>}
        columns={[
          { key: "name", label: "工具", render: row => {
            const connector = () => props.connectors?.find(item => item.componentId === row.connector)
            const tool = () => hubTool(row.key)
            const copy = () => connector()?.tools?.find(item => item.name === tool()?.identity.name)
            return <Show when={!row.group} fallback={<span class="grp-h">{row.name}<span class="faint num">{connector()?.enabled && connector()?.connection.kind === "connected" ? connector()?.tools?.length : ""}</span></span>}><span><span class="nm"><span data-tools-row={row.key}>{row.name}</span><code class="id">{tool()?.identity.name}</code></span><span class="ds">{copy()?.description}</span></span></Show>
          } },
          { key: "risk", label: "风险", render: row => row.group ? undefined : (() => { const tool = hubTool(row.key); const connector = props.connectors?.find(item => item.componentId === row.connector); const risk = connector?.tools?.find(item => item.name === tool?.identity.name)?.risk ?? (tool?.annotations?.destructiveHint ? "high" : tool?.authority.kind !== "not-asserted" && tool?.annotations?.readOnlyHint ? "low" : "mid"); return <RiskTag level={risk} label={risk === "low" ? "只读" : risk === "high" ? "高危" : "修改"} /> })() },
          { key: "permission", label: "权限", align: "right", render: row => {
            const connector = () => props.connectors?.find(item => item.componentId === row.connector)
            const service = () => hubServices().find(item => item.service.origin === connector()?.name)
            return <span class="package-tool-permission"><Show when={row.group} fallback={<Show when={hubTool(row.key)}>{tool => <ToolPermission tool={tool()} />}</Show>}><Show when={connector()?.enabled && connector()?.connection.kind === "connected" && (connector()?.auth.kind === "authenticated" || connector()?.auth.kind === "not_required")} fallback={connector() && props.connectorAction?.(connector()!)}><Show when={service()}>{item => <ServicePermission service={item().service} group={item().group} named={false} />}</Show></Show></Show></span>
          } },
        ]}
        footer={<span class="num">{groupedRows().filter(row => !row.group).length} / {hubTools().length} 项</span>}
      />
    </div>
  )

  const HubToolsTable = () => (
    <Show when={props.connectors} fallback={<LegacyHubToolsTable />}><GroupedToolsTable /></Show>
  )
  const LegacyHubToolsTable = () => (
    <div data-tools-table>
      <For each={hubServices()}>
        {({ service }) => (
          <>
            <ConfirmBar forKey={keyOf(serviceSelector(service))} />
            <RowAlert failureKey={keyOf(serviceSelector(service))} />
          </>
        )}
      </For>
      <For each={hubTools()}>{(item) => <RowAlert failureKey={keyOf({ level: "tool", canonical: item.canonical })} />}</For>
      <DataTable
        label={t("codepuppy.settings.toolsColumnTool")}
        dense
        title={<SearchInput label={t("codepuppy.settings.toolsSearch")} placeholder={t("codepuppy.settings.toolsSearch")} value={toolQuery()} onChange={setToolQuery} />}
        actions={<For each={hubServices()}>{({ service, group }) => <ServicePermission service={service} group={group} named={hubServices().length > 1} />}</For>}
        rows={hubToolRows()}
        rowKey={(row) => row.key}
        columns={[
          { key: "name", label: t("codepuppy.settings.toolsColumnTool"), render: (row) => <span data-tools-row={row.key}>{row.name}</span> },
          {
            key: "risk",
            label: t("codepuppy.settings.toolsColumnRisk"),
            render: (row) => <Show when={toolRiskLevel(hubTool(row.key)?.annotations)}>{(level) => <RiskTag level={level()} label={riskWord(level())} />}</Show>,
          },
          ...(props.callsThisWeek
            ? [{ key: "calls", label: t("codepuppy.settings.toolsColumnWeekCalls"), align: "right" as const, sortable: true, render: (row: { calls: number }) => <span class="num" classList={{ faint: row.calls === 0 }} data-tools-calls>{row.calls}</span> }]
            : []),
          { key: "state", label: t("codepuppy.settings.toolsColumnPermission"), render: (row) => <Show when={hubTool(row.key)}>{(item) => <ToolPermission tool={item()} />}</Show> },
        ]}
        footer={<span class="num">{t("codepuppy.settings.toolsShownCount", { shown: hubToolRows().length, total: hubTools().length })}</span>}
      />
    </div>
  )

  const ServiceRow = (sr: { service: ToolPolicyInventoryServiceV1; index: number; group: Group }) => {
    const selector = () => serviceSelector(sr.service)
    const key = () => keyOf(selector())
    const open = () => expanded(sr.service, sr.index)
    const rebind = () =>
      sr.service.tools.some(
        (item) => item.effective.reason.kind === "binding-changed" && item.effective.reason.level === "service",
      )
    const newCount = () => sr.service.tools.filter((item) => item.newlyDiscovered).length
    const classValue = () => sr.group.record?.state ?? classDefault(sr.group.cls)
    // 服务层「重新启用」:失效的是 service 层记录 ⇒ 以服务当前 digest 重写。
    const reenable = () => {
      const digest = sr.service.bindingDigest
      if (digest === undefined) return
      setRecord({ selector: selector(), state: "enabled", bindingDigest: digest })
    }
    return (
      <>
        <div data-tools-service={`${sr.service.source}:${sr.service.origin}`}>
          <SettingRow
            compact
            lead={
              <IconButton
                icon={open() ? "chevron-down" : "chevron-right"}
                size="sm"
                data-tools-expand
                aria-expanded={open() ? "true" : "false"}
                label={open() ? t("codepuppy.settings.toolsCollapse", { name: sr.service.origin }) : t("codepuppy.settings.toolsExpand", { name: sr.service.origin })}
                onClick={() => toggleService(key())}
              />
            }
            title={sr.service.origin}
            badge={
              <>
                <Show when={sr.service.authority.kind === "codepuppy-cloud"}>
                  <Badge tone="info">{t("codepuppy.settings.toolsVerified")}</Badge>
                </Show>
                <Show when={rebind()}>
                  <Badge tone="warning">{t("codepuppy.settings.toolsChanged")}</Badge>
                </Show>
                <Show when={newCount() > 0}>
                  <Badge tone="info">{t("codepuppy.settings.toolsNewCount", { count: newCount() })}</Badge>
                </Show>
              </>
            }
            description={rebind() ? t("codepuppy.settings.toolsChangedDetail") : undefined}
            status={rowStatus(key())}
            error={failureFor(key()) ? failureDetail(failureFor(key())!) : undefined}
            onRetry={() => failureFor(key())?.retry()}
            control={
              <>
                <Show when={rebind()}>
                  <DSButton size="sm" data-tools-reenable disabled={readOnly() || isPending(key()) || sr.service.bindingDigest === undefined} onClick={reenable}>
                    {t("codepuppy.settings.toolsReenable")}
                  </DSButton>
                </Show>
                <Choose
                  label={t("codepuppy.settings.toolsServiceLabel", { name: sr.service.origin })}
                  record={sr.service.record?.state}
                  shown={sr.service.record?.state ?? classValue()}
                  inherit={t("codepuppy.settings.toolsFollowClass", { state: effectiveLabel(classValue()) })}
                  disabled={readOnly() || isPending(key())}
                  enableBlocked={sr.service.bindingDigest === undefined}
                  onChoose={(choice) => choose(selector(), choice, sr.service.bindingDigest, sr.service.record?.state)}
                />
              </>
            }
          />
        </div>
        <ConfirmBar forKey={key()} />
        <Show when={open()}>
          <For each={serviceTools(sr.service)}>{(item) => <ToolRow tool={item} group={sr.group} service={sr.service} nested />}</For>
          <DevDetails tools={sr.service.tools} />
        </Show>
      </>
    )
  }

  return (
    <>
      <div class="codepuppy-tools-live" data-tools-live role="status" aria-live="polite">
        {live()}
      </div>

      <Show when={load().state === "loading"}>
        <div data-tools-state="loading" aria-busy="true">
          <SettingGroup title={t("codepuppy.settings.toolsClassBuiltin")}>
            <div class="codepuppy-tools-skeleton">
              <Skeleton lines={4} />
            </div>
          </SettingGroup>
        </div>
      </Show>

      <Show when={load().state === "failed" ? load() : null}>
        {(failed) => (
          <div class="codepuppy-tools-banner err" role="alert" tabIndex={-1} data-tools-state="failed">
            <span class="codepuppy-tools-dot" aria-hidden="true" />
            <div>
              <b>{loadTitle((failed() as { code: ToolPolicyReadFailureCode }).code)}</b>
              <p>{t("codepuppy.settings.toolsLoadFailedDetail")}</p>
              <div class="codepuppy-tools-act">
                <Button size="sm" data-tools-retry onClick={() => (routeDirectory() ? reload(false) : void refetchDefaultDirectory())}>
                  {t("codepuppy.common.retry")}
                </Button>
              </div>
            </div>
          </div>
        )}
      </Show>

      <Show when={load().state === "ready" && inventory()}>
        {(inv) => (
          <div data-tools-state="ready">
            <Show when={quarantined()}>
              <div
                ref={(element) => (banner = element)}
                class="codepuppy-tools-banner err"
                role="alert"
                tabIndex={-1}
                data-tools-banner="quarantine"
              >
                <span class="codepuppy-tools-dot" aria-hidden="true" />
                <div>
                  <b>{t("codepuppy.settings.toolsQuarantineTitle")}</b>
                  <p>{t("codepuppy.settings.toolsQuarantineDetail")}</p>
                  <div class="codepuppy-tools-act">
                    <Button size="sm" variant="primary" data-tools-reset loading={resetting()} onClick={reset}>
                      {t("codepuppy.settings.toolsReset")}
                    </Button>
                    <small>{t("codepuppy.settings.toolsResetNote")}</small>
                  </div>
                  <Show when={failureFor("reset")}>
                    {(failure) => (
                      <div ref={(element) => (alertToFocus = element)} class="codepuppy-tools-act" role="alert" tabIndex={-1} data-tools-row-alert>
                        <span>{t("codepuppy.settings.toolsSaveFailed")}</span>
                        <Button size="sm" data-tools-retry onClick={() => failure().retry()}>
                          {t("codepuppy.common.retry")}
                        </Button>
                      </div>
                    )}
                  </Show>
                </div>
              </div>
            </Show>
            <Show when={!quarantined() && managedUnreadable()}>
              <div
                ref={(element) => (banner = element)}
                class="codepuppy-tools-banner"
                role="alert"
                tabIndex={-1}
                data-tools-banner="managed-unreadable"
              >
                <span class="codepuppy-tools-dot" aria-hidden="true" />
                <div>
                  <b>{t("codepuppy.settings.toolsManagedUnreadableTitle")}</b>
                  <p>{t("codepuppy.settings.toolsManagedUnreadableDetail")}</p>
                </div>
              </div>
            </Show>

            {/* 整节只读时用 inert(而不是 aria-hidden):展开钮与 <details> summary 本身不是 disabled,
                aria-hidden 只把它们从无障碍树里藏起来却仍可 Tab 到 —— 读屏用户会落在一个不宣告的控件上。 */}
            <div class={readOnly() ? "codepuppy-tools-dim" : undefined} inert={readOnly() ? true : undefined}>
              <Show when={props.onlyServices}>
                <HubToolsTable />
              </Show>
              <For each={props.onlyServices ? [] : visibleGroups()}>
                {(group) => (
                  <div class="codepuppy-tools-group" data-tools-class={group.cls}>
                    <SettingGroup
                      title={classLabel(group.cls)}
                      actions={
                        <>
                          {/* #1911 3A:云端工具这一类按调用计费,组标题上标出。 */}
                          <Show when={group.cls === "codepuppy-cloud"}>
                            <span data-tools-billing>
                              <Badge>{t("codepuppy.settings.toolsBilledPerCall")}</Badge>
                            </span>
                          </Show>
                          <Show when={group.verified}>
                            <Badge tone="info">{t("codepuppy.settings.toolsVerified")}</Badge>
                          </Show>
                          <span class="faint num">{group.toolCount}</span>
                        </>
                      }
                    >
                      <ClassRow group={group} />
                      <Show
                        when={group.cls !== "builtin"}
                        fallback={
                          <>
                            <For each={group.services.flatMap((service) => serviceTools(service).map((tool) => ({ tool, service })))}>
                              {(item) => <ToolRow tool={item.tool} group={group} service={item.service} nested={false} />}
                            </For>
                            <DevDetails tools={group.services.flatMap((service) => service.tools)} />
                          </>
                        }
                      >
                        <For each={visibleServices(group)}>
                          {(service, index) => <ServiceRow service={service} index={index()} group={group} />}
                        </For>
                      </Show>
                    </SettingGroup>
                  </div>
                )}
              </For>
              <Show when={needle() && visibleGroups().length === 0}>
                <p class="codepuppy-tools-none" data-tools-none>
                  {t("codepuppy.settings.toolsNoMatch", { query: view.query().trim() })}
                </p>
              </Show>

              <Show when={inv().invalid.count > 0}>
                <div class="codepuppy-tools-degraded" data-tools-invalid>
                  <span aria-hidden="true">◌</span>
                  <span>{t("codepuppy.settings.toolsInvalidCount", { count: inv().invalid.count })}</span>
                  <details class="codepuppy-tools-dev" data-tools-dev>
                    <summary>{t("codepuppy.settings.toolsDevDetails")}</summary>
                    <div>
                      <For each={inv().invalid.entries}>
                        {(entry) => (
                          <div>
                            {entry.technicalId} · {entry.detail}
                          </div>
                        )}
                      </For>
                    </div>
                  </details>
                </div>
              </Show>
            </div>
          </div>
        )}
      </Show>

      <Show when={props.scoped && load().state === "ready"}>
        <div class="codepuppy-tools-capabilities" data-tools-capabilities>
          <Show when={capabilities().some((group) => group.unreadable)}>
            <div class="codepuppy-tools-banner" role="alert" data-tools-state="capabilities-unreadable">
              <span class="codepuppy-tools-dot" aria-hidden="true" />
              <b>{t("codepuppy.settings.capabilitiesUnreadable")}</b>
            </div>
          </Show>
          <For each={[...failures().keys()].filter((key) => key.startsWith("capability:"))}>
            {(key) => (
              <Show when={failureFor(key)}>
                {(failure) => (
                  <div ref={(element) => (alertToFocus = element)} class="codepuppy-tools-act" role="alert" tabIndex={-1} data-tools-row-alert>
                    <span>{failureDetail(failure())}</span>
                    <Button size="sm" data-tools-retry onClick={() => failure().retry()}>
                      {t("codepuppy.common.retry")}
                    </Button>
                  </div>
                )}
              </Show>
            )}
          </For>
          <DataTable
            label={t("codepuppy.settings.capabilitiesTitle")}
            title={<>{t("codepuppy.settings.capabilitiesTitle")} <span class="faint num">{capabilityRows().length}</span></>}
            dense
            rows={capabilityRows()}
            rowKey={(row) => row.key}
            columns={[
              { key: "kind", label: t("codepuppy.settings.capabilityKind"), dim: true },
              { key: "content", label: t("codepuppy.settings.capabilityContent"), render: (row) => <span class="mono">{row.content}</span> },
              { key: "scopeLabel", label: t("codepuppy.settings.capabilityScope") },
              { key: "at", label: t("codepuppy.settings.capabilityAdded"), sortable: true, dim: true, render: (row) => <span class="num">{row.added}</span> },
              {
                key: "remove",
                label: "",
                align: "right",
                render: (row) => (
                  <DSButton size="xs" variant="ghost" loading={isPending(row.key)} disabled={readOnly()} data-capability-rule={row.content} onClick={() => removeCapability(row.key)}>
                    {t("codepuppy.settings.capabilityRemove")}
                  </DSButton>
                ),
              },
            ]}
          />
        </div>
      </Show>
    </>
  )
}

/** 能力规则的「类型」列:文件夹 / 命令 / 其它能力。 */
function capabilityKind(action: string) {
  if (action === "external_directory") return t("codepuppy.settings.capabilityFolder")
  if (action === "bash" || action === "shell") return t("codepuppy.settings.capabilityCommand")
  return t("codepuppy.settings.capabilityOther")
}

/** 「内容」列:文件夹去掉末尾的 `/*`,命令去掉末尾的 ` *`;其余写动作的人话(不露原始动作名),范围不是全部时跟在后面。 */
function capabilityContent(action: string, resource: string) {
  if (action === "external_directory") return resource.replace(/[\\/]\*$/, "")
  if (action === "bash" || action === "shell") return resource.replace(/ \*$/, "")
  const verb = t(actionVerbKey(action))
  return resource === "*" ? verb : `${verb} · ${resource}`
}
