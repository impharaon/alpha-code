import { workspaceReadonlyMessage } from "./workspace-writable"
import { directoryAccessMetadata, type DirectoryAccessDescription } from "../../../../ext/host/shared/directory-write-approval"
import type {
  PermissionDecision as PermissionV2Decision,
  ApprovalCommand as PermissionV2DecisionCommand,
  ApprovalReceipt as PermissionV2DecisionReceipt,
  ApprovalRequest as PermissionV2Request,
} from "../../shared/engine-types"
import { createSignal, For, type JSX, onCleanup, onMount, Show } from "solid-js"
import { createStore } from "solid-js/store"
import { Portal } from "solid-js/web"
import { APPROVAL_SCOPE_KEY, parseApprovalScope, TOOL_POLICY_CHANGED_EVENT, type ApprovalScope, type ToolPolicyApi, type ToolPolicyChangedDetail } from "../../../../ext/host/shared/tool-policy-wire"
import { approvalToolOf, PROVENANCE_SOURCE_KEYS } from "./session-timeline/cards/tool-card-model"
import { installSourceLabelKey } from "../extensions/ext-package-presentation"
import { authoredLabelKey } from "../extensions/ext-inventory-present"
import {
  ApprovalDockCard,
  ApprovalProvenance,
  ApprovalTarget,
  Button,
  InlineNotice,
  KeyValueList,
  toast,
  type ApprovalDecision,
  type IconName,
  type RiskLevel,
} from "../design-system"
import { permissionRiskOf } from "./permission-risk"
import { actionVerbKey } from "./permission-verbs"
import type { RiskTagLevel } from "./RiskTag"
import { currentLocale, t } from "../i18n"
import "./key-value-list.css"
import "./permission-dialog.css"

type I18nKey = Parameters<typeof t>[0]

export type PermissionDecisionSubmitError = {
  kind: "conflict" | "failed"
  message: string
}

/** 决定 = 交出时的 sha256 快照指纹 + 一次性决定 id;「记住」的范围由请求自己的 save 与策略事实决定,不在命令里。 */
export function createPermissionDecisionCommand(
  request: PermissionV2Request,
  decision: PermissionV2Decision,
  decisionID = `pdec_${crypto.randomUUID()}`,
): PermissionV2DecisionCommand {
  return { requestFingerprint: request.fingerprint, decisionID, decision }
}

