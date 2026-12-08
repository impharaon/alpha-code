// Chart 的纯几何:刻度、柱/线/面/环的 SVG 路径。颜色只引用 --a-chart-1..6。

export const CHART_COLOR_COUNT = 6

export function chartColor(index: number): string {
  return `var(--a-chart-${(((index % CHART_COLOR_COUNT) + CHART_COLOR_COUNT) % CHART_COLOR_COUNT) + 1})`
}

export type Scale = { min: number; max: number; step: number; ticks: number[] }

/**
 * 取一个「好看」的刻度范围:步长为 1/2/2.5/5 × 10^n(小于 1 的量级同样成立),范围总是包含 0,
 * 有负值时下界向下取整到步长。dataMax 由调用方给(可以是 spec 里声明的 max)。
 */
export function niceScale(dataMin: number, dataMax: number, tickCount = 4): Scale {
  let lo = Math.min(0, Number.isFinite(dataMin) ? dataMin : 0)
  let hi = Math.max(0, Number.isFinite(dataMax) ? dataMax : 0)
  if (hi - lo <= 0) hi = 1
  const rough = (hi - lo) / tickCount
  const power = 10 ** Math.floor(Math.log10(rough))
  const step = tidy([1, 2, 2.5, 5, 10].map((m) => m * power).find((candidate) => candidate >= rough * (1 - 1e-9)) ?? 10 * power)
  lo = tidy(Math.floor(lo / step + 1e-9) * step)
  hi = tidy(Math.ceil(hi / step - 1e-9) * step)
  const ticks: number[] = []
  for (let i = 0; tidy(lo + i * step) <= hi; i++) ticks.push(tidy(lo + i * step))
  return { min: lo, max: hi, step, ticks }
}

export type Plot = { x: number; y: number; width: number; height: number }

/** 第 i 个类目中心的横坐标(类目均分绘图区)。 */
export function bandCenter(plot: Plot, count: number, index: number): number {
  const band = plot.width / Math.max(count, 1)
  return plot.x + band * (index + 0.5)
}

/** 值在 [min, max] 里的纵坐标;范围外的值贴边。 */
export function valueY(plot: Plot, value: number, min: number, max: number): number {
  const ratio = max > min ? Math.min(Math.max((value - min) / (max - min), 0), 1) : 0
  return plot.y + plot.height * (1 - ratio)
}

/** 分组柱:每个类目里按序列并排,柱从零基线向上(正值)或向下(负值)。 */
export function barRects(plot: Plot, series: ReadonlyArray<ReadonlyArray<number>>, min: number, max: number) {
  const count = Math.max(...series.map((values) => values.length), 0)
  const band = plot.width / Math.max(count, 1)
  const groupWidth = band * 0.64
  const barWidth = groupWidth / Math.max(series.length, 1)
  const zero = valueY(plot, 0, min, max)
  const rects: Array<{ series: number; index: number; x: number; y: number; width: number; height: number; value: number }> = []
  series.forEach((values, s) =>
    values.forEach((value, i) => {
      const y = valueY(plot, value, min, max)
      rects.push({ series: s, index: i, x: plot.x + band * i + (band - groupWidth) / 2 + barWidth * s, y: Math.min(y, zero), width: Math.max(barWidth - 2, 1), height: Math.abs(zero - y), value })
    }),
  )
  return rects
}

/** 叠加柱:每个类目一根柱,序列从零基线往上叠(负值按 0 计 —— 叠加柱只用于非负的构成,例如花费按来源)。 */
export function stackedRects(plot: Plot, series: ReadonlyArray<ReadonlyArray<number>>, min: number, max: number) {
  const count = Math.max(...series.map((values) => values.length), 0)
  const band = plot.width / Math.max(count, 1)
  const width = Math.max(band * 0.56, 1)
  const rects: Array<{ series: number; index: number; x: number; y: number; width: number; height: number; value: number }> = []
  for (let i = 0; i < count; i++) {
    let base = 0
    series.forEach((values, s) => {
      const value = Math.max(values[i] ?? 0, 0)
      if (value <= 0) return
      const bottom = valueY(plot, base, min, max)
      const top = valueY(plot, base + value, min, max)
      rects.push({ series: s, index: i, x: plot.x + band * i + (band - width) / 2, y: top, width, height: bottom - top, value })
      base += value
    })
  }
  return rects
}

