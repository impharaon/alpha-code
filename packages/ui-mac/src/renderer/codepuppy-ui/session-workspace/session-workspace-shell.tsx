import {
  batch,
  createComputed,
  createEffect,
  createMemo,
  createSignal,
  For,
  mergeProps,
  onCleanup,
  onMount,
  Show,
  on,
  untrack,
  type Accessor,
  type JSX,
} from "solid-js"
import { Portal } from "solid-js/web"
import { CodePuppyBoundary } from "../codepuppy-boundary"
import "../session-rail/rail-empty.css"
import type { WorkspaceWriteProbeResult } from "../../../preload/types"
import { workspaceReadonlyMessage } from "../workspace-writable"
import { t } from "../../i18n"
import { rovingKey, rovingTabIndex } from "../roving-focus"
import { topbarTitleHost } from "../shell-chrome-state"
import { acceptedEngineChannel, type CodePuppyTerminalEngineChannel } from "../session-rail/terminal/terminal-rail-core"
import { onMcpViewRequest } from "../mcp/mcp-app-view"
import { TerminalRailPanel } from "../session-rail/terminal/terminal-rail-panel"
import { createPreviewStore, pendingPreview, SessionRightRail, takePreview, type PreviewStore, type RailTab } from "../../features/preview"
import type { FileNode, TurnPhase } from "../../../shared/engine-types"
import { terminalRailAnyRunning } from "../session-rail/terminal/terminal-rail-state"
import {
  clampRailWidth,
  RAIL_MIN_WIDTH,
  railMaxWidth,
  readRailWidths,
  rememberRailWidth,
} from "./rail-width"
import { rightPanelOpen, setRightPanelOpen } from "./right-panel-state"
import { identityKey, sameSessionIdentity, type CodePuppySessionIdentity, type CodePuppySessionLiveSnapshot } from "./session-workspace-core"
import type { TimelineMediaSource, TimelineTurnWait } from "../session-timeline/timeline-model"

export interface CodePuppySessionLiveContext {
  current: Accessor<CodePuppySessionLiveSnapshot | undefined>
  accepts: (identity: CodePuppySessionIdentity) => boolean
}

// REQ-125 rail state machine. Panels are isomorphic: each is one union member, one tab in the
// rail strip, and (optionally) one injected renderer. C4 added "artifacts" as the fourth member.
export type SessionRailPanel = "review" | "files" | "terminal" | "artifacts"

/**
 * C4 mount point for the approved timeline→artifacts linkage (rows land with #544/#449).
 * I8: the request carries the session identity it was minted for, mirroring
 * SessionRailReviewTarget — it is only ever exposed while that identity is live.
 */
export interface ArtifactFocusRequest {
  identity: CodePuppySessionIdentity
  artifactId: string
  runId?: string
  /** Focus origin at request time; Esc inside the artifacts panel returns focus here. */
  origin?: HTMLElement
}

// I8: a review target carries the session identity it was minted for; it is only ever
// exposed while that identity is still the live one.
export interface SessionRailReviewTarget {
  identity: CodePuppySessionIdentity
  file: string
}

// REQ-108(#244):files→viewer linkage 的孪生形状。`seq` 让同一文件的重复请求也能被消费端
// 识别为新请求(与 review focusTarget 的「fresh request retriggers」同一语义)。
export interface SessionRailFileViewerTarget {
  identity: CodePuppySessionIdentity
  file: string | TimelineMediaSource
  seq: number
  origin?: HTMLElement
}

// Narrow api handed to injected panels. `jumpToReview` implements the approved linkage contract
// (badged file row → review panel's file card); the review lane consumes `reviewTarget`.
// `focusArtifact` is the C4 twin for timeline artifact rows; the artifacts panel consumes
// `artifactTarget`. Both targets reset on session switch (I8).
export interface SessionRailApi {
  reviewTarget: Accessor<SessionRailReviewTarget | undefined>
  jumpToReview: (file: string) => void
  artifactTarget: Accessor<ArtifactFocusRequest | undefined>
  focusArtifact: (artifactId: string, runId?: string) => void
  /** REQ-108(#244):审查文件卡「查看整份文件」→ 文件面板查看器(一跳可达的第二跳)。 */
  fileViewerTarget: Accessor<SessionRailFileViewerTarget | undefined>
  openFileViewer: (file: string | TimelineMediaSource) => void
  /** 当前激活面板 —— files 面板据此兑现「切面板 = 读取终止 / 叠放销毁」(AC5/设计 §4)。 */
  activePanel: Accessor<SessionRailPanel | undefined>
}

// Panels are injected by the workspace (which owns the app contexts) so the shell itself stays
// context-free and harness-mountable.
export type SessionRailPanelRenderers = Partial<Record<SessionRailPanel, (rail: SessionRailApi) => JSX.Element>>

