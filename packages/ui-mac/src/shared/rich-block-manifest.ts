// 回答富块的格式清单(ADR-058 决定 4/5,DESIGN-desktop-ux-standardization §4.4)。
//
// 零 import:renderer 的 RichBlockRegistry 直接消费,main 的行为摘要与本文件的
// `renderRichBlockPromptSummary()` 逐字比对(Slice 3B 的咽喉测试),ext 只读字面量 —— 一份格式定义,三处消费。
// 存储格式仍是 Markdown:富块就是带固定语言标记的围栏块,外加 `$...$` / `$$...$$` 公式。
// 这里只做「解析 + 结构校验」,不渲染、不执行任何内容;校验失败返回可读原因,由调用方在该块原地显示原文与原因。

export const RICH_BLOCK_MANIFEST_VERSION = 1

export type RichBlockKind = "mermaid" | "chart" | "datatable" | "callout" | "math"
export const RICH_BLOCK_KINDS: readonly RichBlockKind[] = ["mermaid", "chart", "datatable", "callout", "math"]

export type ChartType = "bar" | "line" | "area" | "donut"
export const CHART_TYPES: readonly ChartType[] = ["bar", "line", "area", "donut"]

export type ChartSeries = { name: string; values: number[] }
export type ChartSpec = { type: ChartType; title?: string; labels: string[]; series: ChartSeries[]; unit?: string; max?: number }

export type TableAlign = "left" | "center" | "right"
export type TableCell = string | number | boolean | null
export type TableColumn = { key: string; label: string; align?: TableAlign; sortable?: boolean }
export type DataTableSpec = { columns: TableColumn[]; rows: Array<Record<string, TableCell>> }

export type CalloutTone = "info" | "success" | "warning" | "error"
export const CALLOUT_TONES: readonly CalloutTone[] = ["info", "success", "warning", "error"]
export type CalloutSpec = { tone: CalloutTone; title?: string; body: string }

export type MermaidSpec = { source: string }
export type MathSpec = { tex: string; display: boolean }

export type RichBlockValue =
  | { kind: "mermaid"; spec: MermaidSpec }
  | { kind: "chart"; spec: ChartSpec }
  | { kind: "datatable"; spec: DataTableSpec }
  | { kind: "callout"; spec: CalloutSpec }
  | { kind: "math"; spec: MathSpec }

export type RichBlockResult = ({ ok: true } & RichBlockValue) | { ok: false; kind: RichBlockKind; error: string }

/** 围栏语言标记 → 富块种类。`math` 也接受 ```math 围栏(等同 `$$...$$`)。不是富块的语言返回 null。 */
export function richBlockKindOf(info: string): RichBlockKind | null {
  const lang = info.trim().split(/\s+/)[0]?.toLowerCase() ?? ""
  return (RICH_BLOCK_KINDS as readonly string[]).includes(lang) ? (lang as RichBlockKind) : null
}

/** 解析一个围栏块(info = 语言标记行,body = 围栏内文)。不是富块 ⇒ null;是富块 ⇒ 结构化值或可读错误。 */
export function parseRichFence(info: string, body: string): RichBlockResult | null {
  const kind = richBlockKindOf(info)
  if (!kind) return null
  const args = info.trim().split(/\s+/).slice(1)
  switch (kind) {
    case "mermaid":
      return body.trim() ? { ok: true, kind, spec: { source: body } } : fail(kind, "流程图内容为空")
    case "math":
      return parseMath(body, true)
    case "callout":
      return parseCallout(args, body)
    case "chart":
      return withJson(kind, body, validateChart)
    case "datatable":
      return withJson(kind, body, validateDataTable)
  }
}

/** 公式:`$...$`(行内)/ `$$...$$`(独占一段)的内文。只查空与括号配平,不做 TeX 语义校验。 */
export function parseMath(tex: string, display: boolean): RichBlockResult {
  if (!tex.trim()) return fail("math", "公式为空")
  let depth = 0
  for (let i = 0; i < tex.length; i++) {
    if (tex[i] === "\\") {
      i++
      continue
    }
    if (tex[i] === "{") depth++
    else if (tex[i] === "}" && --depth < 0) return fail("math", "公式里的右花括号多于左花括号")
  }
  if (depth !== 0) return fail("math", "公式里的花括号没有配平")
  return { ok: true, kind: "math", spec: { tex, display } }
}

function parseCallout(args: string[], body: string): RichBlockResult {
  const tone = (args[0] ?? "info").toLowerCase()
  if (!(CALLOUT_TONES as readonly string[]).includes(tone))
    return fail("callout", `提示类型「${tone}」不受支持,可用:${CALLOUT_TONES.join(" / ")}`)
  if (!body.trim()) return fail("callout", "提示内容为空")
  const title = args.slice(1).join(" ").trim()
  return { ok: true, kind: "callout", spec: { tone: tone as CalloutTone, body, ...(title ? { title } : {}) } }
}

function withJson(kind: "chart" | "datatable", body: string, validate: (value: unknown) => RichBlockResult): RichBlockResult {
  let value: unknown
  try {
    value = JSON.parse(body)
  } catch (error) {
    return fail(kind, `不是合法的 JSON:${error instanceof Error ? error.message : String(error)}`)
  }
  return validate(value)
}

