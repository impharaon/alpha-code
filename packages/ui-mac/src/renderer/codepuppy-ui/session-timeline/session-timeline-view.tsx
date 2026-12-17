// REQ-125 C5/C6 — alpha 时间线视图(呈现层,数据源无关)。
//
// 形态权威 = docs/design/current/conversation-timeline/design.html ①②③④⑥ 节帧
// (用户气泡/附件卡/内联评论卡/助手 Markdown/流式光标/回合分隔/会话内空态,
// 回合级错误/重试/媒体预览行/产物链接行),以及 ⑧ 节工作过程折叠(`#1473`,process-fold.tsx)。
// 数据经 props 注入(rows 来自 timeline-model 投影),本文件零上游 session DOM/选择器依赖,
// CSS 只用 --a-* 令牌;卡片交互经可选 intents(缺席即降级为纯展示,fail-closed)。
import { createEffect, createSignal, For, on, onCleanup, onMount, Show } from "solid-js"
import { currentLocale, t } from "../../i18n"
import { ASK_AGENT, READONLY_AGENT, UNSANDBOXED_AGENT } from "../composer-state"
import { userStoppedTurn } from "../session-workspace/user-stopped-turns"
import { CopyButton } from "../CopyButton"
import { Tooltip } from "../Tooltip"
import {
  TimelineArtifactRows,
  TimelineLocalDeliveries,
  TimelineMediaRow,
  TurnDiffSummaryRow,
  TurnErrorCard,
} from "./cards/tool-cards"
import { TimelineAttachments } from "../attachment-cards"
import { HubInstallCard } from "./cards/hub-install-card"
import { CloudImageCard } from "./cards/cloud-image-card"
import { TimelineIntentsContext, type TimelineIntents, useTimelineIntents } from "./cards/timeline-intents"
import { createProcessOpenState, ProcessOpenContext, ProcessRow } from "./process-fold"
import { TimelineMarkdown } from "./timeline-markdown"
import {
  boundedText,
  formatTokenCount,
  MARKDOWN_MAX_CHARS,
  type TimelineComment,
  type TimelineRow,
  type TimelineSegment,
  type TimelineTurnWait,
} from "./timeline-model"
import {
  anchorDelta,
  createPrependCoordinator,
  distanceFromBottom,
  followAfterScroll,
  keyIntent,
  shouldLoadOlder,
  wheelIntent,
  type ScrollIntent,
} from "./timeline-scroll"
import { Button } from "../../design-system"
import "./session-timeline.css"

// ── Major-1:Markdown 引擎窗口化 ─────────────────────────────────────────────
// 引擎(parse/sanitize/Shiki/DOM)只在视口±overscan 内实例化:离屏行渲染占位并保留
// 实测高度,进窗才挂引擎、出窗即卸载 —— 万行会话的常驻引擎实例数以窗口为上限。
// 共享一个 IntersectionObserver;不可用时(降级环境)直接实例化,不改变正确性。
const ENGINE_WINDOW_OVERSCAN = "800px 0px"
const engineWindowCallbacks = new WeakMap<Element, (visible: boolean) => void>()
let engineWindowObserver: IntersectionObserver | undefined

/**
 * `#1970`:对话槽隐藏(祖先 `display: none`)时,观察器对每一行都报「不相交」且矩形全 0。那不是出窗:
 * 不卸载引擎、不改占位高(高度是 0,记了也没用);重新显示时观察器按真实矩形再报一次。
 */
function hiddenEntry(entry: IntersectionObserverEntry) {
  const rect = entry.boundingClientRect
  return !entry.isIntersecting && !!rect && rect.width === 0 && rect.height === 0
}

function observeEngineWindow(el: Element, callback: (visible: boolean) => void) {
  if (typeof IntersectionObserver === "undefined") {
    callback(true)
    return () => {}
  }
  engineWindowObserver ??= new IntersectionObserver(
    (entries) =>
      entries.forEach((entry) => {
        if (!hiddenEntry(entry)) engineWindowCallbacks.get(entry.target)?.(entry.isIntersecting)
      }),
    { rootMargin: ENGINE_WINDOW_OVERSCAN },
  )
  engineWindowCallbacks.set(el, callback)
  engineWindowObserver.observe(el)
  return () => {
    engineWindowCallbacks.delete(el)
    engineWindowObserver?.unobserve(el)
  }
}

export interface SessionTimelineHistory {
  more: boolean
  loading: boolean
}

export interface SessionTimelineViewProps {
  rows: TimelineRow[]
  /** 消息页是否已加载(false = 首次 sync 进行中,不渲染空态)。 */
  ready: boolean
  /**
   * `#1588` AC1:未就绪时的读取状态 —— slow = 超过 0.3 秒仍在读(读取行);failed = 被拒或到期限(失败行 + 重试)。
   * 缺席 = 什么都不显示(刚发出的读取不闪一下)。
   */
  read?: "slow" | "failed"
  /** `#1588` AC1:失败行「重试」—— 绑定层发出新的读取请求;缺席 = 不出按钮。 */
  onRetryRead?: () => void
  /** I8:serverKey+directory+sessionID 的合成键;变更即换代,滞后的滚动补偿被丢弃。 */
  epoch: string
  emptyTitle: string
  history: SessionTimelineHistory
  /**
   * `#1399`:活跃回合在等你(审批 / 提问)—— 回合脚行据此翻到等你面。真相住在 dock(审批 feed 只在那里建),
   * 经 workspace 的 signal 供给;缺席 = 运行面(fail-closed:不知道就不说「在等你」)。
   */
  turnWait?: TimelineTurnWait
  onLoadOlder: () => Promise<void>
  /** settling 生命周期上限(测试注入用;缺省 SETTLE_TIMEOUT_MS)。 */
  settleTimeoutMs?: number
  /** 卡片交互意图(可选):#568 起由绑定层接 C4 rail api;handler 缺席即降级纯展示。 */
  intents?: TimelineIntents
  /** SDK 目录的可读显示名投影；缺席/异常时诚实回落原始 id。 */
  displayNames?: TimelineDisplayNames
}

