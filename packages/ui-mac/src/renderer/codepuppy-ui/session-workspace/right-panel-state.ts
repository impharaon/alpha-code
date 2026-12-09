import { batch, createSignal } from "solid-js"
import { railFits, setSidebarAutoCollapsed, sidebarCollapsed, sidebarFits } from "../../sidebar/sidebar-state"

// 右栏开合 —— 全应用唯一一份(首页与对话页共用同一块右栏的开关)。
//
// 对外接缝(顶栏右侧那颗「右栏」开关用它):
//   - `rightPanelOpen()`        当前是否展开(aria-pressed / aria-expanded 读它)
//   - `toggleRightPanel()`      切换
//   - `setRightPanelOpen(open)` 显式设置
// 右栏本体(会话页 `SessionWorkspaceShell` 的 rail、首页 `HomeRightPanel`)只读这一个信号;
// 「当前停在哪一页」属于各自的 rail,不在这里。默认收起(冻结稿 #session / #home 的默认态)。
//
// #2000:窗口窄到放不下右栏(对话列要留够最小宽度)时,外壳把右栏临时收起(`setRightPanelAutoHidden`),窗口够宽就回来;
// 用户的开合不改。用户自己开合时清掉这层临时收起 —— 他点开的就开;打开时左栏放不下就由左栏临时让位,关上时左栏放得下就回来。
const [open, setOpen] = createSignal(false)
const [autoHidden, setAutoHidden] = createSignal(false)

export const rightPanelOpen = () => open() && !autoHidden()

export function setRightPanelOpen(next: boolean): void {
  batch(() => {
    setAutoHidden(false)
    setOpen(next)
    if (next && !sidebarCollapsed() && !railFits()) setSidebarAutoCollapsed(true)
    if (!next && sidebarFits()) setSidebarAutoCollapsed(false)
  })
}

export function toggleRightPanel(): void {
  setRightPanelOpen(!rightPanelOpen())
}

/** 外壳按窗口宽度收起 / 放回右栏(临时,不改用户的开合)。 */
export function setRightPanelAutoHidden(value: boolean): void {
  setAutoHidden(value)
}
