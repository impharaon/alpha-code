// 通用表单(DESIGN-v033-plugins-preview-office §4.1,#1954;ADR-057 Tier 3):按引擎 Form.Field 直接渲染,不经 SchemaForm ——
// SchemaForm 不认 `when`,会显示不活跃字段,提交即被引擎拒。每次值变化按 form-fields.ts 重算可见字段;控件只组合现有原子。
import { createMemo, createSignal, For, Match, Show, Switch as Branch, type JSX } from "solid-js"
import { Button, Checkbox, FormField, InlineNotice, Input, Select, Switch } from "../../design-system"
import { activeFormFields, formAnswerOf, formFieldsSupported, type FormField as EngineField, type FormFieldValue, type FormFieldValues } from "./form-fields"

const initial = (fields: readonly EngineField[]): FormFieldValues =>
  Object.fromEntries(fields.flatMap((field) => ("default" in field && field.default !== undefined ? [[field.key, field.default as FormFieldValue]] : [])))

const missing = (value: FormFieldValue | undefined) => value === undefined || value === "" || (Array.isArray(value) && value.length === 0)

export function FormFieldsForm(props: {
  fields: readonly EngineField[]
  onSubmit: (answer: Record<string, string | number | boolean | string[]>) => Promise<void>
  onCancel: () => void
  footerNote?: JSX.Element
}) {
  const [values, setValues] = createSignal<FormFieldValues>(initial(props.fields))
  const [raw, setRaw] = createSignal<Record<string, string>>({})
  const [attempted, setAttempted] = createSignal(false)
  const [pending, setPending] = createSignal(false)
  const [failure, setFailure] = createSignal<string>()
  const shown = createMemo(() => activeFormFields(props.fields, values()))
  const required = createMemo(() => shown().filter((field) => field.type !== "external" && field.required && missing(values()[field.key])).map((field) => field.key))
  const set = (key: string, value: FormFieldValue | undefined) => setValues((previous) => ({ ...previous, [key]: value }))

  const submit = async (event: SubmitEvent) => {
    event.preventDefault()
    setAttempted(true)
    if (required().length > 0) return
    setPending(true)
    setFailure(undefined)
    try {
      await props.onSubmit(formAnswerOf(props.fields, values()))
    } catch (cause) {
      // 引擎拒了(例如条件字段判定不一致):表单留着,说出原因,可改了再交或取消。
      setFailure(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setPending(false)
    }
  }

  return (
    <Show
      when={formFieldsSupported(props.fields)}
      fallback={
        <div class="ui-schema-form" data-codepuppy-form-unsupported>
          <InlineNotice tone="info">这个请求暂时无法在这里填写</InlineNotice>
          <div class="ui-form-f">
            <Button variant="secondary" size="sm" onClick={() => props.onCancel()}>
              取消
            </Button>
          </div>
        </div>
      }
    >
      <form class="ui-schema-form" onSubmit={(event) => void submit(event)} novalidate>
        <div class="ui-form">
          <For each={shown()}>
            {(field) => (
              <FormFieldControl
                field={field}
                value={values()[field.key]}
                raw={raw()[field.key]}
                error={attempted() && required().includes(field.key) ? "必填" : undefined}
                onValue={(value) => set(field.key, value)}
                onNumber={(text) => {
                  setRaw((previous) => ({ ...previous, [field.key]: text }))
                  set(field.key, text.trim() === "" ? undefined : Number(text))
                }}
              />
            )}
          </For>
        </div>
        <Show when={failure()}>
          <InlineNotice tone="error">{failure()}</InlineNotice>
        </Show>
        <div class="ui-form-f">
          <Show when={props.footerNote}>
            <span class="left faint">{props.footerNote}</span>
          </Show>
          <Button variant="secondary" size="sm" disabled={pending()} onClick={() => props.onCancel()}>
            取消
          </Button>
          <Button variant="primary" size="sm" type="submit" loading={pending()}>
            提交
          </Button>
        </div>
      </form>
    </Show>
  )
}

function FormFieldControl(props: {
  field: EngineField
  value: FormFieldValue | undefined
  raw: string | undefined
  error: string | undefined
  onValue: (value: FormFieldValue | undefined) => void
  onNumber: (text: string) => void
}) {
  const title = () => props.field.title ?? props.field.key
  const field = () => props.field
  return (
    <Branch>
      <Match when={field().type === "external" && (field() as Extract<EngineField, { type: "external" }>)}>
        {(spec) => (
          <InlineNotice
            tone="info"
            title={spec().title ?? "需要在浏览器中完成"}
            actions={
              <Button size="sm" variant="secondary" icon="external" onClick={() => window.api.openLink(spec().url)}>
                打开
              </Button>
            }
          >
            <span>{spec().description ?? spec().url}</span>
          </InlineNotice>
        )}
      </Match>
      <Match when={field().type === "string" && (field() as Extract<EngineField, { type: "string" }>)}>
        {(spec) => (
          <Show
            when={spec().options?.length}
            fallback={
              <Input
                label={title()}
                description={spec().description}
                required={spec().required}
                error={props.error}
                type={spec().format === "email" ? "email" : spec().format === "uri" ? "url" : "text"}
                placeholder={spec().placeholder ?? (spec().format === "date" ? "YYYY-MM-DD" : undefined)}
                value={typeof props.value === "string" ? props.value : ""}
                onChange={(text) => props.onValue(text === "" ? undefined : text)}
              />
            }
          >
            <FormField label={title()} required={spec().required} hint={spec().description} error={props.error}>
              {() => (
                <Select
                  label={title()}
                  hideLabel
                  options={(spec().options ?? []).map((option) => ({ value: option.value, label: option.label }))}
                  value={typeof props.value === "string" ? props.value : undefined}
                  placeholder="请选择"
                  onChange={(value) => props.onValue(value)}
                />
              )}
            </FormField>
          </Show>
        )}
      </Match>
      <Match when={(field().type === "number" || field().type === "integer") && (field() as Extract<EngineField, { type: "number" | "integer" }>)}>
        {(spec) => (
          <Input
            label={title()}
            description={spec().description}
            required={spec().required}
            error={props.error}
            type="number"
            value={props.raw ?? (typeof props.value === "number" ? String(props.value) : "")}
            onChange={(text) => props.onNumber(text)}
          />
        )}
      </Match>
      <Match when={field().type === "boolean" && (field() as Extract<EngineField, { type: "boolean" }>)}>
        {(spec) => (
          <FormField label={title()} hint={spec().description} error={props.error}>
            {() => <Switch checked={props.value === true} ariaLabel={title()} onChange={(checked) => props.onValue(checked)} />}
          </FormField>
        )}
      </Match>
      <Match when={field().type === "multiselect" && (field() as Extract<EngineField, { type: "multiselect" }>)}>
        {(spec) => {
          const selected = () => (Array.isArray(props.value) ? (props.value as readonly string[]) : [])
          const toggle = (value: string, on: boolean) =>
            props.onValue(on ? spec().options.map((option) => option.value).filter((item) => item === value || selected().includes(item)) : selected().filter((item) => item !== value))
          return (
            <FormField label={title()} required={spec().required} hint={spec().description} error={props.error}>
              {(ids) => (
                <div class="ui-check-group" role="group" aria-labelledby={ids.labelId} aria-describedby={ids.describedBy}>
                  <For each={spec().options}>{(option) => <Checkbox label={option.label} checked={selected().includes(option.value)} onChange={(on) => toggle(option.value, on)} />}</For>
                </div>
              )}
            </FormField>
          )
        }}
      </Match>
    </Branch>
  )
}
