// Input / Textarea / SearchInput / InlineEdit。标签、说明与错误经 Kobalte TextField 关联到输入框(读屏一起读)。
import { TextField } from "@kobalte/core/text-field"
import { createSignal, Show, splitProps, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { KbdCombo } from "./kbd"

type FieldBase = {
  label?: string
  description?: string
  error?: string
  required?: boolean
  disabled?: boolean
  readOnly?: boolean
  placeholder?: string
  name?: string
  class?: string
  value: string
  onChange: (value: string) => void
  /** 值确定时(失焦 / 回车)回调,用于「值确定才提交」的设置项。 */
  onCommit?: (value: string) => void
  /** 只在回车时回调(输入法选字的回车除外):弹窗里的「确认」,失焦、Esc、取消都不算(#1924)。 */
  onSubmit?: (value: string) => void
}

function Frame(props: FieldBase & { children: JSX.Element; counter?: string }) {
  return (
    <TextField
      class={["ui-field", props.class ?? ""].filter(Boolean).join(" ")}
      value={props.value}
      onChange={props.onChange}
      validationState={props.error ? "invalid" : "valid"}
      required={props.required}
      disabled={props.disabled}
      readOnly={props.readOnly}
      name={props.name}
    >
      <Show when={props.label}>
        <TextField.Label class="ui-label">
          {props.label}
          <Show when={props.required}>
            <span class="req" aria-hidden="true">
              *
            </span>
          </Show>
        </TextField.Label>
      </Show>
      {props.children}
      <Show when={props.description && !props.error}>
        <TextField.Description class="ui-hint">{props.description}</TextField.Description>
      </Show>
      <TextField.ErrorMessage class="ui-error">
        <Icon name="circle-alert" size={12} />
        {props.error}
      </TextField.ErrorMessage>
    </TextField>
  )
}

const boxClass = (extra: string, error: string | undefined, disabled: boolean | undefined) =>
  ["ui-input", extra, error ? "is-invalid" : "", disabled ? "is-disabled" : ""].filter(Boolean).join(" ")

export function Input(props: FieldBase & { type?: "text" | "email" | "url" | "password" | "number"; icon?: IconName; suffix?: JSX.Element; pill?: boolean }) {
  const [local, field] = splitProps(props, ["type", "icon", "suffix", "pill"])
  return (
    <Frame {...field}>
      <div class={boxClass(local.pill ? "ui-input--pill" : "", field.error, field.disabled)}>
        <Show when={local.icon}>{(icon) => <Icon name={icon()} size={14} />}</Show>
        <TextField.Input
          type={local.type ?? "text"}
          placeholder={field.placeholder}
          onBlur={(event) => field.onCommit?.(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key !== "Enter") return
            field.onCommit?.(event.currentTarget.value)
            if (!event.isComposing) field.onSubmit?.(event.currentTarget.value)
          }}
        />
        {local.suffix}
      </div>
    </Frame>
  )
}

export function Textarea(props: FieldBase & { rows?: number; maxLengthHint?: number }) {
  return (
    <Frame {...props}>
      <div class={boxClass("ui-textarea", props.error, props.disabled)}>
        <TextField.TextArea rows={props.rows ?? 3} placeholder={props.placeholder} autoResize onBlur={(event) => props.onCommit?.(event.currentTarget.value)} />
      </div>
      <Show when={props.maxLengthHint}>
        <span class="ui-count">
          {props.value.length} / {props.maxLengthHint}
        </span>
      </Show>
    </Frame>
  )
}

/** 搜索输入:前置放大镜,有内容时出现清除;shortcut 只作键帽提示,绑定由调用方的命令服务持有。 */
export function SearchInput(props: Omit<FieldBase, "label" | "required"> & { label: string; shortcut?: string; pill?: boolean }) {
  return (
    <TextField class={props.class} value={props.value} onChange={props.onChange} disabled={props.disabled}>
      <TextField.Label class="ui-sr">{props.label}</TextField.Label>
      <div class={boxClass(["ui-input--search", props.pill ? "ui-input--pill" : ""].join(" "), undefined, props.disabled)}>
        <Icon name="search" size={14} />
        <TextField.Input type="search" placeholder={props.placeholder} onKeyDown={(event) => event.key === "Enter" && props.onCommit?.(props.value)} />
        <Show when={props.value} fallback={<Show when={props.shortcut}>{(combo) => <KbdCombo combo={combo()} />}</Show>}>
          <button type="button" class="ui-iconbtn sm" aria-label="清除" onClick={() => props.onChange("")}>
            <Icon name="x" size={12} />
          </button>
        </Show>
      </div>
    </TextField>
  )
}

/** 行内改名:点击或回车进入编辑,回车/失焦提交,Esc 还原。空值不提交(保留原值)。 */
export function InlineEdit(props: { value: string; label: string; onCommit: (value: string) => void; disabled?: boolean }) {
  const [editing, setEditing] = createSignal(false)
  const [draft, setDraft] = createSignal(props.value)
  const begin = () => {
    if (props.disabled) return
    setDraft(props.value)
    setEditing(true)
  }
  const commit = () => {
    if (!editing()) return
    setEditing(false)
    const next = draft().trim()
    if (next && next !== props.value) props.onCommit(next)
  }
  return (
    <Show
      when={editing()}
      fallback={
        <span
          class="ui-inline-edit"
          tabIndex={props.disabled ? -1 : 0}
          role="button"
          aria-label={`${props.label}:${props.value}`}
          onClick={begin}
          onKeyDown={(event) => (event.key === "Enter" || event.key === "F2") && begin()}
        >
          {props.value}
        </span>
      }
    >
      <span class="ui-inline-edit is-editing">
        <input
          aria-label={props.label}
          value={draft()}
          ref={(el) => queueMicrotask(() => el.select())}
          onInput={(event) => setDraft(event.currentTarget.value)}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === "Enter") commit()
            if (event.key === "Escape") setEditing(false)
          }}
        />
      </span>
    </Show>
  )
}
