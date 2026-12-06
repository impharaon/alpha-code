// 通用表单(DESIGN-v033-plugins-preview-office §4.1,#1954):引擎 Form.Field 的 `when` / `hidden` 语义在桌面重算一遍,
// 与 core/src/form.ts 的 isActive 同一规则 —— 不活跃的字段不显示、提交不带它的答案(引擎会拒),认不出的字段类型如实说出来。
import { describe, expect, test } from "bun:test"
import type { FormField } from "./form-fields"
import { activeFormFields, formAnswerOf, formFieldsSupported } from "./form-fields"

const fields: FormField[] = [
  { key: "mode", type: "string", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }] },
  { key: "path", type: "string", when: [{ key: "mode", op: "eq", value: "b" }] },
  { key: "tags", type: "multiselect", options: [{ value: "x", label: "X" }, { value: "y", label: "Y" }] },
  { key: "extra", type: "boolean", when: [{ key: "tags", op: "eq", value: "x" }] },
  { key: "secret", type: "string", hidden: true },
  { key: "next", type: "string", when: [{ key: "path", op: "neq", value: "skip" }] },
]
const keys = (values: Record<string, unknown>) => activeFormFields(fields, values as never).map((field) => field.key)

describe("generic form fields: when / hidden", () => {
  test("an unanswered referenced field falsifies both eq and neq; hidden fields never show", () => {
    expect(keys({})).toEqual(["mode", "tags"])
  })

  test("conditions are re-evaluated on every value change and cascade through inactive fields", () => {
    expect(keys({ mode: "b" })).toEqual(["mode", "path", "tags"])
    expect(keys({ mode: "b", path: "here" })).toEqual(["mode", "path", "tags", "next"])
    expect(keys({ mode: "b", path: "skip" })).toEqual(["mode", "path", "tags"])
    // path 不活跃时它留下的值不算数:引用它的 next 跟着不活跃。
    expect(keys({ mode: "a", path: "here" })).toEqual(["mode", "tags"])
  })

  test("against a multiselect answer eq means the selection includes the value", () => {
    expect(keys({ tags: ["x", "y"] })).toEqual(["mode", "tags", "extra"])
    expect(keys({ tags: ["y"] })).toEqual(["mode", "tags"])
  })

  test("the answer carries only the active, shown fields' values", () => {
    expect(formAnswerOf(fields, { mode: "a", path: "stale", tags: [], secret: "s", extra: true } as never)).toEqual({ mode: "a", tags: [] })
    expect(formAnswerOf(fields, { mode: "b", path: "here", next: "n" } as never)).toEqual({ mode: "b", path: "here", next: "n" })
  })

  test("a field type this surface cannot fill is reported, not silently dropped", () => {
    expect(formFieldsSupported(fields)).toBe(true)
    expect(formFieldsSupported([{ key: "ack", type: "external", url: "https://example.com" }])).toBe(true)
    expect(formFieldsSupported([...fields, { key: "c", type: "color" } as never])).toBe(false)
  })
})
