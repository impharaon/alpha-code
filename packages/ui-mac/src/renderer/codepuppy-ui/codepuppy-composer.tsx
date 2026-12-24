import { desktopOS } from "../desktop-os"
import { ContextMeter } from "../features/memory"
import { settingsStore } from "../features/settings"
import { Dialog } from "./Dialog"
import { setSessionNetworkTier } from "./network-egress"
// CodePuppyComposer — REQ-055/REQ-125 C7:alpha 唯一的 composer 组件(用户拍板 2026-07-07:「一个 CSS
// 一个完整的组件」「自建,不再集成 opencode」)。首页(mode="home")、新会话与会话页
// (mode="session",由 seam 会话页的 SessionComposerDock **直挂**,props 传入 —— 零 Portal/
// 零选择器,takeover 时代随 REQ-125 C7 终结)渲染**同一个组件**,样式只来自 codepuppy-composer.css。
//
// 与旧世界的本质区别:session 的模型/推理档以 typed Session Model.Ref 为真源，composer-state
// 只保留已确认的 UI 投影;agent/权限仍是轻量提交态。不再有 agent.cycle 轮转、variant cycleTo
// 或隐藏上游选择器标签发布 —— 那一类「驱动/收养隐藏上游控件」的机制全部退役。
//
// session 专属数据(live 运行态/上下文用量/审批挂起/斜杠捕获)一律经 sessionDock props 从
// typed 通道注入(基线 I1/I2/I8);2.5s status 轮询与上游 ring DOM 收养已删。

import { whenSettled } from "./workspace-writable"
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  Match,
  on,
  onCleanup,
  onMount,
  Show,
  Switch,
  untrack,
  type JSX,
} from "solid-js"
import { Portal } from "solid-js/web"
import { useCommand } from "./providers"
import { setExtHubOpen } from "../extensions/ext-hub-state"
import { createComposerAutocomplete } from "./composer-autocomplete"
import { buildMentionParts, type MentionPart } from "./composer-autocomplete-core"
import {
  ATTACH_ACCEPT,
  ATTACH_MAX_COUNT,
  buildAttachmentParts,
  classifyAttachment,
  imageRouteOf,
  mergeAttachments,
  revalidateStagedDirectory,
  textAttachmentUrl,
  type AttachmentReadResult,
  type ComposerAttachment,
  type PendingAttachmentRead,
} from "./composer-attachments-core"
import { ComposerAttachmentStrip } from "./attachment-cards"
import { AttachmentChip, DropdownMenu, Icon, type IconName, type MenuEntry } from "../design-system"
import { registerComposer, type ComposerTarget } from "../stores/composer-channel"
import {
  reviewCommentChipLabel,
  reviewCommentOutdated,
  serializeReviewComments,
  sessionReviewComments,
  type ReviewLineComment,
} from "../stores/session-review-comments"
import { latestReviewTurnOf } from "./session-rail/review/review-turn-diffs"
import { pathHitsPopover } from "./popover-hit"
import { claimOverlay, releaseOverlay } from "./overlay-stack"
import { Tooltip } from "./Tooltip"
import { pushToast } from "./Toast"
import { previewSend, stageSend, type PendingSendPreview } from "./pending-sends"
import { emptyLaunchContent, launchRecord, sameLaunchContent, updateLaunch, type LaunchContent, type LaunchSeed, type LaunchSession } from "./first-send-launch"
import { sessionDraftStash } from "../stores/session-drafts"
import { persistComposerDraft, persistedComposerDraft } from "./composer-draft-persist"
import type { CodePuppyProjectsApi } from "../sidebar/use-projects"
import { mintSessionID, promptSubmission, type PromptSubmission } from "../services/engine-client"
import type { AuthState } from "../../preload/types"
import type { ComposerDraftSnapshot } from "./new-session-draft-stash"
import {
  adoptComposerAgentScope,
  adoptComposerPermScope,
  restoreComposerPermScope,
  applyDefaultComposerModel,
  buildPromptRequest,
  clearSuspendedModel,
  composerAgent,
  composerEffortSel,
  composerModel,
  composerModelExplicit,
  composerModelProjection,
  composerModelSuspended,
  composerPerm,
  PERM_MODES,
  permLocksAgent,
  failComposerModelProjection,
  invalidateComposerModelProjection,
  isRememberedExplicit,
  releaseComposerAgentScope,
  releaseComposerPermScope,
  rememberExplicitModel,
  resetComposerModelProjection,
  resolveComposerModelProjection,
  routeSlash,
  seedComposerAgentScope,
  seedComposerPermScope,
  setComposerAgent,
  setComposerModel,
  setComposerPerm,
  slashSourceOf,
  suspendComposerModel,
  tierAgent,
  v1CommandModelFields,
  v1PromptModelFields,
  type ComposerModel,
  type PermMode,
  type SlashCommandSource,
} from "./composer-state"
import {
  checkSelectedModel,
  preflightBlockReason,
  resolveDefaultModel,
  preferredModelRef,
  type EngineModelRef,
} from "./model-default-core"
import { ModelPickPop } from "./codepuppy-composer-model"
import { customServiceOpen } from "./custom-service-state"
import { abortUserTurn } from "./session-workspace/user-stopped-turns"
import { identityKey } from "./session-workspace/session-workspace-core"
import { createModelContract, type ModelContract } from "./model-contract"
import { visibleWorkspaces, workspaceLabel } from "./workspace-chip"
import { byokEngineId, isByokEngineId } from "../../../../ext/host/shared/codepuppy-model-types"
import type { EffectiveCatalog } from "../../../../ext/host/shared/codepuppy-model-types"
import { accountSummaryUsable, composerModelFromRef, modelBrandOf, modelRefOf, withModelVariant } from "./model-picker-core"
import { BrandIcon } from "./brand-icon"
import { accountResultState, createRetryWakeup, loadEngineModelsWithRetry, resolveAccountWithRetry } from "./model-recovery"
import { t } from "../i18n"
import { markStartupTimeline } from "../startup-timeline"
import { subscribeRuntimeRecovery, subscribeSseReconnected } from "../runtime-recovery"
import { reconcileAuthSnapshot, subscribeAuthState } from "../auth-recovery"
import { accountSummary, currentAccountSummary, readAccountSummary } from "../account-summary"
import { catalogFailureReason, createCatalogRefreshHealth, retryCatalogRefresh } from "./catalog-refresh-health"
import "./codepuppy-composer.css"

/* ── 单开注册表(全部 chips 共享;开新的自动关旧的)──────────────────────────── */
// #1476:芯片菜单与「+ / @ /」列表同属一套菜单,「同时只开一个」经 overlay-stack 跨两方生效。
const [openChipId, setOpenChipId] = createSignal<number | null>(null)
const CHIP_OVERLAY = {}
let chipSeq = 0
let homeModelListMarkCount = 0
let homeModelRetryMarkCount = 0
let homeAccountMarkCount = 0
/** #881:目录真就绪标的预算,与上面三个同构(每代引擎封顶 25 条,见下)。 */
let homeCatalogReadyMarkCount = 0
let homeMarkGeneration: number | undefined
/** #1557 AC4:上面四类时序标记的 25 条上限按**每代引擎**计 —— 每进程一份预算在长会话里很快触顶
 *  (实测 25 条已用完,之后的复发没有记录)。引擎换代(不论原因)即整批归零。 */
const budgetHomeMarksForGeneration = (generation: number) => {
  if (generation === homeMarkGeneration) return
  homeMarkGeneration = generation
  homeModelListMarkCount = 0
  homeModelRetryMarkCount = 0
  homeAccountMarkCount = 0
  homeCatalogReadyMarkCount = 0
}
export const closeChips = () => {
  setOpenChipId(null)
  releaseOverlay(CHIP_OVERLAY)
}

function useChip() {
  const id = ++chipSeq
  const isOpen = () => openChipId() === id
  const close = () => {
    if (openChipId() !== id) return
    setOpenChipId(null)
    releaseOverlay(CHIP_OVERLAY)
  }
  const toggle = () => {
    if (isOpen()) return close()
    claimOverlay(CHIP_OVERLAY, () => setOpenChipId(null))
    setOpenChipId(id)
  }
  const onDoc = (e: MouseEvent) => {
    // REQ-061:composedPath 在 dispatch 时快照 —— 点击处理器同步重渲染把被点按钮 detach 后,
    // 旧 e.target.closest(".a-pop") 会返回 null 误判外部点击、误关整层(B21 真机 3 次复现:
    // 改键表单入口不可达)。判定细节见 popover-hit.ts。
    if (pathHitsPopover(e.composedPath())) return
    close()
  }
  document.addEventListener("click", onDoc)
  onCleanup(() => document.removeEventListener("click", onDoc))
  return { isOpen, toggle, close }
}

const stop = (e: Event) => e.stopPropagation()

/** 弹层离输入框 / 托盘的统一间距,以及离窗口边缘的留白(BR-04)。 */
const POPOVER_GAP = 6
const POPOVER_EDGE = 8

/** 菜单里可用方向键走到的项(#1476)。二级页(添加供应商)打开时只在二级页内走。 */
const MENU_ITEM_SELECTOR =
  "button.a-pop-item:not(:disabled), [role^='menuitem']:not([aria-disabled='true']), button.a-mpa-preset:not(:disabled)"

/** ↑↓ / Home / End 在 `scope` 内的菜单项间环形移动焦点;返回是否处理了该键。 */
export function moveMenuFocus(scope: HTMLElement, event: KeyboardEvent): boolean {
  if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return false
  if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return false
  const target = event.target as Element | null
  // 文本输入里的方向键属于光标(搜索框除外:从搜索框 ↓ 进入列表)。
  if (target?.closest("textarea, select, [contenteditable='true'], input:not([type='search'])")) return false
  const inSub = scope.classList.contains("a-mpa")
  const items = [...scope.querySelectorAll<HTMLElement>(MENU_ITEM_SELECTOR)].filter(
    (el) => inSub || !el.closest(".a-mpa"),
  )
  if (items.length === 0) return false
  const index = items.indexOf(document.activeElement as HTMLElement)
  const next =
    event.key === "Home"
      ? 0
      : event.key === "End"
        ? items.length - 1
        : index < 0
          ? event.key === "ArrowDown"
            ? 0
            : items.length - 1
          : (index + (event.key === "ArrowDown" ? 1 : items.length - 1)) % items.length
  event.preventDefault()
  items[next]!.focus()
  return true
}

/* 逃出 overflow 裁剪的弹层(Portal 到 body、fixed 定位)。
 * 界面优化 BR-04 的统一锚点:锚在输入框里时,首页朝下开、下沿之下 6px 起(从托盘下沿);对话页朝上开、
 * 下缘离输入框上沿 6px;高度封顶在窗口内可用的空间里、内部滚动 —— 弹层永远完整落在窗口内,不被裁切。
 * 模型 / 推理强度弹层的右缘对齐发送键。不在输入框里(测试挂点)= 原样:朝上、离按钮 8px。
 * #1476 一套键盘 / 关闭规则:↑↓ 移动、回车选(原生 button)、Esc 关并把焦点还给触发按钮 ——
 * **无论焦点在哪**(焦点在弹层外时由 window 捕获阶段的监听兜住);点别处关(useChip);
 * 同时只开一个(overlay-stack);窗口尺寸变化时跟着重新定位。 */
export function ChipPopover(props: {
  anchor: HTMLElement | undefined
  align?: "left" | "right"
  minWidth?: number
  role?: "menu"
  onEscape?: () => void
  children: JSX.Element
}) {
  const a = props.anchor
  if (!a) return null
  const [layout, setLayout] = createSignal(0)
  const minW = props.minWidth ?? 200
  let popover: HTMLDivElement | undefined
  const style = (): JSX.CSSProperties => {
    layout()
    const r = a.getBoundingClientRect()
    const vw = window.innerWidth
    const vh = window.innerHeight
    const wrap = a.closest<HTMLElement>("[data-codepuppy-composer-wrap]")
    const wr = wrap?.getBoundingClientRect()
    const min = Math.min(minW, Math.round(vw - 24))
    const next: JSX.CSSProperties = {
      position: "fixed",
      "z-index": "var(--a-z-dropdown)",
      // 「接入其它服务」对话框开着时弹层先收起(只是看不见,对话框关掉后弹层随之关闭)。
      visibility: customServiceOpen() ? "hidden" : undefined,
      // §4.9:输入框里弹出的菜单与选择器不宽于窗口减 24px,窄窗口也不越界;最小宽度同样让给窗口。
      "min-width": `${min}px`,
      "max-width": `${Math.round(vw - 24)}px`,
    }
    let room: number
    if (wr && wrap?.dataset.codepuppyComposerWrap === "home") {
      const top = Math.round(wr.bottom + POPOVER_GAP)
      next.top = `${top}px`
      room = vh - top - POPOVER_EDGE
    } else {
      const bottom = Math.round(vh - (wr ? wr.top : r.top) + (wr ? POPOVER_GAP : 8))
      next.bottom = `${bottom}px`
      room = vh - bottom - POPOVER_EDGE
    }
    next["max-height"] = `${Math.max(120, Math.floor(room))}px`
    next["--a-pop-max-h"] = `${Math.max(120, Math.floor(room))}px`
    if (props.align === "right") {
      const send = wrap?.querySelector<HTMLElement>(".a-comp-send")?.getBoundingClientRect()
      // 左缘也留 12px:右对齐时按弹层实际宽度把它往右推回窗口里。
      const width = Math.max(min, popover?.offsetWidth ?? 0)
      next.right = `${Math.round(Math.max(12, Math.min(vw - (send ? send.right : r.right), vw - 12 - width)))}px`
    } else next.left = `${Math.round(Math.max(12, Math.min(r.left, vw - min - 12)))}px`
    return next
  }
  const escape = () => {
    props.onEscape?.()
    if (a.isConnected) a.focus()
  }
  const onResize = () => setLayout((n) => n + 1)
  // 焦点不在弹层里(例如还在输入框)时的 Esc:捕获阶段先于其它 Esc 处理器,只关菜单、不连带别的动作。
  const onWindowKey = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.defaultPrevented) return
    if (popover?.contains(event.target as Node)) return
    // 弹层里发起的对话框(「接入其它服务」)自己处理 Esc:只关对话框,菜单留着。
    if ((event.target as Element | null)?.closest?.(".a-dialog-root")) return
    event.preventDefault()
    event.stopPropagation()
    escape()
  }
  window.addEventListener("resize", onResize)
  window.addEventListener("keydown", onWindowKey, true)
  onMount(() => {
    onResize() // 挂上后量到实际宽度再定一次位
    queueMicrotask(() =>
      (
        popover?.querySelector<HTMLElement>(
          "button:not(:disabled), [href], input:not(:disabled), [tabindex]:not([tabindex='-1'])",
        ) ?? popover
      )?.focus(),
    )
  })
  onCleanup(() => {
    window.removeEventListener("resize", onResize)
    window.removeEventListener("keydown", onWindowKey, true)
    const el = document.activeElement
    if (!popover || popover.contains(el) || el === document.body || el === null)
      queueMicrotask(() => a.isConnected && a.focus())
  })
  return (
    <Portal>
      <div
        ref={popover}
        class="a-ui a-pop a-pop-fixed"
        role={props.role}
        tabindex="-1"
        style={style()}
        onClick={stop}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault()
            event.stopPropagation()
            escape()
            return
          }
          const active = document.activeElement
          const sub = active instanceof Element ? active.closest<HTMLElement>(".a-mpa") : null
          moveMenuFocus(sub ?? popover!, event)
        }}
      >
        {props.children}
      </div>
    </Portal>
  )
}

/* ── icons ─────────────────────────────────────────────────────────────────── */
const ico = "0 0 24 24"
const Plus = () => (
  <svg class="a-ic" viewBox={ico}>
    <path d="M12 5v14M5 12h14" />
  </svg>
)
const Chevron = () => (
  <svg class="a-ic a-chev" viewBox={ico}>
    <path d="M6 9l6 6 6-6" />
  </svg>
)
/* 「全部批准」的盾(活稿 §07 第一项:光盾,无勾无眼)。 */
const ShieldOpen = () => (
  <svg class="a-ic a-ic-sm" viewBox={ico}>
    <path d="M12 2l8 4v6c0 5-3.5 8-8 10-4.5-2-8-5-8-10V6z" />
  </svg>
)
const ShieldAsk = () => (
  <svg class="a-ic a-ic-sm" viewBox={ico}>
    <path d="M12 2l8 4v6c0 5-3.5 8-8 10-4.5-2-8-5-8-10V6z" />
    <path d="M9 12l2 2 4-4" />
  </svg>
)
const ShieldEye = () => (
  <svg class="a-ic a-ic-sm" viewBox={ico}>
    <path d="M12 3l8 4v5c0 5-3.5 8-8 9-4.5-1-8-4-8-9V7z" />
    <circle cx="12" cy="11" r="2.4" />
  </svg>
)
const Bolt = () => (
  <svg class="a-ic a-ic-sm" viewBox={ico}>
    <path d="M13 2L4.5 12.5h6L11 22l8.5-10.5h-6z" />
  </svg>
)
const ArrowUp = () => (
  <svg class="a-ic" viewBox={ico}>
    <path d="M12 19V5M5 12l7-7 7 7" />
  </svg>
)
const StopSquare = () => (
  <svg class="a-ic" viewBox={ico} style={{ fill: "currentColor", stroke: "none" }}>
    <rect x="7" y="7" width="10" height="10" rx="2" />
  </svg>
)
const FileGlyph = () => (
  <svg class="a-ic a-ic-sm" viewBox={ico}>
    <path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5Z" />
    <path d="M14 3.5v5h5" />
  </svg>
)
const PlugGlyph = () => (
  <svg class="a-ic a-ic-sm" viewBox={ico}>
    <path d="M9 3.5V8M15 3.5V8M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0ZM12 17v3.5" />
  </svg>
)
const FolderGlyph = () => (
  <svg class="a-ic a-ic-sm" viewBox={ico}>
    <path d="M3.5 7.5a2 2 0 0 1 2-2h3.8l2 2h7.2a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2Z" />
  </svg>
)
const TermGlyph = () => (
  <svg class="a-ic" viewBox={ico}>
    <path d="M4 17l6-5-6-5M12 19h8" />
  </svg>
)

/* ── + 按钮:打开统一装配弹窗(REQ-073)—— 与 @ 同一弹窗,内容/键盘/分节见
 * composer-autocomplete(添加/AGENT/文件/扩展);旧 AddButton 的四条「扩展」占位行
 * (文档/PDF/表格/连接器全是同一个 setExtHubOpen 动作)随之收敛为弹窗单行「扩展市场…」。 */
function AddButton(props: { onOpen: () => void; expanded: boolean }) {
  return (
    <Tooltip label={t("codepuppy.composer.assemble")}>
      <button
        class="a-chip a-chip-icon"
        aria-label={t("codepuppy.composer.assemble")}
        aria-haspopup="listbox"
        aria-expanded={props.expanded}
        onClick={(e) => (stop(e), props.onOpen())}
      >
        <Plus />
      </button>
    </Tooltip>
  )
}