export interface TimelineDisplayNames {
  agent: (agent: string) => string
  model: (providerID: string, modelID: string) => string
}

const timeFormat = new Intl.DateTimeFormat(undefined, { timeStyle: "short" })

function formatTime(createdAt: number) {
  return timeFormat.format(createdAt)
}

export function SessionTimelineView(props: SessionTimelineViewProps) {
  let scrollRef: HTMLDivElement | undefined
  let columnRef: HTMLDivElement | undefined
  const prepend = createPrependCoordinator()
  // 跟随底部(意图驱动,见 timeline-scroll):内容怎么长都跟着,只有用户主动往上翻才停。
  const [following, setFollowing] = createSignal(true)
  // `#1588` AC2:往上翻加载更早消息失败 —— 那一行说失败并给「重试」;换代复位。
  const [olderFailed, setOlderFailed] = createSignal(false)
  // `#1473`:工作过程的开合住在视图级(按回合 / 步骤键),行对象换代不重置用户的选择。
  const processOpen = createProcessOpenState()

  // 上一次看到的滚动位置(判断这次滚动是不是往上)与用户最近的滚动手势。
  let lastTop = 0
  let intent: { kind: ScrollIntent; until: number } | undefined
  let dragging = false
  const INTENT_WINDOW_MS = 400
  const noteIntent = (kind: ScrollIntent | undefined) => {
    if (kind) intent = { kind, until: Date.now() + INTENT_WINDOW_MS }
  }
  const currentIntent = (): ScrollIntent | undefined =>
    dragging ? "drag" : intent && Date.now() <= intent.until ? intent.kind : undefined
  const endDrag = () => {
    if (!dragging) return
    dragging = false
    noteIntent("drag") // 松手后的惯性滚动仍算这次拖动。
  }

  const scrollToEnd = () => {
    if (!scrollRef) return
    scrollRef.scrollTop = scrollRef.scrollHeight
    lastTop = scrollRef.scrollTop
    setFollowing(true)
  }

  // 「回到底部」:平滑回到最新并重新跟随。
  const jumpToBottom = () => {
    if (!scrollRef) return
    intent = undefined
    if (typeof scrollRef.scrollTo !== "function") return scrollToEnd()
    setFollowing(true)
    scrollRef.scrollTo({ top: scrollRef.scrollHeight, behavior: "smooth" })
  }

  // `#1970`:离开对话时对话槽 `display: none`,滚动容器没有布局盒 —— 宽高与每个矩形都是 0,算出来的锚、位移、
  // 是否贴底都没有意义。隐藏期间高度变化与滚动一律不处理;回来后的第一次按当时的贴底状态照常处理。
  // 行在 `content-visibility: auto` 下仍有布局尺寸,不会被误判。
  const hidden = () => !!scrollRef && scrollRef.clientWidth === 0 && scrollRef.clientHeight === 0

  const schedule = (task: () => void) => {
    if (typeof requestAnimationFrame === "function") requestAnimationFrame(task)
    else setTimeout(task, 0)
  }

  // ── Major-3:连续锚定(settling) ─────────────────────────────────────────
  // 一次性补偿会被窗口化绕过:锚上方的 deferred Markdown 行在补偿之后才实测高度。
  // 因此 prepend 开始即锁锚进入 settling 窗口:凡内容高度变化(ResizeObserver)就
  // 重算并再应用 anchorDelta,直到稳定(连续 2 次无位移)或超时;加载期间用户滚动
  // → 以滚动后的首个可见行重捕获锚,继续 settling(不放弃、不拉拽)。
  // `#1970`:对话槽隐藏时量不出锚 —— 不复位、不丢锚,记下欠一次补偿(held);时限在隐藏期间到了也不丢,
  // 记为 expired。回来后第一次回调(高度变化或滚动事件)先按原锚补偿,expired 的补偿完即结束。
  const SETTLE_QUIET_EVENTS = 2
  const SETTLE_TIMEOUT_MS = 2000

  type SettlingState = {
    epoch: string
    anchor: { el: Element; top: number } | undefined
    loadDone: boolean
    quiet: number
    held: boolean
    expired: boolean
    timer?: ReturnType<typeof setTimeout>
  }
  let settling: SettlingState | undefined

  const endSettling = () => {
    if (settling?.timer !== undefined) clearTimeout(settling.timer)
    settling = undefined
  }
  onCleanup(endSettling)

  // 锚 = 首个进入视口的「行」元素 + 其相对滚动容器的偏移(跳过历史驻点等非行子元素,
  // 它们会随加载态消失,不配当锚)。
  const findAnchor = () => {
    if (!scrollRef || !columnRef) return undefined
    const containerTop = scrollRef.getBoundingClientRect().top
    for (const child of Array.from(columnRef.children)) {
      if (!child.hasAttribute("data-codepuppy-timeline-row")) continue
      const rect = child.getBoundingClientRect()
      if (rect.bottom > containerTop) return { el: child, top: rect.top - containerTop }
    }
    return undefined
  }

  /** 量一次锚、应用一次复位。返回 true = 本事件由 settling 消费(不再走贴底跟随)。 */
  const applySettling = (): boolean => {
    const state = settling
    if (!state) return false
    if (props.epoch !== state.epoch || !scrollRef) {
      // I8:换代即终结,滞后的 settling 不得触碰新会话的视口。
      endSettling()
      return false
    }
    if (hidden()) {
      state.held = true
      return true
    }
    state.held = false
    if (!state.anchor || !state.anchor.el.isConnected) state.anchor = findAnchor()
    const anchor = state.anchor
    if (!anchor) {
      if (state.expired) endSettling()
      return true
    }
    const containerTop = scrollRef.getBoundingClientRect().top
    const nextTop = anchor.el.getBoundingClientRect().top - containerTop
    const delta = anchorDelta(anchor.top, nextTop)
    if (delta !== 0) {
      // 复位量只由锚偏移导出 —— 锚下方(底部流式)的增高不改变锚偏移,天然免疫。
      scrollRef.scrollTop += delta
      state.quiet = 0
    } else state.quiet += 1
    if (state.expired || (delta === 0 && state.loadDone && state.quiet >= SETTLE_QUIET_EVENTS)) endSettling()
    return true
  }

  const triggerLoadOlder = () => {
    const epoch = props.epoch
    if (!scrollRef || !epoch || prepend.busy(epoch) || !props.history.more || props.history.loading) return
    prepend.begin(epoch)
    setOlderFailed(false)
    endSettling()
    // settling 的生命周期上限在进入那一刻无条件建立,不依赖任何后续事件
    // (load 挂起/中途换代都不会让 settling 泄漏);用户滚动重锚只换锚,
    // 复用同一 timer,不重置时限。
    const state: SettlingState = { epoch, anchor: findAnchor(), loadDone: false, quiet: 0, held: false, expired: false }
    settling = state
    state.timer = setTimeout(() => {
      if (settling === state && hidden()) {
        state.expired = true
        state.held = true
        return
      }
      endSettling()
    }, props.settleTimeoutMs ?? SETTLE_TIMEOUT_MS)
    void props
      .onLoadOlder()
      .catch(() => {
        if (props.epoch === epoch) setOlderFailed(true)
      })
      .finally(() => {
        prepend.finish(epoch)
        if (!settling || settling.epoch !== epoch) return
        if (props.epoch !== epoch) {
          endSettling()
          return
        }
        settling.loadDone = true
        // 同帧先复位一次(solid 同步渲染,新行已在 DOM);其余高度变化
        // (占位行进窗挂引擎等)由 RO 事件持续复位,直到稳定或超时。
        applySettling()
      })
  }

  const handleScroll = () => {
    const el = scrollRef
    if (!el || hidden()) return
    if (settling) {
      if (settling.epoch !== props.epoch) endSettling()
      // `#1970`:离开期间欠下的补偿先做(回来时浏览器恢复滚动位置可能先来一次滚动事件),不拿此刻的位置重捕获锚。
      else if (settling.held) applySettling()
      else {
        // 审计口径:加载期间滚动 → 以滚动后的首个可见行为新锚,继续 settling。
        settling.anchor = findAnchor()
        settling.quiet = 0
      }
    }
    const top = el.scrollTop
    const movedUp = top < lastTop - 0.5
    lastTop = top
    setFollowing(
      followAfterScroll({
        following: following(),
        intent: currentIntent(),
        movedUp,
        distance: distanceFromBottom(top, el.clientHeight, el.scrollHeight),
      }),
    )
    // 失败后不随滚动自动再试:由那一行的「重试」重新发起(不在顶部反复撞同一个失败)。
    if (
      !olderFailed() &&
      shouldLoadOlder({ scrollTop: el.scrollTop, more: props.history.more, loading: props.history.loading })
    )
      triggerLoadOlder()
  }

  // 会话进入/切换(epoch)且消息页就绪 → 视口落到最新一条。
  createEffect(
    on(
      () => `${props.epoch}|${props.ready}`,
      () => {
        if (!props.ready) return
        setFollowing(true)
        schedule(scrollToEnd)
      },
    ),
  )

  createEffect(on(() => props.epoch, () => setOlderFailed(false)))

  // `#1588` AC6(批准稿 #send-follow):新出现的最后一条用户消息 = 自己刚发出的 —— 不在底部也回到最新。
  // 助手生成内容只走下面的贴底跟随(不在底部就不动,与之前一致)。换代后第一次观察只记基线。
  let lastUser: { epoch: string; key: string | undefined } | undefined
  createEffect(
    on(
      () => [props.epoch, lastUserKeyOf(props.rows)] as const,
      ([epoch, key]) => {
        const previous = lastUser
        lastUser = { epoch, key }
        if (!previous || previous.epoch !== epoch || key === undefined || key === previous.key) return
        schedule(scrollToEnd)
      },
    ),
  )

  // 内容高度变化的统一入口:settling 活跃(当前 epoch)时归锚定复位;否则做贴底跟随。
  // 贴底跟随按「当前 epoch」判定 in-flight(I8 minor):A 会话的滞后加载不得阻塞
  // B 会话的贴底跟随。
  onMount(() => {
    window.addEventListener("pointerup", endDrag)
    window.addEventListener("touchend", endDrag)
    onCleanup(() => {
      window.removeEventListener("pointerup", endDrag)
      window.removeEventListener("touchend", endDrag)
    })
    if (typeof ResizeObserver === "undefined" || !columnRef) return
    const observer = new ResizeObserver(() => {
      // settling 在隐藏时只记下欠一次补偿(见 applySettling);其余高度变化隐藏时不处理。
      if (applySettling()) return
      if (hidden()) return
      if (!prepend.busy(props.epoch) && following()) scrollToEnd()
    })
    observer.observe(columnRef)
    // 视口本身变矮(输入框长高、停靠区多了卡片)也要把最后一行留在输入框之上。
    if (scrollRef) observer.observe(scrollRef)
    onCleanup(() => observer.disconnect())
  })

  return (
    <div class="a-tl-root" data-codepuppy-session-timeline>
      <TimelineIntentsContext.Provider value={props.intents ?? {}}>
        <ProcessOpenContext.Provider value={processOpen}>
          <div
            class="a-tl-scroll"
            ref={scrollRef}
            role="log"
            aria-label={t("codepuppy.session.timelineHost")}
            tabindex="0"
            onScroll={handleScroll}
            onWheel={(event) => noteIntent(wheelIntent(event.deltaY))}
            onKeyDown={(event) => {
              const target = event.target as HTMLElement
              if (target.isContentEditable || target.tagName === "INPUT" || target.tagName === "TEXTAREA") return
              noteIntent(keyIntent(event.key, event.shiftKey))
            }}
            // 按在滚动容器自己身上(滚动条)或手指触屏:拖动,方向由位移决定。
            onPointerDown={(event) => {
              dragging = event.target === event.currentTarget
            }}
            onTouchStart={() => (dragging = true)}
          >
            <div class="a-tl-column" ref={columnRef}>
              <Show when={props.rows.length > 0 && (props.history.more || props.history.loading)}>
                <div
                  class="a-tl-history"
                  data-codepuppy-timeline-history
                  data-loading={props.history.loading ? "true" : undefined}
                >
                  <Show
                    when={props.history.loading}
                    fallback={
                      <Show
                        when={olderFailed()}
                        fallback={
                          <button type="button" class="a-tl-history-button" onClick={triggerLoadOlder}>
                            {t("codepuppy.timeline.loadOlder")}
                          </button>
                        }
                      >
                        <span class="a-tl-history-failed" data-codepuppy-timeline-history-failed role="alert">
                          <span>{t("codepuppy.timeline.loadOlderFailed")}</span>
                          <span class="a-tl-int-dot" aria-hidden="true" />
                          <button type="button" class="a-tl-int-continue" onClick={triggerLoadOlder}>
                            {t("codepuppy.timeline.retry")}
                          </button>
                        </span>
                      </Show>
                    }
                  >
                    <span class="a-tl-history-loading">
                      <span class="a-tl-spinner" aria-hidden="true" />
                      {t("codepuppy.timeline.loadingOlder")}
                    </span>
                  </Show>
                </div>
              </Show>
              <For each={props.rows}>
                {(row) => <TimelineRowView row={row} displayNames={props.displayNames} turnWait={props.turnWait} />}
              </For>
            </div>
          </div>
        </ProcessOpenContext.Provider>
      </TimelineIntentsContext.Provider>
      {/* `#1588` AC1(批准稿 #conv-loading):读取中与读取失败复用会话空态的版式。 */}
      <Show when={!props.ready && props.read === "slow"}>
        <div class="a-tl-empty" data-codepuppy-timeline-read="loading" role="status">
          <p class="a-tl-read-loading">
            <span class="a-tl-spinner" aria-hidden="true" />
            {t("codepuppy.timeline.reading")}
          </p>
        </div>
      </Show>
      <Show when={!props.ready && props.read === "failed"}>
        <div class="a-tl-empty" data-codepuppy-timeline-read="failed" role="alert">
          <div class="a-tl-empty-name">{t("codepuppy.timeline.readFailed")}</div>
          <Show when={props.onRetryRead}>
            <button type="button" class="a-tl-int-continue a-tl-read-retry" onClick={() => props.onRetryRead?.()}>
              {t("codepuppy.timeline.retry")}
            </button>
          </Show>
        </div>
      </Show>
      <Show when={props.ready && props.rows.length === 0}>
        <div class="a-tl-empty" data-codepuppy-timeline-empty>
          <div class="a-tl-empty-name">{props.emptyTitle}</div>
          <p class="a-tl-empty-hint">{t("codepuppy.timeline.emptyHint")}</p>
          <svg class="a-tl-empty-arrow" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M12 5v14M5 12l7 7 7-7" />
          </svg>
        </div>
      </Show>
      <Show when={!following()}>
        <Button class="a-tl-jump" size="sm" pill icon="chevron-down" onClick={jumpToBottom}>
          {t("codepuppy.timeline.jumpLatest")}
        </Button>
      </Show>
    </div>
  )
}

