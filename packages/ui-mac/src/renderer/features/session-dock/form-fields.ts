// 通用表单的字段语义(DESIGN-v033-plugins-preview-office §4.1,#1954):提问与连接器提问两个转换器都不认的表单,
// 直接按引擎的 Form.Field 渲染。`when` 与 core/src/form.ts 的 isActive 同一规则:条件全部成立(AND)才活跃;
// 被引用的字段没回答 ⇒ eq / neq 都不成立;对多选答案 eq 表示「选中包含」。不活跃字段的值不算数,引用它的字段随之不活跃。
// `hidden` 的字段不显示、不交答案(引擎用默认值);引擎会拒不活跃字段的答案,所以提交只带活跃且显示的字段。
import type { FormInfo } from "@opencode/client/promise"

export type FormField = FormInfo["fields"][number]
export type FormFieldValue = string | number | boolean | readonly string[]
export type FormFieldValues = Readonly<Record<string, FormFieldValue | undefined>>

const SUPPORTED: ReadonlySet<string> = new Set(["string", "number", "integer", "boolean", "multiselect", "external"])

/** 每个字段的类型这里都认得;认不出的交给调用方说「这里暂时无法填写」,不静默丢弃。 */
export function formFieldsSupported(fields: readonly FormField[]): boolean {
  return fields.every((field) => SUPPORTED.has(field.type))
}

function matches(when: { op: "eq" | "neq"; value: string | number | boolean }, value: FormFieldValue | undefined) {
  if (value === undefined) return false
  const hit = Array.isArray(value) ? value.some((item) => item === when.value) : value === when.value
  return when.op === "eq" ? hit : !hit
}

/** 按当前值算出活跃且显示的字段(按表单原顺序);每次值变化都重算。 */
export function activeFormFields(fields: readonly FormField[], values: FormFieldValues): FormField[] {
  const effective: Record<string, FormFieldValue> = {}
  const shown: FormField[] = []
  for (const field of fields) {
    if (field.type === "external") {
      shown.push(field)
      continue
    }
    if (field.when && !field.when.every((when) => matches(when, effective[when.key]))) continue
    if (field.hidden) continue
    const value = values[field.key]
    if (value !== undefined) effective[field.key] = value
    shown.push(field)
  }
  return shown
}

/** 提交的答案:只带活跃且显示的字段;需要在浏览器完成的字段以 `true` 表示已确认。 */
export function formAnswerOf(fields: readonly FormField[], values: FormFieldValues): Record<string, string | number | boolean | string[]> {
  const answer: Record<string, string | number | boolean | string[]> = {}
  for (const field of activeFormFields(fields, values)) {
    if (field.type === "external") {
      answer[field.key] = true
      continue
    }
    const value = values[field.key]
    if (value !== undefined) answer[field.key] = Array.isArray(value) ? [...value] : (value as string | number | boolean)
  }
  return answer
}