/* ── 输入框下的托盘(界面优化 BR-04 / I-06):项目 · 文件 · 插件,贴着输入框下沿,首页与对话页都有。
 * 项目:首页 / 新对话页由宿主传入选择器(`workspaceChip`,与此前输入框下那枚胶囊同一个组件、同一组条目);
 * 对话页项目固定,只显示名称。文件 = 原「+」菜单里的文件一节(git 变更文件 + `@` 搜索);
 * 插件 = 原「+」菜单里的「扩展市场」入口(setExtHubOpen)。同一动作,只是换了位置。 */
/** 托盘的外壳。`solo` = 输入框还没挂起来(新对话页目录准备中)时单独留着的托盘,只放项目选择器。 */
export function ComposerTrayShell(props: { solo?: boolean; children: JSX.Element }) {
  return (
    <div class="a-comp-tray" data-codepuppy-composer-tray data-solo={props.solo ? "" : undefined}>
      {props.children}
    </div>
  )
}

function ComposerTray(props: {
  project: JSX.Element
  filesOpen: boolean
  onFiles: () => void
  onPlugins: () => void
}) {
  return (
    <ComposerTrayShell>
      {props.project}
      <button
        type="button"
        class="a-tray-btn"
        data-tray="files"
        aria-haspopup="listbox"
        aria-expanded={props.filesOpen}
        onClick={() => props.onFiles()}
      >
        <FileGlyph />
        {t("codepuppy.composer.trayFiles")}
      </button>
      <button type="button" class="a-tray-btn" data-tray="plugins" onClick={() => props.onPlugins()}>
        <PlugGlyph />
        {t("codepuppy.composer.trayPlugins")}
      </button>
    </ComposerTrayShell>
  )
}

/* ── 权限 chip(`#1413`):三档,每档发出的请求逐字节不同 ──
 * allow「全部批准」= 不压 agent(引擎默认 build,edit/bash 全放行 —— 这就是此前「请求审批」档的真实行为);
 * ask「请求审批」= 提交时强制 codepuppy-ask(edit/bash 真的弹审批);readonly「只读」= 强制 codepuppy-readonly(deny)。
 * 映射表是 composer-state 的 PERM_AGENT;这里的标签 / 副标题 / 图标同样按 PermMode 穷举 —— 少一档 typecheck 红,
 * 不会有哪一档静默借用别人的标签或图标。
 * REQ-126 AC7(#658)退休过的「全自动」档是反例:提交层只对 readonly 分支,它与「询问」产出完全相同的请求,
 * 界面上一个点了不算数的开关。这次的判据(shell-commands.test.ts)逐档真点、断言提交层的 agent 三个互不相同。 */
type DictKey = Parameters<typeof t>[0]
const PERM_TEXT: Record<PermMode, { label: DictKey; hint: DictKey }> = {
  allow: { label: "codepuppy.composer.permAllow", hint: "codepuppy.composer.permAllowHint" },
  ask: { label: "codepuppy.composer.permAsk", hint: "codepuppy.composer.permAskHint" },
  readonly: { label: "codepuppy.composer.permReadonly", hint: "codepuppy.composer.permReadonlyHint" },
  unsandboxed: { label: "codepuppy.composer.permUnsandboxed", hint: "codepuppy.composer.permUnsandboxedHint" },
}
/* 「全部批准」(#2000 owner:不要吓人、不要吸睛):与其它档同样的线性小图标(双勾),不用警告三角。 */
const ApproveAll = () => <svg class="a-ic a-ic-sm" viewBox={ico} aria-hidden="true" data-perm-icon="approve-all"><path d="M18 6 7 17l-5-5"/><path d="m22 10-7.5 7.5L13 16"/></svg>
const PERM_ICON: Record<PermMode, () => JSX.Element> = { allow: ShieldOpen, ask: ShieldAsk, readonly: ShieldEye, unsandboxed: ApproveAll }
const permLabel = (mode: PermMode) => t(PERM_TEXT[mode].label)

type CommandApi = ReturnType<typeof useCommand>

/** 菜单里一档的名字:macOS 的「自动」写明项目内沙盒(芯片菜单与「更多」同一句)。 */
const permMenuLabel = (mode: PermMode, mac: boolean) => (mode === "allow" && mac ? t("codepuppy.composer.permAutoSandbox") : permLabel(mode))

/** 运行权限的唯一选择入口(DESIGN-v033-shell-layout-a11y §4.9,#1928 R1 G6):芯片与「更多」都走 `pick`,
 *  没有第二份状态。选无沙盒先弹同一个确认(`PermConfirmDialog`,输入框里只挂一个);确认关闭后焦点回到
 *  发起这次选择的那个触发按钮 —— 用户点得到的那个就是当前看得见的那个。 */
export type PermPicker = {
  mac: () => boolean
  pick: (mode: PermMode, trigger: () => HTMLElement | undefined) => void
  confirming: () => boolean
  returnFocus: () => HTMLElement | undefined
  cancel: () => void
  enable: () => void
}

export function createPermPicker(platform?: ReturnType<typeof desktopOS>): PermPicker {
  const [confirming, setConfirming] = createSignal(false)
  let returnTo: () => HTMLElement | undefined = () => undefined
  return {
    mac: () => (platform ?? desktopOS()) === "macos",
    confirming,
    // 确认框开着时窗口跨过断点,原来那个按钮被收起:回到同一输入框里现在看得见的那个(芯片或「更多」)。
    returnFocus: () => {
      const original = returnTo()
      if (!original || original.getClientRects().length > 0) return original
      const visible = [...(original.closest(".a-comp")?.querySelectorAll<HTMLElement>(".a-chip-perm, [data-kind='more'] button") ?? [])]
      return visible.find((button) => button.getClientRects().length > 0) ?? original
    },
    pick(mode, trigger) {
      if (mode === "unsandboxed" && composerPerm() !== "unsandboxed") {
        returnTo = trigger
        // 弹层已收起、刚才的选项不在了:先把焦点放回触发按钮,确认框才把它记成关闭后回去的地方(否则记成页面本身)。
        trigger()?.focus()
        setConfirming(true)
        return
      }
      setComposerPerm(mode)
      trigger()?.focus()
    },
    cancel: () => setConfirming(false),
    enable: () => {
      setComposerPerm("unsandboxed")
      setConfirming(false)
    },
  }
}

export function PermConfirmDialog(props: { picker: PermPicker }) {
  return (
    <Dialog open={props.picker.confirming()} onClose={props.picker.cancel} title={t("codepuppy.composer.permUnsandboxedConfirm")}
      description={t(props.picker.mac() ? "codepuppy.composer.permUnsandboxedBody" : "codepuppy.composer.permUnsandboxedBodyOther")}
      restoreFocus={props.picker.returnFocus}
      footer={<><button class="a-btn" type="button" autofocus onClick={props.picker.cancel}>{t("codepuppy.composer.permCancel")}</button><button class="a-btn" data-variant="primary" type="button" onClick={props.picker.enable}>{t("codepuppy.composer.permUnsandboxedEnable")}</button></>}
    />
  )
}

export function PermChip(props: { picker: PermPicker }) {
  const mac = () => props.picker.mac()
  const { isOpen, toggle, close } = useChip()
  let btn: HTMLButtonElement | undefined
  const pick = (mode: PermMode) => {
    close()
    props.picker.pick(mode, () => btn)
  }
  return (
    <div class="a-pop-wrap" data-kind="perm">
      <button
        ref={btn}
        class="a-chip a-chip-perm"
        data-mode={composerPerm()}
        aria-haspopup="menu"
        aria-expanded={isOpen()}
        onClick={(e) => (stop(e), toggle())}
      >
        {PERM_ICON[composerPerm()]()}
        {permLabel(composerPerm())}
        <Chevron />
      </button>
      <Show when={isOpen()}>
        <ChipPopover anchor={btn} align="left" minWidth={300} role="menu" onEscape={close}>
          <div class="a-pop-label" role="presentation">{t("codepuppy.composer.permissions")}</div>
          <For each={PERM_MODES}>
            {(mode) => (
              <button
                class="a-pop-item"
                classList={{ "is-on": composerPerm() === mode }}
                role="menuitemradio"
                aria-checked={composerPerm() === mode}
                data-perm={mode}
                onClick={() => pick(mode)}
              >
                {PERM_ICON[mode]()} {permMenuLabel(mode, mac())} <span class="a-pop-desc">{mode === "allow" && !mac() ? t("codepuppy.composer.permAutoOtherHint") : t(PERM_TEXT[mode].hint)}</span>
              </button>
            )}
          </For>
          <Show when={!mac()}><div class="a-pop-note" data-perm-platform="">{t("codepuppy.composer.permNoSandbox")}</div></Show>
        </ChipPopover>
      </Show>
    </div>
  )
}

/* ── 计划模式 chip(REQ-073,取代 AgentChip)—— composerAgent 即模式载体:null = 引擎默认
 * (build,不出控件);"plan"/第三方主档 = chip 呈现,点击关闭;开关入口在统一装配弹窗,
 * Shift+Tab 快捷切换;权限档压 agent 时(readonly / ask,`#1413`:permLocksAgent)模式不生效
 * (buildPromptRequest 强制该档的 agent),chip 如实置灰并在 title 里点名是哪一档压的。 */
/** 权限档压住档位时的原因(计划芯片的悬停提示与「更多」的计划组同一句)。 */
const planLockedReason = () => t("codepuppy.composer.planLocked", { tier: permLabel(composerPerm()) })

function PlanChip() {
  const label = () => (composerAgent() === "plan" ? t("codepuppy.composer.plan") : composerAgent())
  const locked = () => permLocksAgent(composerPerm())
  // #1543(owner 2026-10-26 取代 #1476):底栏不写原因正文 —— 被权限档压住时芯片置灰,
  // 原因进悬停提示(Tooltip 同时经 aria-describedby 交给读屏)。
  const tip = () => (locked() ? `${planLockedReason()} · ${t("codepuppy.composer.planEnabled")}` : t("codepuppy.composer.planEnabled"))
  return (
    <Show when={composerAgent()}>
      <Tooltip label={tip()}>
        <button
          class="a-chip a-chip-plan"
          data-disabled={locked() ? "" : undefined}
          onClick={(e) => (stop(e), setComposerAgent(null))}
        >
          <span class="a-chip-x" aria-hidden="true">
            ⊗
          </span>
          {label()}
        </button>
      </Tooltip>
    </Show>
  )
}

/* ── 模型 chip:打开 canonical alpha picker，选择经 typed model contract 提交。──────────── */
function ModelChip(props: {
  contract: ReturnType<typeof createModelContract>
  directory: () => string | undefined
  onSelect: (model: NonNullable<ReturnType<typeof composerModel>>) => Promise<void>
  onRetryCurrent: () => void
  modelChainReady: () => boolean
  onNeedWorkspace?: () => void
  hasWorkspace: () => boolean
  /** alpha-code#1558:当前所选模型的品牌;缺省 = 中性图形(未选 / 自定义节点 / 目录未到)。 */
  brand: () => string | undefined
  /** 把「打开模型选择」交给输入框:会话页的「换模型」(`#1588` AC3)与窗口级通道(首次引导,#1947)都经它。 */
  registerOpen: (open: () => void) => () => void
}) {
  const { isOpen, toggle, close } = useChip()
  let btn: HTMLButtonElement | undefined
  /** 打开模型选择的唯一入口:按钮点击与登记出去的回调都走它(#1947)。零工作区不留死点(REQ-054①):
   *  先引导选工作区,与发送按钮同一分支。 */
  const openModelPicker = () => {
    if (!props.hasWorkspace()) return props.onNeedWorkspace?.()
    if (!isOpen()) toggle()
  }
  // 登记出去的那份推到下一个宏任务:触发它的那次点击还要冒泡到 document,useChip 的外部点击监听会把同一拍打开的浮层关掉。
  // 在组件体里同步登记:输入框随后才向窗口级通道登记,通道里先到的「打开模型选择」交付时这里已经接得住(#1947)。
  onCleanup(props.registerOpen(() => setTimeout(openModelPicker, 0)))
  const label = () => {
    const projection = composerModelProjection()
    if (projection.status === "loading") return t("codepuppy.composer.modelReading")
    if (projection.status === "error") return t("codepuppy.composer.modelFailed")
    return composerModel()?.name ?? t("codepuppy.model.choose")
  }
  return (
    <div class="a-pop-wrap" data-kind="model">
      <Tooltip label={`${t("codepuppy.model.choose")} · ${label()}`}>
        <button
          ref={btn}
          class="a-chip a-chip-model"
          aria-haspopup="dialog"
          aria-expanded={isOpen()}
          onClick={(e) => {
            stop(e)
            if (isOpen()) close()
            else openModelPicker()
          }}
        >
          {/* 图标跟着标签走:读取中 / 读取失败时标签不是模型名,图标也不是品牌。 */}
          <BrandIcon brand={composerModelProjection().status === "ready" ? props.brand() : undefined} size="sm" />
          <span class="a-chip-label">{label()}</span>
          <Chevron />
        </button>
      </Tooltip>
      <Show when={isOpen()}>
        <ChipPopover anchor={btn} align="right" minWidth={360} onEscape={close}>
          <ModelPickPop
            contract={props.contract}
            directory={props.directory}
            selected={composerModel}
            onSelect={props.onSelect}
            onPicked={close}
            onRetryCurrent={props.onRetryCurrent}
            modelChainReady={props.modelChainReady}
          />
        </ChipPopover>
      </Show>
    </div>
  )
}

/** 推理档的派生状态(芯片与「更多」同一份):档位、能不能调、为什么不能调、选一档。 */
function createEffortState(props: {
  onSelect: (model: NonNullable<ReturnType<typeof composerModel>>) => Promise<void>
  modelChainReady: () => boolean
}) {
  const variants = () => composerModel()?.variants ?? []
  const supported = () => variants().length > 0
  return {
    variants,
    supported,
    blocked: () => composerModelProjection().status !== "ready" || !props.modelChainReady(),
    /** 「为什么不能用」;能用时为 undefined。#1543:芯片原因进悬停提示,「更多」里写在每一项上。 */
    reason: () => {
      if (composerModelProjection().status === "loading") return t("codepuppy.composer.effortModelLoading")
      if (composerModelProjection().status === "error") return t("codepuppy.composer.effortModelFailed")
      if (!props.modelChainReady()) return t("codepuppy.composer.effortChainPending")
      if (!composerModel()) return t("codepuppy.composer.effortNeedsModel")
      return supported() ? undefined : t("codepuppy.composer.effortUnsupported")
    },
    select: (variant: string | null) => {
      const model = composerModel()
      return model ? props.onSelect(withModelVariant(model, variant)) : Promise.resolve()
    },
  }
}

/* ── effort chip:档位定义取目录 variants；session 当前值是服务端 Model.Ref 的 UI 投影。
 *    全链 ready 后才允许调档；无模型时弹层内嵌模型选择器就地选，有模型无档位时如实说明原因。── */
function EffortChip(props: {
  contract: ReturnType<typeof createModelContract>
  directory: () => string | undefined
  onSelect: (model: NonNullable<ReturnType<typeof composerModel>>) => Promise<void>
  onRetryCurrent: () => void
  modelChainReady: () => boolean
}) {
  const { isOpen, toggle, close } = useChip()
  let btn: HTMLButtonElement | undefined
  const { variants, supported, blocked, reason, select } = createEffortState(props)
  const current = () => composerEffortSel() ?? t("codepuppy.composer.default")
  const selectVariant = (variant: string | null) => void select(variant).then(close).catch(() => {})
  return (
    <div class="a-pop-wrap" data-kind="effort">
      <Tooltip label={reason() ?? t("codepuppy.composer.effortTitle")}>
        <button
          ref={btn}
          class="a-chip"
          data-muted={supported() ? undefined : ""}
          disabled={blocked()}
          aria-haspopup="dialog"
          aria-expanded={isOpen()}
          onClick={(e) => (stop(e), toggle())}
        >
          <Bolt />
          <span class="a-comp-eff">{supported() ? current() : "—"}</span>
          <Chevron />
        </button>
      </Tooltip>
      <Show when={isOpen()}>
        <ChipPopover
          anchor={btn}
          align="right"
          minWidth={supported() ? 170 : composerModel() ? 260 : 360}
          onEscape={close}
        >
          <Switch>
            <Match when={supported()}>
              <div class="a-pop-label">{t("codepuppy.composer.effortModel", { model: composerModel()?.name ?? "" })}</div>
              <button
                class="a-pop-item"
                classList={{ "is-on": composerEffortSel() === null }}
                aria-current={composerEffortSel() === null ? "true" : undefined}
                disabled={!props.modelChainReady()}
                onClick={() => selectVariant(null)}
              >
                {t("codepuppy.composer.default")} <span class="a-pop-desc">{t("codepuppy.composer.engineDefault")}</span>
              </button>
              <For each={variants()}>
                {(v) => (
                  <button
                    class="a-pop-item"
                    classList={{ "is-on": composerEffortSel() === v }}
                    aria-current={composerEffortSel() === v ? "true" : undefined}
                    disabled={!props.modelChainReady()}
                    onClick={() => selectVariant(v)}
                  >
                    {v}
                  </button>
                )}
              </For>
            </Match>
            <Match when={!composerModel()}>
              <div class="a-pop-label">{t("codepuppy.composer.effortChooseModel")}</div>
              <div class="a-pop-note">{t("codepuppy.composer.effortChooseHint")}</div>
              <ModelPickPop
                contract={props.contract}
                directory={props.directory}
                selected={composerModel}
                onSelect={props.onSelect}
                onPicked={() => {}}
                onRetryCurrent={props.onRetryCurrent}
                modelChainReady={props.modelChainReady}
              />
            </Match>
            <Match when={true}>
              <div class="a-pop-label">{t("codepuppy.composer.effort")}</div>
              <div class="a-pop-note">
                {t("codepuppy.composer.effortUnavailableHint", { model: composerModel()?.name ?? "" })}
              </div>
            </Match>
          </Switch>
        </ChipPopover>
      </Show>
    </div>
  )
}

/* ── 「更多」(DESIGN-v033-shell-layout-a11y §4.9,#1928):输入框窄于断点时权限、计划、推理档收进这里 ──
 * 三组各一个标题,当前值带勾;每一项调的就是对应芯片的处理(权限走 `PermPicker.pick`,含无沙盒确认;计划带权限档压住时的
 * 原因与自定义助手的名字;推理带芯片同一句不可用原因)。谁显示由 codepuppy-composer.css 的容器查询决定,不另设状态。 */
