// Dialog / AlertDialog / Popover / HoverCard(Kobalte)。弹层经 Portal 挂到 body,外层带 .ui-root 以拿到 V2 令牌与基础样式;
// 焦点圈定、Esc 关闭、关闭后焦点回到触发处由 Kobalte 负责。
import { AlertDialog as KAlertDialog } from "@kobalte/core/alert-dialog"
import { Dialog as KDialog } from "@kobalte/core/dialog"
import { HoverCard as KHoverCard } from "@kobalte/core/hover-card"
import { Popover as KPopover } from "@kobalte/core/popover"
import { createSignal, Show, type JSX } from "solid-js"
import { Icon } from "../icons"
import { Button } from "./button"
import { trackModalPresence } from "../modal-presence"

export type DialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description?: JSX.Element
  children?: JSX.Element
  footer?: JSX.Element
  /** 页脚左侧的次要内容(例如「不再提示」)。 */
  footerStart?: JSX.Element
  width?: "sm" | "md" | "lg"
}

export function Dialog(props: DialogProps) {
  // 开着就报强模态在场:右栏的原生预览(WebContentsView)不在 DOM 里,不让开就会浮在弹窗上面(#2000 UX-08)。
  trackModalPresence(() => props.open)
  return (
    <KDialog open={props.open} onOpenChange={props.onOpenChange} modal>
      <KDialog.Portal>
        <div class="ui-root ui-scrim is-fixed">
          <KDialog.Content class={["ui-dialog static", props.width === "lg" ? "is-lg" : props.width === "sm" ? "is-sm" : ""].filter(Boolean).join(" ")}>
            <div class="ui-dialog-h">
              <div class="grow">
                <KDialog.Title as="h3">{props.title}</KDialog.Title>
              </div>
              <KDialog.CloseButton class="ui-iconbtn sm" aria-label="关闭">
                <Icon name="x" size={14} />
              </KDialog.CloseButton>
            </div>
            <div class="ui-dialog-b">
              <Show when={props.description}>
                <KDialog.Description>{props.description}</KDialog.Description>
              </Show>
              {props.children}
            </div>
            <Show when={props.footer}>
              <div class="ui-dialog-f">
                <Show when={props.footerStart}>
                  <span class="left">{props.footerStart}</span>
                </Show>
                {props.footer}
              </div>
            </Show>
          </KDialog.Content>
        </div>
      </KDialog.Portal>
    </KDialog>
  )
}

/**
 * 需要明确确认的破坏性/不可逆操作。onConfirm 可返回 Promise:进行中按钮显示加载,失败时对话框保持打开并显示原因。
 */
export function AlertDialog(props: {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description: JSX.Element
  confirmLabel: string
  cancelLabel?: string
  tone?: "danger" | "default"
  onConfirm: () => void | Promise<void>
}) {
  const [pending, setPending] = createSignal(false)
  const [error, setError] = createSignal<string>()
  trackModalPresence(() => props.open)
  const confirm = async () => {
    setPending(true)
    setError(undefined)
    try {
      await props.onConfirm()
      props.onOpenChange(false)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setPending(false)
    }
  }
  return (
    <KAlertDialog open={props.open} onOpenChange={props.onOpenChange}>
      <KAlertDialog.Portal>
        <div class="ui-root ui-scrim is-fixed">
          <KAlertDialog.Content class="ui-dialog static">
            <div class="ui-dialog-h">
              <KAlertDialog.Title as="h3">{props.title}</KAlertDialog.Title>
            </div>
            <div class="ui-dialog-b">
              <KAlertDialog.Description>{props.description}</KAlertDialog.Description>
              <Show when={error()}>
                <p class="ui-error" role="alert">
                  <Icon name="circle-alert" size={12} />
                  {error()}
                </p>
              </Show>
            </div>
            <div class="ui-dialog-f">
              <Button variant="ghost" onClick={() => props.onOpenChange(false)}>
                {props.cancelLabel ?? "取消"}
              </Button>
              <Button variant={props.tone === "danger" ? "danger" : "primary"} loading={pending()} onClick={() => void confirm()}>
                {props.confirmLabel}
              </Button>
            </div>
          </KAlertDialog.Content>
        </div>
      </KAlertDialog.Portal>
    </KAlertDialog>
  )
}

export type Placement = "top" | "bottom" | "left" | "right" | "bottom-start" | "bottom-end" | "top-start" | "top-end" | "right-end"

/** 点击触发的弹出面板。trigger 是触发按钮内的内容;按钮样式由 triggerClass 指定。 */
export function Popover(props: {
  trigger: JSX.Element
  triggerClass?: string
  label: string
  children: JSX.Element
  open?: boolean
  onOpenChange?: (open: boolean) => void
  placement?: Placement
  title?: string
  /** 弹出层上多加的类(调用方按自己的内容约束宽度与留白,例如窄栏的账户弹层)。 */
  contentClass?: string
}) {
  return (
    <KPopover open={props.open} onOpenChange={props.onOpenChange} placement={props.placement ?? "bottom-start"} gutter={6}>
      <KPopover.Trigger class={props.triggerClass ?? "ui-btn ui-btn--secondary"} aria-label={props.label}>
        {props.trigger}
      </KPopover.Trigger>
      <KPopover.Portal>
        {/* 没有标题时,面板(role=dialog)用触发按钮的名字作读屏名;有标题时由 Kobalte 指向标题。 */}
        <KPopover.Content class={["ui-root ui-pop static ui-popover", props.contentClass].filter(Boolean).join(" ")} aria-label={props.title ? undefined : props.label}>
          <Show when={props.title}>
            <KPopover.Title class="ui-pop-label">{props.title}</KPopover.Title>
          </Show>
          {props.children}
        </KPopover.Content>
      </KPopover.Portal>
    </KPopover>
  )
}

/** 悬停/聚焦时预览补充信息(不承载必须读到的内容)。 */
export function HoverCard(props: { trigger: JSX.Element; children: JSX.Element; href?: string; placement?: Placement }) {
  return (
    <KHoverCard openDelay={500} closeDelay={120} placement={props.placement ?? "bottom-start"} gutter={6}>
      <KHoverCard.Trigger class="ui-hovercard-anchor" href={props.href}>
        {props.trigger}
      </KHoverCard.Trigger>
      <KHoverCard.Portal>
        <KHoverCard.Content class="ui-root ui-pop static ui-hovercard">{props.children}</KHoverCard.Content>
      </KHoverCard.Portal>
    </KHoverCard>
  )
}
