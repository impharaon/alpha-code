// FilterBar / FilterChip / InlineNotice / Banner / EmptyState。
import { Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"

export function FilterBar(props: { label: string; children: JSX.Element }) {
  return (
    <div class="ui-filterbar" role="group" aria-label={props.label}>
      {props.children}
    </div>
  )
}

/** 可切换的筛选条件;value 给出当前取值(例如「状态:进行中」)。dashed = 「添加条件」入口。 */
export function FilterChip(props: { label: string; value?: string; active?: boolean; dashed?: boolean; icon?: IconName; onClick: () => void }) {
  return (
    <button
      type="button"
      class={["ui-filter-chip", props.active ? "is-on" : "", props.dashed ? "dashed" : ""].filter(Boolean).join(" ")}
      aria-pressed={props.dashed ? undefined : Boolean(props.active)}
      onClick={() => props.onClick()}
    >
      <Show when={props.icon}>{(icon) => <Icon name={icon()} size={12} />}</Show>
      {props.label}
      <Show when={props.value}>
        <span class="v">{props.value}</span>
      </Show>
    </button>
  )
}

export type NoticeTone = "neutral" | "info" | "success" | "warning" | "error"

const NOTICE_ICON: Record<NoticeTone, IconName> = {
  neutral: "info",
  info: "info",
  success: "circle-check",
  warning: "alert",
  error: "circle-alert",
}

/** 就地说明:一段话 + 可选动作。错误用 alert(读屏立即读),其余用 status。 */
export function InlineNotice(props: { tone?: NoticeTone; title?: string; children: JSX.Element; actions?: JSX.Element }) {
  const tone = () => props.tone ?? "neutral"
  return (
    <div class={["ui-notice", tone() === "neutral" ? "" : tone()].filter(Boolean).join(" ")} role={tone() === "error" ? "alert" : "status"}>
      <Icon name={NOTICE_ICON[tone()]} class="ic" />
      <div class="tx">
        <Show when={props.title}>
          <b class="ui-notice-t">{props.title}</b>
        </Show>
        {props.children}
      </div>
      <Show when={props.actions}>
        <span class="acts">{props.actions}</span>
      </Show>
    </div>
  )
}

/** 页面顶部横幅:全局性状态(离线、契约不兼容等),一行文字 + 动作。 */
export function Banner(props: { tone?: "warning" | "error" | "info"; icon?: IconName; children: JSX.Element; actions?: JSX.Element }) {
  const tone = () => props.tone ?? "warning"
  return (
    <div class={`ui-banner ${tone()}`} role={tone() === "error" ? "alert" : "status"}>
      <Icon name={props.icon ?? NOTICE_ICON[tone()]} size={14} />
      <span class="grow">{props.children}</span>
      <Show when={props.actions}>
        <span class="acts">{props.actions}</span>
      </Show>
    </div>
  )
}

/** 空结果:说明「这里还没有什么」以及下一步能做什么。不用于加载中或出错。 */
export function EmptyState(props: { icon?: IconName; title: string; description?: JSX.Element; actions?: JSX.Element }) {
  return (
    <div class="ui-empty">
      <span class="art" aria-hidden="true">
        <Icon name={props.icon ?? "archive"} size={20} />
      </span>
      <h4>{props.title}</h4>
      <Show when={props.description}>
        <p class="faint">{props.description}</p>
      </Show>
      <Show when={props.actions}>
        <div class="acts">{props.actions}</div>
      </Show>
    </div>
  )
}