/** Tab-strip live decorations. Absent accessors fail closed: no badge, no dot override. */
export interface SessionRailMeta {
  /** Review tab badge — changed-file count from the C2 typed diff channel. */
  reviewCount?: Accessor<number | undefined>
  /**
   * Terminal tab breathing dot — explicit override; when absent the shell consumes the
   * panel-published projection (terminal-rail-state) fed by the identity-gated channel.
   */
  terminalRunning?: Accessor<boolean>
}

const RAIL_PANELS: readonly SessionRailPanel[] = ["review", "files", "terminal", "artifacts"]
// 首页右栏(冻结稿 #home-right-panel,owner U-02):只有当前项目的文件与终端。
const WORKSPACE_RAIL_PANELS: readonly SessionRailPanel[] = ["files", "terminal"]

function railPanelLabel(panel: SessionRailPanel) {
  if (panel === "review") return t("codepuppy.session.review")
  if (panel === "files") return t("codepuppy.session.files")
  if (panel === "terminal") return t("codepuppy.session.terminal")
  return t("codepuppy.session.artifacts")
}

// #905:各区域独立的 CodePuppyBoundary 名字(区分崩溃提示/激活复验探针)。与时间线共用同一命名
// 前缀,与 index.tsx 顶层注入件的 CodePuppyBoundary 名字空间不重叠。
function railPanelBoundaryName(panel: SessionRailPanel) {
  if (panel === "review") return "SessionPanelReview"
  if (panel === "files") return "SessionPanelFiles"
  if (panel === "terminal") return "SessionPanelTerminal"
  return "SessionPanelArtifacts"
}

const READONLY_PILL_ID = "codepuppy-workspace-readonly-pill"
const READONLY_POP_ID = "codepuppy-workspace-readonly-pop"

function LockIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <rect x="5" y="11" width="14" height="10" rx="2" />
      <path d="M8 11V7a4 4 0 0 1 8 0v4" />
    </svg>
  )
}

/**
 * REQ-159 `#1322`(AC2):当前工作区**写不进去**时的只读胶囊 + 弹层。只读是工作区状态不是会话状态,
 * 所以是状态胶囊之后的另一枚胶囊,不是第三态。出现条件只认 `readonly()`(宿主经 workspace-writable 投影:
 * main 的 reason 已知且探针不是 writable 才为 true)。
 * 悬停与点击打开单句说明;Esc / 再点 / 失焦关闭,没有操作按钮。
 * 判据钩子:`data-codepuppy-workspace-readonly`(设计稿 2026-09-10-req159-sandbox-disclosure §3.2)。
 */
function WorkspaceReadonlyPill(props: { readonly: Accessor<boolean>; reason?: Accessor<WorkspaceWriteProbeResult["reason"]> }) {
  const [open, setOpen] = createSignal(false)
  const [hover, setHover] = createSignal(false)
  const visible = () => open() || hover()
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      setOpen(false)
      setHover(false)
      return
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault()
      setOpen((current) => !current)
    }
  }
  return (
    <Show when={props.readonly()}>
      <span
        class="a-swk-readonly-wrap"
        onMouseEnter={() => setHover(true)}
        onMouseLeave={() => setHover(false)}
        onFocusOut={(event) => {
          const next = event.relatedTarget
          if (next instanceof Node && event.currentTarget.contains(next)) return
          setOpen(false)
        }}
      >
        <span
          id={READONLY_PILL_ID}
          class="a-swk-readonly"
          data-codepuppy-workspace-readonly
          role="status"
          tabIndex={0}
          onClick={() => setOpen((current) => !current)}
          onKeyDown={onKey}
        >
          <LockIcon />
          {t("codepuppy.workspace.readonly")}
        </span>
        <Show when={visible()}>
          <div
            id={READONLY_POP_ID}
            class="a-swk-readonly-pop"
            data-codepuppy-workspace-readonly-pop
            role="note"
            aria-describedby={READONLY_PILL_ID}
            onKeyDown={onKey}
          >
            <p>{workspaceReadonlyMessage(props.reason?.())}</p>
          </div>
        </Show>
      </span>
    </Show>
  )
}