/** 声明式图表的结构校验。donut 只取第一组数据,每个 label 对应一段。 */
export function validateChart(value: unknown): RichBlockResult {
  if (!isRecord(value)) return fail("chart", "图表定义必须是对象")
  const known = new Set(["type", "title", "labels", "series", "unit", "max"])
  const extra = Object.keys(value).find((key) => !known.has(key))
  if (extra) return fail("chart", `未知字段「${extra}」`)
  const { type, title, labels, series, unit, max } = value
  if (typeof type !== "string" || !(CHART_TYPES as readonly string[]).includes(type))
    return fail("chart", `type 必须是 ${CHART_TYPES.join(" / ")} 之一`)
  if (title !== undefined && typeof title !== "string") return fail("chart", "title 必须是文字")
  if (unit !== undefined && typeof unit !== "string") return fail("chart", "unit 必须是文字")
  if (max !== undefined && !(typeof max === "number" && Number.isFinite(max) && max > 0)) return fail("chart", "max 必须是正数")
  if (!Array.isArray(labels) || labels.length === 0 || !labels.every((l) => typeof l === "string"))
    return fail("chart", "labels 必须是非空的文字列表")
  if (!Array.isArray(series) || series.length === 0) return fail("chart", "series 至少要有一组数据")
  const parsed: ChartSeries[] = []
  for (const [index, item] of series.entries()) {
    if (!isRecord(item) || typeof item.name !== "string" || !Array.isArray(item.values))
      return fail("chart", `series[${index}] 需要 name(文字)与 values(数字列表)`)
    if (item.values.length !== labels.length)
      return fail("chart", `series[${index}] 有 ${item.values.length} 个值,labels 有 ${labels.length} 个`)
    if (!item.values.every((v) => typeof v === "number" && Number.isFinite(v)))
      return fail("chart", `series[${index}].values 里有不是有限数字的值`)
    if (type === "donut" && item.values.some((v) => (v as number) < 0)) return fail("chart", "donut 的值不能为负")
    parsed.push({ name: item.name, values: item.values as number[] })
  }
  const spec: ChartSpec = { type: type as ChartType, labels: labels as string[], series: parsed }
  if (title !== undefined) spec.title = title
  if (unit !== undefined) spec.unit = unit
  if (max !== undefined) spec.max = max
  return { ok: true, kind: "chart", spec }
}

/** 交互表格的结构校验:列 key 唯一;行里只允许列出的 key 与标量值。 */
export function validateDataTable(value: unknown): RichBlockResult {
  if (!isRecord(value)) return fail("datatable", "表格定义必须是对象")
  const extra = Object.keys(value).find((key) => key !== "columns" && key !== "rows")
  if (extra) return fail("datatable", `未知字段「${extra}」`)
  const { columns, rows } = value
  if (!Array.isArray(columns) || columns.length === 0) return fail("datatable", "columns 至少要有一列")
  const cols: TableColumn[] = []
  for (const [index, col] of columns.entries()) {
    if (!isRecord(col) || typeof col.key !== "string" || !col.key || typeof col.label !== "string")
      return fail("datatable", `columns[${index}] 需要 key 与 label`)
    if (cols.some((c) => c.key === col.key)) return fail("datatable", `列 key「${col.key}」重复`)
    if (col.align !== undefined && col.align !== "left" && col.align !== "center" && col.align !== "right")
      return fail("datatable", `columns[${index}].align 必须是 left / center / right`)
    if (col.sortable !== undefined && typeof col.sortable !== "boolean") return fail("datatable", `columns[${index}].sortable 必须是布尔值`)
    cols.push({
      key: col.key,
      label: col.label,
      ...(col.align ? { align: col.align as TableAlign } : {}),
      ...(col.sortable !== undefined ? { sortable: col.sortable as boolean } : {}),
    })
  }
  if (!Array.isArray(rows)) return fail("datatable", "rows 必须是列表")
  const keys = new Set(cols.map((c) => c.key))
  for (const [index, row] of rows.entries()) {
    if (!isRecord(row)) return fail("datatable", `rows[${index}] 必须是对象`)
    for (const [key, cell] of Object.entries(row)) {
      if (!keys.has(key)) return fail("datatable", `rows[${index}] 里的「${key}」不是已声明的列`)
      if (!(cell === null || ["string", "number", "boolean"].includes(typeof cell)))
        return fail("datatable", `rows[${index}].${key} 只能是文字、数字、布尔或 null`)
    }
  }
  return { ok: true, kind: "datatable", spec: { columns: cols, rows: rows as Array<Record<string, TableCell>> } }
}

/** 给模型的窄摘要(约 250 B):受支持的富块与各自的最小写法。重型看板/办公排版走按需技能,不放这里。 */
export function renderRichBlockPromptSummary(): string {
  return [
    "Rich blocks (JSON bodies):",
    "```mermaid;",
    '```chart {"type":"bar|line|area|donut","labels":[],"series":[{"name":"","values":[]}]} +unit,max;',
    '```datatable {"columns":[{"key":"","label":""}],"rows":[{}]} +align,sortable;',
    "```callout info|success|warning|error;",
    "$x$ / $$x$$ math.",
  ].join(" ")
}

function fail(kind: RichBlockKind, error: string): RichBlockResult {
  return { ok: false, kind, error }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}
