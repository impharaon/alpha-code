// REQ-131 / #1130 —— Settings「工具」节:按来源分组的工具三态策略面。
// 视觉与交互基线:docs/design/2026-08-25-req131-settings-tool-policy(approved,§3 数据映射 / §4 交互规范);
// 活稿锚 docs/design/current/settings/design.html#set-tools。
//
// 这一面只消费引擎的 live inventory(#1129 `CodePuppyToolInventory.list()` 经 #1130 的 HTTP 出口 → main → IPC),
// 不建第二份工具名单、不做任何授权判决:
//   · 三态 radiogroup 显示的是**用户 override**(无记录 = 无选中);
//   · 「生效」徽标是 resolver 终值,「生效:…」小字是原因(9 型 reason 逐型文案,一型不落);
//   · 三者可以不一致(record=enabled 而 binding 变了 ⇒ 徽标是每次询问),这正是要让用户看见的。
// 逐条即写、无草稿、无整页保存键:每次写完重读 inventory,控件永远显示权威值;写失败不做乐观更新,
// 只给 role=alert + 重试(§4「写失败 ⇒ 回退到权威值」的实现就是「从不离开权威值」)。
// 收紧畅通,放宽有闸:询问 / 停用一点即存;class / service 层「启用」先弹行内确认(broad intent 明示
// 未来成员),service / tool 层的启用写入携带 inventory 给出的**当前** bindingDigest,class 层不带 ——
// 这条由 wire schema 在引擎侧再执行一次(400),本文件不是最后一道。
import { createEffect, createMemo, createSignal, createUniqueId, For, on, onCleanup, Show } from "solid-js"
import {
  TOOL_POLICY_CHANGED_EVENT,
  USER_GLOBAL_WORKSPACE,
  type CapabilityRuleEntry,
  type CapabilityScopeRules,
  type ToolPolicyChangedDetail,
  type ToolPolicyScope,
} from "../../shared/tool-policy-wire"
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
} from "../../shared/tool-policy-wire"
import { Button } from "./Button"
import { Button as DSButton, DataTable, RiskTag, SearchInput, SegmentedControl, Select as DSSelect, type RiskLevel } from "../design-system"
import { actionVerbKey } from "./PermissionDialog"
import { rovingKey, rovingTabIndex } from "./roving-focus"
import { t } from "../i18n"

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
const classCaption = (cls: ToolClass) => {
  if (cls === "builtin") return t("codepuppy.settings.toolsCapBuiltin")
  if (cls === "codepuppy-bundled") return t("codepuppy.settings.toolsCapBundled")
  if (cls === "codepuppy-cloud") return t("codepuppy.settings.toolsCapCloud")
  if (cls === "third-party-mcp") return t("codepuppy.settings.toolsCapMcp")
  return t("codepuppy.settings.toolsCapPlugin")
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
  /** #2000(样张 #hub-stage-status 的「工具」页):扩展详情里只列这个扩展自己的服务与工具,不带整类的总开关。 */
  onlyServices?: (service: ToolPolicyInventoryServiceV1) => boolean
  /** #2000:给了就多一列「本周调用」(这个工具本周被调用的次数)。 */
  callsThisWeek?: (tool: ToolPolicyInventoryToolV1) => number
  /** 读到清单时告诉嵌入方(扩展详情用它把调用记录里的工具名换成显示名)。 */
  onInventory?: (inventory: ToolPolicyInventoryV1) => void
}) {
  const [load, setLoad] = createSignal<LoadState>({ state: "idle" })
  const [inventory, setInventory] = createSignal<ToolPolicyInventoryV1 | null>(null)
  const [pending, setPending] = createSignal<ReadonlySet<string>>(new Set())
  const [failures, setFailures] = createSignal<ReadonlyMap<string, Failure>>(new Map())
  const [confirm, setConfirm] = createSignal<Confirm | null>(null)
  const [collapsed, setCollapsed] = createSignal<ReadonlySet<string>>(new Set())
  const [live, setLive] = createSignal("")
  const [resetting, setResetting] = createSignal(false)
  /** 「全局」= 用户全局分区;「当前项目」= 这个目录所在的分区(git 项目按项目,其余就是全局)。 */
  const [scopeKind, setScopeKind] = createSignal<"location" | "user">("location")
  /** 当前位置自己的分区键;是 user-global 时只有「全局」一档,不画切换。 */
  const [locationWorkspace, setLocationWorkspace] = createSignal<string>()
  const [capabilities, setCapabilities] = createSignal<readonly CapabilityScopeRules[]>([])
  const scope = (): ToolPolicyScope | undefined => (scopeKind() === "user" ? { kind: "user" } : undefined)
  let run = 0
  let loadedFor: string | undefined
  let alertToFocus: HTMLElement | undefined
  let banner: HTMLDivElement | undefined
  let bannerFocused = false

  const reload = (silent: boolean) => {
    const directory = props.directory
    if (!directory) return
    const current = ++run
    if (!silent) setLoad({ state: "loading" })
    const kind = scopeKind()
    void props.api.inventory({ directory, scope: scope() }).then(
      (result) => {
        if (current !== run || !props.open) return
        if (result.ok) {
          setInventory(result.inventory)
          props.onInventory?.(result.inventory)
          setCapabilities(result.capabilities ?? [])
          if (kind === "location") setLocationWorkspace(result.inventory.partition.workspace)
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

  // 首次进入本节(或项目目录变了)才读;关闭整页时作废在途读取,下次打开重读。
  createEffect(
    on(
      () => [props.open, props.active, props.directory, scopeKind()] as const,
      ([open, active, directory, kind]) => {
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
          setLoad({ state: "idle" })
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
      if (props.active && props.directory && loadedFor !== undefined) reload(true)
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

  const directoryOrEmpty = () => props.directory ?? ""
  const setRecord = (record: ToolPolicyRecord) =>
    write(keyOf(record.selector), () => props.api.setRecord({ directory: directoryOrEmpty(), scope: scope(), record }))
  const removeRecord = (selector: ToolPolicySelector) =>
    write(keyOf(selector), () => props.api.removeRecord({ directory: directoryOrEmpty(), scope: scope(), selector }))
  // DataTable rows carry display cells only; the rule and its scope are looked up by the row key.
  const capabilityTargets = new Map<string, { scope: CapabilityScopeRules["scope"]; action: string; resource: string }>()
  const removeCapability = (key: string) => {
    const target = capabilityTargets.get(key)
    if (!target) return
    write(key, () => props.api.removeRecord({ capabilityScope: target.scope, rule: { action: target.action, resource: target.resource, effect: "allow" } }))
  }

  type CapabilityRow = { key: string; kind: string; content: string; scopeLabel: string; at: string; added: string }
  const projectName = () => (props.directory ?? "").split(/[\\/]/).filter(Boolean).pop() ?? ""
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
          scopeLabel: group.scope.kind === "user" ? t("codepuppy.settings.scopeGlobal") : projectName(),
          at: rule.at,
          added: new Date(rule.at).toLocaleDateString(),
        }
      }),
    )
  })

  /**
   * 三态点选(§4):收紧一点即存;class / service 层启用先确认;service / tool 层启用带当前 digest。
   * 没有可核验的 digest 时「启用」按钮本身是禁用的(见 Tri),这里不再判。
   */
  const pick = (selector: ToolPolicySelector, state: ToolPolicyState, digest: string | undefined, current?: ToolPolicyState) => {
    setConfirm(null)
    if (state === current) return
    if (state !== "enabled") {
      setRecord({ selector, state })
      return
    }
    if (selector.level === "class") {
      setConfirm({ key: keyOf(selector), level: "class", record: { selector, state } })
      return
    }
    if (digest === undefined) return
    const record: ToolPolicyRecord = { selector, state, bindingDigest: digest }
    if (selector.level === "service") {
      setConfirm({ key: keyOf(selector), level: "service", record })
      return
    }
    setRecord(record)
  }

  const reset = () => {
    const directory = props.directory
    if (!directory || resetting()) return
    setResetting(true)
    setLive("")
    void props.api
      .reset({ directory, scope: scope() })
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
  // 默认:每组第一个服务展开,其余折叠(与帧一致);用户点过之后按点的来。
  const expanded = (service: ToolPolicyInventoryServiceV1, index: number) => {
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
      : t("codepuppy.settings.toolsSaveFailedDetail")

  // ── 子组件 ─────────────────────────────────────────────────────────────────
  // 三态 radiogroup 的方向键走全 codepuppy-ui 唯一的 roving-focus 实现(C21 AC2 棘轮):
  // `radio` 键表 = →↓ 下一项、←↑ 上一项;Tab 进出整组一次。
  // 但**移动只移动焦点,不写入**(已批帧:「左右键切换、空格确认」)—— 这是放宽权限的路径
  // (询问 → 启用),方向键不该在无确认下改动长期策略;空格 / 回车落在原生 <button> 上才走 pick。
  const Tri = (tri: {
    label: string
    value: ToolPolicyState | undefined
    disabled: boolean
    enableBlocked: boolean
    busy: boolean
    attr: "data-tools-radio" | "data-tools-class-radio"
    onPick: (state: ToolPolicyState) => void
  }) => {
    let group: HTMLDivElement | undefined
    const selectable = () =>
      tri.disabled || tri.busy ? [] : STATES.filter((state) => !(state === "enabled" && tri.enableBlocked))
    const focusState = (state: ToolPolicyState) =>
      group?.querySelector<HTMLButtonElement>(`button[${tri.attr}="${state}"]`)?.focus()
    // 方向键相对**此刻聚焦**的那一项移动(不是相对记录值 —— 否则连按两次会卡在同一项)。
    const focused = (): ToolPolicyState | undefined => {
      const element = document.activeElement
      if (!(element instanceof HTMLElement) || !group?.contains(element)) return tri.value
      return (element.getAttribute(tri.attr) as ToolPolicyState | null) ?? tri.value
    }
    // Tab 落点:有记录落在选中项;无记录落在第一个可选项(无选中 = 无记录,不是「默认选中启用」)。
    const active = () => tri.value ?? selectable()[0]
    return (
      <div
        ref={(element) => (group = element)}
        class="codepuppy-tools-seg"
        role="radiogroup"
        aria-label={tri.label}
        aria-disabled={tri.disabled ? "true" : undefined}
        aria-busy={tri.busy ? "true" : undefined}
        onKeyDown={(event) =>
          rovingKey(event, "radio", selectable(), focused(), focusState)
        }
      >
        <For each={STATES}>
          {(state) => (
            <button
              type="button"
              role="radio"
              aria-checked={tri.value === state ? "true" : "false"}
              tabIndex={rovingTabIndex(active() === state)}
              disabled={tri.disabled || tri.busy || (state === "enabled" && tri.enableBlocked)}
              title={state === "enabled" && tri.enableBlocked && !tri.disabled ? t("codepuppy.settings.toolsNoBinding") : undefined}
              {...{ [tri.attr]: state }}
              onClick={() => tri.onPick(state)}
            >
              {stateLabel(state)}
            </button>
          )}
        </For>
      </div>
    )
  }

  const Lock = () => (
    <span class="codepuppy-tools-lock" role="img" aria-label={t("codepuppy.settings.toolsLocked")}>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <rect x="5" y="11" width="14" height="9" rx="2" />
        <path d="M8 11V7a4 4 0 0 1 8 0v4" />
      </svg>
    </span>
  )

  const Clear = (clear: { selector: ToolPolicySelector }) => (
    <button
      type="button"
      class="codepuppy-tools-clear"
      data-tools-clear
      title={t("codepuppy.settings.toolsInherit")}
      aria-label={t("codepuppy.settings.toolsInherit")}
      disabled={readOnly() || isPending(keyOf(clear.selector))}
      onClick={() => {
        setConfirm(null)
        removeRecord(clear.selector)
      }}
    >
      ↺
    </button>
  )

  const RowAlert = (alert: { failureKey: string }) => (
    <Show when={failureFor(alert.failureKey)}>
      {(failure) => (
        <div
          ref={(element) => (alertToFocus = element)}
          class="codepuppy-tools-alert"
          role="alert"
          tabIndex={-1}
          data-tools-row-alert
        >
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

  const ToolRow = (tr: { tool: ToolPolicyInventoryToolV1; cls: ToolClass }) => {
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
    // #1593 AC5:只有真有计费数据的工具才挂徽标;不再给每行挂「计费:未知」(计费说法写在组说明里一次)。
    const billing = () =>
      (tr.cls === "codepuppy-cloud" || tr.cls === "third-party-mcp") && tr.tool.billing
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
      <>
        <div class="codepuppy-tools-row" data-tools-row={tr.tool.canonical}>
          <div class="codepuppy-tools-meta">
            <div class="codepuppy-tools-name">
              <b>{tr.tool.identity.name}</b>
              <Show when={tr.tool.newlyDiscovered}>
                <span class="codepuppy-tools-badge new">{t("codepuppy.settings.toolsNew")}</span>
              </Show>
              <Show when={billing()}>{(value) => <span class="codepuppy-tools-badge">{value()}</span>}</Show>
            </div>
            <small>
              {t("codepuppy.settings.toolsEffective", {
                state: effectiveLabel(tr.tool.effective.state),
                reason: reasonCopy(reason()),
              })}
            </small>
          </div>
          <span class={`codepuppy-tools-eff ${tr.tool.effective.state}`}>
            <i aria-hidden="true" />
            {effectiveLabel(tr.tool.effective.state)}
          </span>
          <Show when={locked()}>
            <Lock />
          </Show>
          <Show
            when={!rebind()}
            fallback={
              <Show when={rebindLevel() === "tool"}>
                <Button
                  size="sm"
                  data-tools-reenable
                  disabled={readOnly() || isPending(key()) || tr.tool.bindingDigest === undefined}
                  onClick={reenable}
                >
                  {t("codepuppy.settings.toolsReenable")}
                </Button>
              </Show>
            }
          >
            <Tri
              label={tr.tool.identity.name}
              value={tr.tool.record?.state}
              disabled={locked() || readOnly()}
              enableBlocked={tr.tool.bindingDigest === undefined}
              busy={isPending(key())}
              attr="data-tools-radio"
              onPick={(state) => pick(selector(), state, tr.tool.bindingDigest, tr.tool.record?.state)}
            />
          </Show>
          <Show when={tr.tool.record && !locked()}>
            <Clear selector={selector()} />
          </Show>
        </div>
        <RowAlert failureKey={key()} />
      </>
    )
  }

  // ── #2000 连接器详情的「工具」页(样张 #hub-stage-enabled):一张表 —— 工具 / 风险 / 权限;
  // 表头搜索工具与「全部工具」(服务层设置),表尾「n / m 项」。写入走与设置页同一条 pick / setRecord。
  const [toolQuery, setToolQuery] = createSignal("")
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
          size="sm"
          hideLabel
          label={toolDisplayName(cell.tool)}
          value={cell.tool.record?.state ?? cell.tool.effective.state}
          options={stateOptions(cell.tool.bindingDigest === undefined)}
          disabled={lockedBy(reason()) || readOnly() || isPending(keyOf(selector()))}
          onChange={(state) => pick(selector(), state, cell.tool.bindingDigest, cell.tool.record?.state)}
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
        <span class="faint">{cell.named ? cell.service.origin : t("codepuppy.settings.toolsAll")}</span>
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
            size="sm"
            hideLabel
            label={t("codepuppy.settings.toolsServiceLabel", { name: cell.service.origin })}
            value={cell.service.record?.state ?? inherited()}
            options={stateOptions(cell.service.bindingDigest === undefined)}
            disabled={readOnly() || isPending(keyOf(selector()))}
            onChange={(state) => pick(selector(), state, cell.service.bindingDigest, cell.service.record?.state)}
          />
        </Show>
      </span>
    )
  }

  const HubToolsTable = () => (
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
    const inherited = () => {
      if (sr.service.record) return t("codepuppy.settings.toolsInheritedUser")
      if (sr.group.record) return t("codepuppy.settings.toolsInheritedUser")
      return sr.group.cls === "builtin"
        ? t("codepuppy.settings.toolsInheritedDefaultEnabled")
        : t("codepuppy.settings.toolsInheritedDefaultAsk")
    }
    const summary = () => {
      const parts = [t("codepuppy.settings.toolsServiceSummary", { count: sr.service.tools.length })]
      if (sr.group.cls === "codepuppy-cloud" || sr.group.cls === "third-party-mcp") {
        const billed = sr.service.tools.find((item) => item.billing)?.billing?.class
        if (billed) parts.push(t("codepuppy.settings.toolsBilling", { value: billed }))
      }
      parts.push(t("codepuppy.settings.toolsInherited", { value: inherited() }))
      return parts.join(" · ")
    }
    // 服务层「重新启用」:失效的是 service 层记录 ⇒ 以服务当前 digest 重写。
    const reenable = () => {
      const digest = sr.service.bindingDigest
      if (digest === undefined) return
      setRecord({ selector: selector(), state: "enabled", bindingDigest: digest })
    }
    return (
      <>
        <div class="codepuppy-tools-row codepuppy-tools-service" data-tools-service={`${sr.service.source}:${sr.service.origin}`}>
          <button
            type="button"
            class="codepuppy-tools-exp"
            data-tools-expand
            aria-expanded={open() ? "true" : "false"}
            aria-label={
              open()
                ? t("codepuppy.settings.toolsCollapse", { name: sr.service.origin })
                : t("codepuppy.settings.toolsExpand", { name: sr.service.origin })
            }
            onClick={() => toggleService(key())}
          >
            {open() ? "▾" : "▸"}
          </button>
          <div class="codepuppy-tools-meta">
            <div class="codepuppy-tools-name">
              <b>{sr.service.origin}</b>
              <Show when={sr.service.authority.kind === "codepuppy-cloud"}>
                <span class="codepuppy-tools-badge cloud">{t("codepuppy.settings.toolsVerified")}</span>
              </Show>
              <Show when={rebind()}>
                <span class="codepuppy-tools-badge warn">{t("codepuppy.settings.toolsChanged")}</span>
              </Show>
              <Show when={newCount() > 0}>
                <span class="codepuppy-tools-badge new">{t("codepuppy.settings.toolsNewCount", { count: newCount() })}</span>
              </Show>
            </div>
            <small>{rebind() ? t("codepuppy.settings.toolsChangedDetail") : summary()}</small>
          </div>
          <Show
            when={!rebind()}
            fallback={
              <Button
                size="sm"
                data-tools-reenable
                disabled={readOnly() || isPending(key()) || sr.service.bindingDigest === undefined}
                onClick={reenable}
              >
                {t("codepuppy.settings.toolsReenable")}
              </Button>
            }
          >
            <Tri
              label={t("codepuppy.settings.toolsServiceLabel", { name: sr.service.origin })}
              value={sr.service.record?.state}
              disabled={readOnly()}
              enableBlocked={sr.service.bindingDigest === undefined}
              busy={isPending(key())}
              attr="data-tools-radio"
              onPick={(state) => pick(selector(), state, sr.service.bindingDigest, sr.service.record?.state)}
            />
          </Show>
          <Show when={sr.service.record}>
            <Clear selector={selector()} />
          </Show>
        </div>
        <ConfirmBar forKey={key()} />
        <RowAlert failureKey={key()} />
        <Show when={open()}>
          <div class="codepuppy-tools-svc-tools">
            <For each={sr.service.tools}>{(item) => <ToolRow tool={item} cls={sr.group.cls} />}</For>
            <DevDetails tools={sr.service.tools} />
          </div>
        </Show>
      </>
    )
  }

  return (
    <>
      <Show when={!props.onlyServices}>
      <div class="codepuppy-settings-section-head">
        <div>
          <h2>{t("codepuppy.settings.tools")}</h2>
          <p>{load().state === "loading" ? t("codepuppy.settings.toolsLoading") : t("codepuppy.settings.toolsDetail")}</p>
        </div>
        <Show when={props.scoped && locationWorkspace() !== undefined && locationWorkspace() !== USER_GLOBAL_WORKSPACE}>
          <SegmentedControl
            label={t("codepuppy.settings.scopeLabel")}
            size="sm"
            value={scopeKind()}
            onChange={(value) => setScopeKind(value)}
            items={[
              { value: "user", label: t("codepuppy.settings.scopeGlobal") },
              { value: "location", label: projectName() },
            ]}
          />
        </Show>
      </div>
      </Show>
      <div class="codepuppy-tools-live" data-tools-live role="status" aria-live="polite">
        {live()}
      </div>

      <Show when={!props.directory}>
        <div class="codepuppy-tools-banner" role="status" data-tools-state="no-project">
          <span class="codepuppy-tools-dot" aria-hidden="true" />
          <div>
            <b>{t("codepuppy.settings.toolsNoProject")}</b>
            <p>{t("codepuppy.settings.toolsNoProjectDetail")}</p>
          </div>
        </div>
      </Show>

      <Show when={props.directory && load().state === "loading"}>
        <div class="codepuppy-tools-group" data-tools-state="loading" aria-busy="true">
          <div class="codepuppy-tools-group-head">
            <div class="codepuppy-tools-skel" style={{ width: "90px" }} />
          </div>
          <div class="codepuppy-tools-card">
            <div class="codepuppy-tools-row">
              <div class="codepuppy-tools-meta">
                <div class="codepuppy-tools-skel" style={{ width: "140px" }} />
                <div class="codepuppy-tools-skel" style={{ width: "220px", "margin-top": "7px", height: "9px" }} />
              </div>
              <div class="codepuppy-tools-skel" style={{ width: "130px", height: "24px" }} />
            </div>
            <div class="codepuppy-tools-row">
              <div class="codepuppy-tools-meta">
                <div class="codepuppy-tools-skel" style={{ width: "110px" }} />
                <div class="codepuppy-tools-skel" style={{ width: "180px", "margin-top": "7px", height: "9px" }} />
              </div>
              <div class="codepuppy-tools-skel" style={{ width: "130px", height: "24px" }} />
            </div>
          </div>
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
                <Button size="sm" data-tools-retry onClick={() => reload(false)}>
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
              <For each={props.onlyServices ? [] : groups()}>
                {(group) => (
                  <div class="codepuppy-tools-group" data-tools-class={group.cls}>
                    <Show when={!props.onlyServices}>
                    <div class="codepuppy-tools-group-head">
                      <h3>{classLabel(group.cls)}</h3>
                      <span class="codepuppy-tools-n">
                        {group.cls === "builtin"
                          ? t("codepuppy.settings.toolsCountItems", { count: group.toolCount })
                          : group.cls === "plugin"
                            ? t("codepuppy.settings.toolsCountSources", { services: group.services.length, count: group.toolCount })
                            : t("codepuppy.settings.toolsCountServices", { services: group.services.length, count: group.toolCount })}
                      </span>
                      {/* #1911 3A(已批样张 #shell-settings 工具权限):云端工具这一类按调用计费,组标题上标出。 */}
                      <Show when={group.cls === "codepuppy-cloud"}>
                        <span class="codepuppy-tools-badge" data-tools-billing>按次计费</span>
                      </Show>
                      <Show when={group.verified}>
                        <span class="codepuppy-tools-badge cloud">{t("codepuppy.settings.toolsVerified")}</span>
                      </Show>
                      <span class="codepuppy-tools-sp" />
                      <Tri
                        label={t("codepuppy.settings.toolsGroupLabel", { name: classLabel(group.cls) })}
                        value={group.record?.state}
                        disabled={readOnly()}
                        enableBlocked={false}
                        busy={isPending(`class:${group.cls}`)}
                        attr="data-tools-class-radio"
                        onPick={(state) =>
                          pick({ level: "class", class: group.cls }, state, undefined, group.record?.state)
                        }
                      />
                      <Show when={group.record}>
                        <Clear selector={{ level: "class", class: group.cls }} />
                      </Show>
                    </div>
                    <ConfirmBar forKey={`class:${group.cls}`} />
                    <RowAlert failureKey={`class:${group.cls}`} />
                    <p class="codepuppy-tools-group-cap">{classCaption(group.cls)}</p>
                    </Show>
                    <Show when={group.services.length > 0}>
                      <div class="codepuppy-tools-card">
                        <Show
                          when={group.cls !== "builtin"}
                          fallback={
                            <>
                              <For each={group.services.flatMap((service) => service.tools)}>
                                {(item) => <ToolRow tool={item} cls={group.cls} />}
                              </For>
                              <DevDetails tools={group.services.flatMap((service) => service.tools)} />
                            </>
                          }
                        >
                          <For each={group.services}>
                            {(service, index) => <ServiceRow service={service} index={index()} group={group} />}
                          </For>
                        </Show>
                      </div>
                    </Show>
                  </div>
                )}
              </For>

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

            <p class="codepuppy-tools-foot">{t("codepuppy.settings.toolsFooter")}</p>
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
          <For each={[...failures().keys()].filter((key) => key.startsWith("capability:"))}>{(key) => <RowAlert failureKey={key} />}</For>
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