function WorkspaceTopbar(props: {
  live: CodePuppySessionLiveContext
  panel: Accessor<SessionRailPanel | undefined>
  terminalAvailable: boolean
  toggleRail: () => void
  toggleTerminal: () => void
  /** REQ-159:当前工作区写不进去(引擎明确回报);缺席 = 无标记。 */
  workspaceReadonly?: Accessor<boolean>
  workspaceReadonlyReason?: Accessor<WorkspaceWriteProbeResult["reason"]>
  /** `#1588` AC4:时间线同一个等待信号(审批 / 提问);缺席 = 只按运行 / 重试说。 */
  turnWait?: Accessor<TimelineTurnWait | undefined>
}) {
  const snapshot = () => props.live.current()
  // `#1946`(DESIGN-v033 §4.8,R1 audit):运行中说当前阶段在做什么;没有阶段沿用「正在生成」。
  const phaseLabel = (phase: TurnPhase | undefined) => {
    switch (phase?.kind) {
      case "admitted":
        return t("codepuppy.session.statusAdmitted")
      case "awaiting-first-token":
        return t("codepuppy.session.statusAwaitingReply")
      case "streaming":
        return t("codepuppy.session.statusStreaming")
      case "running-tool":
        return t("codepuppy.session.statusRunningTool")
      default:
        return t("codepuppy.session.statusRunning")
    }
  }
  // `#1588` AC4(批准稿 #conv-header):与时间线工作过程标题同一优先级 —— 在等你 > 重试 > 生成;空闲不显示。
  const status = () => {
    const current = snapshot()
    if (current?.activity !== "running") return undefined
    const wait = props.turnWait?.()
    if (wait?.kind === "approval") return { kind: "approval", label: t("codepuppy.session.statusWaitApproval") }
    if (wait?.kind === "question") return { kind: "question", label: t("codepuppy.session.statusWaitQuestion") }
    if (current.retrying) return { kind: "retry", label: t("codepuppy.session.statusRetrying") }
    return { kind: "running", label: phaseLabel(current.phase) }
  }
  // `#1946`(DESIGN-v033 §4.8):当前回合阶段的真实已等待时长(now − since);不估进度、不设上限。
  const [now, setNow] = createSignal(Date.now())
  createEffect(() => {
    if (!snapshot()?.phase) return
    setNow(Date.now())
    const timer = setInterval(() => setNow(Date.now()), 1_000)
    onCleanup(() => clearInterval(timer))
  })
  const phaseWaited = () => {
    const phase = snapshot()?.phase
    if (!phase || status()?.kind !== "running") return undefined
    const seconds = Math.max(0, Math.floor((now() - phase.since) / 1_000))
    const label = seconds < 60 ? t("codepuppy.timeline.reasoningDuration", { seconds }) : t("codepuppy.timeline.durationMinutes", { minutes: Math.floor(seconds / 60), seconds: seconds % 60 })
    return { kind: phase.kind, label }
  }
  const railOpen = () => props.panel() !== undefined
  // The breadcrumb and status pills (frame #session: "project / title").
  const crumb = () => (
    <>
      <span class="a-swk-project-label">{snapshot()?.project || t("codepuppy.session.session")}</span>
      <span class="a-swk-separator" aria-hidden="true">
        /
      </span>
      <span class="a-swk-session-title">{snapshot()?.title || t("codepuppy.session.session")}</span>
      <Show when={status()}>
        {(current) => (
          <span
            class="a-swk-status"
            classList={{
              "a-swk-status--running": current().kind === "running" || current().kind === "retry",
              "a-swk-status--wait": current().kind === "approval" || current().kind === "question",
            }}
            data-codepuppy-session-status={current().kind}
            role="status"
            aria-live="polite"
          >
            <span class="a-swk-status-dot" aria-hidden="true" />
            {current().label}
            <Show when={phaseWaited()}>
              {(waited) => (
                // 时长每秒在变:对读屏隐藏,播报区只在阶段换了时说一次。
                <span class="a-swk-status-elapsed" data-codepuppy-turn-phase={waited().kind} aria-hidden="true">
                  {waited().label}
                </span>
              )}
            </Show>
          </span>
        )}
      </Show>
      <WorkspaceReadonlyPill readonly={() => props.workspaceReadonly?.() === true} reason={props.workspaceReadonlyReason} />
    </>
  )
  // With the window chrome mounted (production) the breadcrumb renders into its top-bar slot and the
  // right-panel toggle is the chrome's (right-panel-state.ts). Without it (component
  // harnesses) the workspace carries its own top bar, toggles included.
  return (
    <Show
      when={topbarTitleHost()}
      fallback={
        <header class="a-swk-topbar" data-codepuppy-session-workspace-topbar>
          {crumb()}
          <span class="a-swk-grow" aria-hidden="true" />
          <button
            type="button"
            class="a-swk-panel-button"
            classList={{ "a-swk-panel-button--active": props.panel() === "terminal" }}
            aria-label={t("codepuppy.session.terminal")}
            aria-pressed={props.panel() === "terminal"}
            aria-controls="codepuppy-session-rail-host"
            disabled={!props.terminalAvailable}
            onClick={props.toggleTerminal}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M4 17l6-6-6-6M12 19h8" />
            </svg>
          </button>
          <span class="a-swk-control-separator" aria-hidden="true" />
          <button
            type="button"
            class="a-swk-panel-button"
            classList={{ "a-swk-panel-button--active": railOpen() }}
            aria-label={railOpen() ? t("codepuppy.session.closeRail") : t("codepuppy.session.openRail")}
            aria-expanded={railOpen()}
            aria-controls="codepuppy-session-rail-host"
            onClick={props.toggleRail}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <rect x="3" y="4" width="18" height="16" rx="2" />
              <path d="M15 4v16" />
            </svg>
          </button>
        </header>
      }
    >
      {(host) => (
        <Portal mount={host()}>
          <div class="a-swk-topbar-content" data-codepuppy-session-workspace-topbar>
            {crumb()}
          </div>
        </Portal>
      )}
    </Show>
  )
}

