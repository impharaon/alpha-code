// ComposerSurface(输入区外框 + 发送/停止)、AttachmentChip(上传进度环)、QueuedInputsBar(排队输入)、ComposerTray。
// 输入框本身(富文本、@ 与 / 弹窗)由会话功能提供,放进 children。
import { For, Show, type JSX } from "solid-js"
import { BrandIcon, Icon, type BrandName, type IconName } from "../icons"
import { StatusIndicator } from "../cross-cutting"
import { Button } from "../primitives/button"
import { DropdownMenu } from "../primitives/menu"

export type SendState = "idle" | "ready" | "stop"

export function ComposerSurface(props: {
  children: JSX.Element
  chips?: JSX.Element
  /** 左下角控件(附件、模型、权限档位等)。 */
  toolbar?: JSX.Element
  sendState: SendState
  onSend: () => void
  onStop: () => void
  /** 停靠在输入框上方的排队栏;下方的托盘。 */
  queue?: JSX.Element
  tray?: JSX.Element
}) {
  return (
    <div class="ui-composer-stack">
      {props.queue}
      <div class="ui-composer">
        <Show when={props.chips}>
          <div class="chips">{props.chips}</div>
        </Show>
        <div class="in has">{props.children}</div>
        <div class="row">
          {props.toolbar}
          <span class="grow" />
          <Show
            when={props.sendState === "stop"}
            fallback={
              <button
                type="button"
                class={["send", props.sendState === "ready" ? "is-ready" : ""].filter(Boolean).join(" ")}
                aria-label="发送"
                aria-keyshortcuts="Enter"
                aria-disabled={props.sendState === "ready" ? undefined : "true"}
                onClick={() => props.sendState === "ready" && props.onSend()}
              >
                <Icon name="arrow-up" size={16} />
              </button>
            }
          >
            <button type="button" class="send is-stop" aria-label="停止" onClick={() => props.onStop()}>
              <Icon name="square" size={12} />
            </button>
          </Show>
        </div>
      </div>
      {props.tray}
    </div>
  )
}

/**
 * 附件:上传中显示进度环(progress 0..1),完成后显示大小。不限制大小。
 * 有 `onSelect` 时标签主体是一个按钮(键盘可达),点它即选中这一项;叉号仍是独立的移除按钮。
 */
export function AttachmentChip(props: {
  name: string
  size?: string
  progress?: number
  icon?: IconName
  brand?: BrandName
  thumb?: string
  onRemove?: () => void
  onSelect?: () => void
}) {
  const uploading = () => props.progress !== undefined && props.progress < 1
  const body = () => (
    <>
      <Show
        when={props.thumb}
        fallback={<Show when={props.brand} fallback={<Icon name={props.icon ?? "file"} size={14} />}>{(brand) => <BrandIcon name={brand()} size={16} />}</Show>}
      >
        {(src) => <img class="thumb" src={src()} alt="" />}
      </Show>
      <span class="ui-ellipsis">{props.name}</span>
      <Show when={uploading()} fallback={<Show when={props.size}><span class="sz">{props.size}</span></Show>}>
        <UploadRing progress={props.progress ?? 0} />
      </Show>
    </>
  )
  return (
    <span class={["ui-chip", uploading() ? "is-up" : "", props.onSelect ? "is-selectable" : ""].filter(Boolean).join(" ")}>
      <Show when={props.onSelect} fallback={body()}>
        {(select) => (
          <button type="button" class="chip-main" onClick={() => select()()}>
            {body()}
          </button>
        )}
      </Show>
      <Show when={props.onRemove}>
        {(remove) => (
          <button type="button" class="x" aria-label={`移除 ${props.name}`} onClick={() => remove()()}>
            <Icon name="x" size={12} />
          </button>
        )}
      </Show>
    </span>
  )
}

