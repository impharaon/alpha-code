// SchemaForm 的纯逻辑:把「扁平对象」JSON Schema(MCP Elicitation 的 requestedSchema 形状)解析成字段描述,
// 生成初值、校验并给出逐字段的可读错误。只支持扁平属性:原始类型、单选,以及 `type: "array"` 的多选
// (items.enum / items.anyOf,minItems / maxItems)—— 与引擎 `toElicitationField`(packages/core/src/mcp/index.ts)同一组形状。

export type FieldSpec =
  | { kind: "string"; key: string; title: string; description?: string; required: boolean; minLength?: number; maxLength?: number; format?: "email" | "uri" | "date" | "date-time"; defaultValue?: string }
  | { kind: "number"; key: string; title: string; description?: string; required: boolean; integer: boolean; minimum?: number; maximum?: number; defaultValue?: number }
  | { kind: "boolean"; key: string; title: string; description?: string; required: boolean; defaultValue?: boolean }
  | { kind: "enum"; key: string; title: string; description?: string; required: boolean; options: Array<{ value: string; label: string }>; defaultValue?: string }
  | { kind: "multiselect"; key: string; title: string; description?: string; required: boolean; options: Array<{ value: string; label: string }>; minItems?: number; maxItems?: number; defaultValue?: string[] }

export type FormValue = string | number | boolean | string[] | undefined
export type SubmittedValue = string | number | boolean | string[]
export type FormValues = Record<string, FormValue>

export type ParsedSchema = { ok: true; fields: FieldSpec[] } | { ok: false; error: string }

const FORMATS = new Set(["email", "uri", "date", "date-time"])

export function parseFormSchema(schema: unknown): ParsedSchema {
  if (!isRecord(schema) || schema.type !== "object" || !isRecord(schema.properties)) return { ok: false, error: "表单定义必须是含 properties 的对象" }
  const required = new Set(Array.isArray(schema.required) ? schema.required.filter((k): k is string => typeof k === "string") : [])
  const fields: FieldSpec[] = []
  for (const [key, raw] of Object.entries(schema.properties)) {
    if (!isRecord(raw)) return { ok: false, error: `字段「${key}」的定义不是对象` }
    const base = { key, title: str(raw.title) ?? key, description: str(raw.description), required: required.has(key) }
    const enumOptions = readEnum(raw)
    if (enumOptions) {
      fields.push({ kind: "enum", ...base, options: enumOptions, defaultValue: str(raw.default) })
      continue
    }
    switch (raw.type) {
      case "string": {
        const format = str(raw.format)
        fields.push({
          kind: "string",
          ...base,
          minLength: num(raw.minLength),
          maxLength: num(raw.maxLength),
          format: format && FORMATS.has(format) ? (format as "email" | "uri" | "date" | "date-time") : undefined,
          defaultValue: str(raw.default),
        })
        break
      }
      case "number":
      case "integer":
        fields.push({ kind: "number", ...base, integer: raw.type === "integer", minimum: num(raw.minimum), maximum: num(raw.maximum), defaultValue: num(raw.default) })
        break
      case "boolean":
        fields.push({ kind: "boolean", ...base, defaultValue: typeof raw.default === "boolean" ? raw.default : undefined })
        break
      case "array": {
        const options = isRecord(raw.items) ? readEnum(raw.items) : undefined
        if (!options) return { ok: false, error: `字段「${key}」的多选项没有给出可选值` }
        const defaults = Array.isArray(raw.default) ? raw.default.filter((v): v is string => typeof v === "string") : undefined
        fields.push({ kind: "multiselect", ...base, options, minItems: num(raw.minItems), maxItems: num(raw.maxItems), defaultValue: defaults })
        break
      }
      default:
        return { ok: false, error: `字段「${key}」的类型「${String(raw.type)}」不受支持(只支持文字、数字、开关、单选与多选)` }
    }
  }
  return { ok: true, fields }
}

export function initialValues(fields: ReadonlyArray<FieldSpec>): FormValues {
  return Object.fromEntries(
    fields.map((field) => [field.key, field.kind === "multiselect" ? [...(field.defaultValue ?? [])] : (field.defaultValue ?? (field.kind === "boolean" ? false : undefined))]),
  )
}

