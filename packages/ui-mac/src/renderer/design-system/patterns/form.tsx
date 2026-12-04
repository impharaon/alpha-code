// FormField / Fieldset / SchemaForm。SchemaForm 按 JSON Schema(MCP Elicitation 的扁平对象)生成表单:
// 首次提交前不打扰,提交时逐字段校验并就地显示原因;提交出错时表单保持原样并显示原因。
import { createMemo, createSignal, createUniqueId, For, Match, Show, Switch as Branch, type JSX } from "solid-js"
import { Icon } from "../icons"
import { Button } from "../primitives/button"
import { Input } from "../primitives/fields"
import { Select } from "../primitives/select"
import { Checkbox, Switch } from "../primitives/toggles"
import { initialValues, parseFormSchema, submittedValues, validateForm, type FieldSpec, type FormValues, type SubmittedValue } from "../schema-form"
import { InlineNotice } from "./notice"

/** 给非文本控件(开关、选择器、步进器)套上统一的标签、说明与错误。文本输入自带这些,直接用 Input。 */
export function FormField(props: { label: string; required?: boolean; hint?: string; error?: string; children: (ids: { labelId: string; describedBy?: string }) => JSX.Element }) {
  const id = createUniqueId()
  const describedBy = () => (props.error ? `ff-e-${id}` : props.hint ? `ff-h-${id}` : undefined)
  return (
    <div class="ui-field">
      <span class="ui-label" id={`ff-l-${id}`}>
        {props.label}
        <Show when={props.required}>
          <span class="req" aria-hidden="true">
            *
          </span>
        </Show>
      </span>
      {props.children({ labelId: `ff-l-${id}`, describedBy: describedBy() })}
      <Show when={props.error} fallback={<Show when={props.hint}>{(hint) => <span class="ui-hint" id={`ff-h-${id}`}>{hint()}</span>}</Show>}>
        {(error) => (
          <span class="ui-error" id={`ff-e-${id}`}>
            <Icon name="circle-alert" size={12} />
            {error()}
          </span>
        )}
      </Show>
    </div>
  )
}

export function Fieldset(props: { legend: string; children: JSX.Element; wide?: boolean }) {
  return (
    <fieldset class={["ui-fieldset", props.wide ? "is-wide" : ""].filter(Boolean).join(" ")}>
      <legend>{props.legend}</legend>
      {props.children}
    </fieldset>
  )
}

export function SchemaForm(props: {
  schema: unknown
  onSubmit: (values: Record<string, SubmittedValue>) => void | Promise<void>
  onCancel: () => void
  submitLabel?: string
  cancelLabel?: string
  columns?: 1 | 2
  /** 页脚左侧说明(例如「由 GitHub 连接器发起」)。 */
  footerNote?: JSX.Element
}) {
  const parsed = createMemo(() => parseFormSchema(props.schema))
  const fields = () => {
    const result = parsed()
    return result.ok ? result.fields : []
  }
  const [values, setValues] = createSignal<FormValues>(initialValues(fields()))
  const [raw, setRaw] = createSignal<Record<string, string>>({})
  const [attempted, setAttempted] = createSignal(false)
  const [pending, setPending] = createSignal(false)
  const [submitError, setSubmitError] = createSignal<string>()
  const errors = createMemo(() => (attempted() ? validateForm(fields(), values()) : {}))

  const set = (key: string, value: FormValues[string]) => setValues((prev) => ({ ...prev, [key]: value }))
  const setNumber = (key: string, text: string) => {
    setRaw((prev) => ({ ...prev, [key]: text }))
    set(key, text.trim() === "" ? undefined : Number(text))
  }

  const submit = async (event: SubmitEvent) => {
    event.preventDefault()
    setAttempted(true)
    if (Object.keys(validateForm(fields(), values())).length > 0) return
    setPending(true)
    setSubmitError(undefined)
    try {
      await props.onSubmit(submittedValues(fields(), values()))
    } catch (cause) {
      setSubmitError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setPending(false)
    }
  }

  return (
    <Show
      when={parsed().ok}
      fallback={
        <div class="ui-schema-form">
          <InlineNotice tone="error">{(parsed() as { error: string }).error}</InlineNotice>
          <div class="ui-form-f">
            <Button variant="secondary" size="sm" onClick={() => props.onCancel()}>
              {props.cancelLabel ?? "取消"}
            </Button>
          </div>
        </div>
      }
    >
      <form class="ui-schema-form" onSubmit={(event) => void submit(event)} novalidate>
        <div class={["ui-form", props.columns === 2 ? "cols-2" : ""].filter(Boolean).join(" ")}>
          <For each={fields()}>
            {(field) => (
              <SchemaField
                field={field}
                value={values()[field.key]}
                raw={raw()[field.key]}
                error={errors()[field.key]}
                onValue={(value) => set(field.key, value)}
                onNumber={(text) => setNumber(field.key, text)}
              />
            )}
          </For>
        </div>
        <Show when={submitError()}>
          <InlineNotice tone="error">{submitError()}</InlineNotice>
        </Show>
        <div class="ui-form-f">
          <Show when={props.footerNote}>
            <span class="left faint">{props.footerNote}</span>
          </Show>
          <Button variant="secondary" size="sm" disabled={pending()} onClick={() => props.onCancel()}>
            {props.cancelLabel ?? "取消"}
          </Button>
          <Button variant="primary" size="sm" type="submit" loading={pending()}>
            {props.submitLabel ?? "提交"}
          </Button>
        </div>
      </form>
    </Show>
  )
}