/** 最后一条用户消息行的 key;没有 = undefined。 */
function lastUserKeyOf(rows: readonly TimelineRow[]): string | undefined {
  for (let index = rows.length - 1; index >= 0; index -= 1) if (rows[index]!.kind === "user") return rows[index]!.key
  return undefined
}

function TimelineRowView(props: { row: TimelineRow; displayNames?: TimelineDisplayNames; turnWait?: TimelineTurnWait }) {
  // 行对象引用稳定(reuseTimelineRows),kind 不随内容变化;内容字段经 store proxy 反应式读取。
  const row = props.row
  if (row.kind === "turn") return <TurnRow row={row} />
  if (row.kind === "user") return <UserRow row={row} displayNames={props.displayNames} />
  if (row.kind === "process") return <ProcessRow row={row} wait={props.turnWait} />
  if (row.kind === "markdown") return <MarkdownRow row={row} />
  if (row.kind === "media") return <TimelineMediaRow media={row.media} />
  if (row.kind === "artifacts") return <TimelineArtifactRows row={row} />
  if (row.kind === "localDeliveries") return <TimelineLocalDeliveries row={row} />
  if (row.kind === "cloudImage") return <CloudImageCard row={row} />
  if (row.kind === "hubInstall") return <HubInstallCard row={row} />
  if (row.kind === "turnError") return <TurnErrorCard row={row} />
  if (row.kind === "divider") return <DividerRow row={row} />
  if (row.kind === "footnote") return <FootnoteRow row={row} displayNames={props.displayNames} />
  if (row.kind === "diffsum") return <TurnDiffSummaryRow row={row} />
  // fail-closed:未知行类型不渲染任何内容。
  return null
}