/** 逐字段校验;返回 key → 错误。空对象表示可提交。可选字段留空不校验其余规则。 */
export function validateForm(fields: ReadonlyArray<FieldSpec>, values: FormValues): Record<string, string> {
  const errors: Record<string, string> = {}
  for (const field of fields) {
    const value = values[field.key]
    const empty = isEmpty(value)
    if (empty) {
      if (field.required && field.kind !== "boolean") errors[field.key] = "必填"
      continue
    }
    const message = checkField(field, value)
    if (message) errors[field.key] = message
  }
  return errors
}

function checkField(field: FieldSpec, value: FormValue): string | undefined {
  switch (field.kind) {
    case "string": {
      if (typeof value !== "string") return "需要文字"
      if (field.minLength !== undefined && value.length < field.minLength) return `至少 ${field.minLength} 个字符`
      if (field.maxLength !== undefined && value.length > field.maxLength) return `最多 ${field.maxLength} 个字符`
      if (field.format === "email" && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value)) return "不是有效的邮箱地址"
      if (field.format === "uri" && !isUrl(value)) return "不是有效的网址"
      if (field.format === "date" && !/^\d{4}-\d{2}-\d{2}$/.test(value)) return "日期格式为 YYYY-MM-DD"
      if (field.format === "date-time" && Number.isNaN(Date.parse(value))) return "不是有效的日期时间"
      return undefined
    }
    case "number": {
      if (typeof value !== "number" || !Number.isFinite(value)) return "需要数字"
      if (field.integer && !Number.isInteger(value)) return "需要整数"
      if (field.minimum !== undefined && value < field.minimum) return `不能小于 ${field.minimum}`
      if (field.maximum !== undefined && value > field.maximum) return `不能大于 ${field.maximum}`
      return undefined
    }
    case "boolean":
      return typeof value === "boolean" ? undefined : "需要开或关"
    case "enum":
      return field.options.some((option) => option.value === value) ? undefined : "请选择列表中的一项"
    case "multiselect": {
      if (!Array.isArray(value)) return "需要选择一项或多项"
      if (value.some((item) => !field.options.some((option) => option.value === item))) return "包含列表之外的选项"
      if (field.minItems !== undefined && value.length < field.minItems) return `至少选 ${field.minItems} 项`
      if (field.maxItems !== undefined && value.length > field.maxItems) return `最多选 ${field.maxItems} 项`
      return undefined
    }
  }
}

const isEmpty = (value: FormValue) => value === undefined || value === "" || (Array.isArray(value) && value.length === 0)

/** 提交内容:只带有值的字段(可选字段留空即省略),数字保持数字。 */
export function submittedValues(fields: ReadonlyArray<FieldSpec>, values: FormValues): Record<string, SubmittedValue> {
  const out: Record<string, SubmittedValue> = {}
  for (const field of fields) {
    const value = values[field.key]
    if (!isEmpty(value)) out[field.key] = Array.isArray(value) ? [...value] : (value as SubmittedValue)
  }
  return out
}

function readEnum(raw: Record<string, unknown>): Array<{ value: string; label: string }> | undefined {
  if (Array.isArray(raw.enum) && raw.enum.every((v) => typeof v === "string")) {
    const names = Array.isArray(raw.enumNames) ? raw.enumNames : []
    return (raw.enum as string[]).map((value, i) => ({ value, label: typeof names[i] === "string" ? (names[i] as string) : value }))
  }
  // 单选用 oneOf,多选的 items 用 anyOf;两者都是 { const, title } 列表。
  const choices = Array.isArray(raw.oneOf) ? raw.oneOf : Array.isArray(raw.anyOf) ? raw.anyOf : undefined
  if (choices && choices.every((o) => isRecord(o) && typeof o.const === "string")) {
    return (choices as Array<Record<string, unknown>>).map((o) => ({ value: o.const as string, label: str(o.title) ?? (o.const as string) }))
  }
  return undefined
}

function isUrl(value: string): boolean {
  try {
    return Boolean(new URL(value).protocol)
  } catch {
    return false
  }
}

const str = (value: unknown) => (typeof value === "string" ? value : undefined)
const num = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? value : undefined)

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}
