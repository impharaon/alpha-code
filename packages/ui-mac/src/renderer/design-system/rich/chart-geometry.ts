// Chart 的纯几何:刻度、柱/线/面/环的 SVG 路径。颜色只引用 --a-chart-1..6。

export const CHART_COLOR_COUNT = 6

export function chartColor(index: number): string {
  return `var(--a-chart-${(((index % CHART_COLOR_COUNT) + CHART_COLOR_COUNT) % CHART_COLOR_COUNT) + 1})`
}

/** 取一个「好看」的上界与步长:步长为 1/2/2.5/5 × 10^n,刻度从 0 起。 */
export function niceScale(maxValue: number, tickCount = 4): { max: number; step: number; ticks: number[] } {
  const target = maxValue > 0 && Number.isFinite(maxValue) ? maxValue : 1
  const rough = target / tickCount
  const power = 10 ** Math.floor(Math.log10(rough))
  const step = [1, 2, 2.5, 5, 10].map((m) => m * power).find((candidate) => candidate >= rough) ?? 10 * power
  const max = Math.ceil(target / step - 1e-9) * step
  const ticks: number[] = []
  for (let value = 0; value <= max + step / 2; value += step) ticks.push(round(value))
  return { max: round(max), step: round(step), ticks }
}

export type Plot = { x: number; y: number; width: number; height: number }

/** 第 i 个类目中心的横坐标(类目均分绘图区)。 */
export function bandCenter(plot: Plot, count: number, index: number): number {
  const band = plot.width / Math.max(count, 1)
  return plot.x + band * (index + 0.5)
}

export function valueY(plot: Plot, value: number, max: number): number {
  const ratio = max > 0 ? Math.min(Math.max(value / max, 0), 1) : 0
  return plot.y + plot.height * (1 - ratio)
}

/** 分组柱:每个类目里按序列并排。返回每根柱的矩形。 */
export function barRects(plot: Plot, series: ReadonlyArray<ReadonlyArray<number>>, max: number) {
  const count = Math.max(...series.map((values) => values.length), 0)
  const band = plot.width / Math.max(count, 1)
  const groupWidth = band * 0.64
  const barWidth = groupWidth / Math.max(series.length, 1)
  const rects: Array<{ series: number; index: number; x: number; y: number; width: number; height: number; value: number }> = []
  series.forEach((values, s) =>
    values.forEach((value, i) => {
      const y = valueY(plot, value, max)
      rects.push({ series: s, index: i, x: plot.x + band * i + (band - groupWidth) / 2 + barWidth * s, y, width: Math.max(barWidth - 2, 1), height: plot.y + plot.height - y, value })
    }),
  )
  return rects
}

export function linePath(plot: Plot, values: ReadonlyArray<number>, max: number): string {
  return values.map((value, i) => `${i === 0 ? "M" : "L"}${round(bandCenter(plot, values.length, i))} ${round(valueY(plot, value, max))}`).join(" ")
}

export function areaPath(plot: Plot, values: ReadonlyArray<number>, max: number): string {
  if (values.length === 0) return ""
  const base = round(plot.y + plot.height)
  const first = round(bandCenter(plot, values.length, 0))
  const last = round(bandCenter(plot, values.length, values.length - 1))
  return `${linePath(plot, values, max)} L${last} ${base} L${first} ${base} Z`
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

/** 读数显示:整数加千分位,小数保留至多两位。 */
export function formatValue(value: number, unit?: string): string {
  const text = Number.isInteger(value) ? value.toLocaleString("zh-CN") : value.toLocaleString("zh-CN", { maximumFractionDigits: 2 })
  return unit ? `${text}${unit}` : text
}

function round(value: number): number {
  return Math.round(value * 100) / 100
}
