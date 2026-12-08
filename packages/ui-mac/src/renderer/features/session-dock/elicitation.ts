// 连接器提问(MCP Elicitation)→ 设计系统 SchemaForm 的表单定义(AC-14)。
// 引擎交来的字段已是严格解码后的自有形状(shared/engine-types.ts ElicitationField);这里只是换成 SchemaForm 读的
// JSON Schema 子集,不加、不删任何字段约束。需要在浏览器完成的字段(external)不进表单,单独给出链接。
import type { ElicitationField, ElicitationValue, McpElicitationReply } from "../../../shared/engine-types"

type JsonSchema = { type: "object"; properties: Record<string, Record<string, unknown>>; required: string[] }

export function elicitationSchema(fields: readonly ElicitationField[]): JsonSchema {
  const properties: JsonSchema["properties"] = {}
  const required: string[] = []
  for (const field of fields) {
    if (field.type === "external") continue
    const base: Record<string, unknown> = { title: field.title ?? field.key, ...(field.description ? { description: field.description } : {}) }
    if (field.required) required.push(field.key)
    switch (field.type) {
      case "string":
        properties[field.key] = field.options
          ? { ...base, type: "string", oneOf: field.options.map((option) => ({ const: option.value, title: option.label })), ...(field.default !== undefined ? { default: field.default } : {}) }
          : {
              ...base,
              type: "string",
              ...(field.format ? { format: field.format } : {}),
              ...(field.minLength !== undefined ? { minLength: field.minLength } : {}),
              ...(field.maxLength !== undefined ? { maxLength: field.maxLength } : {}),
              ...(field.default !== undefined ? { default: field.default } : {}),
            }
        break
      case "number":
      case "integer":
        properties[field.key] = {
          ...base,
          type: field.type,
          ...(field.minimum !== undefined ? { minimum: field.minimum } : {}),
          ...(field.maximum !== undefined ? { maximum: field.maximum } : {}),
          ...(field.default !== undefined ? { default: field.default } : {}),
        }
        break
      case "boolean":
        properties[field.key] = { ...base, type: "boolean", ...(field.default !== undefined ? { default: field.default } : {}) }
        break
      case "multiselect":
        properties[field.key] = {
          ...base,
          type: "array",
          items: { anyOf: field.options.map((option) => ({ const: option.value, title: option.label })) },
          ...(field.minItems !== undefined ? { minItems: field.minItems } : {}),
          ...(field.maxItems !== undefined ? { maxItems: field.maxItems } : {}),
          ...(field.default !== undefined ? { default: [...field.default] } : {}),
        }
        break
    }
  }
  return { type: "object", properties, required }
}

export function externalFields(fields: readonly ElicitationField[]) {
  return fields.flatMap((field) => (field.type === "external" ? [field] : []))
}

/**
 * SchemaForm 提交的值 → 引擎的接受回复。U08:需要在浏览器完成的字段由「完成 / 提交」本身确认(`true`)——
 * 引擎要求每个 external 字段都被确认,少了它整条回复被拒,用户点「完成」什么也不发生。
 */
export function acceptReply(values: Record<string, string | number | boolean | string[]>, fields: readonly ElicitationField[]): McpElicitationReply {
  const content: Record<string, ElicitationValue> = {}
  for (const [key, value] of Object.entries(values)) content[key] = Array.isArray(value) ? [...value] : value
  for (const field of externalFields(fields)) content[field.key] = true
  return { action: "accept", content }
}