export function PermissionDialog(props: {
  request: PermissionV2Request
  directoryContext?: { server: string; origin: string }
  onConflict?: () => void
  /** `beforeReply`: the folder-write grant, run by the receipt ledger after its fingerprint check and before the engine reply. */
  onSubmit: (command: PermissionV2DecisionCommand, beforeReply?: () => Promise<void>) => Promise<PermissionV2DecisionReceipt>
  onResolved?: (receipt: PermissionV2DecisionReceipt) => void
  /**
   * 「始终允许」写进设置的那一口(生产 = preload `toolPolicy.setRecord`):身份轴写工具级「启用」(分区由请求的真实位置决定),
   * 文件夹 / 命令 / 能力类写进 main 的能力规则(作用域由 ext 写在请求上,DESIGN §4.5.1)。
   */
  saveToolPolicy: ToolPolicyApi["setRecord"]
  /** 请求来自子会话时的来源(「子会话 · 标题」);本会话发起的为缺省。 */
  source?: string
  /**
   * 请求没带 ext 写的作用域时用的作用域:宿主按请求所属会话的项目算(`approvalScopeOfProject`)。引擎把发起方传的 metadata
   * 原样放进请求,发起方没传(读工作区外的文件)就没有对象可写,ext 的 evaluate 钩子写不进去(#1994)。
   */
  fallbackScope?: ApprovalScope
}) {
  const facts = permissionRequestFacts(props.request)
  const approval = permissionApprovalOf(props.request)
  const what = requestWhat(props.request, approval, facts)
  // `#1314`:分类缺失或不认识时是「风险未知」,每张卡都有标签。
  const risk = permissionRiskOf(props.request)
  const external = directoryAccessMetadata(props.request.metadata)
  const directoryWrite = external?.access === "write" && props.directoryContext
  const [directoryDescription, setDirectoryDescription] = createSignal<DirectoryAccessDescription>()
  // SPEC v8 BR-08 (design v7 NP6): once main has described a folder-write card, its resources row names what approving makes
  // writable — for a new path directly in HOME that path, not HOME, which the engine's request lists.
  const describedResources = () => (directoryWrite ? directoryDescription()?.targets.map((target) => target.realDirectory) : undefined)
  const [directoryFailure, setDirectoryFailure] = createSignal(false)
  const describeDirectory = async () => {
    if (!directoryWrite || !external) return
    setDirectoryFailure(false)
    try {
      setDirectoryDescription(await window.api.describeDirectoryAccess({ server: directoryWrite.server, sessionID: props.request.sessionID, requestID: props.request.id, requestFingerprint: props.request.fingerprint, targets: external.targets }))
    } catch { setDirectoryFailure(true) }
  }
  const [state, setState] = createStore<{
    /** 正在提交的那个键(「始终允许」从写设置起就算在途)。 */
    busy?: ApprovalDecision
    failed?: { decision: ApprovalDecision; command: PermissionV2DecisionCommand; error: PermissionDecisionSubmitError }
  }>({})
  let errorSummary: HTMLDivElement | undefined

  /** 「始终允许」要写的那一条(或几条);拿不到就只有两键(每次都要问的操作、没有可记住的范围)。 */
  const persistence = (): Parameters<ToolPolicyApi["setRecord"]>[0] | undefined => {
    if (!facts.verified) return undefined
    if (approval.kind === "project")
      return approval.directory
        ? { directory: approval.directory, record: { selector: { level: "tool", canonical: approval.canonical }, state: "enabled", bindingDigest: approval.bindingDigest } }
        : undefined
    if (approval.kind !== "session" || !facts.action) return undefined
    const saved = savedResources(props.request)
    const scope = parseApprovalScope(props.request.metadata?.[APPROVAL_SCOPE_KEY]) ?? props.fallbackScope
    if (!saved?.length || !scope) return undefined
    return { capabilityScope: scope, rules: saved.map((resource) => ({ action: facts.action!, resource, effect: "allow" as const })) }
  }

  const submit = async (decision: ApprovalDecision, command: PermissionV2DecisionCommand) => {
    setState({ busy: decision, failed: undefined })
    try {
      const receipt = await props.onSubmit(command, command.decision !== "reject" && directoryWrite ? folderGrant(directoryWrite.server, decision, command) : undefined)
      setState("busy", undefined)
      props.onResolved?.(receipt)
    } catch (error) {
      setState({ busy: undefined, failed: { decision, command, error: permissionDecisionSubmitError(error) } })
      queueMicrotask(() => errorSummary?.focus())
    }
  }

  /** The folder grant the fence keeps follows the user's choice; the engine reply is a plain once (DESIGN §4.5.1). */
  const folderGrant = (server: string, decision: ApprovalDecision, command: PermissionV2DecisionCommand) => {
    const shown = directoryDescription()
    if (!shown) throw new Error(t("codepuppy.permission.cannotVerify"))
    return async () => {
      const result = await window.api.approveDirectoryWrite({ server, sessionID: props.request.sessionID, requestID: props.request.id, requestFingerprint: props.request.fingerprint, decisionID: command.decisionID, decision: decision === "allow_always" ? "always" : "once", snapshotID: shown.snapshotID })
      if (result.outcome === "granted" || result.outcome === "no-fence") return
      if (result.outcome === "failed") throw new Error(workspaceReadonlyMessage(result.reason) ?? t("codepuppy.permission.failedFallback"))
      props.onConflict?.()
      throw { status: 409, message: t("codepuppy.permission.conflictFallback") }
    }
  }

  // DESIGN §4.5.1:「始终允许」先持久化,再以普通一次放行结束待答。持久化失败仍放行这一次,并如实说没记住。
  const allowAlways = async (input: Parameters<ToolPolicyApi["setRecord"]>[0]) => {
    setState({ busy: "allow_always", failed: undefined })
    const saved = await props.saveToolPolicy(input).then((result) => result.ok, () => false)
    if (!saved) toast.error(t("codepuppy.permission.persistFailed"))
    // An open Settings page reads the saved rule at once (#1994).
    else window.dispatchEvent(new CustomEvent<ToolPolicyChangedDetail>(TOOL_POLICY_CHANGED_EVENT, { detail: { origin: "approval" } }))
    const retry = state.failed?.decision === "allow_always" ? state.failed.command : undefined
    await submit("allow_always", retry ?? createPermissionDecisionCommand(props.request, "once"))
  }

  const decide = (decision: ApprovalDecision) => {
    if (state.busy) return
    const safe: ApprovalDecision = facts.verified ? decision : "deny"
    const reply: PermissionV2Decision = safe === "deny" ? "reject" : "once"
    if (safe === "allow_always") {
      const input = persistence()
      if (!input) return
      void allowAlways(input)
      return
    }
    submit(safe, state.failed?.decision === safe ? state.failed.command : createPermissionDecisionCommand(props.request, reply))
  }

  onMount(() => {
    if (facts.verified) void describeDirectory()
    if (!facts.verified) decide("deny")
  })

  const label = (decision: ApprovalDecision) => {
    const base = t(DECISION_LABEL_KEYS[decision])
    if (state.busy === decision) return t("codepuppy.permission.submitting")
    return state.failed?.decision === decision ? t("codepuppy.permission.retryDecision", { label: base }) : base
  }
  const waitingForFolder = () => !!directoryWrite && !directoryDescription()
  // #2000(冻结稿 #hub-in-chat):助手发起的安装,标题就是「安装 <名称> 连接器？」(种类认不出就不写),正文 来源 / 内容 / 需要;
  // 审批卡不带说明段落。
  const title = what.install
    ? t(what.install.kind ? INSTALL_TITLE_KEYS[what.install.kind] : "codepuppy.permission.installTitle", { name: what.install.name })
    : t("codepuppy.permission.title")

  return (
    <PermissionPanel busy={!!state.busy} label={`${title} ${t(RISK_LABEL_KEYS[risk.level])}`}>
      <ApprovalDockCard
        title={title}
        icon={ACTION_ICONS[facts.action ?? ""] ?? "shield"}
        risk={DS_RISK[risk.level]}
        riskLabel={t(RISK_LABEL_KEYS[risk.level])}
        status={<Show when={props.source}>{(source) => <span class="faint">{source()}</span>}</Show>}
        provenance={<ApprovalProvenance icon={what.remote ? "globe" : "monitor"}>{what.provenance}</ApprovalProvenance>}
        onDecide={decide}
        allowAlways={persistence() !== undefined}
        pending={state.busy}
        disabled={{ allow_once: !facts.verified || waitingForFolder(), allow_always: waitingForFolder() }}
        labels={{ deny: label("deny"), allow_once: label("allow_once"), allow_always: label("allow_always") }}
        decisionAttrs={(decision) => ({ "data-permission-decision": decision })}
        autofocus
      >
        <div class="a-permission-what" data-permission-fact="action">
          <Show
            when={facts.action}
            fallback={<ApprovalTarget what={t("codepuppy.permission.cannotVerify")}>{t("codepuppy.permission.actionMissing")}</ApprovalTarget>}
          >
            <Show
              when={approval.kind === "session" && !what.delegate}
              fallback={
                <Show when={what.install} fallback={<ApprovalTarget what={t(what.verb)}>{what.line?.title}</ApprovalTarget>}>
                  {(install) => <KeyValueList items={installRows(install())} />}
                </Show>
              }
            >
              <div data-permission-fact="resources">
                <Show
                  when={facts.resources}
                  fallback={<ApprovalTarget what={t("codepuppy.permission.cannotVerify")}>{t("codepuppy.permission.resourcesMissing")}</ApprovalTarget>}
                >
                  {(resources) => (
                    <ApprovalTarget what={t(what.verb)}>
                      <Show when={resources().length > 0} fallback={t("codepuppy.permission.resourceCount", { count: 0 })}>
                        <For each={describedResources() ?? resources()}>{(resource, index) => <>{index() > 0 ? " " : ""}<code>{resourceText(props.request.action, resource)}</code></>}</For>
                      </Show>
                    </ApprovalTarget>
                  )}
                </Show>
              </div>
            </Show>
          </Show>
          <Show when={what.delegate && what.line?.detail}>{(detail) => <small>{detail()}</small>}</Show>
          <For each={what.connects}>{(line) => <small data-permission-install-connects="">{line}</small>}</For>
        </div>
        <For each={directoryDescription()?.targets}>{(target) => <span hidden data-permission-real-directory>{target.realDirectory}</span>}</For>
        <Show when={directoryFailure()}>
          <InlineNotice tone="error">
            <span>{t("codepuppy.permission.failedDetail")}</span>
            <Button size="xs" variant="ghost" onClick={() => void describeDirectory()}>{t("codepuppy.permission.retryDecision", { label: t("codepuppy.approval.allowOnce") })}</Button>
          </InlineNotice>
        </Show>
        <Show when={state.failed}>
          {(failed) => (
            <div ref={errorSummary} class="a-permission-error" data-kind={failed().error.kind} role="alert" tabIndex={-1}>
              <strong>{failed().error.kind === "conflict" ? t("codepuppy.permission.conflictTitle") : t("codepuppy.permission.failedTitle")}</strong>
              <span>
                {failed().error.kind === "conflict"
                  ? t("codepuppy.permission.conflictDetail")
                  : t("codepuppy.permission.failedDetail")}
              </span>
              <small>{failed().error.message}</small>
            </div>
          )}
        </Show>
      </ApprovalDockCard>
    </PermissionPanel>
  )
}