/** 右栏需要的全部外部输入。会话页给四页、首页给「文件 + 终端」两页,同一份实现。 */
export interface RightRailInput {
  live: CodePuppySessionLiveContext
  /** 本栏有哪几页(顺序即页签顺序)。会话页 = 全部四页;首页 = 文件、终端。 */
  kinds: readonly SessionRailPanel[]
  panels?: SessionRailPanelRenderers
  /** 真引擎 channel(#554 适配器投影;缺席 = 终端面板 fail-closed 空态)。 */
  terminalChannel?: Accessor<CodePuppyTerminalEngineChannel | undefined>
  /** REQ-159 `#1322`:这一代引擎装上了进程围栏(引擎自报,宿主经 sandbox-state 投影);缺席 = 终端面不告知。 */
  sandbox?: Accessor<boolean>
}

function createRightRail(props: RightRailInput) {
  // Panel renderers: injected slot first; terminal falls back to the shell-built-in
  // C550 panel fed by the #554 engine-channel projection (absent = fail-closed empty
  // state; I8 via live.accepts). Every other absent slot stays a disabled tab and no
  // open path works.
  const rendererFor = (kind: SessionRailPanel): ((rail: SessionRailApi) => JSX.Element) | undefined => {
    const injected = props.panels?.[kind]
    if (injected) return injected
    if (kind === "terminal")
      return () => (
        <TerminalRailPanel channel={props.terminalChannel?.()} accepts={props.live.accepts} sandbox={props.sandbox} />
      )
    return undefined
  }
  const available = (kind: SessionRailPanel) => props.kinds.includes(kind) && rendererFor(kind) !== undefined
  const firstAvailable = props.kinds.find(available)
  // 开合是全应用一份(right-panel-state.ts,顶栏右侧开关读写它);这里只管「停在哪一页」。
  const [activeKind, setActiveKind] = createSignal<SessionRailPanel | undefined>(firstAvailable)
  const panel = createMemo<SessionRailPanel | undefined>(() => (rightPanelOpen() ? activeKind() : undefined))
  // Panels visited while the rail is open stay mounted (hidden) so switching tabs does not throw
  // away panel state (tree expansion, scroll…). Closing the rail unmounts everything.
  const [visited, setVisited] = createSignal<readonly SessionRailPanel[]>([])
  const [reviewTarget, setReviewTarget] = createSignal<SessionRailReviewTarget>()
  const [artifactTarget, setArtifactTarget] = createSignal<ArtifactFocusRequest>()
  const [fileViewerTarget, setFileViewerTarget] = createSignal<SessionRailFileViewerTarget>()
  let fileViewerSeq = 0
  // I8: any change of the live session identity (including to undefined) invalidates every
  // pending linkage target — none may ever be consumed by another session.
  createEffect((previous: CodePuppySessionIdentity | undefined) => {
    const identity = props.live.current()?.identity
    if (previous && !sameSessionIdentity(previous, identity)) {
      setReviewTarget(undefined)
      setArtifactTarget(undefined)
      setFileViewerTarget(undefined)
    }
    return identity
  })
  // Per-panel rail width, persisted (REQ-140 contract: floor 320, ceiling = workspace − 480,
  // remembered per panel). The remembered value is the user's choice and is never rewritten by a
  // window change; only the displayed width converges onto the current ceiling.
  const [widths, setWidths] = createSignal<Record<string, number>>(readRailWidths())
  const [resizing, setResizing] = createSignal(false)
  // Measured width of the rail's container (`.a-swk-root` on the session page; the home split
  // on home — window minus the project sidebar). 0 = not measured yet; the CSS twin
  // `max-width: calc(100% - 480px)` caps the paint either way.
  const [workspaceWidth, setWorkspaceWidth] = createSignal(0)
  let rootEl: HTMLElement | undefined
  const setRoot = (el: HTMLElement | undefined) => {
    rootEl = el
  }
  const measureWorkspace = (fallback?: HTMLElement | null) => setWorkspaceWidth((rootEl ?? fallback)?.clientWidth ?? 0)
  onMount(() => {
    measureWorkspace()
    const onResize = () => measureWorkspace()
    window.addEventListener("resize", onResize)
    onCleanup(() => window.removeEventListener("resize", onResize))
  })
  const railMax = () => railMaxWidth(workspaceWidth())
  const railWidth = () => {
    const kind = panel()
    return clampRailWidth(kind ? widths()[kind] : undefined, workspaceWidth())
  }
  // #554 焦点交接请求端(上游 terminal.toggle 语义):终端面板从关到开 → 对当前激活实例发
  // 聚焦请求(须先于面板挂载,上游 Terminal 挂载时一次性消费);从开到关 → 撤销未消费的
  // 请求,防陈旧请求日后误触发。经 I8 闸:身份不被当前会话接受的 channel 一律不触碰。
  // 开合可能来自顶栏开关(right-panel-state),所以挂在 panel 的变化上:纯计算先于挂载。
  const terminalFocusHandoff = (prev: SessionRailPanel | undefined, next: SessionRailPanel | undefined) => {
    if ((prev === "terminal") === (next === "terminal")) return
    const channel = acceptedEngineChannel(props.terminalChannel?.(), props.live.accepts)
    if (!channel) return
    if (next === "terminal") channel.requestFocus(channel.activeID())
    else channel.cancelFocus()
  }
  createComputed((previous: SessionRailPanel | undefined) => {
    const next = panel()
    untrack(() => terminalFocusHandoff(previous, next))
    return next
  }, untrack(panel))
  createComputed(() => {
    const next = panel()
    setVisited((seen) => (next === undefined ? (seen.length === 0 ? seen : []) : seen.includes(next) ? seen : [...seen, next]))
  })
  const openPanel = (next: SessionRailPanel) => {
    if (!available(next)) return
    batch(() => {
      setActiveKind(next)
      setRightPanelOpen(true)
    })
  }
  const closeRail = () => setRightPanelOpen(false)
  const toggleTerminal = () => {
    if (panel() === "terminal") {
      closeRail()
      return
    }
    openPanel("terminal")
  }
  const toggleRail = () => {
    if (panel()) {
      closeRail()
      return
    }
    const next = activeKind()
    if (next) openPanel(next)
  }
  const rail: SessionRailApi = {
    // Consumer side stays fail-closed even between effect runs: a target whose identity is
    // no longer accepted by the live context reads as absent.
    reviewTarget: () => {
      const target = reviewTarget()
      return target && props.live.accepts(target.identity) ? target : undefined
    },
    jumpToReview: (file) => {
      const identity = props.live.current()?.identity
      if (!identity) return
      setReviewTarget({ identity, file })
      openPanel("review")
    },
    artifactTarget: () => {
      const target = artifactTarget()
      return target && props.live.accepts(target.identity) ? target : undefined
    },
    focusArtifact: (artifactId, runId) => {
      const identity = props.live.current()?.identity
      if (!identity) return
      const active = document.activeElement
      setArtifactTarget({ identity, artifactId, runId, origin: active instanceof HTMLElement ? active : undefined })
      openPanel("artifacts")
    },
    fileViewerTarget: () => {
      const target = fileViewerTarget()
      return target && props.live.accepts(target.identity) ? target : undefined
    },
    openFileViewer: (file) => {
      const identity = props.live.current()?.identity
      if (!identity) return
      const active = document.activeElement
      setFileViewerTarget({
        identity,
        file,
        seq: ++fileViewerSeq,
        origin: active instanceof HTMLElement ? active : undefined,
      })
      openPanel("files")
    },
    activePanel: panel,
  }

  const enabledPanels = () => props.kinds.filter(available)
  const onTabKey = (event: KeyboardEvent) =>
    rovingKey(event, "horizontal-tabs", enabledPanels(), panel(), (kind) => {
      openPanel(kind)
      document.getElementById(`codepuppy-session-rail-tab-${kind}`)?.focus()
    })

  const applyWidth = (kind: SessionRailPanel, value: number) => {
    setWidths((current) => ({ ...current, [kind]: clampRailWidth(value, workspaceWidth()) }))
  }
  const startResize = (event: PointerEvent) => {
    const kind = panel()
    if (!kind) return
    event.preventDefault()
    const startX = event.clientX
    const startWidth = railWidth()
    setResizing(true)
    const move = (ev: PointerEvent) => applyWidth(kind, startWidth + (startX - ev.clientX))
    const stop = () => {
      window.removeEventListener("pointermove", move)
      window.removeEventListener("pointerup", stop)
      setResizing(false)
      rememberRailWidth(kind, clampRailWidth(widths()[kind] ?? startWidth, workspaceWidth()))
    }
    window.addEventListener("pointermove", move)
    window.addEventListener("pointerup", stop)
  }
  const onGripKey = (event: KeyboardEvent) => {
    const kind = panel()
    if (!kind) return
    const step = event.key === "ArrowLeft" ? 16 : event.key === "ArrowRight" ? -16 : 0
    if (step === 0) return
    event.preventDefault()
    const next = clampRailWidth(railWidth() + step, workspaceWidth())
    applyWidth(kind, next)
    rememberRailWidth(kind, next)
  }

  return {
    kinds: props.kinds,
    rail,
    panel,
    visited,
    available,
    rendererFor,
    openPanel,
    toggleRail,
    toggleTerminal,
    setRoot,
    measureWorkspace,
    railWidth,
    railMax,
    resizing,
    startResize,
    onGripKey,
    onTabKey,
  }
}

