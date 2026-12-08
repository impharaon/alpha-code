// Tooltip 与 DisabledReasonTip:取代原生 title(不压字、有延迟、带快捷键)。
// 悬停由 Kobalte 处理;键盘聚焦用 focusin/focusout 打开,所以包住的是普通可聚焦控件也能被键盘读到。
import { Tooltip as KTooltip } from "@kobalte/core/tooltip"
import { createSignal, createUniqueId, Show, type JSX } from "solid-js"
import type { DisabledReason } from "../contracts"
import { Icon } from "../icons"
import { KbdCombo } from "./kbd"

export type TooltipPlacement = "top" | "bottom" | "left" | "right"

type TipFrameProps = {
  content: JSX.Element
  shortcut?: string
  placement?: TooltipPlacement
  wrap?: boolean
  openDelay?: number
  class?: string
  describedBy?: string
  children: JSX.Element
}

function TipFrame(props: TipFrameProps) {
  const [open, setOpen] = createSignal(false)
  return (
    <KTooltip
      open={open()}
      onOpenChange={setOpen}
      openDelay={props.openDelay ?? 400}
      closeDelay={80}
      placement={props.placement ?? "top"}
      gutter={6}
    >
      <KTooltip.Trigger
        as="span"
        class={props.class ?? "ui-tip-anchor"}
        on:focusin={() => setOpen(true)}
        on:focusout={() => setOpen(false)}
        on:keydown={(event: KeyboardEvent) => event.key === "Escape" && setOpen(false)}
      >
        {props.children}
      </KTooltip.Trigger>
      <KTooltip.Portal>
        <KTooltip.Content class={["ui-root ui-tooltip static", props.wrap ? "wrap" : ""].join(" ")} id={props.describedBy}>
          {props.content}
          <Show when={props.shortcut}>{(shortcut) => <KbdCombo combo={shortcut()} />}</Show>
        </KTooltip.Content>
      </KTooltip.Portal>
    </KTooltip>
  )
}

/** 一般提示:说明图标按钮是什么、快捷键是什么。不承载必须读到的信息(那种用可见文字)。 */
export function Tooltip(props: Omit<TipFrameProps, "describedBy" | "class">) {
  return <TipFrame {...props} />
}

/**
 * 禁用原因:悬停与键盘聚焦都给出同一句原因,读屏经隐藏文本同步读到(不依赖提示是否弹出)。
 * `children` 拿到 aria-describedby 要挂的 id;没有原因时原样渲染(可选地给一般提示 fallbackTip)。
 */
export function DisabledReasonTip(props: {
  reason: DisabledReason | undefined
  fallbackTip?: string
  children: JSX.Element | ((describedBy: string | undefined) => JSX.Element)
}) {
  const id = createUniqueId()
  const render = (describedBy: string | undefined) =>
    typeof props.children === "function" ? props.children(describedBy) : props.children
  return (
    <Show
      when={props.reason}
      fallback={
        <Show when={props.fallbackTip} fallback={render(undefined)}>
          {(tip) => <TipFrame content={tip()}>{render(undefined)}</TipFrame>}
        </Show>
      }
    >
      {(reason) => (
        <TipFrame content={reason().message} wrap class="ui-disabled-reason">
          {/* 锁在控件前面:控件靠右放在卡片里时,锁仍落在卡内,不被卡边裁掉。 */}
          <span class="why" aria-hidden="true">
            <Icon name="lock" size={12} />
          </span>
          {render(`dr-${id}`)}
          <span id={`dr-${id}`} class="ui-sr">
            {reason().message}
          </span>
        </TipFrame>
      )}
    </Show>
  )
}