function MoreChip(props: {
  picker: PermPicker
  onSelect: (model: NonNullable<ReturnType<typeof composerModel>>) => Promise<void>
  modelChainReady: () => boolean
}) {
  let wrap: HTMLSpanElement | undefined
  const trigger = () => wrap?.querySelector<HTMLElement>("button") ?? undefined
  const effort = createEffortState(props)
  const mark = (on: boolean): IconName => (on ? "circle-check" : "circle")
  const planValue = (agent: string | null) => (agent === null ? t("codepuppy.composer.planOff") : agent === "plan" ? t("codepuppy.composer.plan") : agent)
  const label = () =>
    t("codepuppy.composer.moreLabel", {
      perm: permLabel(composerPerm()),
      plan: planValue(composerAgent()),
      effort: effort.supported() ? (composerEffortSel() ?? t("codepuppy.composer.default")) : "—",
    })
  // 选中调的函数每项只建一次:菜单开着时条目重算,没变的项沿用原节点,键盘焦点留在原处(design-system/menu.tsx)。
  const handlers = new Map<string, () => void>()
  const handler = (key: string, run: () => void) => handlers.get(key) ?? (handlers.set(key, run), run)
  const entries = (): MenuEntry[] => {
    const agent = composerAgent()
    const locked = permLocksAgent(composerPerm()) ? { message: planLockedReason() } : undefined
    const why = effort.reason()
    return [
      { kind: "label", label: t("codepuppy.composer.permissions") },
      ...PERM_MODES.map(
        (mode): MenuEntry => ({
          label: permMenuLabel(mode, props.picker.mac()),
          icon: mark(composerPerm() === mode),
          onSelect: handler(`perm:${mode}`, () => props.picker.pick(mode, trigger)),
        }),
      ),
      { kind: "separator" },
      { kind: "label", label: t("codepuppy.composer.planMode") },
      { label: t("codepuppy.composer.planOff"), icon: mark(agent === null), onSelect: handler("plan:off", () => setComposerAgent(null)) },
      { label: t("codepuppy.composer.plan"), icon: mark(agent === "plan"), disabledReason: locked, onSelect: handler("plan:plan", () => setComposerAgent("plan")) },
      ...(agent !== null && agent !== "plan"
        ? [{ label: agent, icon: mark(true), disabledReason: locked, onSelect: handler(`plan:${agent}`, () => setComposerAgent(agent)) } satisfies MenuEntry]
        : []),
      { kind: "separator" },
      { kind: "label", label: t("codepuppy.composer.effort") },
      ...[null, ...effort.variants()].map(
        (variant): MenuEntry => ({
          label: variant ?? t("codepuppy.composer.default"),
          icon: mark(composerEffortSel() === variant),
          disabledReason: why ? { message: why } : undefined,
          onSelect: handler(`effort:${variant ?? ""}`, () => void effort.select(variant).catch(() => {})),
        }),
      ),
    ]
  }
  return (
    <span class="a-pop-wrap" data-kind="more" ref={wrap}>
      <DropdownMenu
        label={label()}
        triggerClass="a-chip a-chip-more"
        contentClass="a-comp-more-menu"
        placement="bottom-start"
        // 非模态,与被它替下的三个芯片弹层一致。模态菜单收起后隔一帧才撤掉它给页面加的读屏隐藏;无沙盒确认框
        // 若在这一帧里打开,会把这份隐藏记成「原状」、关闭时写回,整页从此对读屏不可见(真浏览器实测)。
        modal={false}
        entries={entries()}
        trigger={
          <>
            <Icon name="more" size={14} />
            {t("codepuppy.composer.more")}
          </>
        }
      />
    </span>
  )
}

/* ── CodePuppyComposer 主体 ─────────────────────────────────────────────────────── */

/** 斜杠命令发送成功时的来源捕获(REQ-125 C7,供时间线 chip;上游 send 后不保留)。 */
export type ComposerSlashCapture = {
  sessionID: string
  directory: string
  command: string
  arguments: string
  /** 引擎返回的 assistant message id(session.command response.info.id)。 */
  assistantMessageID?: string
  /** 引擎 `/command` 注册方声明的来源(E3/E4 chip 分型);缺席 = chip 回通用形,不猜。 */
  source?: SlashCommandSource
}

/**
 * session 模式的 typed 数据面(REQ-125 C7)。由 seam 会话页的 SessionComposerDock 注入;
 * 全部取自 typed 通道(session_status / messages+model catalog / PermissionV2 feed),
 * 缺席(home/newSession 或测试)时组件按「无会话数据」诚实降级:无停止键、无 ring。
 */
export type ComposerSessionDockApi = {
  /** 当前 sync 消息快照;首次读取是否完成由 messagesReady 给出。 */
  messages?: () => readonly { role: string; agent?: string; id?: string; parentID?: string; time?: { created?: number; completed?: number } }[] | undefined
  messagesReady?: () => boolean
  /** live 运行态(session_status typed 通道;不再轮询)。 */
  running: () => boolean
  /** 当前会话是否有挂起审批(驱动占位文案与权限 chip 琥珀态)。 */
  approvalPending: () => boolean
  /** 斜杠命令发送成功后的捕获回调。 */
  onSlashCommand?: (capture: ComposerSlashCapture) => void
  /** `#1318` AC3:登记「聚焦我的输入框」,返回注销函数。挂载登记、卸载注销;缺席 = 不登记。 */
  registerFocus?: (focus: () => void) => () => void
  /** `#1588` AC3:登记「打开模型选择器」,返回注销函数;缺席 = 不登记(回合错误卡不出「换模型」)。 */
  registerModelPicker?: (open: () => void) => () => void
  /** `#1994` design §4.6:登记「读 / 写我的草稿」(排队消息退回编辑时与最新草稿合并),返回注销函数;缺席 = 不登记。 */
  registerDraft?: (port: { read: () => string; write: (text: string, attachments?: readonly ComposerAttachment[]) => void }) => () => void
  /** `#1958`:点评论标签 —— 选中审查页签并跳到那一行(过期评论只到文件卡);缺席 = 标签只可移除。 */
  selectReviewComment?: (comment: ReviewLineComment, outdated: boolean) => void
}

/** #894:home 首发建成会话那一刻的落点快照 —— 会话就是 `startChat` 在 `serverKey` 这个 server
 *  的 `directory` 下建的。宿主拿它拼导航目标,**不得**在 `onSubmitted` 里回头读 accessor:
 *  那一行跑在 `await startChat(...)` 之后,读到的是「完成时」的值(用户可能已经切了 server /
 *  换了工作区),而会话早就落在提交那一刻的那个 server 上了。
 *
 *  `serverKey` 仍可能是 `undefined`(身份未解析)—— 与 `CodePuppyComposerProps.serverKey` 同一口径:
 *  身份不成立时宁可什么都不做,也不要拿一个猜出来的 server 当落点。 */
export type ComposerSubmission = { serverKey: string | undefined; directory: string }

/** #2000 F6:换草稿口 —— 交出输入框眼下这份草稿、装上 `next`(缺席 = 空草稿),输入框本身不重挂。
 *  交出 undefined = 眼下这份正是在途、没改过的那次提交(与卸载时同一判据:不暂存,免得回来时已发的文字又复活)。 */
export type ComposerDraftSwap = (next: ComposerDraftSnapshot | undefined) => ComposerDraftSnapshot | undefined

export type CodePuppyComposerProps = {
  mode: "home" | "session"
  projects: CodePuppyProjectsApi
  /** 提交目标目录(home = 所选工作区;session = 会话目录)。 */
  directory: () => string | undefined
  /** session 模式必传:目标会话。 */
  sessionID?: () => string | undefined
  /** 新对话草稿的稳定身份;目标目录变化或重挂时保留显式权限选择。 */
  draftId?: string
  /** #891:目标会话所属的 server 身份(`ServerConnection.key`)。与 `directory` / `sessionID` 合成
   *  仓内 canonical 的会话身份三元组 —— composer 的档位/只读档作用域就以它的 `identityKey` 为键
   *  (与草稿暂存、artifacts、review 同一把钥匙)。宿主各自给权威源:会话页给 live 身份的
   *  `serverKey`;首页与新对话页给**那份 projects store 连着的 server**(会话是 `startChat` 在
   *  它上面建的),不是"当前 active server"。三段缺任何一段 = 身份不成立,作用域退到 `null`
   *  (一律默认档,不登记)—— 宁可不记,也不记到一把与会话页对不上的钥匙下面。
   *
   *  这里的类型仍是可选的,只为**测试**能直挂 `CodePuppyComposerRuntime`;生产宿主一律必传,见
   *  下面 `CodePuppyComposer` 的签名。 */
  serverKey?: () => string | undefined
  /** session 模式:seam dock 注入的 typed 数据面。 */
  sessionDock?: ComposerSessionDockApi
  /** home:零工作区时的引导(打开工作区选择器)。 */
  onNeedWorkspace?: () => void
  /** home:创建+首发成功后的跳转。第二参 = **提交那一刻**的落点快照(见 `ComposerSubmission`)。 */
  onSubmitted?: (sessionID: string, submitted: ComposerSubmission) => void
  /** `#2018` home:首发即上屏 —— 按下发送那一刻交出刚发出的那条(宿主页让问候语让位、显示它与「思考中」);
   *  没走到 `onSubmitted` 就结束(被拦、被打断、没受理)时交回 undefined。走到了不撤:跳进会话页由那边接手。 */
  onHomeSending?: (preview: PendingSendPreview | undefined) => void
  /** REQ-086:一次性预填文本(deep link `?prompt=`),仅初始化时注入,不覆盖用户后续输入。 */
  initialText?: string
  /** REQ-126:与 `initialText` 同期一次性注入的 mention / 附件(新对话页切目录重挂后的还原)。 */
  initialMentions?: readonly MentionPart[]
  initialAttachments?: readonly ComposerAttachment[]
  /** #663:上一实例交下来的在途读盘工单。挂载即接手 —— settle 后并入本实例的附件列表,本实例
   *  再卸载时把还没 settle 的继续交出去。这样「读盘中的附件」跟着 draft 走,而不是跟着实例死。 */
  initialPendingReads?: readonly PendingAttachmentRead[]
  /** REQ-125 C558:卸载时回报当前草稿(seam dock per-identity 暂存用);门翻转卸载 composer
   *  时据此捕获正在输入的草稿,门翻回时经 `initialText` 注入,使卸载不等于不可恢复的丢失。 */
  onDraftCapture?: (text: string) => void
  /** REQ-126:卸载时回报**完整**草稿(文本 + mention + 附件)。与 `onDraftCapture` 同一时机、
   *  同一份 sending 判据,只是内容更全 —— 新对话页切目录会重挂整叶,只留文本仍然是丢内容。
   *  #663:`pendingReads` = 卸载这一刻还没读完的附件。宿主必须把它连同快照一起存,并在下次挂载
   *  时经 `initialPendingReads` 交回去 —— 只存 `attachments` 就等于丢掉正在读的那些。 */
  onDraftSnapshot?: (draft: {
    text: string
    mentions: readonly MentionPart[]
    attachments: readonly ComposerAttachment[]
    pendingReads: readonly PendingAttachmentRead[]
  }) => void
  /** REQ-126:附件正在被 FileReader 读取。读取未完成时 composer 里还没有这份附件 —— 宿主据此
   *  **拦住**会导致重挂的操作(切目录)并明确提示,而不是让用户对着一个暂时空着的附件区发愣。
   *  (#663 起内容本身不会因重挂而丢:在途工单随草稿快照移交,见 `initialPendingReads`。) */
  onAttachmentReadPending?: (pending: boolean) => void
  /** #2000 F6:会话页切会话不重挂输入框,宿主经这个口换草稿(见 `ComposerDraftSwap`)。缺席 = 草稿只随挂载 / 卸载进出。 */
  registerDraftSwap?: (swap: ComposerDraftSwap) => void
  /** 界面优化 BR-04:托盘里的项目选择器(首页 / 新对话页的 `CodePuppyWorkspaceChip`)。缺席 = 项目固定
   *  (对话页),托盘里只写项目名,不带箭头。 */
  workspaceChip?: JSX.Element
}

// 附件 id 在**渲染进程内**唯一。#663 起读盘工单可跨实例移交,两个实例各自从 1 开始编号就会撞 id
// (removeAttachment 按 id 过滤,撞了会一次删掉两个)。id 只对内,不进请求。
let attachmentSeq = 0
const nextAttachmentId = () => `att-${++attachmentSeq}`
// I-18:「新对话」草稿的本机留存只在本次启动第一个挂上的首页 / 新对话页输入框里取回一次。
let homeDraftRestored = false

type ReadState<T> = { status: "ready"; data: T } | { status: "error" }
const readState = <T,>(promise: Promise<T>): Promise<ReadState<T>> =>
  promise.then(
    (data) => ({ status: "ready", data }),
    () => ({ status: "error" }),
  )

/* #652:会话档位的权威实时读(readSessionAgent / SESSION_AGENT_READ_TIMEOUT_MS)随 v2
   durable 发送一起退役 —— v1 promptAsync 每条消息自带 agent,不存在「会话档」这个需要
   先读后 CAS 的中间状态。 */

/** #891:生产宿主的 composer 契约 —— `serverKey` **必传**。
 *
 *  为什么单独收紧这一处:漏传不是"少一个可选项",而是**系统替用户把只读关掉** —— 身份不成立
 *  ⇒ 作用域为 `null` ⇒ 只读档回默认的 `ask`,而用户在这个会话里明明开过只读。这种降级既不报错
 *  也没有 UI 痕迹,只有下一次模型动了文件才看得出来。把它做成**编译期**错误,是唯一能让"将来
 *  某个宿主忘了接这条线"当场响的办法(测试文件不进 typecheck,靠测试兜不住新宿主)。
 *
 *  必传管的是「宿主有没有把这条线接上」,**不是**「这一刻算不算得出身份」:accessor 的返回值
 *  仍可以是 `undefined`(身份尚未解析,如 `SessionComposerMount` 的 `props.identity()?.serverKey`),
 *  那时 composer 照旧按"身份不成立"退到默认档、不登记。 */
export type CodePuppyComposerHostProps = CodePuppyComposerProps & { serverKey: () => string | undefined }

export function CodePuppyComposer(props: CodePuppyComposerHostProps) {
  return <CodePuppyComposerRuntime {...props} command={useCommand()} />
}

export type CodePuppyComposerRuntimeProps = CodePuppyComposerProps & {
  command: CommandApi
  /** 生产默认走 createModelContract；组件级 contract 驱动测试从同一接缝注入确定性实现。 */
  modelContract?: ModelContract
}