function TurnRow(props: { row: Extract<TimelineRow, { kind: "turn" }> }) {
  return (
    <div class="a-tl-row a-tl-turn" data-codepuppy-timeline-row="turn">
      {formatTime(props.row.createdAt)} · {t("codepuppy.timeline.newTurn")}
    </div>
  )
}

// ── 回合末富脚注(A6/A7):agent·model·tokens + hover 复制;字段诚实缺席 ──
// `#1473`:用时移到工作过程摘要(整轮用时),脚注不再显示。

/** 效率档:命中率 ≥60% 高、≥25% 中、其余低(段本身只在有缓存读取时出现,见 footnoteOf)。 */
function efficiencyLabel(percent: number): string {
  if (percent >= 60) return t("codepuppy.timeline.efficiencyHigh")
  if (percent >= 25) return t("codepuppy.timeline.efficiencyMedium")
  return t("codepuppy.timeline.efficiencyLow")
}

function FootnoteRow(props: { row: Extract<TimelineRow, { kind: "footnote" }>; displayNames?: TimelineDisplayNames }) {
  const footnote = () => props.row.footnote
  const agent = () => {
    const name = footnote().agent
    const mode = firstPartyMode(name)
    return mode ? t(mode.label) : name ? displayName(() => props.displayNames?.agent(name) ?? name, name) : ""
  }
  // 复制动作:剪贴板通道缺席即不渲染按钮(fail-closed)。重试/分支钮按 owner 直令登记跳过:
  // 引擎无「重试」操作(SDK 无对应端点),分支只有 v1 `session.fork`(建新会话 + 导航,
  // 属另建链路)—— 两者均不在时间线的数据面内,不为凑形态伪造。
  // 脚注写模型的显示名(与用户消息脚行同一口径),查不到才退回编号。
  const modelName = (modelID: string) =>
    displayName(() => props.displayNames?.model(footnote().provider ?? "", modelID) ?? modelID, modelID)
  const canCopy = typeof navigator !== "undefined" && !!navigator.clipboard && !!props.row.copyText()
  return (
    <div class="a-tl-row a-tl-footnote" data-codepuppy-timeline-row="footnote">
      <Show when={footnote().provider || footnote().agent}>
        <span class="a-tl-fn-item a-tl-fn-agent">
          <Show when={footnote().provider}>
            <i class="a-tl-fn-prov" aria-hidden="true">
              {footnote().provider!.slice(0, 1).toUpperCase()}
            </i>
          </Show>
          {agent()}
        </span>
      </Show>
      <Show when={footnote().model}>
        {/* #1560:实际执行的模型与所选不一致时如实说「实际使用 X」;一致时与原来逐字相同。 */}
        <span class="a-tl-fn-item">
          {footnote().actualModel
            ? t("codepuppy.timeline.actualModel", { model: modelName(footnote().actualModel!) })
            : modelName(footnote().model!)}
        </span>
      </Show>
      <Show when={footnote().cacheHit !== undefined}>
        <Tooltip label={t("codepuppy.timeline.cacheHit", { percent: footnote().cacheHit! })}>
          <span class="a-tl-fn-item" tabindex="0">
            {efficiencyLabel(footnote().cacheHit!)}
          </span>
        </Tooltip>
      </Show>
      <Show when={footnote().tokens !== undefined}>
        <span class="a-tl-fn-item a-tl-fn-num">
          {t("codepuppy.timeline.tokens", { tokens: formatTokenCount(footnote().tokens!, currentLocale()) })}
        </span>
      </Show>
      <Show when={canCopy}>
        <span class="a-tl-fn-actions">
          <CopyButton label={t("codepuppy.timeline.copyResponse")} text={() => props.row.copyText()} />
        </span>
      </Show>
    </div>
  )
}

