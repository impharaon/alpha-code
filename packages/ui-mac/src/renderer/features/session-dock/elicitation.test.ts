// 连接器提问 → SchemaForm:引擎字段换成表单定义后,设计系统的解析器读出的约束与原字段一致(含多选)。
import { describe, expect, test } from "bun:test"
import { parseFormSchema } from "../../design-system/schema-form"
import type { ElicitationField } from "../../../shared/engine-types"
import { acceptReply, elicitationSchema, externalFields } from "./elicitation"

const fields: ElicitationField[] = [
  { key: "repo", type: "string", title: "仓库", required: true, minLength: 1 },
  { key: "branch", type: "string", title: "分支", options: [{ value: "main", label: "主干" }, { value: "dev", label: "开发" }], default: "main" },
  { key: "limit", type: "integer", title: "条数", minimum: 1, maximum: 50 },
  { key: "draft", type: "boolean", title: "草稿", default: true },
  { key: "labels", type: "multiselect", title: "标签", required: true, options: [{ value: "bug", label: "缺陷" }, { value: "ui", label: "界面" }], minItems: 1, maxItems: 2 },
  { key: "auth", type: "external", url: "https://example.com/authorize", title: "去授权" },
]

describe("elicitationSchema", () => {
  test("每种字段都被 SchemaForm 解析成对应控件,约束不丢;external 不进表单", () => {
    const parsed = parseFormSchema(elicitationSchema(fields))
    expect(parsed.ok).toBe(true)
    if (!parsed.ok) return
    expect(parsed.fields).toEqual([
      { kind: "string", key: "repo", title: "仓库", description: undefined, required: true, minLength: 1, maxLength: undefined, format: undefined, defaultValue: undefined },
      { kind: "enum", key: "branch", title: "分支", description: undefined, required: false, options: [{ value: "main", label: "主干" }, { value: "dev", label: "开发" }], defaultValue: "main" },
      { kind: "number", key: "limit", title: "条数", description: undefined, required: false, integer: true, minimum: 1, maximum: 50, defaultValue: undefined },
      { kind: "boolean", key: "draft", title: "草稿", description: undefined, required: false, defaultValue: true },
      { kind: "multiselect", key: "labels", title: "标签", description: undefined, required: true, options: [{ value: "bug", label: "缺陷" }, { value: "ui", label: "界面" }], minItems: 1, maxItems: 2, defaultValue: undefined },
    ])
    expect(externalFields(fields).map((field) => field.url)).toEqual(["https://example.com/authorize"])
  })

  test("提交值原样成为接受回复,多选是数组副本", () => {
    const labels = ["bug"]
    const reply = acceptReply({ repo: "a/b", labels })
    expect(reply).toEqual({ action: "accept", content: { repo: "a/b", labels: ["bug"] } })
    expect(reply.action === "accept" && reply.content.labels).not.toBe(labels)
  })
})