const DECISION_LABEL_KEYS: Record<ApprovalDecision, I18nKey> = {
  deny: "codepuppy.approval.deny",
  allow_once: "codepuppy.approval.allowOnce",
  allow_always: "codepuppy.approval.allowAlways",
}

const RISK_LABEL_KEYS: Record<RiskTagLevel, I18nKey> = {
  low: "codepuppy.riskTag.low",
  medium: "codepuppy.riskTag.medium",
  high: "codepuppy.riskTag.high",
  critical: "codepuppy.riskTag.critical",
  unknown: "codepuppy.riskTag.unknown",
}
const DS_RISK: Record<RiskTagLevel, RiskLevel> = { low: "low", medium: "mid", high: "high", critical: "high", unknown: "unknown" }

const ACTION_ICONS: Record<string, IconName> = {
  bash: "terminal",
  shell: "terminal",
  edit: "pencil",
  external_directory: "folder-open",
  read: "file",
  webfetch: "globe",
  websearch: "globe",
  task: "bot",
}

/** 会话输入框的锚点:面板贴在它上方这么多像素。 */
const PANEL_GAP = 8
const COMPOSER_SELECTOR = '[data-codepuppy-composer="session"]'

type PanelAnchor = { bottom: number; left: number; width: number }

/**
 * 工具批准面板的外壳(#1478 / REQ-230 AC4,owner 2026-10-10 裁决)。
 *
 * 仍是全应用**唯一**的批准呈现面(PermissionWatcher 在应用根挂它,任何路由都在),
 * 仍**关不掉**(没有关闭按钮;Esc 在面板内被吞掉,不关面板、也不漏给页面);
 * 但**不再是强模态**:没有遮罩,不给页面其余部分写 inert / aria-hidden,不建焦点陷阱 ——
 * 时间线照常可翻看可读。只在两处动焦点:出现时落到「允许一次」,消失时(焦点仍在面板里)
 * 还给会话输入框。
 *
 * 位置:窗口底部居中;页面上有会话输入框时贴在它正上方、与它同宽。
 */
