// 富块格式清单(ADR-058 决定 4/5):每种富块各有正反例,坏格式返回可读原因而不是抛错;
// 模型摘要提到每一种富块、每一种图表类型与提示类型,且保持窄(UTF-8 ≤ 300 B)。
import { describe, expect, test } from "bun:test"
import {
  CALLOUT_TONES,
  CHART_TYPES,
  RICH_BLOCK_KINDS,
  parseMath,
  parseRichFence,
  renderRichBlockPromptSummary,
  richBlockKindOf,
} from "./rich-block-manifest"

const chart = (value: unknown) => parseRichFence("chart", JSON.stringify(value))
const table = (value: unknown) => parseRichFence("datatable", JSON.stringify(value))
const errorOf = (result: ReturnType<typeof parseRichFence>) => (result && !result.ok ? result.error : "")

describe("richBlockKindOf / parseRichFence", () => {
  test("only the five rich languages are rich blocks; ordinary code fences pass through as null", () => {
    expect(RICH_BLOCK_KINDS.map((kind) => richBlockKindOf(`${kind} extra`))).toEqual([...RICH_BLOCK_KINDS])
    expect(richBlockKindOf("  Mermaid ")).toBe("mermaid")
    expect(parseRichFence("ts", "const a = 1")).toBeNull()
    expect(parseRichFence("", "plain")).toBeNull()
  })

  test("mermaid keeps the source verbatim; an empty diagram is a readable error", () => {
    expect(parseRichFence("mermaid", "graph TD\n  A-->B")).toEqual({ ok: true, kind: "mermaid", spec: { source: "graph TD\n  A-->B" } })
    expect(errorOf(parseRichFence("mermaid", "  \n"))).toContain("为空")
  })

  test("callout reads the tone and optional title from the fence line", () => {
    expect(parseRichFence("callout warning 注意 磁盘", "空间不足")).toEqual({
      ok: true,
      kind: "callout",
      spec: { tone: "warning", title: "注意 磁盘", body: "空间不足" },
    })
    expect(parseRichFence("callout", "默认")).toMatchObject({ ok: true, spec: { tone: "info" } })
    expect(errorOf(parseRichFence("callout danger", "x"))).toContain("danger")
  })

  test("math checks emptiness and brace balance, inline and display", () => {
    expect(parseMath("\\frac{a}{b}", false)).toEqual({ ok: true, kind: "math", spec: { tex: "\\frac{a}{b}", display: false } })
    expect(parseRichFence("math", "x^{2}")).toMatchObject({ ok: true, spec: { display: true } })
    expect(parseMath("\\{ a", false)).toMatchObject({ ok: true })
    expect(errorOf(parseMath("x^{2", true))).toContain("配平")
    expect(errorOf(parseMath("x}", true))).toContain("右花括号")
    expect(errorOf(parseMath(" ", true))).toContain("为空")
  })
})

describe("chart", () => {
  const good = { type: "bar", title: "用量", labels: ["一", "二"], series: [{ name: "tokens", values: [1, 2.5] }], unit: "k", max: 10 }

  test("every chart type with aligned finite series is accepted and normalised", () => {
    for (const type of CHART_TYPES) expect(chart({ ...good, type })).toMatchObject({ ok: true, kind: "chart", spec: { type } })
    expect(chart(good)).toEqual({ ok: true, kind: "chart", spec: good })
  })

  test("known-bad charts name the defect", () => {
    expect(errorOf(parseRichFence("chart", "{not json"))).toContain("JSON")
    expect(errorOf(chart([]))).toContain("对象")
    expect(errorOf(chart({ ...good, type: "pie" }))).toContain("type")
    expect(errorOf(chart({ ...good, labels: [] }))).toContain("labels")
    expect(errorOf(chart({ ...good, series: [] }))).toContain("series")
    expect(errorOf(chart({ ...good, series: [{ name: "a", values: [1] }] }))).toContain("2 个")
    expect(errorOf(chart({ ...good, series: [{ name: "a", values: [1, Number.NaN] }] }))).toContain("有限数字")
    expect(errorOf(parseRichFence("chart", '{"type":"bar","labels":["a"],"series":[{"name":"a","values":["1"]}]}'))).toContain("有限数字")
    expect(errorOf(chart({ ...good, max: 0 }))).toContain("max")
    expect(errorOf(chart({ ...good, colors: ["red"] }))).toContain("colors")
    expect(errorOf(chart({ ...good, type: "donut", series: [{ name: "a", values: [1, -1] }] }))).toContain("负")
  })
})

describe("datatable", () => {
  const good = {
    columns: [
      { key: "name", label: "名称" },
      { key: "n", label: "次数", align: "right", sortable: true },
    ],
    rows: [{ name: "a", n: 2 }, { name: "b", n: null }, { n: 1 }],
  }

  test("declared columns with scalar cells are accepted (missing cells allowed)", () => {
    expect(table(good)).toEqual({ ok: true, kind: "datatable", spec: good })
    expect(table({ columns: good.columns, rows: [] })).toMatchObject({ ok: true })
  })

  test("known-bad tables name the defect", () => {
    expect(errorOf(table({ columns: [], rows: [] }))).toContain("columns")
    expect(errorOf(table({ columns: [{ key: "a" }], rows: [] }))).toContain("label")
    expect(errorOf(table({ columns: [{ key: "a", label: "A" }, { key: "a", label: "B" }], rows: [] }))).toContain("重复")
    expect(errorOf(table({ columns: [{ key: "a", label: "A", align: "middle" }], rows: [] }))).toContain("align")
    expect(errorOf(table({ columns: [{ key: "a", label: "A", sortable: "yes" }], rows: [] }))).toContain("sortable")
    expect(errorOf(table({ columns: good.columns, rows: [{ other: 1 }] }))).toContain("other")
    expect(errorOf(table({ columns: good.columns, rows: [{ name: { nested: true } }] }))).toContain("文字、数字")
    expect(errorOf(table({ columns: good.columns, rows: {} }))).toContain("rows")
    expect(errorOf(table({ ...good, footer: [] }))).toContain("footer")
  })
})

test("the prompt summary names every kind, chart type and tone, and stays narrow", () => {
  const summary = renderRichBlockPromptSummary()
  for (const word of [...RICH_BLOCK_KINDS.filter((kind) => kind !== "math"), ...CHART_TYPES, ...CALLOUT_TONES]) expect(summary).toContain(word)
  expect(summary).toContain("$$")
  expect(new TextEncoder().encode(summary).byteLength).toBeLessThanOrEqual(300)
  expect(renderRichBlockPromptSummary()).toBe(summary)
})
