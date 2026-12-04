// SchemaForm 的纯逻辑:把「扁平对象」JSON Schema(MCP Elicitation 的 requestedSchema 形状)解析成字段描述,
// 生成初值、校验并给出逐字段的可读错误。只支持扁平的原始类型属性 —— 那正是 Elicitation 允许的全部形状。

export type FieldSpec =
  | { kind: "string"; key: string; title: string; description?: string; required: boolean; minLength?: number; maxLength?: number; format?: "email" | "uri" | "date" | "date-time"; defaultValue?: string }
  | { kind: "number"; key: string; title: string; description?: string; required: boolean; integer: boolean; minimum?: number; maximum?: number; defaultValue?: number }
  | { kind: "boolean"; key: string; title: string; description?: string; required: boolean; defaultValue?: boolean }
  | { kind: "enum"; key: string; title: string; description?: string; required: boolean; options: Array<{ value: string; label: string }>; defaultValue?: string }

export type FormValue = string | number | boolean | undefined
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
      default:
        return { ok: false, error: `字段「${key}」的类型「${String(raw.type)}」不受支持(只支持文字、数字、开关与单选)` }
    }
  }
  return { ok: true, fields }
}

export function initialValues(fields: ReadonlyArray<FieldSpec>): FormValues {
  return Object.fromEntries(fields.map((field) => [field.key, field.defaultValue ?? (field.kind === "boolean" ? false : undefined)]))
}

/** 逐字段校验;返回 key → 错误。空对象表示可提交。可选字段留空不校验其余规则。 */
export function validateForm(fields: ReadonlyArray<FieldSpec>, values: FormValues): Record<string, string> {
  const errors: Record<string, string> = {}
  for (const field of fields) {
    const value = values[field.key]
    const empty = value === undefined || value === ""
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
  }
}

/** 提交内容:只带有值的字段(可选字段留空即省略),数字保持数字。 */
export function submittedValues(fields: ReadonlyArray<FieldSpec>, values: FormValues): Record<string, string | number | boolean> {
  const out: Record<string, string | number | boolean> = {}
  for (const field of fields) {
    const value = values[field.key]
    if (value !== undefined && value !== "") out[field.key] = value
  }
  return out
}

function readEnum(raw: Record<string, unknown>): Array<{ value: string; label: string }> | undefined {
  if (Array.isArray(raw.enum) && raw.enum.every((v) => typeof v === "string")) {
    const names = Array.isArray(raw.enumNames) ? raw.enumNames : []
    return (raw.enum as string[]).map((value, i) => ({ value, label: typeof names[i] === "string" ? (names[i] as string) : value }))
  }
  if (Array.isArray(raw.oneOf) && raw.oneOf.every((o) => isRecord(o) && typeof o.const === "string")) {
    return (raw.oneOf as Array<Record<string, unknown>>).map((o) => ({ value: o.const as string, label: str(o.title) ?? (o.const as string) }))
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