function PermissionPanel(props: {
  busy?: boolean
  /** 对话框的可读名称 = 标题 + 风险档位(`#1314`:读屏先听到档位)。 */
  label: string
  children: JSX.Element
}) {
  const [anchor, setAnchor] = createSignal<PanelAnchor>()
  let panel!: HTMLDivElement
  const trigger = document.activeElement

  const measure = () => {
    const composer = document.querySelector<HTMLElement>(COMPOSER_SELECTOR)
    const rect = composer?.getBoundingClientRect()
    if (!rect || (rect.width === 0 && rect.height === 0)) return setAnchor(undefined)
    setAnchor({ bottom: Math.max(0, window.innerHeight - rect.top) + PANEL_GAP, left: rect.left, width: rect.width })
  }

  onMount(() => {
    let frame: number | undefined
    let observed: Element | undefined
    const resize = typeof ResizeObserver === "function" ? new ResizeObserver(() => schedule()) : undefined
    const schedule = () => {
      if (frame !== undefined) return
      frame = requestAnimationFrame(() => {
        frame = undefined
        const composer = document.querySelector(COMPOSER_SELECTOR) ?? undefined
        if (composer !== observed) {
          if (observed) resize?.unobserve(observed)
          if (composer) resize?.observe(composer)
          observed = composer
        }
        measure()
      })
    }
    // 会话页进出、输入框增高都会挪动锚点:结构变化与尺寸变化各一路,按帧合并。
    const mutations = new MutationObserver(schedule)
    mutations.observe(document.body, { childList: true, subtree: true })
    window.addEventListener("resize", schedule)
    measure()
    schedule()
    queueMicrotask(() => focusInitial(panel))

    onCleanup(() => {
      if (frame !== undefined) cancelAnimationFrame(frame)
      mutations.disconnect()
      resize?.disconnect()
      window.removeEventListener("resize", schedule)
      // 焦点仍在面板里(或已随面板消失落回 body)才归还;用户已经把焦点移到别处就不抢。
      const active = document.activeElement
      if (active && active !== document.body && !panel.contains(active)) return
      queueMicrotask(() => restoreFocus(trigger, panel))
    })
  })

  const style = () => {
    const value = anchor()
    if (!value) return undefined
    return {
      bottom: `${value.bottom}px`,
      "--a-permission-panel-bottom": `${value.bottom}px`,
      left: `${value.left}px`,
      width: `${value.width}px`,
      transform: "none",
    }
  }

  return (
    <Portal>
      {/* `ui-root`:Portal 出了外壳,设计系统的作用域规则(`.ui-root .grow` 等)与令牌要在这里重新生效,和停靠区里的卡一模一样(#1994)。 */}
      <div class="ui-root a-ui a-permission-panel-root" data-anchored={anchor() ? "composer" : "window"} style={style()}>
        <div
          ref={(element) => (panel = element)}
          class="a-permission-panel"
          role="dialog"
          aria-label={props.label}
          aria-busy={props.busy ? "true" : undefined}
          tabIndex={-1}
          data-codepuppy-permission-panel=""
          // 关不掉:Esc 在面板内不做任何事,也不冒泡到页面(免得被当作「停止生成」之类)。
          // 用原生监听而非 Solid 的委托事件 —— 委托挂在 document 上,那里 stopPropagation 已经太晚。
          on:keydown={(event) => {
            if (event.key !== "Escape") return
            event.preventDefault()
            event.stopPropagation()
          }}
        >
          {props.children}
        </div>
      </div>
    </Portal>
  )
}