function commentRange(comment: TimelineComment) {
  if (comment.startLine === undefined) return ""
  if (comment.endLine === undefined || comment.endLine === comment.startLine)
    return t("codepuppy.timeline.commentLine", { line: comment.startLine })
  return t("codepuppy.timeline.commentLines", { start: comment.startLine, end: comment.endLine })
}

/** 连接器徽标:取来源名里的大写字母(GitHub → GH),不足两个则退回前两个字符。 */
function connectorInitials(name: string): string {
  const capitals = name.replace(/[^A-Z]/g, "").slice(0, 2)
  return capitals.length >= 2 ? capitals : name.slice(0, 2).toUpperCase()
}

/** 用户正文片段:普通文本 / 文件·子代理提及 / 连接器 chip(TL-06)。 */
function UserSegment(props: { segment: TimelineSegment }) {
  const segment = props.segment
  if (segment.kind === "resource") {
    const name = segment.label ?? segment.text
    return (
      <span class="a-tl-conn" data-mention="resource">
        <i aria-hidden="true">{connectorInitials(name)}</i>
        {name}
      </span>
    )
  }
  if (segment.kind)
    return (
      <span class="a-tl-mention" data-mention={segment.kind}>
        {segment.text}
      </span>
    )
  return <span>{segment.text}</span>
}