/** 每个类目叠起来的总和(叠加柱的刻度上界与悬停读数)。 */
export function columnTotals(series: ReadonlyArray<ReadonlyArray<number>>): number[] {
  const count = Math.max(...series.map((values) => values.length), 0)
  return Array.from({ length: count }, (_, i) => series.reduce((sum, values) => sum + Math.max(values[i] ?? 0, 0), 0))
}

/** 纵轴刻度的默认读法:上万写「万」、上亿写「亿」,刻度文字不会长到挤出图外。 */
export function compactNumber(value: number): string {
  const abs = Math.abs(value)
  const short = (scaled: number) => scaled.toLocaleString("zh-CN", { maximumFractionDigits: 2 })
  if (abs >= 100_000_000) return `${short(value / 100_000_000)} 亿`
  if (abs >= 10_000) return `${short(value / 10_000)} 万`
  return formatValue(value)
}

/** 文字在 SVG 里的大致宽度(没有布局可量时用):汉字一个字号宽,其他字符约 0.6 个字号。 */
export function textWidth(text: string, fontSize: number): number {
  let width = 0
  for (const char of text) width += /[\u2e80-\u9fff\uff00-\uffef]/.test(char) ? fontSize : fontSize * 0.6
  return width
}

export function linePath(plot: Plot, values: ReadonlyArray<number>, min: number, max: number): string {
  return values.map((value, i) => `${i === 0 ? "M" : "L"}${round(bandCenter(plot, values.length, i))} ${round(valueY(plot, value, min, max))}`).join(" ")
}

/** 面积图:线下到零基线(有负值时零基线在中间)。 */
export function areaPath(plot: Plot, values: ReadonlyArray<number>, min: number, max: number): string {
  if (values.length === 0) return ""
  const base = round(valueY(plot, 0, min, max))
  const first = round(bandCenter(plot, values.length, 0))
  const last = round(bandCenter(plot, values.length, values.length - 1))
  return `${linePath(plot, values, min, max)} L${last} ${base} L${first} ${base} Z`
}

/** 环形图:从 12 点方向顺时针。单一非零项画整环(两段半弧,避免起终点重合时 SVG 不画)。 */
export function donutArcs(values: ReadonlyArray<number>, cx: number, cy: number, radius: number, inner: number) {
  const total = values.reduce((sum, value) => sum + Math.max(value, 0), 0)
  if (total <= 0) return []
  let angle = -Math.PI / 2
  return values.map((raw, index) => {
    const value = Math.max(raw, 0)
    const sweep = (value / total) * Math.PI * 2
    const start = angle
    angle += sweep
    return { index, value, share: value / total, path: sweep <= 0 ? "" : arc(cx, cy, radius, inner, start, start + sweep) }
  })
}

function arc(cx: number, cy: number, r: number, inner: number, start: number, end: number): string {
  if (end - start >= Math.PI * 2 - 1e-6) {
    const mid = start + Math.PI
    return `${arc(cx, cy, r, inner, start, mid)} ${arc(cx, cy, r, inner, mid, end)}`
  }
  const large = end - start > Math.PI ? 1 : 0
  const p = (radius: number, a: number) => `${round(cx + radius * Math.cos(a))} ${round(cy + radius * Math.sin(a))}`
  return `M${p(r, start)} A${r} ${r} 0 ${large} 1 ${p(r, end)} L${p(inner, end)} A${inner} ${inner} 0 ${large} 0 ${p(inner, start)} Z`
}

/** 读数显示:整数加千分位;绝对值 ≥ 1 的小数保留至多两位,小于 1 的保留三位有效数字(0.00025 不显示成 0)。 */
export function formatValue(value: number, unit?: string): string {
  const text = Number.isInteger(value)
    ? value.toLocaleString("zh-CN")
    : Math.abs(value) < 1
      ? value.toLocaleString("zh-CN", { maximumSignificantDigits: 3 })
      : value.toLocaleString("zh-CN", { maximumFractionDigits: 2 })
  return unit ? `${text}${unit}` : text
}

/** 去掉浮点尾差(0.30000000000000004 → 0.3),保留小量级的有效位。 */
function tidy(value: number): number {
  return Number(value.toPrecision(12))
}

function round(value: number): number {
  return Math.round(value * 100) / 100
}