function focusInitial(panel: HTMLElement) {
  if (!panel.isConnected) return
  const once = panel.querySelector<HTMLButtonElement>('[data-approval-decision="allow_once"]')
  if (once && once.getAttribute("aria-disabled") !== "true") {
    once.focus()
    if (document.activeElement === once) return
  }
  panel.focus()
}

function restoreFocus(trigger: Element | null, panel: HTMLElement) {
  const composer = document.querySelector<HTMLTextAreaElement>(`${COMPOSER_SELECTOR} textarea`)
  const candidates = [composer, trigger]
  for (const target of candidates) {
    if (!(target instanceof HTMLElement) || !target.isConnected || panel.contains(target)) continue
    target.focus()
    if (document.activeElement === target) return
  }
}

export function permissionDecisionSubmitError(error: unknown): PermissionDecisionSubmitError {
  const value = errorRecord(error)
  const cause = errorRecord(value?.cause)
  const conflict = [value, cause].some(
    (item) => item?.kind === "conflict" || item?._tag === "ConflictError" || item?.status === 409,
  )
  const kind = conflict ? "conflict" : "failed"
  const message = [value?.message, cause?.message].find(
    (item): item is string => typeof item === "string" && !!item.trim(),
  )
  if (message) return { kind, message }
  if (typeof error === "string" && error.trim()) return { kind: "failed", message: error }
  return { kind, message: conflict ? t("codepuppy.permission.conflictFallback") : t("codepuppy.permission.failedFallback") }
}

function errorRecord(value: unknown) {
  if (typeof value !== "object" || value === null) return undefined
  return value as Record<string, unknown>
}

/** 请求事实的严格核验(REQ-125 C7 起同时供会话审批 dock 复用 —— 单一安全逻辑源)。 */
export function permissionRequestFacts(request: PermissionV2Request) {
  const subjectValue = exactFactRecord(request.subject, ["kind", "id"])
  const subject =
    subjectValue?.kind === "agent" && typeof subjectValue.id === "string" && !!subjectValue.id.trim()
      ? { kind: "agent" as const, id: subjectValue.id }
      : undefined
  const action = typeof request.action === "string" && !!request.action.trim() ? request.action : undefined
  const resources =
    Array.isArray(request.resources) && request.resources.every((resource) => typeof resource === "string")
      ? request.resources
      : undefined
  const scopeValue = exactFactRecord(request.scope, [
    "kind",
    (request.scope as { kind?: string } | undefined)?.kind === "project" ? "projectID" : "sessionID",
  ])
  const scope =
    scopeValue?.kind === "session" &&
    typeof scopeValue.sessionID === "string" &&
    scopeValue.sessionID.startsWith("ses")
      ? { kind: "session" as const, sessionID: scopeValue.sessionID }
      : scopeValue?.kind === "project" && typeof scopeValue.projectID === "string" && !!scopeValue.projectID.trim()
        ? { kind: "project" as const, projectID: scopeValue.projectID }
        : undefined
  const expiry =
    request.expiresAt === null ||
    (typeof request.expiresAt === "number" && Number.isInteger(request.expiresAt) && request.expiresAt >= 0)
      ? { value: request.expiresAt }
      : undefined
  return {
    subject,
    action,
    resources,
    scope,
    expiry,
    verified: !!subject && !!action && !!resources && !!scope && !!expiry,
  }
}

