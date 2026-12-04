// Button / IconButton。禁用而带原因时不用原生 disabled(原生禁用拿不到焦点与悬停,原因就读不到),
// 改为 aria-disabled + 拦截点击,并由 DisabledReasonTip 在悬停与键盘聚焦时给出同一句原因。
import { Show, splitProps, type JSX } from "solid-js"
import type { DisabledReason } from "../contracts"
import { Icon, type IconName } from "../icons"
import { DisabledReasonTip } from "./tooltip"

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "danger-ghost"
export type ButtonSize = "xs" | "sm" | "md" | "lg"

type NativeButton = Omit<JSX.ButtonHTMLAttributes<HTMLButtonElement>, "disabled" | "title" | "onClick">

export type ButtonProps = NativeButton & {
  variant?: ButtonVariant
  size?: ButtonSize
  pill?: boolean
  loading?: boolean
  icon?: IconName
  trailingIcon?: IconName
  disabled?: boolean
  disabledReason?: DisabledReason
  onClick?: (event: MouseEvent) => void
}

const SPLIT = ["variant", "size", "pill", "loading", "icon", "trailingIcon", "disabled", "disabledReason", "class", "children", "onClick", "type"] as const

export function Button(props: ButtonProps) {
  const [local, rest] = splitProps(props, SPLIT)
  const blocked = () => Boolean(local.disabled || local.disabledReason || local.loading)
  const small = () => local.size === "xs" || local.size === "sm"
  const classes = () =>
    [
      "ui-btn",
      `ui-btn--${local.variant ?? "secondary"}`,
      local.size && local.size !== "md" ? `ui-btn--${local.size}` : "",
      local.pill ? "ui-btn--pill" : "",
      local.loading ? "is-loading" : "",
      blocked() ? "is-disabled" : "",
      local.class ?? "",
    ]
      .filter(Boolean)
      .join(" ")
  return (
    <DisabledReasonTip reason={local.disabledReason}>
      {(describedBy) => (
        <button
          {...rest}
          type={local.type ?? "button"}
          class={classes()}
          aria-disabled={blocked() ? "true" : undefined}
          aria-busy={local.loading ? "true" : undefined}
          aria-describedby={describedBy}
          onClick={(event) => (blocked() ? event.preventDefault() : local.onClick?.(event))}
        >
          <Show when={local.icon}>{(name) => <Icon name={name()} size={small() ? 14 : 16} />}</Show>
          {local.children}
          <Show when={local.trailingIcon}>{(name) => <Icon name={name()} size={14} />}</Show>
        </button>
      )}
    </DisabledReasonTip>
  )
}

export type IconButtonProps = Omit<ButtonProps, "children" | "icon" | "trailingIcon" | "variant" | "pill" | "loading"> & {
  icon: IconName
  /** 可读名称:必填,图标按钮没有可见文字;同时作为悬停提示。 */
  label: string
  shortcut?: string
  active?: boolean
  bordered?: boolean
}

export function IconButton(props: IconButtonProps) {
  const [local, rest] = splitProps(props, ["icon", "label", "shortcut", "active", "bordered", "size", "class", "disabledReason", "disabled", "onClick", "type"])
  const blocked = () => Boolean(local.disabled || local.disabledReason)
  const small = () => local.size === "sm" || local.size === "xs"
  return (
    <DisabledReasonTip reason={local.disabledReason} fallbackTip={local.label}>
      {(describedBy) => (
        <button
          {...rest}
          type={local.type ?? "button"}
          aria-label={local.label}
          aria-keyshortcuts={local.shortcut}
          aria-pressed={local.active === undefined ? undefined : local.active ? "true" : "false"}
          aria-disabled={blocked() ? "true" : undefined}
          aria-describedby={describedBy}
          class={["ui-iconbtn", small() ? "sm" : "", local.active ? "is-on" : "", local.bordered ? "bordered" : "", local.class ?? ""].filter(Boolean).join(" ")}
          onClick={(event) => (blocked() ? event.preventDefault() : local.onClick?.(event))}
        >
          <Icon name={local.icon} size={small() ? 14 : 16} />
        </button>
      )}
    </DisabledReasonTip>
  )
}