function UploadRing(props: { progress: number }) {
  const r = 5.5
  const length = 2 * Math.PI * r
  const ratio = () => Math.min(Math.max(props.progress, 0), 1)
  return (
    <svg class="ring" viewBox="0 0 14 14" role="progressbar" aria-label="上传中" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(ratio() * 100)}>
      <circle cx="7" cy="7" r={r} fill="none" stroke="var(--a-border)" stroke-width="2" />
      <circle cx="7" cy="7" r={r} fill="none" stroke="var(--a-text-secondary)" stroke-width="2" stroke-linecap="round" stroke-dasharray={`${length * ratio()} ${length}`} transform="rotate(-90 7 7)" />
    </svg>
  )
}

export type QueuedInput = { id: string; text: string; delivery?: "queue" | "steer" }
export type QueuedAction = "send-now" | "take-back" | "remove"

/**
 * 排队的后续输入(#1994 design §4.6):没有说明头;每行只有一个常显的「⋯」(立即发送 / 退回编辑 / 移除),
 * 已改成 steer 的行显示「正在插入」;≥2 条才有计数与「清空」。正在处理的行只禁这一行的菜单项。
 */
export function QueuedInputsBar(props: {
  items: ReadonlyArray<QueuedInput>
  pending?: ReadonlySet<string>
  /** 动作没做成的原因,按行 id 放在那一行;「清空」没做成的放在键 `""`(计数那一行)。 */
  errors?: ReadonlyMap<string, string>
  onAction: (id: string, action: QueuedAction) => void
  onClear: () => void
}) {
  const busy = { message: "正在处理" }
  return (
    <Show when={props.items.length > 0}>
      <section class="ui-queue" aria-label="排队的输入">
        <Show when={props.items.length > 1}>
          <div class="ui-queue-h min">
            <span class="ui-badge count num" aria-label={`排队 ${props.items.length} 条`}>
              {props.items.length}
            </span>
            <Show when={props.errors?.get("")}>
              {(error) => (
                <span class="ui-queue-err" role="alert">
                  {error()}
                </span>
              )}
            </Show>
            <span class="acts">
              <Button variant="ghost" size="xs" onClick={() => props.onClear()}>
                清空
              </Button>
            </span>
          </div>
        </Show>
        <ol class="ui-queue-list">
          <For each={props.items}>
            {(item, i) => {
              const disabledReason = () => (props.pending?.has(item.id) ? busy : undefined)
              return (
                <li class="ui-queue-i" classList={{ "is-steer": item.delivery === "steer" }}>
                  <span class="no num" aria-hidden="true">
                    {i() + 1}
                  </span>
                  <span class="grow ui-ellipsis">{item.text}</span>
                  <Show when={props.errors?.get(item.id)}>
                    {(error) => (
                      <span class="ui-queue-err" role="alert">
                        {error()}
                      </span>
                    )}
                  </Show>
                  <Show when={item.delivery === "steer"}>
                    <StatusIndicator status="running" variant="pill" label="正在插入" />
                  </Show>
                  <DropdownMenu
                    label="排队消息操作"
                    triggerClass="ui-iconbtn sm menu-t"
                    trigger={<Icon name="more" size={14} />}
                    entries={[
                      { label: "立即发送", icon: "send", disabledReason: disabledReason(), onSelect: () => props.onAction(item.id, "send-now") },
                      { label: "退回编辑", icon: "corner-up-left", disabledReason: disabledReason(), onSelect: () => props.onAction(item.id, "take-back") },
                      { kind: "separator" },
                      { label: "移除", icon: "trash", danger: true, disabledReason: disabledReason(), onSelect: () => props.onAction(item.id, "remove") },
                    ]}
                  />
                </li>
              )
            }}
          </For>
        </ol>
      </section>
    </Show>
  )
}

/** 输入框下方的托盘(工作目录、分支、上下文用量等次要控件)。 */
export function ComposerTray(props: { children: JSX.Element }) {
  return <div class="ui-tray">{props.children}</div>
}