/**
 * 严格键集核验:被核验的值必须**恰好**带着 expectedKeys,多一个字段就核不实。
 *
 * 判据域刻意取「自有可枚举字符串键」,而不是 `Reflect.ownKeys`(REQ-090 #561):被核验的值
 * 恒来自 JSON wire,`JSON.parse` 只可能产出可枚举字符串键 ⇒ 非枚举键与符号键**结构上到不了
 * 这里**,只可能由进程内代码事后盖章(solid store 的 $PROXY / $NODE、devtools 注解)。把它们
 * 计入 = 把「进程内注解」误读成「wire 上多出来的字段」,让合法请求核不实并触发静默自动拒绝。
 * 反向不放松:wire 上任何真实多出来的字段都是可枚举字符串键,照旧被这里拒掉。
 */
function exactFactRecord(value: unknown, expectedKeys: string[]) {
  const record = errorRecord(value)
  if (!record || Array.isArray(value)) return undefined
  const keys = Object.keys(record)
  if (keys.length !== expectedKeys.length || expectedKeys.some((key) => !Object.hasOwn(record, key))) return undefined
  return record
}

type ProjectApproval = { kind: "project"; directory?: string; canonical: string; bindingDigest: string }

/**
 * 这张卡的中间按钮是哪一种(REQ-236 方案 §2.4,判据都是引擎写进请求的事实):
 *  · `v2`         —— 新式请求(带自己的 `save`),「始终允许」照旧;
 *  · `session`    —— v1 能力轴(`metadata.policy` 缺席):「本次会话内允许」= v1 `always`;
 *  · `project`    —— 身份轴且 `askedBy === "policy"`:「在此项目中始终允许」= 写设置里的工具策略;
 *  · `every-time` —— 身份轴且档位或权限规则要求每次确认(`askedBy === "ruleset"`):只能允许一次。
 *    `askedBy` 不是 `"policy"`、或 `canonical` 缺失时也落这一类 —— 拿不准就不给持久放行;
 *    没有 `bindingDigest` 同样落这一类:工具级「启用」必须带它(schema `ToolPolicyRecord`),写入必被拒。
 */
function permissionApprovalOf(
  request: PermissionV2Request,
): { kind: "session" } | { kind: "every-time" } | ProjectApproval {
  const policy = errorRecord(request.metadata?.policy)
  if (!policy) return { kind: "session" }
  if (policy.askedBy !== "policy" || typeof policy.canonical !== "string" || typeof policy.bindingDigest !== "string")
    return { kind: "every-time" }
  return {
    kind: "project",
    directory: typeof policy.directory === "string" && policy.directory.trim() ? policy.directory : undefined,
    canonical: policy.canonical,
    bindingDigest: policy.bindingDigest,
  }
}

function savedResources(request: PermissionV2Request) {
  const save = request.save
  return Array.isArray(save) && save.every((resource) => typeof resource === "string") ? save : undefined
}


/**
 * 卡上「要做什么」:一句人话动词,外加至多一行对象 ——
 *  · 身份轴:「使用工具」+ 工具可读名与来源(与时间线同一套判定,#1576);第三方远端带主机(#1617 AC3,
 *    主机是引擎写的 `metadata.location`,这里不解析地址);canonical 是技术原文,不上卡;
 *  · 委派:「派出子任务」+「交给助手 <名字>」(名字 = 请求的 patterns,即 subagent_type)与任务描述;
 *  · 其余能力轴 / 新式请求:按动作取人话,对象由资源行列出。
 */
