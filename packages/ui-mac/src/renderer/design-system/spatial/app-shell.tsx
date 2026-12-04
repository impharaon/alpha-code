// AppShell:顶栏 + 48px 窄轨 + 248px 上下文左栏 + 圆角工作面 + 可选右栏(已批样张 #shell-*)。
// 只做空间骨架:模式、左栏内容与页面由调用方(shell/ 层)组合传入,本组件不持有任何域状态。
// keepAlive 里的模式访问过一次后保持挂载,离开时 display:none 隐藏(ADR-056 决定 4:草稿、滚动位置、终端不丢)。
import { createSignal, createEffect, For, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { Badge } from "../primitives/feedback"
import { Tooltip } from "../primitives/tooltip"

export type ShellModule<M extends string> = { id: M; label: string; icon: IconName; shortcut?: string; badge?: number }

export function AppShell<M extends string>(props: {
  modules: ReadonlyArray<ShellModule<M>>
  mode: M
  onModeChange: (mode: M) => void
  /** 每个模式的页面;只在该模式激活(或已被保活)时挂载。 */
  pages: Record<M, () => JSX.Element>
  keepAlive?: ReadonlyArray<M>
  sidebar?: JSX.Element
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
    <div class="ui-root ui-app-shell fr" data-mode={props.mode}>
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
        <Show when={props.sidebar}>{props.sidebar}</Show>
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

/** 窄轨底部的头像按钮(账户菜单的触发内容)。 */
export function Avatar(props: { initials: string; label: string }) {
  return (
    <span class="avatar" role="img" aria-label={props.label}>
      {props.initials}
    </span>
  )
}
