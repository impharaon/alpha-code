// AppShell:顶栏 + 48px 窄轨 + 上下文左栏(默认 248px,右缘可拖宽,#1927)+ 圆角工作面 + 可选右栏(已批样张 #shell-*)。
// 只做空间骨架:模式、左栏内容与页面由调用方(shell/ 层)组合传入,本组件不持有任何域状态。
// keepAlive 里的模式访问过一次后保持挂载,离开时 display:none 隐藏(ADR-056 决定 4:草稿、滚动位置、终端不丢)。
import { createSignal, createEffect, For, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { Badge } from "../primitives/feedback"
import { Tooltip } from "../primitives/tooltip"
import { useDragWidth } from "./layout"

export type ShellModule<M extends string> = { id: M; label: string; icon: IconName; shortcut?: string; badge?: number }

/** 左栏右缘分隔条的约束与回调:拖动中 onMove(实时),松手与按键 onCommit。 */
export type SidebarResize = { min: number; max: () => number; onMove: (width: number) => void; onCommit: (width: number) => void }

export function AppShell<M extends string>(props: {
  modules: ReadonlyArray<ShellModule<M>>
  mode: M
  onModeChange: (mode: M) => void
  /** 每个模式的页面;只在该模式激活(或已被保活)时挂载。 */
  pages: Record<M, () => JSX.Element>
  keepAlive?: ReadonlyArray<M>
  sidebar?: JSX.Element
  /**
   * 左栏的有效宽度(#1927):写在根上的 --ui-sidebar-w(左栏收起时调用方传 0),左栏与顶栏标题都读它。
   * 不传时不写,CSS 回落到 --a-sidebar-w。
   */
  sidebarWidth?: number
  /** 左栏右缘的分隔条:拖动中 onMove(实时),松手与按键 onCommit;只在有左栏时出现。 */
  sidebarResize?: SidebarResize
  rightRail?: JSX.Element
  title?: JSX.Element
  topbarRight?: JSX.Element
  railFooter?: JSX.Element
  /** 主区用浅灰画布(设置页)。 */
  subtleMain?: boolean
}) {
  const [visited, setVisited] = createSignal<ReadonlySet<M>>(new Set([props.mode]))
  createEffect(() => {
    const mode = props.mode
    if (!visited().has(mode)) setVisited(new Set([...visited(), mode]))
  })
  const mounted = (mode: M) => mode === props.mode || (visited().has(mode) && (props.keepAlive ?? []).includes(mode))
  return (
    <div
      class="ui-root ui-app-shell fr"
      data-mode={props.mode}
      style={props.sidebarWidth === undefined ? undefined : { "--ui-sidebar-w": `${props.sidebarWidth}px` }}
    >
      <header class="tb">
        <div class="tb-title">{props.title}</div>
        <div class="tb-right">{props.topbarRight}</div>
      </header>
      <nav class="rail" aria-label="模块">
        <For each={props.modules}>
          {(module) => (
            <Tooltip content={module.label} shortcut={module.shortcut} placement="right">
              <button
                type="button"
                class={["rail-btn", module.id === props.mode ? "is-on" : ""].filter(Boolean).join(" ")}
                aria-label={module.label}
                aria-current={module.id === props.mode ? "page" : undefined}
                onClick={() => props.onModeChange(module.id)}
              >
                <Icon name={module.icon} size={18} />
                <Show when={module.badge}>
                  {(count) => (
                    <Badge count tone="error">
                      {count()}
                    </Badge>
                  )}
                </Show>
              </button>
            </Tooltip>
          )}
        </For>
        <div class="rail-grow" />
        {props.railFooter}
      </nav>
      <div class="box">
        <Show when={props.sidebar}>
          {(sidebar) => (
            <>
              {sidebar()}
              <Show when={props.sidebarResize}>{(resize) => <SidebarSeparator width={props.sidebarWidth ?? 248} resize={resize()} />}</Show>
            </>
          )}
        </Show>
        <main class={["main", props.subtleMain ? "on-subtle" : ""].filter(Boolean).join(" ")}>
          <For each={props.modules}>
            {(module) => (
              <Show when={mounted(module.id)}>
                <div class="ui-shell-slot" data-mode={module.id} hidden={module.id !== props.mode}>
                  {props.pages[module.id]()}
                </div>
              </Show>
            )}
          </For>
        </main>
        <Show when={props.rightRail}>{props.rightRail}</Show>
      </div>
    </div>
  )
}

/** 左栏右缘的分隔条(键盘左右键每步 16px)。宽度由调用方持有。 */
function SidebarSeparator(props: { width: number; resize: SidebarResize }) {
  const drag = useDragWidth({
    width: () => props.width,
    min: props.resize.min,
    max: () => props.resize.max(),
    onMove: (width) => props.resize.onMove(width),
    onCommit: (width) => props.resize.onCommit(width),
  })
  return (
    <div
      class="cs-resize"
      role="separator"
      aria-orientation="vertical"
      aria-label="调整左栏宽度"
      aria-valuemin={props.resize.min}
      aria-valuemax={props.resize.max()}
      aria-valuenow={props.width}
      tabIndex={0}
      onPointerDown={drag.start}
      onKeyDown={drag.key}
    />
  )
}

/** 窄轨底部的头像按钮(账户菜单的触发内容)。 */
export function Avatar(props: { initials: string; label: string }) {
  return (
    <span class="avatar" role="img" aria-label={props.label}>
      {props.initials}
    </span>
  )
}