type RightRailState = ReturnType<typeof createRightRail>

function RightRail(props: {
  state: RightRailState
  reviewCount?: Accessor<number | undefined>
  terminalRunning: Accessor<boolean>
}) {
  const state = props.state
  const rail = state.rail
  return (
    <Show when={state.panel()}>
      {(activePanel) => (
        <aside
          id="codepuppy-session-rail-host"
          class="a-swk-rail-host"
          data-codepuppy-session-rail-host
          data-codepuppy-session-rail-panel={activePanel()}
          aria-label={t("codepuppy.session.railHost")}
          style={{ width: `${state.railWidth()}px` }}
          ref={(element) => onMount(() => state.measureWorkspace(element.parentElement))}
        >
          <div
            class="a-swk-rail-grip"
            classList={{ "a-swk-rail-grip--active": state.resizing() }}
            role="separator"
            aria-orientation="vertical"
            aria-label={t("codepuppy.session.railResize")}
            aria-valuemin={RAIL_MIN_WIDTH}
            aria-valuemax={state.railMax()}
            aria-valuenow={state.railWidth()}
            tabIndex={0}
            onPointerDown={state.startResize}
            onKeyDown={state.onGripKey}
          />
          <div class="a-swk-rail-tabs" role="tablist" aria-label={t("codepuppy.session.railTabs")}>
            <For each={state.kinds}>
              {(kind) => (
                <button
                  type="button"
                  role="tab"
                  id={`codepuppy-session-rail-tab-${kind}`}
                  class="a-swk-rail-tab"
                  classList={{ "a-swk-rail-tab--on": activePanel() === kind }}
                  aria-selected={activePanel() === kind}
                  aria-controls={`codepuppy-session-rail-panel-${kind}`}
                  data-codepuppy-session-rail-tab={kind}
                  disabled={!state.available(kind)}
                  tabIndex={rovingTabIndex(activePanel() === kind)}
                  onClick={() => state.openPanel(kind)}
                  onKeyDown={state.onTabKey}
                >
                  <Show when={kind === "terminal" && props.terminalRunning()}>
                    {/* State arrives via railMeta.terminalRunning — the accessor twin of the
                        C550 panel's data-codepuppy-terminal-any-running root attribute. */}
                    <span class="a-swk-rail-tab-dot" data-codepuppy-session-terminal-dot aria-hidden="true" />
                  </Show>
                  {railPanelLabel(kind)}
                  <Show when={kind === "review" && (props.reviewCount?.() ?? 0) > 0}>
                    <span class="a-swk-rail-tab-badge" data-codepuppy-session-review-count>
                      {props.reviewCount?.()}
                    </span>
                  </Show>
                </button>
              )}
            </For>
          </div>
          <For each={state.visited()}>
            {(kind) => {
              const renderPanel = state.rendererFor(kind)
              if (!renderPanel) return undefined
              return (
                <div
                  id={`codepuppy-session-rail-panel-${kind}`}
                  class="a-swk-rail-panel"
                  role="tabpanel"
                  aria-labelledby={`codepuppy-session-rail-tab-${kind}`}
                  data-codepuppy-session-rail-panel-host={kind}
                  classList={{ "a-swk-rail-panel--hidden": state.panel() !== kind }}
                >
                  {/* #905:每个已访问面板各自的区域边界 —— 一个面板渲染期抛错,只降级该
                      面板(可「重载此区域」),其余面板/时间线/composer 照常挂载。 */}
                  <CodePuppyBoundary name={railPanelBoundaryName(kind)}>{renderPanel(rail)}</CodePuppyBoundary>
                </div>
              )
            }}
          </For>
        </aside>
      )}
    </Show>
  )
}