function requestWhat(
  request: PermissionV2Request,
  approval: ReturnType<typeof permissionApprovalOf>,
  facts: ReturnType<typeof permissionRequestFacts>,
): { verb: I18nKey; line?: { title: string; detail?: string }; delegate: boolean; provenance: string; remote: boolean; install?: InstallSubjectView; connects?: string[] } {
  const local = { provenance: t("codepuppy.permission.local"), remote: false }
  if (approval.kind === "project" || approval.kind === "every-time") {
    const tool = approvalToolOf({
      identity: request.metadata?.identity,
      authority: request.metadata?.authority,
      location: request.metadata?.location,
      technicalId: request.action,
    })
    // BR-10:助手发起的安装 —— Code Puppy 随附的安装工具,卡上只写要装的名称与真实来源(不写工具、编号或组件清单)。
    const install = tool?.source === "builtin" ? installSubjectOf(request) : undefined
    if (install) return { verb: "codepuppy.permission.verbInstall", line: { title: install.name, detail: t(install.sourceKey) }, delegate: false, provenance: t(install.sourceKey), remote: false, install,
      ...(install.connects.length ? { connects: install.connects.map(installConnectsLine) } : {}) }
    const source = tool ? t(PROVENANCE_SOURCE_KEYS[tool.source]) : ""
    const remote = tool?.location.kind === "remote"
    const detail = tool ? (tool.location.kind === "remote" ? `${source} · ${tool.location.host}` : source) : ""
    return {
      verb: "codepuppy.permission.verbTool",
      line: tool ? { title: tool.titleKey ? t(tool.titleKey as I18nKey) : tool.name, detail } : undefined,
      delegate: false,
      provenance: detail || local.provenance,
      remote,
    }
  }
  const verb = facts.action ? actionVerbKey(facts.action) : "codepuppy.permission.verbTool"
  const agent = facts.action === "task" ? facts.resources?.[0] : undefined
  if (!agent) return { verb, delegate: false, ...local }
  const description = request.metadata?.description
  return {
    verb,
    line: {
      title: t("codepuppy.permission.delegateTo", { name: agent }),
      detail: typeof description === "string" && description.trim() ? description : undefined,
    },
    delegate: true,
    ...local,
  }
}

type InstallKind = "mcp" | "skill" | "agent" | "plugin"
type InstallConnectsView = { kind: "ports"; name: string; ports: number[] } | { kind: "app"; name: string } | { kind: "container"; image: string }
type InstallSubjectView = { name: string; sourceKey: I18nKey; kind?: InstallKind; contents: string[]; needs: string[]; connects: InstallConnectsView[] }
/** One card line per kind (DESIGN-connector-local-reach §4.2); a container image is shown without its digest. */
function installConnectsLine(line: InstallConnectsView): string {
  if (line.kind === "app") return t("codepuppy.permission.installConnectsApp", { name: line.name })
  if (line.kind === "container") return t("codepuppy.permission.installRunsContainer", { image: line.image.replace(/@sha256:[0-9a-f]+$/, "") })
  return t("codepuppy.permission.installConnects", { name: line.name, ports: line.ports.join(currentLocale() === "zh" || currentLocale() === "zht" ? "、" : ", ") })
}
const INSTALL_TITLE_KEYS: Record<InstallKind, I18nKey> = {
  mcp: "codepuppy.permission.installTitleMcp",
  skill: "codepuppy.permission.installTitleSkill",
  agent: "codepuppy.permission.installTitleAgent",
  plugin: "codepuppy.permission.installTitlePlugin",
}
/** 「内容」一行的顺序与写法:1 个连接器 · 12 个工具。 */
const INSTALL_CONTENT_KEYS = [
  ["connectors", "codepuppy.permission.installConnectors"],
  ["skills", "codepuppy.permission.installSkills"],
  ["agents", "codepuppy.permission.installAgents"],
  ["commands", "codepuppy.permission.installCommands"],
  ["tools", "codepuppy.permission.installTools"],
] as const satisfies readonly (readonly [string, I18nKey])[]
/**
 * 执行闸写进安装请求的主题(`metadata.policy.install`,packages/ext/src/policy/gate.ts `confirm`;main 核实,
 * plugin-sources.ts `InstallSubjectV1`):名称与来源缺项或来源不认识 ⇒ 不画安装行;种类 / 内容 / 需要里认不出的项不写。
 * #2000:安装会放行连这台 Mac 上端口的每个本机连接器(`connects`),卡上各一行写明连哪个应用或连接器、哪些端口;形状不对的那一行不写。
 */