function displayName(read: () => string, fallback: string) {
  try {
    return read().trim() || fallback
  } catch {
    return fallback
  }
}

// `#1588` AC5(批准稿 #user-meta):第一方模式写输入框里的档名 + 色点,不写内部代号;不在表里的(用户自建的助手)照写原名。
// 档名复用输入框的同一组文案。Map 而不是对象字面量:agent 名是任意字符串(「constructor」不能命中原型)。
const FIRST_PARTY_MODES = new Map<string, { label: Parameters<typeof t>[0]; tier: string }>([
  ["build", { label: "codepuppy.composer.permAllow", tier: "allow" }],
  [UNSANDBOXED_AGENT, { label: "codepuppy.composer.permUnsandboxed", tier: "unsandboxed" }],
  [ASK_AGENT, { label: "codepuppy.composer.permAsk", tier: "ask" }],
  [READONLY_AGENT, { label: "codepuppy.composer.permReadonly", tier: "readonly" }],
  ["plan", { label: "codepuppy.composer.plan", tier: "plan" }],
])

function firstPartyMode(agent: string | undefined) {
  return agent ? FIRST_PARTY_MODES.get(agent.replace(/^alpha-/, "codepuppy-")) : undefined
}

function UserRow(props: { row: Extract<TimelineRow, { kind: "user" }>; displayNames?: TimelineDisplayNames }) {
  const intents = useTimelineIntents()
  const mode = () => firstPartyMode(props.row.message.agent)
  const meta = () => {
    const message = props.row.message
    const firstParty = mode()
    const agent = firstParty
      ? t(firstParty.label)
      : message.agent
        ? t("codepuppy.timeline.sentTo", {
            agent: displayName(() => props.displayNames?.agent(message.agent!) ?? message.agent!, message.agent),
          })
        : ""
    const modelID = message.model?.modelID ?? ""
    const model = message.model
      ? displayName(
          () => props.displayNames?.model(message.model!.providerID, message.model!.modelID) ?? modelID,
          modelID,
        )
      : ""
    const items = [agent, model, formatTime(message.time.created)]
    return items.filter(Boolean).join(" · ")
  }
  const canCopy = typeof navigator !== "undefined" && !!navigator.clipboard && !!props.row.copyText()
  const edit = () => {
    const handler = intents.editUserMessage
    const text = props.row.copyText()
    if (!handler || !text) return
    try {
      void Promise.resolve(
        handler({ sessionID: props.row.message.sessionID, messageID: props.row.message.id, text }),
      ).catch(() => {})
    } catch {
      // 同步 handler 异常同样不得击穿时间线；生产宿主会自行给失败反馈。
    }
  }
  // 斜杠命令 chip(U 节):展开提示词默认折叠;正文缺席则 chip 不可展开。
  const [promptOpen, setPromptOpen] = createSignal(false)
  const bubbleInner = () => (
    <>
      <For each={props.row.segments}>{(segment) => <UserSegment segment={segment} />}</For>
      <Show when={props.row.truncated}>
        <span class="a-tl-truncated-inline">{t("codepuppy.timeline.truncated")}</span>
      </Show>
    </>
  )
  // E3/E4(对照稿 `#user` 帧1):chip 按引擎声明的 source 分型 —— skill 橙星形、mcp 紫立方、
  // 其余(含 source 缺席)保持通用「运行命令」形。来源只读声明,不从命令名反推(基线 §6/T3)。
  const chipInner = (slash: { command: string; arguments?: string; source?: "command" | "mcp" | "skill" }) => (
    <>
      <span class="a-tl-cmd-slash" aria-hidden="true">
        {slash.source === "skill" ? (
          <svg viewBox="0 0 24 24">
            <path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z" />
          </svg>
        ) : slash.source === "mcp" ? (
          <svg viewBox="0 0 24 24">
            <path d="M4 7l8-4 8 4-8 4z" />
            <path d="M4 7v10l8 4 8-4V7" />
            <path d="M12 11v10" />
          </svg>
        ) : (
          "/"
        )}
      </span>
      <span class="a-tl-cmd-lab">
        {slash.source === "skill"
          ? t("codepuppy.timeline.slashSkill")
          : slash.source === "mcp"
            ? t("codepuppy.timeline.slashMcp")
            : t("codepuppy.timeline.slashCommand")}
      </span>
      <span class="a-tl-cmd-name">{slash.command}</span>
      <Show when={slash.arguments}>
        <span class="a-tl-cmd-args">{slash.arguments}</span>
      </Show>
    </>
  )
  return (
    <article class="a-tl-row a-tl-user" data-codepuppy-timeline-row="user">
      <Show when={props.row.attachments.length > 0}>
        <TimelineAttachments
          attachments={props.row.attachments}
          onReadAgain={intents.readAttachment ? (attachment) => attachment.staged && intents.readAttachment?.(attachment.staged) : undefined}
        />
      </Show>
      <Show when={props.row.comments.length > 0}>
        <div class="a-tl-comments">
          <For each={props.row.comments}>
            {(comment) => (
              <div class="a-tl-comment">
                <div class="a-tl-comment-ref">
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
                    <path d="M14 3v6h6" />
                  </svg>
                  <span class="a-tl-comment-path">{comment.path}</span>
                  <Show when={commentRange(comment)}>
                    <span class="a-tl-comment-range">{commentRange(comment)}</span>
                  </Show>
                </div>
                <div class="a-tl-comment-text">{comment.comment}</div>
              </div>
            )}
          </For>
        </div>
      </Show>
      <Show
        when={props.row.slash}
        fallback={
          <Show when={props.row.text}>
            <div class="a-tl-bubble">{bubbleInner()}</div>
          </Show>
        }
      >
        {(slash) => (
          <div class="a-tl-cmd" data-codepuppy-timeline-slash data-open={promptOpen() ? "true" : undefined}>
            <Show
              when={props.row.text}
              fallback={
                <span class="a-tl-cmd-chip" data-source={slash().source}>
                  {chipInner(slash())}
                </span>
              }
            >
              <button
                type="button"
                class="a-tl-cmd-chip"
                data-source={slash().source}
                aria-expanded={promptOpen()}
                onClick={() => setPromptOpen((value) => !value)}
              >
                {chipInner(slash())}
                <span class="a-tl-cmd-more">
                  {t("codepuppy.timeline.slashViewPrompt")}
                  <svg class="a-tl-cmd-chev" viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M9 6l6 6-6 6" />
                  </svg>
                </span>
              </button>
            </Show>
            <Show when={promptOpen() && props.row.text}>
              <div class="a-tl-cmd-body">{bubbleInner()}</div>
            </Show>
          </div>
        )}
      </Show>
      <div class="a-tl-user-meta">
        <span>
          <Show when={mode()}>
            {(firstParty) => <i class="a-tl-user-mode" data-tier={firstParty().tier} aria-hidden="true" />}
          </Show>
          {meta()}
        </span>
        <Show when={canCopy || (!!intents.editUserMessage && !!props.row.copyText())}>
          <span class="a-tl-user-actions">
            <Show when={canCopy}>
              <CopyButton label={t("codepuppy.timeline.copyMessage")} text={() => props.row.copyText()} />
            </Show>
            <Show when={intents.editUserMessage && !!props.row.copyText()}>
              <Tooltip label={t("codepuppy.timeline.editResend")}>
                <button type="button" aria-label={t("codepuppy.timeline.editResend")} onClick={edit}>
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M12 20h9" />
                    <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L8 18l-4 1 1-4Z" />
                  </svg>
                </button>
              </Tooltip>
            </Show>
          </span>
        </Show>
      </div>
    </article>
  )
}