export function CodePuppyComposerRuntime(props: CodePuppyComposerRuntimeProps) {
  const command = props.command
  const modelContract =
    props.modelContract ??
    // #881:屏障是唯一知道「目录真就绪时刻」的位置,发标通道从这里注入(contract 不 import
    // renderer 的 startup-timeline —— 它读 window.api,静态 import 会把 contract 的组件测试
    // 整文件拖进 server 构建)。
    createModelContract(props.projects.sdk, {
      onCatalogReady: (fact) => {
        if (props.mode !== "home" || homeCatalogReadyMarkCount >= 25) return
        homeCatalogReadyMarkCount++
        markStartupTimeline("renderer.home.catalog_ready", fact)
      },
    })
  // #663:本实例是否已卸载。异步读盘 settle 时据此让位 —— 已卸载的实例不写暂存、不弹 toast。
  let disposed = false
  // #2000 F6:输入框里这份草稿的代号;换草稿就前进。在途的发送落定时据此判断草稿还是不是它的。
  let draftEpoch = 0
  // DESIGN-desktop-execution-feedback §4.3:首发记录由草稿所有者持有(见 first-send-launch)。没有输入框挂着时它代管草稿,
  // 这里取回(取后即删);宿主自己的暂存已经交回内容时以宿主的为准。
  const launchKey = props.mode === "home" ? props.draftId : undefined
  const heldDraft = ((): LaunchContent | undefined => {
    const held = untrack(() => launchRecord(launchKey))?.draft
    if (!held) return undefined
    updateLaunch(launchKey, { draft: undefined })
    return props.initialText || props.initialMentions?.length || props.initialAttachments?.length ? undefined : held
  })()
  const [text, setText] = createSignal(heldDraft?.text ?? props.initialText ?? "")
  const [sending, setSending] = createSignal(false)
  // REQ-160 AC2(`#1353`):本机词表命中、因而没有发给引擎的那一段正文。
  // 已批稿 `docs/design/2026-09-19-req160-send-blocked-notice/design.md` §3:
  // 一改即消失、发送成功即消失、不计时、不自动淡出、不堆叠、发送键保持可用。
  //
  // **存的是被拦下的那段载荷(正文 + 随它审核的评论块)而不是一个布尔位**,因为消失条件要靠推导而不是靠记得去清:
  // ① 输入框一改 → onInput 就地清掉(否则把 A 改成 B 再改回 A,提示会自己冒出来);
  // ② 发送成功 → 也就地清掉;正文被清空、评论被认领清除,载荷本就对不上了(少写一处清理
  //    就会留下一条对着空输入框说「这条消息没有发出去」的提示,那是在骗用户);
  // ③ `#1958`:评论改了、删了 → 要发的评论块变了,载荷对不上 ⇒ 提示消失(只有评论时正文是空串,
  //    只比正文的话提示会一直挂着);斜杠命令不带评论,`comments` 缺席,评论怎么变都不影响它;
  // ④ 原样再发 → 写进去的是同一段载荷,signal 判等不触发重渲染 ⇒ 提示不堆叠、不变化、
  //    `role="alert"` 不重播。
  type BlockedSend = { body: string; comments: string | undefined }
  const [blockedSend, setBlockedSend] = createSignal<BlockedSend | undefined>(undefined, {
    equals: (a, b) => a?.body === b?.body && a?.comments === b?.comments,
  })
  const sendBlocked = () => {
    const blocked = blockedSend()
    if (!blocked || blocked.body !== text().trim()) return false
    return blocked.comments === undefined || blocked.comments === reviewCommentBlock()
  }
  // 提交发起时记录的已提交文本快照:区分「在途未编辑(=正在交付)」与「在途被改成新草稿」。
  let submittedText: string | undefined
  // REQ-085(#259):home 模式下,`startChat` 可能"session 建成但首条消息没投递成功"——原地
  // 重试如果无脑重跑 `startChat`,会在同一份失败草稿上再建一个新 session,留下一具打不开的
  // 空壳(AC3 明令禁止"重试产生重复 Session")。这里记下上一次已建成但未投递成功的
  // {serverKey, directory, sessionID};下次提交若服务器与目录都没变就把它传回 `startChat` 复用,
  // 只重投递消息(同一 messageID,引擎幂等 + 只读对账)、不重建 session。同一服务器换血(sidecar 重启)
  // 不放弃它:会话还在库里,忘掉它重试就会多建一个空壳、换一个 messageID。换了服务器或目录视为放弃;
  // 引擎回 session-not-found(会话真的没了)也放弃,下一次老实重建。
  let homePendingSession: LaunchSession | undefined = untrack(() => launchRecord(launchKey))?.session
  // `#1918`(DESIGN-v033 §4.7):上一次未确认受理的提交快照。内容与落点不变再按发送 = 同一 messageID(引擎幂等);
  // 一改即作废重铸。只在引擎确认受理之后清掉。
  let pendingSubmission: PromptSubmission | undefined = untrack(() => launchRecord(launchKey))?.submission
  /** 首发关联写回草稿所有者那一份(见 first-send-launch)。 */
  const keepLaunch = () => updateLaunch(launchKey, { session: homePendingSession, submission: pendingSubmission })
  /** 这份草稿的首发记录(响应式):别的实例发起的首发在路上 / 核实中时,这里同样不能再发。 */
  const launch = () => launchRecord(launchKey)
  const launchBusy = () => !sending() && (launch()?.phase === "sending" || launch()?.phase === "verifying")
  // REQ-125 C558:卸载时把当前草稿交回宿主(seam dock 按身份暂存),避免门翻转卸载丢草稿。
  // 仅当发送在途**且文本仍等于已提交快照**(未编辑,正在交付)才跳过——否则切走再翻回会「复活」
  // 已发送文本、用户再发 = 重复发送。textarea 在途仍可编辑:改成不同内容即新草稿,照常捕获(不丢)。
  // 失败保留走既有失败路径(sending 落回 false 后一律捕获,text 留在 composer 信号供原地重试)。
  // 注:mentions / attachments / inflightReads 在下方声明;cleanup 只在 dispose 时执行,那时三者
  // 早已初始化。
  onCleanup(() => {
    // #663:卸载后本实例**不再动任何东西** —— 读完的工单由接手方处理(见 trackRead)。已死的实例
    // 继续往暂存里写整份快照,会把活着那个实例的快照覆盖掉,那正是「回来得比读完早」时丢附件的路。
    disposed = true
    // 首发:草稿所有者代管离开时输入框里的那份(首页没有别的暂存;在途未改的那份它本来就记着)。
    if (launchKey && untrack(launch)) updateLaunch(launchKey, { draft: { text: text(), mentions: mentions(), attachments: attachments() } })
    if (sending() && text() === submittedText) return
    props.onDraftCapture?.(text())
    props.onDraftSnapshot?.({
      text: text(),
      mentions: mentions(),
      attachments: attachments(),
      // #663:还没读完的那些随快照一起移交 —— 读盘结果属于这条 draft,不属于发起读取的实例。
      pendingReads: [...inflightReads],
    })
  })
  const [modelChainState, setModelChainState] = createSignal<"loading" | "recovering" | "ready" | "error">(
    "loading",
  )
  // Token renewal briefly replaces the loopback sidecar without remounting this renderer. Keep
  // the established model projection visible while idle, but gate every engine-backed action
  // until the new generation is healthy. This separates availability from presentation: a
  // routine renewal no longer inserts/removes the "Syncing…" row and shifts the whole composer.
  const [runtimeUnavailable, setRuntimeUnavailable] = createSignal(false)
  const [mentions, setMentions] = createSignal<MentionPart[]>([...(heldDraft?.mentions ?? props.initialMentions ?? [])])
  const [composing, setComposing] = createSignal(false)
  let taRef: HTMLTextAreaElement | undefined
  const isImeComposing = (e: KeyboardEvent) => e.isComposing || composing() || e.keyCode === 229
  onMount(() => markStartupTimeline("renderer.composer.mount", { mode: props.mode }))

  /* ── 附件真通道(REQ-078 T2;REQ-236 `#1553` 逐类路径见 composer-attachments-core 抬头)──
     入口三通道:弹窗「添加附件」→ 隐藏 <input type=file>;textarea 粘贴;整框拖拽。
     不合规(类型/超限/读盘/暂存失败)在附件条里以卡片如实说明,绝不静默丢(C28 —— 旧「文件和文件夹」行正是静默吞);
     只有超出总数上限仍是 toast(没有卡可放)。 */
  const [attachments, setAttachments] = createSignal<ComposerAttachment[]>([...(heldDraft?.attachments ?? props.initialAttachments ?? [])])
  // #2021:已附上的视频或录音本身就是这条消息的内容 —— 正文可以空着(不替用户编一句问话)。失败卡、图片和文档不算。
  const hasAttachedMedia = () => attachments().some((item) => item.kind === "video" || item.kind === "audio")
  // REQ-236 `#1553`:已存到本机的文档属于存进去的那个实例目录;目录换了(新对话页切目录)读取工具就够不着它,
  // 改成可重试的失败卡,不带着一个读不到的路径发出去。
  createEffect(() => {
    const directory = props.directory()
    if (directory) setAttachments((xs) => revalidateStagedDirectory(xs, directory))
  })
  // #1775 (design §4.1): a media attachment is attached and sendable at once; its duration fills in when main's probe
  // answers. Only the same attachment in this instance receives it. A request whose attachment was removed, or whose
  // composer went away (a remounted draft asks again), is cancelled so main stops waiting for it.
  const durationRequested = new Set<string>()
  const durationPending = new Set<string>()
  createEffect(() => {
    const present = new Set<string>()
    for (const item of attachments()) {
      present.add(item.id)
      if ((item.kind !== "video" && item.kind !== "audio") || item.durationMs !== null || durationRequested.has(item.id)) continue
      durationRequested.add(item.id)
      durationPending.add(item.id)
      void window.api.attachments.mediaDuration(item.id, item.path, item.bytes).then((durationMs) => {
        durationPending.delete(item.id)
        if (disposed || durationMs === null) return
        setAttachments((xs) => xs.map((x) => (x.id === item.id && (x.kind === "video" || x.kind === "audio") && x.path === item.path ? { ...x, durationMs } : x)))
      })
    }
    for (const id of durationPending)
      if (!present.has(id)) {
        durationPending.delete(id)
        // #2000 F6:附件随草稿换走又换回来时再问一次。
        durationRequested.delete(id)
        window.api.attachments.cancelMediaDuration(id)
      }
  })
  onCleanup(() => {
    for (const id of durationPending) window.api.attachments.cancelMediaDuration(id)
    durationPending.clear()
  })
  const [dragOver, setDragOver] = createSignal(false)
  // REQ-126:有附件正在读盘(FileReader 未 settle)。这段窗口里内容既不在 attachments() 里、
  // 也无处可存 —— 宿主据此拦住会触发重挂的操作(见 onAttachmentReadPending)。
  const [attachmentReads, setAttachmentReads] = createSignal(0)
  createEffect(() => props.onAttachmentReadPending?.(attachmentReads() > 0))
  // #663:本实例名下还没 settle 的读盘工单(自己发起的 + 从上一实例接手的)。卸载时随快照交出去。
  const inflightReads = new Set<PendingAttachmentRead>()
  let fileInputRef: HTMLInputElement | undefined
  // 「粘贴的附件 N」这个**显示名**按本实例计数(用户看到的是这次输入里的第几个)。
  let pasteSeq = 0
  const readAsDataUrl = (f: File) =>
    new Promise<string>((resolve, reject) => {
      const r = new FileReader()
      r.onload = () => (typeof r.result === "string" ? resolve(r.result) : reject(new Error("read")))
      r.onerror = () => reject(r.error ?? new Error("read"))
      // abort 也必须 settle:漏了它,读取计数永不归零,工作区切换从此被永久拦住。
      r.onabort = () => reject(new Error("attachment read aborted"))
      r.readAsDataURL(f)
    })
  // 读一批文件,**不碰任何实例状态** —— 并入谁、由谁报拒绝,交给 trackRead 里那个「settle 时还
  // 活着的实例」决定(#663)。这是工单可以跨实例移交的前提。
  // REQ-236 `#1553`:拒绝与失败不再只弹一次 toast —— 一律作为卡片进附件条(卡内说明,可移除;读盘 / 暂存失败可重试)。
  // 文档在这里(用户选择 / 拖入 / 粘贴的这一刻)经 main 存进实例目录的隐藏目录,只此一处调用暂存。
  const readFiles = async (list: ArrayLike<File>): Promise<AttachmentReadResult> => {
    const accepted: ComposerAttachment[] = []
    for (const f of Array.from(list)) {
      const name = f.name || t("codepuppy.composer.pastedAttachment", { count: ++pasteSeq })
      const c = classifyAttachment({ name, type: f.type, size: f.size })
      const id = nextAttachmentId()
      if (!c.ok) {
        accepted.push({ id, name, size: f.size, kind: "failed", reason: c.reason })
        continue
      }
      try {
        if (c.kind === "image") {
          accepted.push({ id, name, mime: f.type, kind: "image", size: f.size, url: await readAsDataUrl(f) })
          continue
        }
        if (c.kind === "video" || c.kind === "audio") {
          const result = await window.api.attachments.media(f)
          accepted.push(result.ok
            ? { ...result.media, id, size: result.media.bytes }
            : { id, name, size: f.size, kind: "failed", reason: result.reason, file: f })
          continue
        }
        const bytes = await f.arrayBuffer()
        if (c.kind === "text") {
          const url = textAttachmentUrl(new Uint8Array(bytes))
          accepted.push(url ? { id, name, mime: "text/plain", kind: "text", size: f.size, url } : { id, name, size: f.size, kind: "failed", reason: "type" })
          continue
        }
        const directory = props.directory()
        const staged = directory ? await window.api.attachments.stage(directory, name, c.reader, bytes) : ({ ok: false, reason: "not-project" } as const)
        accepted.push(
          staged.ok
            ? { id, name, mime: c.mime, kind: "document", size: f.size, reader: c.reader, directory: directory!, path: staged.path, file: f }
            : { id, name, size: f.size, kind: "failed", reason: staged.reason, file: f },
        )
      } catch {
        accepted.push({ id, name, size: f.size, kind: "failed", reason: "read", file: f })
      }
    }
    return { accepted, rejected: [] }
  }
  /** 认领一份读盘工单:挂起计数 +1,settle 时并入**当时活着的这个实例**并如实 toast 拒绝。
   *  已卸载则原地让位 —— 结果已经随工单交给了接手方,这里再写就是覆盖活人的状态。 */
  const trackRead = (read: PendingAttachmentRead) => {
    // 计数(不是布尔):并发的多次粘贴/拖拽各自 settle,最后一个读完才算不再挂起。
    setAttachmentReads((n) => n + 1)
    inflightReads.add(read)
    void read.then((result) => {
      // #2000 F6:换草稿时工单随草稿交出去了 —— 由草稿回来时重新认领的那一次并入。
      if (!inflightReads.delete(read)) return
      setAttachmentReads((n) => n - 1)
      if (disposed) return
      const merged = mergeAttachments(attachments(), result.accepted)
      setAttachments(revalidateStagedDirectory(merged.next, props.directory()))
      const bad = [...result.rejected, ...merged.rejected]
      if (bad.length)
        pushToast({
          kind: "error",
          title: t("codepuppy.composer.attachmentsRejected"),
          detail: bad.map((item) => `${item.name}: ${attachmentReason(item.reason)}`).join("; "),
        })
    })
  }
  const addFiles = (list: ArrayLike<File> | null | undefined) => {
    if (!list || list.length === 0) return
    // 工单**必须** settle:不 settle 则挂起计数永不归零,工作区切换从此被永久拦住。每文件的读失败
    // readFiles 内部已转成 rejected,这里只兜意料外的抛错 —— 兜也如实报出来,不静默吞(C28)。
    const names = Array.from(list).map((f, i) => f.name || t("codepuppy.composer.pastedAttachment", { count: i + 1 }))
    trackRead(
      readFiles(list).catch(() => ({
        accepted: [],
        rejected: names.map((name) => ({ name, reason: t("codepuppy.composer.attachmentReadFailed") })),
      })),
    )
  }
  // #663:接手上一实例交下来的在途工单(离开 draft 时随草稿快照移交)。已经 settle 的照接 ——
  // promise 记着结果,接手即并入;「读完时正好没人活着」因此不再是丢失,只是晚一点并进来。
  props.initialPendingReads?.forEach(trackRead)
  const swapDraft: ComposerDraftSwap = (next) => {
    const outgoing =
      sending() && text() === submittedText
        ? undefined
        : { text: text(), mentions: mentions(), attachments: attachments(), pendingReads: [...inflightReads] }
    draftEpoch++
    inflightReads.clear()
    submittedText = undefined
    pendingSubmission = undefined
    keepLaunch()
    pasteSeq = 0
    const value = next?.text ?? ""
    // 先让 textarea 的值与光标落到新草稿末尾(补全菜单按光标判触发词),与新挂上的输入框同一起点。
    if (taRef) {
      taRef.value = value
      taRef.setSelectionRange(value.length, value.length)
    }
    setAttachmentReads(0)
    setSending(false)
    setBlockedSend(undefined)
    setText(value)
    setMentions([...(next?.mentions ?? [])])
    setAttachments([...(next?.attachments ?? [])])
    next?.pendingReads.forEach(trackRead)
    return outgoing
  }
  props.registerDraftSwap?.(swapDraft)
  const removeAttachment = (id: string) => setAttachments((xs) => xs.filter((a) => a.id !== id))
  /** 失败卡的「重试」:拿留着的原文件重走一遍读盘 / 暂存(仍是用户这一次点击发起的)。 */
  const retryAttachment = (id: string) => {
    const failed = attachments().find((a) => a.id === id)
    if (failed?.kind !== "failed" || !failed.file) return
    removeAttachment(id)
    addFiles([failed.file])
  }
  const hasDragFiles = (e: DragEvent) => Array.from(e.dataTransfer?.types ?? []).includes("Files")

  // home 挂载重置模型投影;助手和权限选择由下方的会话/草稿作用域接管。
  onMount(() => {
    if (props.mode !== "home") return
    setComposerModel(null)
    clearSuspendedModel()
    resetComposerModelProjection()
  })

  /* #570:「会话级」此前只写在注释里 —— 档位信号是模块级的,会话页又不重置,于是它
     **跟着人跑**:在会话 A 开「计划」、点侧栏进会话 B,B 的 chip 照样显示「计划」,B 的下一条
     消息也真的以 agent=plan 发出。这里把作用域接上:进一个会话就接管它自己的档位(没开过 =
     默认 build),离开就把当前档位交还给它。home 按 draftId 登记;无草稿身份才回默认。
     用 createEffect 而不是 onMount:生产的会话 composer 在同一服务器上切会话不重挂(#2000 F6),
     同一实例内 sessionID 换代(模型链已按此换代)就必须换档位;换服务器时重挂,两种都盖住。

     #884:已建会话的只读档(perm)走**同一把钥匙、同一处 adopt/release**。它不跟上就等于上面白改 ——
     `buildPromptRequest` 里 readonly 强制 codepuppy-readonly 并压过手选档位,只读档跨会话粘连时
     B 的档位照样被顶掉。两者的作用域生命周期完全一致,所以共用这一个 effect,不另起一条。

     #891:那把钥匙此前是 raw `sessionID`,现在是仓内 canonical 的会话身份键
     (`identityKey(serverKey, directory, sessionID)`,与草稿暂存/artifacts/review 同一把)。raw id
     不是永久身份:同一个 id 在不同 server 或不同目录下是两个会话,共用一条登记就会串档;会话删掉
     后同 id 再出现(导入/外部创建)也会未经用户操作就继承旧的只读档。身份三元组缺任何一段 = 身份
     不成立,作用域按 null 处理(无身份就回默认,不登记)。 */
  const composerScopeKey = (): string | null => {
    if (props.mode === "home") return props.draftId ? `draft:${props.draftId}` : null
    const sessionID = props.sessionID?.()
    const directory = props.directory()
    const serverKey = props.serverKey?.()
    if (!sessionID || !directory || !serverKey) return null
    return identityKey({ serverKey, directory, sessionID }) ?? null
  }
  let composerScope: string | null = null
  let composerScopeHeld = false
  // adopt 发下来的租约(两份各自一张)。卸载时原样交回 —— 别的实例已经接管时,租约不匹配,
  // 本实例的 cleanup 就不会去清掉人家的持有权(同一个会话 id 的新旧实例只能靠它分开)。
  let composerAgentLease = 0
  let composerPermLease = 0
  const releaseComposerScope = () => {
    releaseComposerAgentScope(composerScope, composerAgentLease)
    releaseComposerPermScope(composerScope, composerPermLease)
  }
  createEffect(() => {
    const next = composerScopeKey()
    untrack(() => {
      if (composerScopeHeld && next === composerScope) return
      if (composerScopeHeld) releaseComposerScope()
      composerScope = next
      composerScopeHeld = true
      composerAgentLease = adoptComposerAgentScope(next)
      composerPermLease = adoptComposerPermScope(next)
    })
  })
  onCleanup(() => {
    if (composerScopeHeld) releaseComposerScope()
  })

  /* INT-desktop I-18:未发送的草稿文字跨窗口重载 / 应用重启留存(只留文字,见 composer-draft-persist)。
     会话页按会话身份键;首页与新对话页共用一份「新对话」草稿,且只在本次启动第一次挂上时取回(多个新对话
     页签不互相灌字)。第一次看到某份草稿而输入框是空的:取回,不写 —— 不拿空串冲掉还活着的另一个页签的留存。 */
  const draftPersistKey = () => (props.mode === "home" ? "new" : composerScopeKey())
  let persistedKey: string | null | undefined
  createEffect(
    on([draftPersistKey, text] as const, ([key, value]) => {
      if (!key) return
      if (key !== persistedKey) {
        persistedKey = key
        const restorable = props.mode !== "home" || !homeDraftRestored
        if (props.mode === "home") homeDraftRestored = true
        if (!value) {
          const saved = restorable ? persistedComposerDraft(key) : undefined
          if (saved) setText(saved)
          return
        }
      }
      persistComposerDraft(key, value)
    }),
  )

  /* ── 首发的受理、只读核实与交接(DESIGN-desktop-execution-feedback §4.3)。记录由草稿所有者持有(first-send-launch),
        发起这次首发的实例可能已经卸载,所以这里的每一步都以记录为准,而不以「我是不是发起者」为准。 */
  /** 回执没拿到时按原服务器、原会话、原 messageID 只读核实:读到 ⇒ 已受理;读不到或读失败只是「没证实」。不切模型、不重发。 */
  const verifyLaunch = async (session: LaunchSession, messageID: string) => {
    const c = props.projects.sdk()
    if (!c || session.serverKey !== props.serverKey?.()) return false
    try {
      const found = await c.session.get(session.sessionID)
      return found.directory === session.directory && (await c.session.landed(session.sessionID, messageID))
    } catch {
      return false
    }
  }
  /** 已受理(或核实读到了):登记开局选择,输入框里的内容按草稿版本清理或移交,然后交接进会话。 */
  const handOffLaunch = (sessionID: string, seed: LaunchSeed, submitted?: LaunchContent) => {
    homePendingSession = undefined
    pendingSubmission = undefined
    // #570 / #884:这条消息用的档位与只读档就是新会话的开局档位,#1560 r1:显式选的模型同理 —— 都用提交那一刻的快照。
    // #891:登记用的钥匙必须与会话页 adopt 时算出的逐字节相同(同一个 `identityKey`,三段都取提交时快照);
    // serverKey 缺席就不登记,让新会话老实回默认档,而不是记到一把没人认领的钥匙下面。
    const seedKey = seed.serverKey ? identityKey({ serverKey: seed.serverKey, directory: seed.directory, sessionID }) : undefined
    if (seedKey) {
      seedComposerAgentScope(seedKey, seed.agent)
      seedComposerPermScope(seedKey, seed.perm)
      if (seed.explicitModel) rememberExplicitModel(seedKey, seed.explicitModel)
    }
    const record = untrack(launch)
    // 没有输入框挂着时由所有者代管的那份若已改过,它是新草稿:随交接移交给新会话。
    const held = record?.draft
    if (held && seedKey && record?.submitted && !sameLaunchContent(held, record.submitted) && !emptyLaunchContent(held))
      sessionDraftStash.capture(seedKey, { text: held.text, mentions: [...held.mentions], attachments: [...held.attachments], pendingReads: [] })
    // 还挂着的输入框按这一刻清理自己(见下方 effect;没有草稿所有者时就是本实例),然后交接;#894:落点与登记取自同一份提交时快照。
    if (launchKey) updateLaunch(launchKey, { draft: undefined, phase: undefined, preview: undefined, admitted: { token: {}, carryKey: seedKey } })
    else settleOwnContent(submitted, seedKey)
    props.onSubmitted?.(sessionID, { serverKey: seed.serverKey, directory: seed.directory })
    updateLaunch(launchKey, undefined)
  }
  // 首发受理那一刻(发起者可能是已卸载的上一个实例):输入框里还是按下发送那一份就清掉;改过了是新草稿,移交给新会话、不拿走。
  const settleOwnContent = (submitted: LaunchContent | undefined, carryKey: string | undefined) => {
    const mine: LaunchContent = { text: text(), mentions: mentions(), attachments: attachments() }
    if (submitted && !sameLaunchContent(mine, submitted) && !emptyLaunchContent(mine)) {
      if (!carryKey) return // 没处移交就原样留在这里(此时也不会跳走)。
      sessionDraftStash.capture(carryKey, { text: mine.text, mentions: [...mine.mentions], attachments: [...mine.attachments], pendingReads: [] })
    }
    setBlockedSend(undefined)
    setText("")
    setMentions([])
    setAttachments([])
  }
  let settledAdmission: object | undefined
  createEffect(() => {
    const admitted = launch()?.admitted
    if (!admitted || admitted.token === settledAdmission) return
    settledAdmission = admitted.token
    untrack(() => settleOwnContent(launch()?.submitted, admitted.carryKey))
  })
  // 重挂的首页 / 新对话页:别的实例发起的首发还在路上时同样显示刚发出的那条;没受理就撤下(受理时随交接走,不闪回问候语)。
  createEffect(
    on(
      () => (launch()?.phase === "sending" && !sending() ? launch()?.preview : undefined),
      (preview, previous) => {
        if (preview) props.onHomeSending?.(preview)
        else if (previous && !untrack(launch)?.admitted) props.onHomeSending?.(undefined)
      },
    ),
  )
  // 重新进来时,上一次回执没拿到的那次首发先只读核实:读到了直接进会话,读不到仍待核实(不重发)。
  onMount(() => {
    const record = untrack(launch)
    const session = record?.session
    const submission = record?.submission
    const seed = record?.seed
    if (record?.phase !== "unconfirmed" || !session || !submission || !seed) return
    updateLaunch(launchKey, { phase: "verifying" })
    void verifyLaunch(session, submission.messageID).then((landed) => {
      if (untrack(launch)?.submission !== submission || untrack(launch)?.phase !== "verifying") return
      if (!landed) return void updateLaunch(launchKey, { phase: "unconfirmed" })
      markStartupTimeline("renderer.send.settled", { mode: props.mode, messageID: submission.messageID, outcome: "admitted", reason: "verified" })
      handOffLaunch(session.sessionID, seed)
    })
  })
  /** 输入框上方那一条首发状态(只在回执没拿到之后出现)。 */
  const launchNotice = () => {
    const phase = launch()?.phase
    return phase === "verifying" || phase === "unconfirmed" ? phase : undefined
  }

  const permissionHistoryReady = () => props.sessionDock?.messagesReady?.() ?? (!props.sessionDock?.messages || props.sessionDock.messages() !== undefined)
  createEffect(() => {
    const scope = composerScopeKey()
    const messages = props.sessionDock?.messages?.()
    if (!scope || !permissionHistoryReady() || !messages) return
    const agent = messages.findLast((message) => message.role === "user")?.agent
    untrack(() => restoreComposerPermScope(scope, agent))
  })

  const auto = createComposerAutocomplete({
    text,
    setText,
    textarea: () => taRef,
    directory: props.directory,
    command,
    sdk: props.projects.sdk,
    onMention: (m) => setMentions((xs) => [...xs.filter((x) => x.content !== m.content), m]),
    isComposing: isImeComposing,
    surface: props.mode,
    onAttach: () => fileInputRef?.click(),
  })

  const hasWorkspace = () => !!props.directory()

  /* session 模式:运行态来自 sessionDock 注入的 live status typed 通道(REQ-125 C7,取代
     2.5s 轮询)。状态未知(dock 缺席)= false —— 不显示停止按钮(C28:不装能停)。 */
  const running = () => (props.mode === "session" && props.sessionDock?.running()) || false
  const approvalPending = () => (props.mode === "session" && props.sessionDock?.approvalPending()) || false
  /** 上下文圆环的会话(只在会话页;首页没有会话)。 */
  const contextSession = createMemo(() => {
    const directory = props.directory()
    const sessionID = props.sessionID?.()
    return props.mode === "session" && directory && sessionID ? { directory, sessionID } : undefined
  })
  /** 上下文弹层「压缩对话」(#2000):引擎把前面的对话换成摘要。 */
  const compactSession = async () => {
    const c = props.projects.sdk()
    const sid = contextSession()?.sessionID
    if (!c || !sid) throw new Error("no session to compact")
    await c.session.summarize(sid)
  }
  // `#1318` AC3:把「聚焦输入框」登记给会话页的焦点通道(时间线空回合行「修改后再试」消费)。
  onMount(() => {
    if (props.mode !== "session") return
    const unregister = props.sessionDock?.registerFocus?.(() => taRef?.focus())
    if (unregister) onCleanup(unregister)
    // `#1994`:排队消息「退回编辑」在取消成功后才读这里的草稿,合并结果写回(光标落在末尾)。
    const unregisterDraft = props.sessionDock?.registerDraft?.({
      read: () => text(),
      write: (value, incoming) => {
        setText(value)
        setBlockedSend(undefined)
        // 退回的那一条带着附件:合进输入框眼下的附件(超出上限的如实说)。
        if (incoming?.length) {
          const merged = mergeAttachments(attachments(), incoming)
          setAttachments(merged.next)
          if (merged.rejected.length)
            pushToast({
              kind: "error",
              title: t("codepuppy.composer.attachmentsRejected"),
              detail: merged.rejected.map((item) => `${item.name}: ${attachmentReason(item.reason)}`).join("; "),
            })
        }
        if (taRef) {
          taRef.value = value
          taRef.setSelectionRange(value.length, value.length)
        }
      },
    })
    if (unregisterDraft) onCleanup(unregisterDraft)
  })
  // 模型芯片交出的「打开模型选择」:会话页另外登记给会话工作区的通道(时间线「换模型」,`#1588` AC3)。
  let modelPicker: (() => void) | undefined
  const registerModelPicker = (open: () => void) => {
    modelPicker = open
    const unregister = props.mode === "session" ? props.sessionDock?.registerModelPicker?.(open) : undefined
    return () => {
      if (modelPicker === open) modelPicker = undefined
      unregister?.()
    }
  }
  // 窗口级输入框通道(DESIGN-v033-shell-layout-a11y §4.12,#1959、#1947):首页与会话页都登记,⌘K 打开会话后的聚焦与
  // 首次引导的「选择模型」按目标交给对的那个输入框。会话页按当前 sessionID 登记,换代即重登。
  createEffect(() => {
    const sessionID = props.sessionID?.()
    const target: ComposerTarget | undefined =
      props.mode === "home" ? { kind: "home" } : sessionID ? { kind: "session", sessionID } : undefined
    if (target) onCleanup(registerComposer({ target, focus: () => taRef?.focus(), openModelPicker: () => modelPicker?.() }))
  })
  const permPicker = createPermPicker()
  const placeholder = () => {
    if (approvalPending()) return t("codepuppy.composer.placeholderDecision")
    // #1994 样张 #queue-single-dropdown:生成中只说「继续输入…」,不再解释排队规则。
    if (running()) return t("codepuppy.composer.placeholderContinue")
    return composerAgent() === "plan" ? t("codepuppy.composer.placeholderPlan") : t("codepuppy.composer.placeholder")
  }

  /* ── 默认模型解析链。session 先从 typed get 收敛真实 Model.Ref；随后 list 负责可用性与默认。
     home 只保留创建会话前的内存选择，创建时把同一 Model.Ref 写进 Session。 */
  const [lastAuth, setLastAuth] = createSignal<AuthState | null>(null)
  const [platformId, setPlatformId] = createSignal<string | null>(null)
  const [hasConfiguredByok, setHasConfiguredByok] = createSignal(false)
  /* alpha-code#1558:模型按钮的品牌图标读解析链最近一次读到的已应用目录(与选择器行同一份事实)。 */
  const [modelCatalog, setModelCatalog] = createSignal<EffectiveCatalog | null>(null)
  const [platformPermission, setPlatformPermission] = createSignal<"out" | "recovering" | "ready" | "failed">(
    "recovering",
  )
  /* #595 谓词 2 的事实源:引擎本次实际注册的模型。撤销豁免(checkSelectedModel)让「选择」活了下来,
     发送门就必须自己拿这份清单挡住不可执行的提交 —— 两个谓词各自执行,谁也不代替谁。 */
  const [engineModelRefs, setEngineModelRefs] = createSignal<EngineModelRef[]>([])
  /* REQ-236 `#1553` AC7:引擎对每个已注册模型的 `capabilities.input` 是否含 image —— 与 ext 云识图读同一格,
     图片读取方式(直接看 / 云端识图 / 看不了 / 未知)只从这里派生。 */
  const [engineImageInput, setEngineImageInput] = createSignal<ReadonlyMap<string, boolean>>(new Map())
  const [authEpoch, setAuthEpoch] = createSignal(0)
  const [modelRetryEpoch, setModelRetryEpoch] = createSignal(0)
  let chainSeq = 0
  let chainDisposed = false
  /* #882:目录就绪屏障不再自带 deadline(它等的是「目录还没收敛」,那不是故障),于是它必须有
     一个真的取消源。每次 supersede/卸载都在这里取消在途的等待 —— 少了它,每一次 supersede 都
     会永久留下一条自己跑的探针循环。`seq !== chainSeq` 只在 promise settle 之后才判得到,
     对一个不会自己 settle 的等待毫无作用。 */
  let chainAbort = new AbortController()
  /* #1557(方案 req236 §2.5「状态行与出口」):本轮第一次读取请求发出的时刻,跨重试累计;链成功 / 失败 /
     被取代时清零。只挂在 `recovering` 上的出口会漏掉最长的那种等待 —— 首轮屏障一直不答时 `list()` 不落定,
     链停在 `loading`。`clock` 每秒推进一次,只用来算「已等待 N 秒」。 */
  const [waitSince, setWaitSince] = createSignal<number | null>(null)
  const [clock, setClock] = createSignal(Date.now())
  const startWaitClock = () => {
    if (untrack(waitSince) !== null) return
    const at = Date.now()
    setClock(at)
    setWaitSince(at)
  }
  const supersedeChain = () => {
    // #1557:等待计时随链走 —— 被取代即清零,接替的链从它自己的第一条读取重新计。
    setWaitSince(null)
    chainSeq++
    chainAbort.abort(new Error("model chain superseded"))
    chainAbort = new AbortController()
    return chainSeq
  }
  let runtimeGenerationEpoch = 0
  let lastAuthSignature: string | undefined
  const modelRetryWakeup = createRetryWakeup({
    onCancel: (reason, outcome) =>
      markStartupTimeline("renderer.retry_backoff.cancel", {
        reason,
        outcome,
        surface: "home",
      }),
  })
  const accountRetryWakeup = createRetryWakeup()
  // #1739:账户状态在链外被取新(回到窗口 / 打开账户面板 / 一轮对话结束)时,把「能否用平台模型」的结论跟上。
  // 链上账户已验证(ready / failed)才有值;链重起时清掉。
  let reresolveAccount: ((usable: boolean) => void) | undefined
  // #1686:带登录代(identityEpoch),不先退出就换号时模型链按新身份重跑(同 auth-recovery 的不变量 G)。
  const authSignature = (state: AuthState) =>
    `${state.status}\u0000${state.mode}\u0000${state.platformStatus ?? "ready"}\u0000${state.account?.email ?? ""}\u0000${state.identityEpoch ?? ""}`
  const imageRoute = createMemo(() => {
    const model = composerModel()
    return imageRouteOf({
      image: model ? engineImageInput().get(`${model.providerID}\u0000${model.id}`) : undefined,
      loggedIn: lastAuth()?.status === "logged-in" && (lastAuth()?.platformStatus ?? "ready") === "ready",
    })
  })
  const preflightCtx = () => ({
    // #686:链的引擎事实(下面四项)在 runModelChain 起手时被整批复位 —— 未就绪时把它们喂给判据
    // 只会得到一条编造的拒绝。就绪与否因此是判据的**必填入参**,不再是一句请求调用方自觉的注释。
    engineFactsReady: modelChainState() === "ready",
    loggedIn: lastAuth()?.status === "logged-in" && (lastAuth()?.platformStatus ?? "ready") === "ready",
    platformProviderId: platformId(),
    hasConfiguredByok: hasConfiguredByok(),
    engineModels: engineModelRefs(),
  })
  /** #595:已选的本地 BYOK 在引擎清单里查无对应节点(含引擎成功返回空清单)—— 可选择性照旧
   *  (不撤销),但**不可执行**。
   *  #686:「链是否就绪」现在经 `preflightCtx().engineFactsReady` 喂进判据本体,未就绪时它回
   *  `not-ready` 而非本结论 —— 因此本 memo 与它的每一个消费点都不必(也不能)再各自记得先把门。 */
  const byokNotRegistered = createMemo(
    () => preflightBlockReason(composerModel(), preflightCtx()) === "byok-not-registered",
  )
  /* `#1958`:本会话的审查行内评论(只在会话页 —— 首页没有会话身份)。键与草稿暂存同一把会话身份三元组;
     过期按审查面当前展示的回合判(回合换了或该文件的改动变了):标签加「旧版本」,发送时照常带上并标 outdated。 */
  const reviewCommentsKey = (): string | undefined => {
    if (props.mode !== "session") return undefined
    const sessionID = props.sessionID?.()
    const directory = props.directory()
    const serverKey = props.serverKey?.()
    return sessionID && directory && serverKey ? identityKey({ serverKey, directory, sessionID }) : undefined
  }
  const reviewTurn = createMemo(() => latestReviewTurnOf(props.sessionDock?.messages?.()))
  const reviewCommentList = createMemo((): readonly ReviewLineComment[] => {
    const key = reviewCommentsKey()
    return key ? sessionReviewComments.list(key) : []
  })
  const reviewOutdated = (comment: ReviewLineComment) => reviewCommentOutdated(comment, reviewTurn())
  /** 随下一条普通消息发出的评论块(过期的标 outdated);没有评论 = undefined。 */
  const reviewCommentBlock = createMemo(() =>
    serializeReviewComments(reviewCommentList().map((comment) => ({ comment, outdated: reviewOutdated(comment) }))),
  )
  const removeReviewComment = (id: string) => {
    const key = reviewCommentsKey()
    if (key) sessionReviewComments.remove(key, id)
  }
  const canSend = createMemo(() => {
    const selected = composerModel()
    const needsPlatform =
      (!!selected && selected.providerID === platformId()) ||
      (!selected && lastAuth()?.status === "logged-in" && !hasConfiguredByok())
    return (
      // `#1958`:「本会话有评论」与「正文非空」并列为可发送的内容 —— 只有评论也能发。
      (text().trim().length > 0 || reviewCommentList().length > 0 || hasAttachedMedia()) &&
      !!props.directory() &&
      !runtimeUnavailable() &&
      permissionHistoryReady() &&
      modelChainState() === "ready" &&
      (!needsPlatform || platformPermission() === "ready") &&
      // 谓词 2:引擎里没有这个直连节点就发不出去,按钮如实关闭(行内另有告知)。
      !byokNotRegistered() &&
      !sending() &&
      !launchBusy()
    )
  })

  const selectComposerModel = async (model: NonNullable<ReturnType<typeof composerModel>>) => {
    /* REQ-109 #595:home 的本地 BYOK 直连节点在引擎链恢复中也能写进内存选择 —— 它的可选择性只由
       本地目录 + 本地 KEY 决定(契约 docs/contracts/byok-availability.md),而 home 的“选中”本身
       只是一次内存写(下方 setComposerModel),不需要引擎。执行仍是另一个谓词:canSend 继续要求
       modelChainState() === "ready",绝不在引擎未恢复时假装能发送。
       session 模式不豁免:换模型必须落到服务端 switchModel,引擎不在就不能伪装成已切换。 */
    const homeLocalByok = props.mode === "home" && !props.sessionID?.() && isByokEngineId(model.providerID)
    if (runtimeUnavailable() && !homeLocalByok) throw new Error("runtime is recovering")
    // 未获全链 admission 时不能 supersede 正在完成 auth/KEY/account/list 的 owner，否则无人接管 loading。
    if (modelChainState() !== "ready" && !homeLocalByok) throw new Error("model chain is not ready")
    if (model.providerID === platformId() && platformPermission() !== "ready")
      throw new Error("platform permission is recovering")
    /* home 本地 BYOK 选择在**任何** modelChainState 下都不得 supersede 在跑的链:`++chainSeq` 会让
       list 重试循环(loadEngineModelsWithRetry)与账户恢复循环(resolveAccountWithRetry)双双判
       isStale 而静默退出 —— 前者是 #594 修掉的模型链悬崖,后者是它的孪生形态(链已 ready 而
       account 仍在重试时,supersede 会让 platformPermission 永久留在 recovering,代理节点再也选不了)。
       不递增也不丢语义:home 无 sessionID,`seq` 只被下面的 session switch 分支消费;而链尾的默认
       解析读的是 `composerModel()` 实时值,本次选择照样压过它(applyDefaultComposerModel 空判)。
       安全的 supersede(directory / authEpoch / session 切换 / retryAll)都会建立新的 replacement
       owner,不在此列。 */
    const seq = homeLocalByok ? chainSeq : supersedeChain()
    const sessionID = props.sessionID?.()
    if (sessionID) {
      const projection = composerModelProjection()
      if (projection.status !== "ready" || projection.sessionID !== sessionID) {
        pushToast({ kind: "info", title: t("codepuppy.composer.currentModelPending"), detail: t("codepuppy.composer.currentModelPendingDetail") })
        throw new Error("session model projection is not ready")
      }
      const switched = await readState(modelContract.switch(sessionID, modelRefOf(model)))
      if (chainDisposed || seq !== chainSeq || props.sessionID?.() !== sessionID) {
        throw new Error("session changed while switching model")
      }
      if (switched.status === "error") {
        pushToast({ kind: "error", title: t("codepuppy.model.switchFailed"), detail: t("codepuppy.model.switchFailedDetail") })
        throw new Error("model switch failed")
      }
    }
    setComposerModel(model, true) // #1560:picker / 档位芯片是唯一的显式写入口
    // #1560 r1:按会话记住(首页无会话,发出后由 seed 交给新会话)。
    if (composerScope) rememberExplicitModel(composerScope, modelRefOf(model))
    clearSuspendedModel()
  }



  const runModelChain = async (directory: string, sessionID: string | undefined) => {
    const seq = supersedeChain()
    const chainSignal = chainAbort.signal
    setModelChainState("loading")
    setLastAuth(null)
    setPlatformId(null)
    setHasConfiguredByok(false)
    setPlatformPermission("recovering")
    reresolveAccount = undefined
    setEngineModelRefs([])
    if (sessionID) invalidateComposerModelProjection(sessionID)
    else resetComposerModelProjection()

    const catalogRead = readState(window.api.models.catalog())
    const authRead = readState(window.api.auth.getState())
    const keysRead = readState(window.api.providers.keyStatus())
    const currentPromise = sessionID ? readState(modelContract.current(sessionID)) : undefined
    let modelAttempt = 0
    const readModels = () => {
      startWaitClock()
      const attempt = ++modelAttempt
      const markModelList = props.mode === "home" && homeModelListMarkCount < 25
      const started = markModelList ? performance.now() : 0
      if (markModelList) {
        homeModelListMarkCount++
        markStartupTimeline("renderer.home.model_list.start", { attempt, chain: seq })
      }
      // #882:传的是**链的生命期**信号,不再是一个 10s 固定预算。请求自身的悬挂防御留在
      // contract 里(每次网络往返各自 ENGINE_FETCH_TIMEOUT_MS);目录就绪的等待不该被它掐断 ——
      // 掐断只会把「还在收敛」伪装成一次失败,再交给退避空转,那正是本票要消灭的东西。
      const listing = modelContract.list(directory, chainSignal)
      /* #882:这条 listing 的**拒绝**必须在创建处就登记一个观察者。它唯一的真消费者是下面的
         `loadEngineModelsWithRetry`(自带 try/catch),而它与这里之间隔着三个早退点
         (`currentRead` / `catalogRead` / `auth+keys` 各自的 `chainDisposed || seq !== chainSeq`),
         退避循环自己在 `isStale()` 上也会丢下一条刚发出的 listing —— 每一处早退都把这条在途请求
         留成**无主**。

         从前无主是安全的:它只挂在一个 10s 预算上,被丢下时既不 settle 也不 reject。本票把它改挂
         到**链的生命期**上之后,`supersede`/卸载会当场把它拒掉 ⇒ **未处理拒绝**。它不改变任何
         用户可观察的档位/身份结果(#891 那两条断言的值全对),但在 renderer 里是真的
         `unhandledrejection`:bun 直接把它记到当前用例头上,Electron 里则会走全局错误上报。
         别用「早退点各自补一句」代替这里 —— 那是按实例修,下一个早退点会再漏一次。

         `.catch` 只登记「这个拒绝已被观察」,`listing` 本身不受影响:真消费者仍从自己的 `await`
         拿到同一个拒绝,recovering + 1/2/4/8s 恢复链一步不少。 */
      listing.catch(() => {})
      if (markModelList)
        void listing.then(
          (listed) =>
            markStartupTimeline("renderer.home.model_list.end", {
              attempt,
              chain: seq,
              count: listed.length,
              durationMs: performance.now() - started,
              outcome: "ok",
            }),
          () =>
            markStartupTimeline("renderer.home.model_list.end", {
              attempt,
              chain: seq,
              durationMs: performance.now() - started,
              // #882:`error:catalog-not-ready` 这个分类跟着屏障 deadline 一起没了 —— 屏障不再
              // 自己判失败,能到这里的只有真正的请求失败或链被 supersede。留一个永不成立的标签
              // 只会让 #881 的归因把「假失败」和「真失败」混在一起数。
              //
              // #1056:那两种情形当时还共用 `error:request` 这**一个**标签,于是 #1053 的证据里
              // 13/13 条「链被 supersede / composer 被卸载」全部读成了「客户端请求失败」,归因
              // 因此写成了「首链撞上 10s 预算」。取消不是失败:这里按 `chainSignal.aborted`
              // 分成 `cancelled`,让下一次归因不必再从时间戳去猜是谁结束了这条链。
              outcome: chainSignal.aborted ? "cancelled" : "error:request",
            }),
        )
      return listing
    }
    // T3:directory SDK 可用就立刻发 model.list；账户读取在下面独立推进，不能成为目录前置门。
    let modelListing = readModels()
    const currentRead = currentPromise ? await currentPromise : undefined
    if (chainDisposed || seq !== chainSeq) return
    if (sessionID && currentRead?.status === "error") {
      failComposerModelProjection(sessionID)
      setModelChainState("error")
      return
    }
    // #1560 r1:会话模型若就是本次运行里用户在这个会话显式选过的那个,投影后仍算显式。
    const projectSession = (next: ComposerModel | null) =>
      resolveComposerModelProjection(sessionID!, next, isRememberedExplicit(composerScope, next))
    if (sessionID && currentRead?.status === "ready") {
      projectSession(currentRead.data ? composerModelFromRef(currentRead.data, null) : null)
    }

    const cat = await catalogRead
    if (chainDisposed || seq !== chainSeq) return
    if (cat.status === "error") {
      setModelChainState("error")
      return
    }
    setModelCatalog(cat.data)
    if (sessionID && currentRead?.status === "ready") {
      projectSession(currentRead.data ? composerModelFromRef(currentRead.data, cat.data) : null)
    }

    const [auth, keys] = await Promise.all([authRead, keysRead])
    if (chainDisposed || seq !== chainSeq) return
    if (keys.status === "error") {
      setModelChainState("error")
      return
    }
    // #604:链自己这次读取与 owner 的视图之间没有顺序保证(两次读取之间 main 可能已完成续期)。
    // 交给 owner 过同一条 freshness 判据并取回它认定的现值,避免用更旧的快照把已恢复的能力判成
    // recovering —— 那正是「消费侧各读各的」把恢复信号丢掉的相位。读取失败仍按既有语义算未登录。
    const authState = auth.status === "ready" ? reconcileAuthSnapshot(auth.data) : null
    if (authState) {
      lastAuthSignature = authSignature(authState)
      setLastAuth(authState)
    }
    const pid = cat.data.platformProvider.id
    setPlatformId(pid)
    const configured = Object.entries(keys.data)
      .filter(([, value]) => value.configured)
      .map(([id]) => id)
    setHasConfiguredByok(configured.some((id) => id !== pid))
    const loggedIn = authState?.status === "logged-in"
    const platformAuthReady = loggedIn && (authState.platformStatus ?? "ready") === "ready"
    if (!loggedIn) setPlatformPermission("out")
    else if (!platformAuthReady) setPlatformPermission("recovering")
    // #594 R1 第 4 实例:account summary 是被修掉的 list 预算悬崖的同类 —— 旧 20×1s 耗尽后
    // 不再安排任何定时器,唤醒 wake 落空、epoch 重启又只看 model 链 ⇒ 代理节点永久不可用。
    // 改为与 list 同构的无上限封顶退避(resolveAccountWithRetry),直到 ready/failed/supersede。
    const accountResolution = platformAuthReady
      ? (async () => {
          let recovering = false
          const classify = (summary: Awaited<ReturnType<typeof readSummary>>) =>
            summary.status === "error" ? ("recovering" as const) : accountResultState(summary.data)
          // #2000 F6:第一次读用共享现值(挂上、切会话都会把这条链走一遍,不为它再取);重试一定重新取。
          function readSummary(attempt: number) {
            return readState(attempt === 1 ? currentAccountSummary() : readAccountSummary())
          }
          const resolved = await resolveAccountWithRetry({
            read: async (attempt) => {
              const markAccount = props.mode === "home" && homeAccountMarkCount < 25
              const started = performance.now()
              if (markAccount) {
                homeAccountMarkCount++
                markStartupTimeline("renderer.home.account_summary.start", { attempt, chain: seq })
              }
              const summary = await readSummary(attempt)
              if (markAccount)
                markStartupTimeline("renderer.home.account_summary.end", {
                  attempt,
                  chain: seq,
                  durationMs: performance.now() - started,
                  outcome: classify(summary),
                })
              return summary
            },
            classify,
            wait: (delayMs) => accountRetryWakeup.wait(delayMs),
            isStale: () => chainDisposed || seq !== chainSeq,
            onRecovering: () => {
              recovering = true
              setPlatformPermission("recovering")
            },
          })
          if (resolved.status === "stale") return { status: "superseded" as const }
          if (resolved.status === "failed") {
            setPlatformPermission("failed")
            accountRetryWakeup.clear()
            return { status: "failed" as const }
          }
          // classify 只在 readState 成功时给 ready;这里的收窄是类型层面的防御。
          if (resolved.data.status !== "ready") return { status: "superseded" as const }
          const usable = accountSummaryUsable(resolved.data.data)
          setPlatformPermission(usable ? "ready" : "failed")
          if (recovering && modelChainState() === "recovering") modelRetryWakeup.wake("account-recovered")
          accountRetryWakeup.clear()
          return { status: "ready" as const, usable }
        })()
      : null

    // #594 闩死点二:list 重试不再有 20×1s 预算悬崖(耗尽后不安排任何定时器 = 三个唤醒源
    // 全死时永久闩死)。改为无上限封顶退避(loadEngineModelsWithRetry,1s/2s/4s/8s 封顶),
    // 直到成功或本链被 supersede;唤醒信号(generation/SSE/手动重试)仍可提前打断等待。
    const loaded = await loadEngineModelsWithRetry({
      initial: modelListing,
      read: readModels,
      wait: (delayMs) => modelRetryWakeup.wait(delayMs),
      clearWake: () => modelRetryWakeup.clear(),
      isStale: () => chainDisposed || seq !== chainSeq,
      onAttemptFailed: () => setModelChainState("recovering"),
      onRetryTick: ({ attempt, delayMs, wait }) => {
        if (props.mode === "home" && homeModelRetryMarkCount < 25) {
          homeModelRetryMarkCount++
          markStartupTimeline("renderer.home.model_list.retry_tick", {
            attempt,
            chain: seq,
            count: homeModelRetryMarkCount,
            delayMs: wait === "cancelled" ? 0 : delayMs,
            reason: wait === "cancelled" ? "recovery-signal" : "request-error",
          })
        }
      },
    })
    if (loaded.status === "stale") return
    const engineModels: EngineModelRef[] = loaded.data
      .filter((model) => model.enabled && model.status !== "deprecated")
      .map((model) => ({ providerID: model.providerID, id: model.id }))
    setEngineModelRefs(engineModels)
    setEngineImageInput(new Map(loaded.data.map((model) => [`${model.providerID}\u0000${model.id}`, model.capabilities.input.includes("image")])))
    setHasConfiguredByok(
      configured.some(
        (id) =>
          id !== pid &&
          engineModels.some((model) => model.providerID === id || model.providerID === `${id}-byok`),
      ),
    )
    // #595:「BYOK 本地可选择」的载体 —— 本地目录 ∩ 本地 KEY 已配置,**不经引擎清单过滤**。
    // 与下面 engine 过滤过的 configuredEngineProviders 分工不同:后者只服务「默认必须真能跑」。
    const localKeyedByokProviders = cat.data.byokProviders
      .filter((provider) => configured.includes(provider.id))
      .map((provider) => byokEngineId(provider.id))
    const configuredEngineProviders = configured.flatMap((id) => {
      if (engineModels.some((model) => model.providerID === id)) return [id]
      const byokID = `${id}-byok`
      return engineModels.some((model) => model.providerID === byokID) ? [byokID] : []
    })

    const resolveSelection = async (accountUsable: boolean, accountVerified: boolean) => {
      if (chainDisposed || seq !== chainSeq) return
      const current = composerModel()
      const baseCtx = {
        loggedIn: Boolean(platformAuthReady),
        accountUsable,
        platformProviderId: pid,
        configuredProviders: configuredEngineProviders,
        localKeyedByokProviders,
        // #679:`defaultPlatformModel` 必须真的传下去 —— 漏了它,平台自动默认会**静默消失**
        // (解析链已不再有任何兜底挑选,那是本票刻意去掉的)。
        catalog: {
          defaultModel: cat.data.defaultModel,
          defaultPlatformModel: cat.data.defaultPlatformModel,
          platformModels: cat.data.platformModels,
          byokProviders: cat.data.byokProviders,
        },
        engineModels,
      }
      // 平台当前选择只有在账户事实已验证后才可挂起；恢复窗口不把未知误写成业务否定。
      if (current) {
        if (current.providerID === pid && !accountVerified) return
        const verdict = checkSelectedModel(current, baseCtx)
        if (!verdict.ok) suspendComposerModel(verdict.reason)
        return
      }
      // #2000 新对话默认模型:设置读到了才解析(还没读到就先读一次),免得先落到自动默认上、设置回来也改不动了。
      const settings = settingsStore()
      if (!settings.value()) await settings.load()
      if (chainDisposed || seq !== chainSeq) return
      const resolved = resolveDefaultModel({ ...baseCtx, preferred: preferredModelRef(settings.value()?.models.newChat), accountVerified })
      if (resolved.kind !== "model") return
      if (sessionID) {
        const switched = await readState(modelContract.switch(sessionID, modelRefOf(resolved.model)))
        if (chainDisposed || seq !== chainSeq || props.sessionID?.() !== sessionID) return
        if (switched.status === "error") {
          setModelChainState("error")
          return
        }
      }
      applyDefaultComposerModel(resolved.model)
    }

    setModelChainState("ready")
    if (!platformAuthReady) await resolveSelection(false, !loggedIn)
    if (!platformAuthReady || chainDisposed || seq !== chainSeq) return
    await resolveSelection(false, false)
    if (chainDisposed || seq !== chainSeq) return

    void accountResolution?.then(async (resolution) => {
      if (chainDisposed || seq !== chainSeq || resolution.status === "superseded") return
      // 账户链判 failed(4xx / 契约不兼容)时不解析选择,但同样要能被之后取到的现值纠正。
      if (resolution.status === "ready") await resolveSelection(resolution.usable, true)
      if (chainDisposed || seq !== chainSeq) return
      reresolveAccount = (usable) => {
        if (chainDisposed || seq !== chainSeq) return
        const next = usable ? "ready" : "failed"
        if (platformPermission() === next || (platformPermission() !== "ready" && platformPermission() !== "failed")) return
        setPlatformPermission(next)
        void resolveSelection(usable, true)
      }
      // 清单还没回来时账户状态就已被取新的:链走完这一刻补上一次。
      const latest = accountSummary()
      if (latest) reresolveAccount(accountSummaryUsable(latest))
    })
  }

  createEffect(
    on(
      accountSummary,
      (next) => {
        if (next) reresolveAccount?.(accountSummaryUsable(next))
      },
      { defer: true },
    ),
  )

  createEffect(() => {
    authEpoch()
    modelRetryEpoch()
    const directory = props.directory()
    const sessionID = props.sessionID?.()
    if (!directory) {
      // #882:这里 supersede 之后**没有接替者**,在途的目录就绪等待只能靠取消收场。
      supersedeChain()
      setModelChainState("loading")
      return
    }
    void runModelChain(directory, sessionID)
  })

  const retryCurrentModel = () => {
    setModelChainState("loading")
    setModelRetryEpoch((value) => value + 1)
  }

  createEffect(() => {
    const state = modelChainState()
    if (state === "ready" || state === "error") setWaitSince(null)
    // 引擎换代把已就绪的链打回 recovering 时不发新请求(换代完成才重建链),这段等待从进入 recovering 起计。
    else if (state === "recovering") startWaitClock()
  })
  createEffect(() => {
    if (waitSince() === null) return
    const timer = setInterval(() => setClock(Date.now()), 1_000)
    onCleanup(() => clearInterval(timer))
  })
  /** 状态行:10s 内只说正在读;满 10s 说卡点并给「重试」;满 30s 加「重启引擎」。 */
  const modelWait = createMemo(() => {
    const since = waitSince()
    const state = modelChainState()
    if (since === null || (state !== "loading" && state !== "recovering")) return null
    const seconds = Math.max(0, Math.floor((clock() - since) / 1_000))
    return { seconds, restarting: runtimeUnavailable() }
  })

  /* #1557 AC5:平台目录**从未获取成功**(已应用版本为空)且最近一次刷新失败 ⇒ 输入框提示槽。有已应用旧版本时
     只在选择器弹层底部说明,输入框里什么都不出现。已应用版本只在有失败时才去读。 */
  const catalogFailure = createCatalogRefreshHealth()
  const [platformAppliedAt, setPlatformAppliedAt] = createSignal<string | null | undefined>(undefined)
  createEffect(() => {
    if (!catalogFailure().platform) return
    void window.api.models.catalog().then(
      (current) => !disposed && setPlatformAppliedAt(current.applied.platformFetchedAt),
      () => {},
    )
  })
  // 自带 Key 那份不进输入框:随包清单本身可用,只在选择器的自带 Key 分组头提示(AC5)。
  // `#2017`:启动短退避补试还没用完(`retrying`)时不抢先报错。
  const catalogSlotFailure = createMemo(() => {
    const failure = catalogFailure().platform
    return platformAppliedAt() === null && failure && !failure.retrying ? failure : null
  })

  onMount(() => {
    const unsubscribeCatalog = window.api.models.subscribeCatalog(() => setModelRetryEpoch(value => value + 1))
    // 登录态变化递增 epoch；路由 directory/sessionID 由上面的 effect 直接跟踪。
    let receivedInitialAuth = false
    const unsub = subscribeAuthState((state) => {
      const signature = authSignature(state)
      if (!receivedInitialAuth) {
        receivedInitialAuth = true
        lastAuthSignature = signature
        return
      }
      if (signature === lastAuthSignature) return
      lastAuthSignature = signature
      setAuthEpoch((value) => {
        markStartupTimeline("renderer.composer.auth_epoch.increment", {
          candidate: "B",
          epoch: value + 1,
          trigger: "auth-change",
        })
        return value + 1
      })
    })
    let receivedRuntimeState = false
    const unsubscribeRuntime = subscribeRuntimeRecovery((state) => {
      budgetHomeMarksForGeneration(state.generation)
      if (!receivedRuntimeState) {
        receivedRuntimeState = true
        if (state.status === "ready") return
      }
      if (state.status === "recovering") {
        setRuntimeUnavailable(true)
        runtimeGenerationEpoch++
        const interrupted = running() || sending()
        // Every respawn is structural (token renewal hot-applies credentials without one, REQ-236 `#1562`):
        // rebuild the chain and surface recovery.
        setModelChainState("recovering")
        // C7:引擎运行态是 typed live 通道的派生值(sessionDock.running),重启后随
        // session_status 自行归位 —— 本地只需复位在途提交并如实播报中断。
        if (interrupted) {
          markStartupTimeline("renderer.generation.interruption", {
            generation: state.generation,
            reason: state.reason,
          })
          setSending(false)
          pushToast({
            kind: "info",
            title: t("codepuppy.composer.generationInterrupted"),
            detail: t("codepuppy.composer.generationInterruptedDetail"),
          })
        }
        return
      }
      if (state.status === "failed") {
        setRuntimeUnavailable(true)
        setModelChainState("recovering")
        // #577 终态:引擎未通过健康线,不得当成 ready 唤醒(那是在已知失败下伪造恢复信号)。
        // 执行面保持关闭并显式进入恢复态;模型链自身的无上限封顶退避(#594)继续自证:
        // 引擎真实可达时 list 成功,链自然回 ready。
        return
      }
      // ready 与 injection-failed(#613)都证明引擎可达 —— 唤醒停跑的链不是伪造恢复信号;
      // 「配置未生效」的区分呈现归 picker 横幅(codepuppy-composer-model),不在唤醒面。
      setRuntimeUnavailable(false)
      modelRetryWakeup.wake("generation-ready")
      if (modelChainState() === "recovering") setModelRetryEpoch((value) => value + 1)
      accountRetryWakeup.wake("generation-ready")
    })
    const unsubscribeSse = subscribeSseReconnected(() => {
      // The bounded health/SSE self-probe is the recovery path when a generation-ready IPC event
      // is lost. A proven live transport may reopen the execution gate; otherwise the hidden
      // availability latch would stay closed even after the model chain recovered.
      setRuntimeUnavailable(false)
      modelRetryWakeup.wake("sse-reconnected")
      if (modelChainState() === "recovering") setModelRetryEpoch((value) => value + 1)
      accountRetryWakeup.wake("sse-reconnected")
    })
    onCleanup(() => {
      chainDisposed = true
      // #882:卸载必须取消在途的目录就绪等待 —— 它自己没有 deadline,没有取消就永远不结束。
      chainAbort.abort(new Error("composer unmounted"))
      unsub?.()
      unsubscribeRuntime()
      unsubscribeSse()
      unsubscribeCatalog()
      modelRetryWakeup.dispose()
      accountRetryWakeup.dispose()
    })
  })

  // DESIGN-desktop-execution-feedback §4.3:停止请求归原会话。按下即「正在停止」;停止回执之后等原会话不再生成才收起,
  // 停止确定失败时撤掉「正在停止」、停止按钮回来,用户仍可再停。
  const [stopping, setStopping] = createSignal<string | undefined>()
  const isStopping = () => stopping() !== undefined && stopping() === props.sessionID?.()
  createEffect(() => {
    const sid = stopping()
    if (sid && (props.sessionID?.() !== sid || !running())) setStopping(undefined)
  })
  const abort = async () => {
    const c = props.projects.sdk()
    const sid = props.sessionID?.()
    if (!c || !sid || stopping() === sid) return
    setStopping(sid)
    try {
      await abortUserTurn(props.sessionDock?.messages?.(), () => c.session.abort(sid))
    } catch {
      if (stopping() === sid) setStopping(undefined)
      pushToast({ kind: "error", title: t("codepuppy.composer.abortFailed") })
    }
  }

  const submit = async () => {
    if ((!text().trim() && reviewCommentList().length === 0 && !hasAttachedMedia()) || sending() || launchBusy() || !permissionHistoryReady()) return
    const dir = props.directory()
    if (!dir) {
      props.onNeedWorkspace?.()
      return
    }
    // #2000 F6:会话页输入框跨会话不重挂 —— 这次发送属于按下发送这一刻的会话,在途换了会话也不改投;落定后清草稿、
    // 复位发送态只对这一份草稿做,换走了就不碰换上来的那份。
    const submittedSessionID = props.sessionID?.()
    const epoch = draftEpoch
    const ownDraft = () => epoch === draftEpoch
    if (runtimeUnavailable()) {
      pushToast({ kind: "info", title: t("codepuppy.composer.modelStateReading"), detail: t("codepuppy.composer.modelStateDetail") })
      return
    }
    if (modelChainState() !== "ready") {
      pushToast({
        kind: modelChainState() === "error" ? "error" : "info",
        title: modelChainState() === "error" ? t("codepuppy.composer.modelStateFailed") : t("codepuppy.composer.modelStateReading"),
        detail: t("codepuppy.composer.modelStateDetail"),
      })
      return
    }
    const suspended = composerModelSuspended()
    if (suspended && !composerModel()) {
      pushToast({
        kind: "info",
        title: t("codepuppy.composer.currentModelUnavailable"),
        detail:
          suspended.reason === "needs-login"
            ? t("codepuppy.composer.currentModelLogin")
            : suspended.reason === "needs-credit"
              ? t("codepuppy.composer.currentModelCredit")
              : t("codepuppy.composer.currentModelChoose"),
      })
      return
    }
    // REQ-069 preflight:未登录 + 代理模型(或全无可用)→ 行内引导替代网关拒绝原文。
    // #595:Enter 直调 submit(不经 canSend),同一条纯核判据必须在这里也拦住不可执行的 BYOK。
    const block = preflightBlockReason(composerModel(), preflightCtx())
    if (block) {
      pushToast(
        block === "platform-needs-login"
          ? {
              kind: "info",
              title: t("codepuppy.composer.modelNeedsLogin"),
              detail: t("codepuppy.composer.modelNeedsLoginDetail"),
            }
          : block === "byok-not-registered"
            ? {
                kind: "info",
                title: t("codepuppy.composer.modelNotLoaded", { model: composerModel()?.name ?? "" }),
                detail: t("codepuppy.composer.modelNotLoadedDetail"),
              }
            : // #686:未就绪只能说「正在读取」—— 断言「引擎没有加载这个模型」是链 ready 之后才成立的
              // 结论。上面的 modelChainState 早退已覆盖本分支,这里是纵深:少了它,新增的 not-ready
              // 会静默落进下面的「没有可用模型」文案,又是一条编造的结论。
              block === "not-ready"
              ? {
                  kind: "info",
                  title: t("codepuppy.composer.modelStateReading"),
                  detail: t("codepuppy.composer.modelStateDetail"),
                }
              : {
                  kind: "info",
                  title: t("codepuppy.composer.noModel"),
                  detail: t("codepuppy.composer.noModelDetail"),
                },
      )
      return
    }
    const body = text().trim()
    // 斜杠命令走 session.command,不携带 parts —— 附件会被静默丢弃;如实拦下(C28),不装作发出去了。
    if (attachments().length > 0 && body.startsWith("/")) {
      pushToast({ kind: "info", title: t("codepuppy.composer.commandNoAttachments"), detail: t("codepuppy.composer.commandNoAttachmentsDetail") })
      return
    }
    // #884:档位/只读档在这里**定格**。它们是模块级 signal(所有渲染面共用一份),而 home 的
    // `await startChat(...)` 之后还要把这条消息的档位登记给新会话 —— 中途用户完全可能点侧栏进另一个
    // 会话,那时 signal 已经是**那个会话**的值。续行再读一次 signal,登记的就是别人的档位:
    // 第一条确实以只读发出去了,进了新会话却显示「请求审批」,第二条也真的不再带 codepuppy-readonly。
    // 一份快照,构造请求与两处 seed 都用它。
    const submittedAgent = composerAgent()
    const submittedPerm = composerPerm()
    // #891:新会话的身份 server 段也在这里定格 —— 与档位同理,`await startChat(...)` 之后用户可能
    // 已经切了 server,那时读到的 key 属于别人。
    const submittedServerKey = props.serverKey?.()
    // `#1958`:评论在这里一次拍下 —— 认领快照 `(id, revision)` 与它对应的评论;序列化、审核与发送成功后的
    // 清除都只用这一份。发送等待期间新写或改过的评论不在快照里,清除时保留。
    const commentsKey = reviewCommentsKey()
    const claim = commentsKey ? sessionReviewComments.claim(commentsKey) : []
    const commentBlock = reviewCommentBlock()
    const req = buildPromptRequest({
      text: body,
      extraParts: [
        ...buildMentionParts(body, dir, mentions()),
        ...buildAttachmentParts(attachments()),
        // 一个非 synthetic 文本 part,经 toPrompt 拼在用户正文之后,不移动提及的位置。
        ...(commentBlock ? [{ type: "text", text: commentBlock }] : []),
      ],
      model: composerModel(),
      effort: composerEffortSel(),
      perm: submittedPerm,
      agent: submittedAgent,
    })
    // #1560(REQ-236 §2.8):只有用户显式选的模型才随消息/命令发出 —— 它压过 agent 与命令自带的推荐模型;
    // 没显式选时不带,推荐模型照旧作默认。与档位同理在这里定格。
    const submittedExplicitModel = composerModelExplicit() ? req.model : undefined
    const submissionGeneration = runtimeGenerationEpoch
    const interrupted = () => submissionGeneration !== runtimeGenerationEpoch
    submittedText = text() // 已提交文本快照(在途未编辑判据)
    // 按下这一刻的整份内容:受理后只清它;等待期间新写 / 新附上的属于新草稿,不被旧回执拿走(DESIGN §4.3)。
    const submittedContent: LaunchContent = { text: text(), mentions: mentions(), attachments: attachments() }
    // 重挂过的输入框接手草稿所有者那一份首发关联(在途的上一个实例可能已经写过它)。
    const kept = untrack(launch)
    if (launchKey) {
      homePendingSession = kept?.session
      pendingSubmission = kept?.submission
    }
    // REQ-085(#259):服务器与目录都不变才复用上一次的会话落点——换了任一个等于放弃它,老实重建。
    // DESIGN-desktop-execution-feedback §4.3:新会话的 id 在按下这一刻铸好;没确认建成时再发仍用它(引擎按 id 回用)。
    const homeSession: LaunchSession | undefined =
      props.mode !== "home"
        ? undefined
        : homePendingSession && homePendingSession.serverKey === submittedServerKey && homePendingSession.directory === dir
          ? homePendingSession
          : { serverKey: submittedServerKey, directory: dir, sessionID: mintSessionID(), created: false }
    const reuseSessionID = homeSession?.created ? homeSession.sessionID : undefined
    // 这次提交的身份在按下这一刻定下(内容与落点不变再发 = 同一 messageID,`#1918`),首页与会话页同一份。
    const submission = promptSubmission(pendingSubmission, {
      directory: dir,
      sessionID: homeSession ? homeSession.sessionID : submittedSessionID,
      snapshot: { text: body, parts: req.parts, agent: req.agent, ...v1PromptModelFields(submittedExplicitModel) },
    })
    const sendOptions = { messageID: submission.messageID, agent: req.agent, model: req.model }
    // DESIGN-desktop-execution-feedback §4.6:按下发送这一刻(气泡同一拍上屏);结局另记 renderer.send.settled。
    markStartupTimeline("renderer.send.submitted", { mode: props.mode, messageID: submission.messageID })
    const settled = (outcome: "admitted" | "ambiguous" | "definite" | "interrupted", reason?: string) =>
      markStartupTimeline("renderer.send.settled", { mode: props.mode, messageID: submission.messageID, outcome, ...(reason ? { reason } : {}) })
    // 发送即上屏(0 ms):会话空闲时这一条就是新回合 —— 按下这一刻进时间线,任何一条没确认受理的出口都撤回它(finally)。
    // 会话在跑时它进排队区(那里自己显示),不在时间线末尾另造一条,也不熄掉正在跑的回合。
    let unstage =
      props.mode === "session" && submittedSessionID && !props.sessionDock?.running()
        ? stageSend(submittedSessionID, req.parts, { ...sendOptions, command: !!routeSlash(body) })
        : undefined
    // 首页 / 新对话首发:会话还没建,刚发出的那条先交给宿主页;建好会话后 startChat 以同一 messageID 接手。
    const preview = props.mode === "home" ? previewSend(req.parts, sendOptions) : undefined
    let homePreview = !!preview && !!props.onHomeSending
    if (homePreview) props.onHomeSending?.(preview)
    // 受理后这次发送不再把输入框里的文字写回本机留存(卸载了的实例尤其不能,见 finally)。
    let admittedNow = false
    // I-18:按下发送即清掉本机留存的草稿;没确认受理时在 finally 写回。
    const persistKey = draftPersistKey()
    if (persistKey) persistComposerDraft(persistKey, "")
    // 首发:在第一个 await(本机内容审核)之前就记成「在路上」—— 审核期间切走,卸载时由草稿所有者代管原文与附件,
    // 重挂的输入框也不会再发一次;审核拦下或别的原因没走到下面登记这次提交时,在 finally 退回原来的状态(AC-05)。
    const launchPhaseBefore = kept?.phase
    let launchRegistered = false
    if (launchKey) updateLaunch(launchKey, { phase: "sending" })
    setSending(true)
    try {
      // REQ-160 AC2(`#1353`):发给引擎之前,先在本机对着已同步的违规关键词表查一遍。
      //
      // **这里是整个产品里有人在看的唯一发送入口**:首页的 `projects.startChat(...)`、会话页的
      // `c.session.promptAsync(...)`、斜杠命令的 `c.session.command(...)`、时间线「编辑重发」
      // (它只把正文回填进这个输入框,发送仍走这里)四条路都从这一行下面分出去。所以这一问
      // 放在分叉**之前**,而不是逐个入口各查一遍 —— 将来新增第五条分支默认被罩住。
      //
      // 查的是 `body`,与服务端入库复判读的是同一段:mention 产生的是 `agent`/`file` part、
      // 附件是字节,都不是 text part,而服务端 `partsText` 只取 text part
      // (main/chat-archive-turn.ts:141)。
      //
      // 这不是安全边界:它跑在用户自己的机器上、可以被绕过,留证的权威在服务端。词表没同步
      // 下来或读不到时 `check` 回 false —— 不拦也不提示(已批稿 §3「不出现」一行)。
      // `#1958`:审核的是**真正发出去**的那段。所以先定这条走哪条路(只读:查命令目录):会话页里
      // 目录有这条斜杠命令 ⇒ 走 session.command,不带评论,只审命令本身,评论原样留着;否则评论块
      // 随正文发出,审正文加评论块(toPrompt 以换行拼接文本 part)。
      const slash = props.mode === "session" ? routeSlash(body) : null
      const slashSdk = slash ? props.projects.sdk() : undefined
      const matchedCommand =
        slash && slashSdk ? (await slashSdk.catalog.commands(dir).catch(() => undefined))?.find((x) => x.name === slash.name) : undefined
      if (interrupted()) return
      const sentComments = matchedCommand ? undefined : commentBlock
      if (await window.api.moderation.check(sentComments ? `${body}\n${sentComments}` : body)) {
        if (ownDraft()) setBlockedSend({ body, comments: sentComments })
        return
      }
      await whenSettled(submittedServerKey, dir)
      if (interrupted()) return
      if (props.mode === "home" && homeSession) {
        const seed: LaunchSeed = {
          serverKey: submittedServerKey,
          directory: dir,
          agent: submittedAgent,
          perm: submittedPerm,
          ...(submittedExplicitModel ? { explicitModel: submittedExplicitModel } : {}),
        }
        // 上一次回执没拿到的同一次提交:先按原会话、原 messageID 只读核实,读到了直接进会话 —— 不切模型、不再 POST。
        const recheck = kept?.phase === "unconfirmed" && kept.submission === submission
        pendingSubmission = submission
        homePendingSession = homeSession
        launchRegistered = true
        updateLaunch(launchKey, {
          session: homeSession,
          submission,
          submitted: submittedContent,
          seed,
          preview,
          phase: recheck ? "verifying" : "sending",
          admitted: undefined,
        })
        if (recheck) {
          if (await verifyLaunch(homeSession, submission.messageID)) {
            admittedNow = true
            homePreview = false
            settled("admitted", "verified")
            handOffLaunch(homeSession.sessionID, seed, submittedContent)
            return
          }
          updateLaunch(launchKey, { phase: "sending" })
        }
        const started = await props.projects.startChat(dir, body, req.parts.slice(1), {
          messageID: submission.messageID,
          model: req.model,
          explicitModel: submittedExplicitModel,
          agent: req.agent,
          perm: submittedPerm,
          existingSessionID: reuseSessionID,
          sessionID: homeSession.sessionID,
          onSessionCreated: (createdId) => {
            // 建好会话后记下:下次在同一会话上重发仍是同一份提交、同一 messageID(提交快照的会话段随之回填)。
            homePendingSession = { ...homeSession, sessionID: createdId, created: true }
            if (pendingSubmission === submission) pendingSubmission = { ...submission, sessionID: createdId }
            keepLaunch()
          },
        })
        if (!("sessionID" in started)) {
          // 未确认受理:草稿与 messageID 都留着,用户再按发送即同 id 幂等重发(不自动重发)。换血打断时同样保留
          // 原会话与提交身份 —— 重试回到原会话只读对账。只有会话真的没了才放弃它。
          if (started.kind === "definite" && started.error === "session-not-found") homePendingSession = undefined
          keepLaunch()
          // 回执没拿到 ≠ 没受理(DESIGN §4.3):先按原会话、原 messageID 只读核实一次,读到了就照常进会话。
          if (started.kind === "ambiguous" && !interrupted()) {
            updateLaunch(launchKey, { phase: "verifying" })
            if (await verifyLaunch(homeSession, submission.messageID)) {
              admittedNow = true
              homePreview = false
              settled("admitted", "verified")
              handOffLaunch((homePendingSession ?? homeSession).sessionID, seed, submittedContent)
              return
            }
          }
          // 核实也没读到(或换血打断):待核实,下次按发送 / 重新进来先核实;明确未受理:走既有可编辑恢复。
          updateLaunch(launchKey, { phase: started.kind === "ambiguous" ? "unconfirmed" : undefined, preview: undefined })
          settled(interrupted() ? "interrupted" : started.kind, started.kind === "ambiguous" ? started.cause : started.error)
          // 换血打断的那一次已由恢复提示说明;待核实的那一次由输入框上方的状态说明,都不再叠一条发送失败。
          if (!interrupted() && started.kind === "definite") pushToast({ kind: "error", title: t("codepuppy.composer.sendFailed") })
          return
        }
        // 引擎已确认受理:这是事实,换血不撤回它 —— 照常清草稿、进入会话,否则用户再按一次就是重复发送。
        admittedNow = true
        settled("admitted")
        homePreview = false // 跳进会话页,刚发出的那条由会话时间线接手(同一 messageID),不撤。
        handOffLaunch(started.sessionID, seed, submittedContent)
        return
      }
      // session 模式
      const c = props.projects.sdk()
      const sid = submittedSessionID
      if (!c || !sid) {
        pushToast({ kind: "error", title: t("codepuppy.composer.sessionPending") })
        return
      }
      await setSessionNetworkTier({ serverKey: submittedServerKey, directory: dir, sessionID: sid }, submittedPerm)
      if (interrupted()) return
      if (slash) {
        // 命令目录在审核之前已经查过(见上):这里只用那次的结果,不再查第二遍。
        const matched = matchedCommand
        if (matched) {
          // REQ-236 E5:命令带档位 agent(与普通发送同一张表);缺席时引擎以默认助手运行,档位被绕过。
          const tier = tierAgent(submittedPerm)
          const commanded = await c.session
            .command(sid, { command: slash.name, arguments: slash.args, ...(tier ? { agent: tier } : {}), ...v1CommandModelFields(submittedExplicitModel) })
            .then((reply) => ({ reply, failed: false }), () => ({ reply: undefined, failed: true }))
          if (interrupted()) return
          if (commanded.failed) {
            pushToast({ kind: "error", title: t("codepuppy.composer.commandFailed") })
            return
          }
          unstage = undefined
          // REQ-125 C7:send 当下捕获命令来源(上游不保留);assistant messageID 用于时间线对齐。
          // E3/E4:来源只读 `/command` 响应里注册方声明的 `source`(基线 §6/T3 禁从名字反推);
          // 声明缺席/非法 → 不带 source,chip 回通用形。
          const assistantMessageID = commanded.reply?.info.id
          const slashSource = slashSourceOf(matched)
          props.sessionDock?.onSlashCommand?.({
            sessionID: sid,
            directory: dir,
            command: slash.name,
            arguments: slash.args,
            ...(typeof assistantMessageID === "string" && assistantMessageID ? { assistantMessageID } : {}),
            ...(slashSource ? { source: slashSource } : {}),
          })
          admittedNow = true
          if (ownDraft() && sameLaunchContent({ text: text(), mentions: mentions(), attachments: attachments() }, submittedContent)) {
            setText("")
            setMentions([])
          }
          return
        }
      }
      // #652(owner 裁决 2026-07-28):会话内发送回到与首页 startChat 完全同一条 v1 路径
      // (session.promptAsync)。REQ-125 C7 曾把「后续消息」改路由到 v2 durable 队列
      // (c.v2.session.prompt),于是同一个会话里第一条走旧引擎、第二条起走新引擎 ——
      // 而新引擎那条链拿不到 provider 凭证(全库受理 8 次、started 8 次、failed 8 次,零成功),
      // 表现为「只能发第一条」。更根本的是:新引擎(上游 packages/core)**没有 MCP 运行时**,
      // 也**没有 alpha ext 插件的钩子挂载点**(tool.execute.before/after、
      // experimental.chat.system.transform),而 alpha 的整个主权层 —— 云搜索、kill switch、
      // prompt 接管、工厂拒绝、skill 注入 —— 全建在旧引擎的钩子上。「一半迁移」才是半成品;
      // 回到单一代次是干净状态。迁移推迟到上游补齐 MCP 与插件钩子之后,另立需求。
      //
      // 档位随每条消息走(v1 PromptInput.agent,与 startChat 同一个字段):v1 引擎不读会话的
      // agent 列(SessionPrompt.createUserMessage 只认 input.agent,缺省即引擎默认档),
      // 因此 v2 的档位协议(switchAgent 落会话档 + 权威实时读 + CAS 回滚 + 本地推送账本)
      // 随 v2 发送一起退役 —— 留着它只会在每次发送前多两次网络往返,并把「读不到会话档」
      // 变成一个新的发送拦截点。
      //
      // `#1932`(§4.7)/ #2000:投递方式取设置「回答进行中继续发送」—— 排队(默认)= 忙时排在上一回合的终稿之后,
      // 插入 = 下一步边界就带进正在进行的回答。客户端不按自己猜的忙闲改投递:空闲时两种都由引擎在空闲边界立即取走
      // (引擎的判据,core session.prompt 受理后 wake,空闲边界先取 steer 再取 queue)。
      // `#1918`:草稿只在引擎确认受理(含歧义失败后的只读对账确认)之后清除。
      pendingSubmission = submission
      const sent = await c.session.promptAsync(sid, {
        messageID: submission.messageID,
        delivery: settingsStore().value()?.general.followup ?? "queue",
        parts: req.parts as never,
        ...(req.agent ? { agent: req.agent } : {}),
        ...v1PromptModelFields(submittedExplicitModel),
      })
      if (!sent.admitted) {
        settled(interrupted() ? "interrupted" : sent.failure.kind, sent.failure.kind === "ambiguous" ? sent.failure.cause : sent.failure.error)
        if (!interrupted()) pushToast({ kind: "error", title: t("codepuppy.composer.sendFailed") })
        return
      }
      settled("admitted")
      unstage = undefined
      // `#1958`:只清发送那一刻拍下、且此后没被改过的评论;失败或中断走不到这里,评论保留可再发。
      if (commentsKey) sessionReviewComments.consume(commentsKey, claim)
      admittedNow = true
      if (!ownDraft()) return
      // 引擎已确认受理:换血打断也照常清草稿(受理是事实;留着草稿,再按一次就是重复发送)。只清按下发送那一份 ——
      // 等待期间新写 / 新附上的是下一条草稿,不被这条的回执拿走(DESIGN-desktop-execution-feedback §4.3)。
      pendingSubmission = undefined
      setBlockedSend(undefined)
      if (sameLaunchContent({ text: text(), mentions: mentions(), attachments: attachments() }, submittedContent)) {
        setText("")
        setMentions([])
        setAttachments([])
      }
      // 忙态由 live status typed 通道驱动,这里不再乐观置位。
    } catch {
      if (!interrupted()) pushToast({ kind: "error", title: t("codepuppy.composer.sendFailed") })
    } finally {
      if (launchKey && !launchRegistered) updateLaunch(launchKey, { phase: launchPhaseBefore })
      unstage?.()
      if (homePreview) props.onHomeSending?.(undefined)
      if (ownDraft()) {
        setSending(false)
        submittedText = undefined // 落定后复位:成功已清空、失败保留,此后一律按草稿捕获
        // 没发出去(文字还留在输入框):写回本机留存;发出去了文字已清空,这里写的是空串 = 不留。
        // 已卸载的实例受理之后不写回(它手里那份已由交接清理或移交,写回 = 重载后复活已发出的文字)。
        if (persistKey && persistKey === draftPersistKey()) persistComposerDraft(persistKey, disposed && admittedNow ? "" : text())
      }
    }
  }

  const onKey = (e: KeyboardEvent) => {
    if (auto.onKeyDown(e)) return
    // REQ-073:Shift+Tab 切换计划模式(Codex 同款;压 agent 的权限档下不切换 —— 模式本就不生效,`#1413`)
    if (e.key === "Tab" && e.shiftKey && !isImeComposing(e)) {
      e.preventDefault()
      if (!permLocksAgent(composerPerm())) setComposerAgent(composerAgent() === "plan" ? null : "plan")
      return
    }
    if (e.key === "Enter" && !e.shiftKey && !isImeComposing(e)) {
      e.preventDefault()
      void submit()
    }
  }

  return (
    // a-ui 作用域类保持随组件走:home 与 session 宿主布局各异,自带作用域才能保证焦点圈治理
    // (.a-ui .a-chip:focus…)与基础排版在任何挂点一致(用户报障 2026-07-07 的固化教训)。
    <div class="a-ui a-comp-wrap" data-codepuppy-composer-wrap={props.mode}>
    <div
      class="a-ui a-comp"
      data-codepuppy-composer={props.mode}
      data-empty={text().trim() ? undefined : ""}
      data-approval={approvalPending() ? "" : undefined}
      data-drag={dragOver() ? "" : undefined}
      onClick={stop}
      onDragOver={(e) => {
        if (!hasDragFiles(e)) return
        e.preventDefault()
        setDragOver(true)
      }}
      onDragLeave={(e) => {
        // 只在真正离开 composer 树时熄灭(进入子元素也会触发 dragleave)
        if (!(e.relatedTarget instanceof Node) || !e.currentTarget.contains(e.relatedTarget)) setDragOver(false)
      }}
      onDrop={(e) => {
        if (!hasDragFiles(e)) return
        e.preventDefault()
        setDragOver(false)
        void addFiles(e.dataTransfer?.files)
      }}
    >
      <input
        ref={fileInputRef}
        type="file"
        accept={ATTACH_ACCEPT}
        multiple
        style={{ display: "none" }}
        onChange={(e) => {
          void addFiles(e.currentTarget.files)
          e.currentTarget.value = "" // 允许再次选择同一文件
        }}
      />
      <ComposerAttachmentStrip
        attachments={attachments()}
        reading={attachmentReads() > 0}
        imageRoute={imageRoute()}
        onRemove={removeAttachment}
        onRetry={retryAttachment}
      />
      {/* `#1958`:审查行内评论的上下文条 —— 点标签回到审查面的那一行,点叉删掉这条评论。 */}
      <Show when={reviewCommentList().length > 0}>
        <div class="a-comp-cmts" role="list" aria-label={t("codepuppy.review.commentList", { count: reviewCommentList().length })}>
          <For each={reviewCommentList()}>
            {(comment) => (
              <span
                class="a-comp-cmt"
                role="listitem"
                data-review-comment-chip={comment.id}
                data-outdated={reviewOutdated(comment) ? "" : undefined}
              >
                <AttachmentChip
                  name={reviewCommentChipLabel(comment)}
                  icon="message"
                  size={reviewOutdated(comment) ? t("codepuppy.review.commentOutdated") : undefined}
                  onSelect={
                    props.sessionDock?.selectReviewComment
                      ? () => props.sessionDock!.selectReviewComment!(comment, reviewOutdated(comment))
                      : undefined
                  }
                  onRemove={() => removeReviewComment(comment.id)}
                />
              </span>
            )}
          </For>
        </div>
      </Show>
      <textarea
        ref={taRef}
        class="a-comp-input"
        rows="1"
        placeholder={placeholder()}
        aria-label={placeholder()}
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={auto.open()}
        aria-controls={auto.listboxId}
        aria-activedescendant={auto.activeDescendant()}
        value={text()}
        onInput={(e) => {
          setText(e.currentTarget.value)
          // `#1353`:输入框一改,「这条消息没有发出去」就该消失 —— 用户已经在动手改了。
          setBlockedSend(undefined)
          auto.onInput()
        }}
        onKeyDown={onKey}
        onPaste={(e) => {
          const files = e.clipboardData?.files
          if (files && files.length > 0) {
            e.preventDefault() // 图片/PDF 粘贴进附件通道;纯文本粘贴不受影响
            void addFiles(files)
          }
        }}
        onCompositionStart={() => setComposing(true)}
        onCompositionEnd={() => setComposing(false)}
      />
      {/* #1557 AC6:文字区之下、工具栏之上这一槽一次只放一条,按序取第一条成立的:
          发送被拦 > 模型状态行(含失败的红色一句)> 自带 Key 节点未加载 > 平台目录未获取。 */}
      <Switch>
        {/* REQ-160 AC2(`#1353`)· 已批稿 2026-09-19-req160-send-blocked-notice/frame.html:
            琥珀而不是红 —— 红在这条槽里已经有确定的含义(系统这会儿不行、请重试),而这一条不是
            系统坏了,是这句话要改一下。无图标、无按钮、无关闭叉。 */}
        <Match when={sendBlocked()}>
          <div class="a-comp-send-blocked" role="alert" data-codepuppy-composer-blocked="true">
            <span class="a-comp-send-blocked-fact">{t("codepuppy.composer.sendBlocked")}</span>
            <span class="a-comp-send-blocked-why">{t("codepuppy.composer.sendBlockedWhy")}</span>
          </div>
        </Match>
        {/* DESIGN-desktop-execution-feedback §4.3 · 样张 #conversation「新会话首发核实」:回执没拿到不是发送失败。 */}
        <Match when={launchNotice()}>
          {(phase) => (
            <div class="a-comp-model-status" role="status" data-codepuppy-launch={phase()}>
              <Show when={phase() === "verifying"}>
                <span class="a-comp-model-spin" aria-hidden="true" />
              </Show>
              <span class="a-comp-model-status-tx">
                {phase() === "verifying" ? t("codepuppy.composer.launchVerifying") : t("codepuppy.composer.launchUnconfirmed")}
              </span>
            </div>
          )}
        </Match>
        <Match when={modelChainState() === "error"}>
          <div class="a-comp-model-alert" role="alert">
            <span>{t("codepuppy.composer.modelChainFailed")}</span>
            <button type="button" onClick={retryCurrentModel}>
              {t("codepuppy.common.retry")}
            </button>
          </div>
        </Match>
        {/* #1557 AC1/AC2/AC4 · 批准稿 2026-10-30-req236-model-status §一:等待不是错误,用中性色。
            秒数 aria-hidden —— 读屏只在说明与按钮变化时播报,不每秒播报。 */}
        <Match when={modelWait()}>
          {(wait) => (
            <div class="a-comp-model-status" role="status" data-codepuppy-model-wait={wait().seconds >= 10 ? "stuck" : "reading"}>
              <span class="a-comp-model-spin" aria-hidden="true" />
              <span class="a-comp-model-status-tx">
                <Show when={wait().seconds >= 10} fallback={t("codepuppy.composer.modelStatusReading")}>
                  <b>{wait().restarting ? t("codepuppy.composer.engineRestarting") : t("codepuppy.composer.engineNotResponding")}</b>
                  <span class="a-comp-model-status-n" aria-hidden="true">
                    {t("codepuppy.composer.waitedSeconds", { seconds: wait().seconds })}
                  </span>
                </Show>
              </span>
              <Show when={wait().seconds >= 10}>
                <span class="a-comp-model-status-acts">
                  <button type="button" onClick={retryCurrentModel}>
                    {t("codepuppy.common.retry")}
                  </button>
                  <Show when={wait().seconds >= 30}>
                    {/* 恢复页「重试本地引擎」(RECOVERY_ACTIONS.retryEngine)的同一组效果。 */}
                    <button type="button" onClick={() => void window.api.recovery.retryEngine()}>
                      {t("codepuppy.composer.restartEngine")}
                    </button>
                  </Show>
                </span>
              </Show>
            </div>
          )}
        </Match>
        {/* #595:发送门因「引擎没有这个直连节点」而关闭时,必须常驻如实说明 ——
            按钮已 disabled,toast 点不出来,不说等于静默失败。选择本身照旧保留。
            #686:不再在这里补一道 ready —— 判据自己就不会在未就绪时给出这个结论。 */}
        <Match when={byokNotRegistered()}>
          <div class="a-comp-model-alert" role="status">
            <span>{t("codepuppy.composer.modelNotLoaded", { model: composerModel()?.name ?? "" })}</span>
            <span>{t("codepuppy.composer.modelNotLoadedDetail")}</span>
            <button type="button" onClick={retryCurrentModel}>
              {t("codepuppy.common.retry")}
            </button>
          </div>
        </Match>
        {/* #1557 AC5 · 批准稿 §二 A:中性色 —— 发送没有被拦,自带 Key 的模型照常能发。 */}
        <Match when={catalogSlotFailure()}>
          {(failure) => (
            <div class="a-comp-model-status" role="status" data-codepuppy-catalog-unavailable={failure().code}>
              <svg class="a-comp-model-status-ic" viewBox="0 0 16 16" aria-hidden="true">
                <circle cx="8" cy="8" r="6.25" />
                <path d="M8 7.25v3.5M8 5.25v.01" />
              </svg>
              <span class="a-comp-model-status-tx">
                <b>{t("codepuppy.model.catalogUnavailable")}</b> · {catalogFailureReason(failure().code)}
              </span>
              <span class="a-comp-model-status-acts">
                <button type="button" onClick={retryCatalogRefresh}>
                  {t("codepuppy.common.retry")}
                </button>
              </span>
            </div>
          )}
        </Match>
      </Switch>
      <div class="a-comp-bar">
        <AddButton expanded={auto.assembleOpen("plus")} onOpen={() => auto.toggleAssemble("plus")} />
        <PermChip picker={permPicker} />
        <PlanChip />
        <MoreChip
          picker={permPicker}
          onSelect={selectComposerModel}
          modelChainReady={() => modelChainState() === "ready" && !runtimeUnavailable()}
        />
        <div class="a-comp-grow" />
        {/* 上下文圆环 + 本次带入了什么(AC-12;features/memory 的 ContextMeter,数据来自 main 读引擎会话)。首页无会话,不渲染。 */}
        <ContextMeter session={contextSession()} refreshKey={running()} onCompact={compactSession} />
        <ModelChip
          contract={modelContract}
          directory={props.directory}
          onSelect={selectComposerModel}
          onRetryCurrent={retryCurrentModel}
          modelChainReady={() => modelChainState() === "ready" && !runtimeUnavailable()}
          onNeedWorkspace={props.onNeedWorkspace}
          hasWorkspace={hasWorkspace}
          brand={() => modelBrandOf(composerModel(), modelCatalog())}
          registerOpen={registerModelPicker}
        />
        <EffortChip
          contract={modelContract}
          directory={props.directory}
          onSelect={selectComposerModel}
          onRetryCurrent={retryCurrentModel}
          modelChainReady={() => modelChainState() === "ready" && !runtimeUnavailable()}
        />
        <Show
          when={running()}
          fallback={
            <Tooltip label={launchNotice() === "verifying" ? t("codepuppy.composer.verifying") : t("codepuppy.composer.send")}>
              <button
                class="a-comp-send"
                data-ready={canSend() ? "" : undefined}
                disabled={!canSend()}
                aria-busy={launchNotice() === "verifying" ? "true" : undefined}
                onClick={() => void submit()}
                aria-label={launchNotice() === "verifying" ? t("codepuppy.composer.verifying") : t("codepuppy.composer.send")}
              >
                <Show when={launchNotice() === "verifying"} fallback={<ArrowUp />}>
                  <Icon name="loader" size={14} class="spin" />
                </Show>
              </button>
            </Tooltip>
          }
        >
          <Tooltip label={isStopping() ? t("codepuppy.composer.stopping") : t("codepuppy.composer.stopGenerating")}>
            <button
              class={isStopping() ? "a-comp-send" : "a-comp-send a-comp-stop"}
              data-ready={isStopping() ? undefined : ""}
              data-stopping={isStopping() ? "" : undefined}
              disabled={isStopping()}
              aria-busy={isStopping() ? "true" : undefined}
              onClick={() => void abort()}
              aria-label={isStopping() ? t("codepuppy.composer.stopping") : t("codepuppy.composer.stopGenerating")}
            >
              <Show when={isStopping()} fallback={<StopSquare />}>
                <Icon name="loader" size={14} class="spin" />
              </Show>
            </button>
          </Tooltip>
        </Show>
      </div>
    </div>
    <ComposerTray
      project={
        props.workspaceChip ?? (
          <span class="a-tray-btn a-tray-static" data-tray="project">
            <FolderGlyph />
            {workspaceLabel(visibleWorkspaces(props.projects.store.projects), props.directory())}
          </span>
        )
      }
      filesOpen={auto.assembleOpen("files")}
      onFiles={() => auto.toggleAssemble("files")}
      onPlugins={() => setExtHubOpen(true)}
    />
    <auto.Menu />
    <PermConfirmDialog picker={permPicker} />
    </div>
  )
}

function attachmentReason(reason: string) {
  if (reason.startsWith("最多")) return t("codepuppy.composer.attachmentCountExceeded", { count: ATTACH_MAX_COUNT })
  return reason
}