function installSubjectOf(request: PermissionV2Request): InstallSubjectView | undefined {
  const install = errorRecord(errorRecord(request.metadata?.policy)?.install)
  const name = typeof install?.name === "string" && install.name.trim() ? install.name : undefined
  const sourceKey: I18nKey | undefined = installSourceLabelKey(install?.source)
  if (!name || !sourceKey) return
  const kind = Object.hasOwn(INSTALL_TITLE_KEYS, String(install?.kind)) ? (install?.kind as InstallKind) : undefined
  const counts = errorRecord(install?.contents)
  const contents = INSTALL_CONTENT_KEYS.flatMap(([field, key]) => {
    const count = counts?.[field]
    return Number.isSafeInteger(count) && (count as number) > 0 ? [t(key, { count: count as number })] : []
  })
  const listed = Array.isArray(install?.needs) ? install.needs : []
  const needs = [
    ...(listed.includes("sign-in") ? [t("codepuppy.permission.installNeedsSignIn", { name })] : []),
    ...(listed.includes("key") ? [t("codepuppy.permission.installNeedsKey")] : []),
  ]
  // #2000:目录包写明了出品方 ⇒「来源」写出品方(Code Puppy / 官方上游 / 第三方社区);没写 ⇒ 仍是来源本身(定制中心等)。
  const publisherKey = typeof install?.publisher === "string" && Object.hasOwn(INSTALL_PUBLISHER_KEYS, install.publisher) ? INSTALL_PUBLISHER_KEYS[install.publisher as keyof typeof INSTALL_PUBLISHER_KEYS] : undefined
  const connects = (Array.isArray(install?.connects) ? install.connects : []).flatMap((value): InstallConnectsView[] => {
    const line = errorRecord(value)
    const target = typeof line?.name === "string" && line.name.trim() ? line.name : undefined
    if (line?.kind === "app") return target ? [{ kind: "app", name: target }] : []
    if (line?.kind === "container") return typeof line.image === "string" && line.image.trim() ? [{ kind: "container", image: line.image }] : []
    const ports = Array.isArray(line?.ports) && line.ports.length && line.ports.every((port) => Number.isSafeInteger(port) && port >= 1 && port <= 65535) ? (line.ports as number[]) : undefined
    return line?.kind === "ports" && target && ports ? [{ kind: "ports", name: target, ports }] : []
  })
  return { name, sourceKey: publisherKey ?? sourceKey, ...(kind ? { kind } : {}), contents, needs, connects }
}
const INSTALL_PUBLISHER_KEYS = {
  codepuppy: authoredLabelKey("codepuppy"),
  official: authoredLabelKey("official"),
  community: authoredLabelKey("community"),
} as const satisfies Record<string, I18nKey>
/** 冻结稿 #hub-in-chat 的 kvlist:来源 / 内容 / 需要;没有的那一行不画。 */
function installRows(install: InstallSubjectView) {
  return [
    { label: t("codepuppy.ext.packageSource"), value: t(install.sourceKey) },
    ...(install.contents.length ? [{ label: t("codepuppy.permission.installContents"), value: install.contents.join(" · ") }] : []),
    ...(install.needs.length ? [{ label: t("codepuppy.permission.installNeeds"), value: install.needs.join(" · ") }] : []),
  ]
}

/** 资源行:外部文件夹去掉末尾通配(与「将记住」同一写法),其余原样。 */
function resourceText(action: string, resource: string) {
  return action === "external_directory" ? resource.replace(/[\\/]\*$/, "") : resource
}

/** 期限写成人话:今天 / 明天 / 日期 + 时分(本地时区),不再露 ISO 与 UTC。`now` 只给测试定点用。 */
export function expiryLabel(expiresAt: PermissionV2Request["expiresAt"], now: number = Date.now()) {
  if (expiresAt === null) return t("codepuppy.permission.neverExpires")
  const date = new Date(expiresAt)
  if (Number.isNaN(date.valueOf())) return String(expiresAt)
  const pad = (value: number) => String(value).padStart(2, "0")
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`
  const today = new Date(now)
  const dayDiff = Math.round(
    (new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime() -
      new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime()) /
      86_400_000,
  )
  if (dayDiff === 0) return t("codepuppy.permission.expiryToday", { time })
  if (dayDiff === 1) return t("codepuppy.permission.expiryTomorrow", { time })
  const parts = { month: date.getMonth() + 1, day: date.getDate(), time }
  return date.getFullYear() === today.getFullYear()
    ? t("codepuppy.permission.expiryDate", parts)
    : t("codepuppy.permission.expiryDateYear", { ...parts, year: date.getFullYear() })
}
