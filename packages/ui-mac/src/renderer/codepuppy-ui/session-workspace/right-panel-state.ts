import { batch, createSignal } from "solid-js"
import { railFits, setSidebarAutoCollapsed, sidebarAutoCollapsed, sidebarCollapsed, sidebarFits } from "../../sidebar/sidebar-state"

// 右栏开合 —— 全应用唯一一份(首页与对话页共用同一块右栏的开关)。
//
// 对外接缝(顶栏右侧那颗「右栏」开关用它):
//   - `rightPanelOpen()`        当前是否展开(aria-pressed / aria-expanded 读它)
//   - `toggleRightPanel()`      切换
//   - `setRightPanelOpen(open)` 显式设置
// 右栏本体(会话页 `SessionWorkspaceShell` 的 rail、首页 `HomeRightPanel`)只读这一个信号;
// 「当前停在哪一页」属于各自的 rail,不在这里。默认收起(冻结稿 #session / #home 的默认态)。
//
// #2000:窗口窄到放不下右栏(对话列要留够最小宽度)时右栏临时收起,窗口够宽就回来;用户的开合不改。外壳每次窗口宽度变了
// 调 `fitColumnsToWindow`。用户自己开合时清掉这层临时收起 —— 他点开的就开;打开时左栏放不下就由左栏临时让位,关上时左栏
// 放得下就回来。
const [open, setOpen] = createSignal(false)
const [autoHidden, setAutoHidden] = createSignal(false)

export const rightPanelOpen = () => open() && !autoHidden()

export function setRightPanelOpen(next: boolean): void {
  batch(() => {
    setAutoHidden(false)
    setOpen(next)
    if (next && !sidebarCollapsed() && !railFits(true)) setSidebarAutoCollapsed(true)
    if (!next && sidebarFits()) setSidebarAutoCollapsed(false)
  })
}

export function toggleRightPanel(): void {
  setRightPanelOpen(!rightPanelOpen())
}

/**
 * 用户在对话里亲手开合了左栏(⌘B、菜单、⌘K 都走外壳的同一条命令)—— 最近一次亲手的操作说了算:
 * 打开左栏而两栏放不下,右栏临时让位;收起左栏而右栏是为它让的位、现在放得下,右栏回来。
 */
export function sidebarToggledByHand(shown: boolean): void {
  if (shown && rightPanelOpen() && !railFits(true)) setAutoHidden(true)
  if (!shown && autoHidden() && open() && railFits(false)) setAutoHidden(false)
}

/**
 * 窗口宽度从 `previous` 变成 `width`(挂上时 `previous` 缺席)。
 * - 变窄:哪一栏的地方**刚好跨过**界线就收哪一栏,两栏都开着时右栏先收。用户在放不下的窗口里亲手开的栏,
 *   只有地方再变小跨过界线时才收 —— 变宽、或在界线以下小幅变化都不动它。
 * - 有地方就放回自动收起的那一栏:右栏开着时,左栏要两栏都放得下才回来;右栏按左栏此刻在不在判断。
 */
export function fitColumnsToWindow(width: number, previous: number | undefined): void {
  const was = (fits: (viewport: number) => boolean) => previous === undefined || fits(previous)
  let sidebar = !sidebarCollapsed()
  let rail = rightPanelOpen()
  let sidebarFolded = sidebarAutoCollapsed()
  let railFolded = autoHidden()
  if (rail && !railFits(sidebar, width) && was((viewport) => railFits(sidebar, viewport))) {
    rail = false
    railFolded = true
  }
  if (sidebar && !sidebarFits(width) && was(sidebarFits)) {
    sidebar = false
    sidebarFolded = true
  }
  if (sidebarFolded && !sidebarCollapsed(false) && sidebarFits(width) && (!rail || railFits(true, width))) {
    sidebar = true
    sidebarFolded = false
  }
  if (railFolded && open() && railFits(sidebar, width)) railFolded = false
  batch(() => {
    setSidebarAutoCollapsed(sidebarFolded)
    setAutoHidden(railFolded)
  })
}