function MarkdownRow(props: { row: Extract<TimelineRow, { kind: "markdown" }> }) {
  // Major-1:离屏不实例化引擎。占位保留最近一次实测高度,出窗卸载、进窗重挂
  // (引擎的 block cache 使重挂只做增量工作);流式行在视口内,始终有引擎。
  const [engineLive, setEngineLive] = createSignal(false)
  const [reservedHeight, setReservedHeight] = createSignal<number>()
  let rootRef: HTMLDivElement | undefined
  onMount(() => {
    const el = rootRef
    if (!el) return
    const dispose = observeEngineWindow(el, (visible) => {
      if (visible) {
        setEngineLive(true)
        return
      }
      const height = el.getBoundingClientRect().height
      if (height > 0) setReservedHeight(height)
      setEngineLive(false)
    })
    onCleanup(dispose)
  })
  return (
    <div
      class="a-tl-row a-tl-ai"
      data-codepuppy-timeline-row="markdown"
      data-streaming={props.row.streaming ? "true" : undefined}
      data-engine={engineLive() ? "live" : "deferred"}
      style={!engineLive() && reservedHeight() ? { "min-height": `${reservedHeight()}px` } : undefined}
      ref={rootRef}
    >
      <Show when={engineLive()} fallback={<div class="a-tl-md-deferred" aria-hidden="true" />}>
        <TimelineMarkdown
          text={props.row.part.text ?? ""}
          cacheKey={props.row.part.id}
          messageID={props.row.part.messageID}
          streaming={props.row.streaming}
        />
      </Show>
    </div>
  )
}

function DividerRow(props: { row: Extract<TimelineRow, { kind: "divider" }> }) {
  // label 随行身份定格;compaction 的 rev 在完成态 summary 到达时变化,两种形态互不重建。
  const row = props.row
  if (row.label === "interrupted") return <InterruptedRow userMessageID={row.userMessageID} />
  if (row.label === "emptyTurn") return <EmptyTurnRow userMessageID={row.userMessageID} />
  const [open, setOpen] = createSignal(false)
  const expandable = () => row.summaryParts.length > 0
  return (
    <div
      class="a-tl-row a-tl-divider"
      data-codepuppy-timeline-row="divider"
      data-label={row.label}
      data-expanded={open() ? "true" : "false"}
    >
      <button
        type="button"
        class="a-tl-divider-pill"
        aria-expanded={expandable() ? open() : undefined}
        disabled={!expandable()}
        onClick={() => setOpen((value) => !value)}
      >
        <svg class="a-tl-compaction-icon" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3M8 12h8" />
        </svg>
        <span>{t("codepuppy.timeline.compacted")}</span>
        <Show when={expandable()}>
          <span aria-hidden="true">·</span>
          <span>{t("codepuppy.timeline.retainedHighlights")}</span>
          <svg class="a-tl-compaction-chevron" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M9 6l6 6-6 6" />
          </svg>
        </Show>
      </button>
      <Show when={open() && expandable()}>
        <div class="a-tl-compaction-body" data-codepuppy-compaction-summary="true">
          <For each={row.summaryParts}>
            {(part) => (
              <TimelineMarkdown
                text={boundedText(part.text ?? "", MARKDOWN_MAX_CHARS).text}
                cacheKey={`compaction:${part.id}`}
                streaming={false}
              />
            )}
          </For>
        </div>
      </Show>
    </div>
  )
}