/** 会话右栏的文件页签取数(工作区目录树、产物归属的父会话)。 */
export type SessionRailFilesSource = {
  listDir: (directory: string, sub: string) => Promise<FileNode[]>
  parentOf?: (sessionID: string) => Promise<string | null | undefined>
}

const PREVIEW_TAB: Record<Exclude<SessionRailPanel, "artifacts">, RailTab> = { review: "review", files: "files", terminal: "terminal" }

/**
 * ADR-058 决定 1:会话右栏 = 常驻「审查 | 文件 | 终端」+ 唯一动态「预览」(features/preview 的 SessionRightRail)。
 * 宽度、拖拽与开合沿用 createRightRail 的状态;页签由预览 store 持有,两边互相跟随。
 */
function SessionPreviewRail(props: {
  state: RightRailState
  preview: PreviewStore
  live: CodePuppySessionLiveContext
  files?: SessionRailFilesSource
  reviewCount?: () => number | undefined
  terminalActive?: () => boolean
}) {
  const state = props.state
  const rail = state.rail
  // 面板 → 页签:右栏从收起到展开的那一刻,若正要显示预览(收起时点了时间线里的产出 / 图片),预览优先,
  // 不被面板记忆的页签盖掉;展开之后面板换了(顶栏、审查跳转、终端命令)页签才跟随。
  createEffect(
    on(state.panel, (kind, previous) => {
      if (!kind || kind === "artifacts") return
      if (previous === undefined && untrack(props.preview.tab) === "preview") return
      untrack(() => props.preview.tab() !== PREVIEW_TAB[kind] && props.preview.selectTab(PREVIEW_TAB[kind]))
    }),
  )
  // 页签 → 面板:只跟随用户真的换了页签,且只在右栏展开时。挂载那一刻不跟 —— 否则每打开一段会话都会把默认收起的右栏
  // 撑开(右栏开合全应用只有 right-panel-state 一个开关,默认收起)。
  createEffect(
    on(
      props.preview.tab,
      (tab) => {
        const current = untrack(state.panel)
        if (tab !== "preview" && current !== undefined && current !== tab) untrack(() => state.openPanel(tab))
      },
      { defer: true },
    ),
  )
  return (
    <Show when={state.panel() && props.live.current()?.identity} keyed>
      {(identity) => (
        <aside
          id="codepuppy-session-rail-host"
          class="a-swk-rail-host"
          data-codepuppy-session-rail-host
          data-codepuppy-session-rail-panel={state.panel()}
          aria-label={t("codepuppy.session.railHost")}
          style={{ width: `${state.railWidth()}px` }}
          ref={(element) => onMount(() => state.measureWorkspace(element.parentElement))}
        >
          <div
            class="a-swk-rail-grip"
            classList={{ "a-swk-rail-grip--active": state.resizing() }}
            role="separator"
            aria-orientation="vertical"
            aria-label={t("codepuppy.session.railResize")}
            aria-valuemin={RAIL_MIN_WIDTH}
            aria-valuemax={state.railMax()}
            aria-valuenow={state.railWidth()}
            tabIndex={0}
            onPointerDown={state.startResize}
            onKeyDown={state.onGripKey}
          />
          <SessionRightRail
            store={props.preview}
            reviewCount={props.reviewCount}
            terminalActive={props.terminalActive}
            review={() => <CodePuppyBoundary name="SessionPanelReview">{state.rendererFor("review")?.(rail)}</CodePuppyBoundary>}
            terminal={() => <CodePuppyBoundary name="SessionPanelTerminal">{state.rendererFor("terminal")?.(rail)}</CodePuppyBoundary>}
            files={{
              workspace: { serverKey: identity.serverKey, directory: identity.directory },
              sessionID: identity.sessionID,
              listDir: (sub) => props.files?.listDir(identity.directory, sub) ?? Promise.resolve([]),
              parentOf: props.files?.parentOf,
            }}
          />
        </aside>
      )}
    </Show>
  )
}