function SchemaField(props: {
  field: FieldSpec
  value: FormValues[string]
  raw: string | undefined
  error: string | undefined
  onValue: (value: FormValues[string]) => void
  onNumber: (text: string) => void
}) {
  const field = () => props.field
  return (
    <Branch>
      <Match when={field().kind === "string" && (field() as Extract<FieldSpec, { kind: "string" }>)}>
        {(spec) => (
          <Input
            label={spec().title}
            description={spec().description}
            required={spec().required}
            error={props.error}
            type={spec().format === "email" ? "email" : spec().format === "uri" ? "url" : "text"}
            placeholder={spec().format === "date" ? "YYYY-MM-DD" : undefined}
            value={typeof props.value === "string" ? props.value : ""}
            onChange={(text) => props.onValue(text)}
          />
        )}
      </Match>
      <Match when={field().kind === "number" && field()}>
        {(spec) => (
          <Input
            label={spec().title}
            description={spec().description}
            required={spec().required}
            error={props.error}
            type="number"
            value={props.raw ?? (typeof props.value === "number" ? String(props.value) : "")}
            onChange={(text) => props.onNumber(text)}
          />
        )}
      </Match>
      <Match when={field().kind === "boolean" && field()}>
        {(spec) => (
          <FormField label={spec().title} hint={spec().description} error={props.error}>
            {() => <Switch checked={props.value === true} ariaLabel={spec().title} onChange={(checked) => props.onValue(checked)} />}
          </FormField>
        )}
      </Match>
      <Match when={field().kind === "multiselect" && (field() as Extract<FieldSpec, { kind: "multiselect" }>)}>
        {(spec) => {
          const selected = () => (Array.isArray(props.value) ? props.value : [])
          const toggle = (value: string, on: boolean) =>
            props.onValue(on ? spec().options.map((o) => o.value).filter((v) => v === value || selected().includes(v)) : selected().filter((v) => v !== value))
          return (
            <FormField label={spec().title} required={spec().required} hint={spec().description} error={props.error}>
              {(ids) => (
                <div class="ui-check-group" role="group" aria-labelledby={ids.labelId} aria-describedby={ids.describedBy}>
                  <For each={spec().options}>
                    {(option) => <Checkbox label={option.label} checked={selected().includes(option.value)} onChange={(on) => toggle(option.value, on)} />}
                  </For>
                </div>
              )}
            </FormField>
          )
        }}
      </Match>
      <Match when={field().kind === "enum" && (field() as Extract<FieldSpec, { kind: "enum" }>)}>
        {(spec) => (
          <FormField label={spec().title} required={spec().required} hint={spec().description} error={props.error}>
            {() => (
              <Select
                label={spec().title}
                hideLabel
                options={spec().options}
                value={typeof props.value === "string" ? props.value : undefined}
                placeholder="请选择"
                onChange={(value) => props.onValue(value)}
              />
            )}
          </FormField>
        )}
      </Match>
    </Branch>
  )
}