// REQ-160 AC3(`#1318` / `#1325`,设计稿 2026-09-11-req160-empty-turn-row)——
// 助手回合跑完了却一个字都没回。挂在那一回合里的行内块,不是顶部横幅、不是居中 pill。
//
// 票面原本要的是「会话头下的常驻顶部横幅 + 气泡内提示」两个元素,owner 2026-09-11 裁掉:
// 事件是**一个回合**的,横幅是整个会话的 —— 票面为此不得不发明「按 messageId 记住已关闭」,
// 那正是元素挂错地方的症状;而会话顶栏已被 REQ-159 的沙箱 / 只读这类**会话级持续状态**占着。
//
// 两层文字:上层是确知的事实,下层把内容安全审核放在**明面上但不断言**(owner 同日裁决)——
// 这一形态没有 error、也没有任何内容安全枚举落在存储里,断言「你没通过安全审核」在猜错时
// 是在指责用户。与 REQ-159「不许宣称比实际更大的保护面」同源。
//
// 没有关闭按钮:它不是通知,是那一回合的事实,回合还在这行就在。
// 动作 fail-closed:intent 缺席就只剩事实,不给一个点不动的按钮(同中断行)。
// 执行反馈 AC-07:行带所属回合的用户消息 ID,参与正常文档流(不与页面空态共用类名),随回合移动;
// 「修改后再试」仍只把焦点交回本会话输入框(不 revert、不代发),样张 #conversation 的块形态。
function EmptyTurnRow(props: { userMessageID: string }) {
  const intents = useTimelineIntents()
  const [sendFailed, setSendFailed] = createSignal(false)
  return (
    <div
      class="a-tl-row a-tl-empty-turn"
      role="status"
      data-codepuppy-timeline-row="empty-turn"
      data-label="emptyTurn"
      data-user-message-id={props.userMessageID}
    >
      <svg class="a-tl-empty-icon" viewBox="0 0 24 24" aria-hidden="true">
        <circle cx="12" cy="12" r="9" />
        <path d="M12 8v4.5M12 16h.01" />
      </svg>
      <span class="a-tl-empty-text">
        <span class="a-tl-empty-fact">{t("codepuppy.timeline.emptyTurn")}</span>
        <span class="a-tl-empty-why">{t("codepuppy.timeline.emptyTurnWhy")}</span>
      </span>
      <Show when={intents.focusPrompt}>
        {(handler) => (
          <>
            <button
              type="button"
              class="a-tl-int-continue"
              onClick={() => {
                setSendFailed(false)
                void Promise.resolve(handler()()).catch(() => setSendFailed(true))
              }}
            >
              {t("codepuppy.timeline.emptyTurnRetry")}
            </button>
            <Show when={sendFailed()}>
              <span class="a-tl-int-failed" role="status">
                {t("codepuppy.timeline.continueFailed")}
              </span>
            </Show>
          </>
        )}
      </Show>
    </div>
  )
}

// 中断态(design ② .interrupted 帧):左对齐安静行,不是居中告警 pill。
// 「继续生成」经 continueTurn intent 接绑定层的现有会话发送入口;intent 缺席即只剩事实陈述
// (fail-closed,不给一个点不动的按钮)。发送失败(admission 前被拒/网络断开)不产生任何
// session_status 事件,typed 通道呈现不了 —— rejection 在此就地给出失败提示,再点即重试
// (审计 R1 Major:此前同步与异步错误全被吞掉,用户点了没反应)。
function InterruptedRow(props: { userMessageID: string }) {
  const intents = useTimelineIntents()
  const [sendFailed, setSendFailed] = createSignal(false)
  return (
    <div class="a-tl-row a-tl-interrupted" data-codepuppy-timeline-row="divider" data-label="interrupted">
      <svg class="a-tl-int-stop" viewBox="0 0 24 24" aria-hidden="true">
        <rect x="7" y="7" width="10" height="10" rx="2" />
      </svg>
      <span>{t(userStoppedTurn(props.userMessageID) ? "codepuppy.timeline.interrupted" : "codepuppy.timeline.interruptedUnknown")}</span>
      <Show when={intents.continueTurn}>
        {(handler) => (
          <>
            <span class="a-tl-int-dot" aria-hidden="true" />
            <button
              type="button"
              class="a-tl-int-continue"
              onClick={() => {
                setSendFailed(false)
                void Promise.resolve(handler()()).catch(() => setSendFailed(true))
              }}
            >
              {t("codepuppy.timeline.continueTurn")}
            </button>
            <Show when={sendFailed()}>
              <span class="a-tl-int-failed" role="status">
                {t("codepuppy.timeline.continueFailed")}
              </span>
            </Show>
          </>
        )}
      </Show>
    </div>
  )
}