/**
 * 首页右栏:只有「文件」「终端」两页,复用会话页同一套页签条、文件视图与终端视图
 * (审查与产物只在对话里出现)。开合读全应用唯一的 right-panel-state。
 * `live` 在首页是「当前项目」的身份(sessionID 为空),终端引擎照常据它盖章与验收。
 */
export function WorkspaceRightPanel(props: Omit<RightRailInput, "kinds">) {
  const state = createRightRail(mergeProps(props, { kinds: WORKSPACE_RAIL_PANELS }))
  // ⌘K 文件结果投递到本项目:在文件页签的查看器里打开(取走即清)。这一版右栏只有文件查看器,运行产物不取走、留给会话页的预览位。
  createEffect(() => {
    if (pendingPreview()?.target.kind !== "WorkspaceFile") return
    const target = takePreview(props.live.current()?.identity.directory)
    if (target?.kind === "WorkspaceFile") untrack(() => state.rail.openFileViewer(target.relPath))
  })
  return <RightRail state={state} terminalRunning={() => terminalRailAnyRunning() === true} />
}

export function SessionWorkspaceShell(props: {
  live: CodePuppySessionLiveContext
  /**
   * C5:时间线(挂进 timeline 宿主;缺省 = 空宿主,组件测试哨位)。
   * #568:renderer 形态收到 rail api,时间线卡片经 timeline-intents 联动右栏
   * (write/edit pill → jumpToReview,媒体/产物行 → focusArtifact)。
   */
  timeline?: JSX.Element | ((rail: SessionRailApi) => JSX.Element)
  /** C7:composer 停靠位内容(CodePuppyComposer 直挂,props 传入 —— 零 Portal/零选择器)。 */
  composer?: () => JSX.Element
  panels?: SessionRailPanelRenderers
  railMeta?: SessionRailMeta
  /** 右栏文件页签取数;缺席 = 文件树为空。 */
  files?: SessionRailFilesSource
  /** 唯一预览 store(会话页持有,时间线正文的岛展开与时间戳跳转也用它);缺席 = 自建一份。 */
  preview?: PreviewStore
  /** 真引擎 channel(#554 适配器投影;缺席 = 终端面板 fail-closed 空态)。 */
  terminalChannel?: Accessor<CodePuppyTerminalEngineChannel | undefined>
  /** REQ-159 `#1322`:这一代引擎装上了进程围栏(引擎自报,宿主经 sandbox-state 投影);缺席 = 终端面不告知。 */
  sandbox?: Accessor<boolean>
  /** REQ-159 `#1322`:当前工作区写不进去(被围栏的引擎明确回报);缺席 = 无只读胶囊。 */
  workspaceReadonly?: Accessor<boolean>
  workspaceReadonlyReason?: Accessor<WorkspaceWriteProbeResult["reason"]>
  /** `#1588` AC4:回合在等你(审批 / 提问)—— 与时间线同一个信号,顶栏状态据此说;缺席 = 只按运行 / 重试说。 */
  turnWait?: Accessor<TimelineTurnWait | undefined>
}) {
  const right = createRightRail(mergeProps(props, { kinds: RAIL_PANELS }))
  const preview = props.preview ?? createPreviewStore()
  const workspaceOf = () => {
    const identity = props.live.current()?.identity
    return identity ? { serverKey: identity.serverKey, directory: identity.directory } : undefined
  }
  // 时间线的联动全部落到唯一预览位:产物与文件在预览页签打开,改动跳审查页签。
  const rail: SessionRailApi = {
    ...right.rail,
    jumpToReview: (file) => {
      right.rail.jumpToReview(file)
      preview.selectTab("review")
    },
    focusArtifact: (artifactId, runId) => {
      const workspace = workspaceOf()
      if (!workspace) return
      if (runId) preview.open({ kind: "RunArtifact", workspace, runId, artifactId })
      else preview.selectTab("files")
      right.openPanel(right.panel() && right.panel() !== "artifacts" ? right.panel()! : "files")
    },
    openFileViewer: (file) => {
      const workspace = workspaceOf()
      const sessionID = props.live.current()?.identity.sessionID
      if (!workspace) return
      if (typeof file === "string") preview.open({ kind: "WorkspaceFile", workspace, relPath: file })
      // #1503:时间线内联的 data: 图片没有文件路径,按产生它的 part 在预览页签打开(同名的两张各是各的)。
      else if (sessionID && file.mime.startsWith("image/") && file.url.startsWith("data:"))
        preview.open({ kind: "InlineMedia", workspace, sessionID, partID: file.partID, name: file.name, mime: file.mime, url: file.url as `data:${string}` })
      else preview.selectTab("files")
      right.openPanel(right.panel() && right.panel() !== "artifacts" ? right.panel()! : "files")
    },
  }
  // 预览状态按会话持有:换会话就清空,上一段的预览(含连接器应用)不在下一段里重新打开。
  // 用 computed:须先于右栏按新身份重挂,否则新挂的预览会先把上一段的内容再打开一次。
  createComputed(
    on(
      () => identityKey(props.live.current()?.identity),
      () => preview.reset(),
      { defer: true },
    ),
  )
  // ADR-058 决定 1:时间线卡片里的连接器应用在右栏唯一「预览」页签打开(进前后历史),不另盖一层侧栏。
  onMount(() =>
    onCleanup(
      onMcpViewRequest((request) => {
        if (request.owner.sessionID !== props.live.current()?.identity.sessionID) return
        preview.open({ kind: "McpAppDescriptor", ...request })
        setRightPanelOpen(true)
      }),
    ),
  )
  const reviewCount = () => props.railMeta?.reviewCount?.()
  // Production state path (integration audit Major-2): the panel-published projection is
  // the default truth; railMeta.terminalRunning stays the explicit override channel.
  const terminalRunning = () => (props.railMeta?.terminalRunning?.() ?? terminalRailAnyRunning()) === true

  return (
    <div class="a-ui a-swk-root" data-codepuppy-session-workspace ref={right.setRoot}>
      <main class="a-swk-main">
        <WorkspaceTopbar
          live={props.live}
          panel={right.panel}
          terminalAvailable={right.available("terminal")}
          toggleRail={right.toggleRail}
          toggleTerminal={right.toggleTerminal}
          workspaceReadonly={props.workspaceReadonly}
          workspaceReadonlyReason={props.workspaceReadonlyReason}
          turnWait={props.turnWait}
        />
        <section
          class="a-swk-timeline-host"
          data-codepuppy-session-timeline-host
          aria-label={t("codepuppy.session.timelineHost")}
        >
          {/* #905:时间线自己的区域边界 —— 崩溃只降级本区域,composer 与其余骨架不受牵连。 */}
          <CodePuppyBoundary name="SessionTimeline">
            {typeof props.timeline === "function" ? props.timeline(rail) : props.timeline}
          </CodePuppyBoundary>
        </section>
        <section
          class="a-swk-composer-dock"
          data-codepuppy-session-composer-dock
          aria-label={t("codepuppy.session.composerHost")}
        >
          <div class="a-swk-composer-host" data-codepuppy-session-composer-host>
            {props.composer?.()}
          </div>
        </section>
      </main>
      <SessionPreviewRail
        state={right}
        preview={preview}
        live={props.live}
        files={props.files}
        reviewCount={reviewCount}
        terminalActive={() => terminalRunning() || (props.terminalChannel?.()?.instances().length ?? 0) > 0}
      />
    </div>
  )
}
