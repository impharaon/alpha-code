// Chart(SVG:柱/线/面/环)与 QuotaMeter(条/环)。颜色只用 --a-chart-1..6 与语义令牌。
// 图表对读屏是一张带标题的图,同时附一张隐藏的数据表,数字可被逐格读到。
import { createMemo, For, Show, type JSX } from "solid-js"
import { areaPath, barRects, bandCenter, chartColor, donutArcs, formatValue, linePath, niceScale, valueY, type Plot } from "./chart-geometry"

export type ChartKind = "bar" | "line" | "area" | "donut"
export type ChartSeriesData = { name: string; values: ReadonlyArray<number> }

const WIDTH = 600

export function Chart(props: { type: ChartKind; labels: ReadonlyArray<string>; series: ReadonlyArray<ChartSeriesData>; title?: string; unit?: string; max?: number; height?: number }) {
  const height = () => props.height ?? 220
  const label = () => props.title ?? "图表"
  const showLegend = () => props.type === "donut" || props.series.length > 1
  const legend = () =>
    props.type === "donut" ? props.labels.map((name, i) => ({ name, color: chartColor(i) })) : props.series.map((s, i) => ({ name: s.name, color: chartColor(i) }))
  return (
    <figure class="ui-chart-fig">
      <svg class="ui-chart" viewBox={`0 0 ${WIDTH} ${height()}`} width="100%" role="img" aria-label={label()}>
        <Show when={props.type === "donut"} fallback={<Cartesian {...props} height={height()} />}>
          <Donut labels={props.labels} values={props.series[0]?.values ?? []} unit={props.unit} height={height()} />
        </Show>
      </svg>
      <Show when={showLegend()}>
        <div class="ui-legend" aria-hidden="true">
          <For each={legend()}>
            {(item) => (
              <span>
                <i style={{ background: item.color }} />
                {item.name}
              </span>
            )}
          </For>
        </div>
      </Show>
      <table class="ui-sr">
        <caption>{label()}</caption>
        <thead>
          <tr>
            <th scope="col">项目</th>
            <For each={props.series}>{(s) => <th scope="col">{s.name}</th>}</For>
          </tr>
        </thead>
        <tbody>
          <For each={props.labels}>
            {(name, i) => (
              <tr>
                <th scope="row">{name}</th>
                <For each={props.series}>{(s) => <td>{formatValue(s.values[i()] ?? 0, props.unit)}</td>}</For>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </figure>
  )
}

function Cartesian(props: { type: ChartKind; labels: ReadonlyArray<string>; series: ReadonlyArray<ChartSeriesData>; unit?: string; max?: number; height: number }) {
  const plot = (): Plot => ({ x: 44, y: 10, width: WIDTH - 54, height: props.height - 34 })
  const scale = createMemo(() => {
    const all = props.series.flatMap((s) => [...s.values])
    return niceScale(Math.min(0, ...all), props.max ?? Math.max(0, ...all))
  })
  const values = () => props.series.map((s) => s.values)
  return (
    <>
      <For each={scale().ticks}>
        {(tick) => (
          <>
            <line class="grid" x1={plot().x} x2={plot().x + plot().width} y1={valueY(plot(), tick, scale().min, scale().max)} y2={valueY(plot(), tick, scale().min, scale().max)} />
            <text class="axis" x={plot().x - 8} y={valueY(plot(), tick, scale().min, scale().max) + 3.5} text-anchor="end">
              {formatValue(tick)}
            </text>
          </>
        )}
      </For>
      <For each={props.labels}>
        {(name, i) => (
          <text class="lbl" x={bandCenter(plot(), props.labels.length, i())} y={props.height - 6} text-anchor="middle">
            {name}
          </text>
        )}
      </For>
      <Show when={props.type === "bar"}>
        <For each={barRects(plot(), values(), scale().min, scale().max)}>
          {(rect) => <rect x={rect.x} y={rect.y} width={rect.width} height={rect.height} rx={2} fill={chartColor(rect.series)} />}
        </For>
      </Show>
      <Show when={props.type === "area"}>
        <For each={values()}>{(series, i) => <path d={areaPath(plot(), series, scale().min, scale().max)} fill={chartColor(i())} fill-opacity={0.14} />}</For>
      </Show>
      <Show when={props.type === "line" || props.type === "area"}>
        <For each={values()}>
          {(series, i) => (
            <>
              <path d={linePath(plot(), series, scale().min, scale().max)} fill="none" stroke={chartColor(i())} stroke-width={2} stroke-linejoin="round" stroke-linecap="round" />
              <For each={series}>{(value, j) => <circle cx={bandCenter(plot(), series.length, j())} cy={valueY(plot(), value, scale().min, scale().max)} r={2.5} fill={chartColor(i())} />}</For>
            </>
          )}
        </For>
      </Show>
    </>
  )
}

function Donut(props: { labels: ReadonlyArray<string>; values: ReadonlyArray<number>; unit?: string; height: number }) {
  const r = () => Math.min(props.height / 2 - 8, 90)
  const total = () => props.values.reduce((sum, value) => sum + Math.max(value, 0), 0)
  return (
    <>
      <For each={donutArcs(props.values, WIDTH / 2, props.height / 2, r(), r() * 0.62)}>{(arc) => <path d={arc.path} fill={chartColor(arc.index)} />}</For>
      <text class="val" x={WIDTH / 2} y={props.height / 2 + 4} text-anchor="middle">
        {formatValue(total(), props.unit)}
      </text>
    </>
  )
}

/**
 * 迷你折线(样张 `data-chart="spark"`):一排数字的走势,放在键值卡的数字旁边;不带坐标轴,最后一个点加圆点。
 * 纵向按这排数自己的最小到最大铺开。对读屏是一张图,`label` 由调用方写成整句(含每个数)。
 */
export function Sparkline(props: { values: ReadonlyArray<number>; label: string; width?: number; height?: number; color?: number }) {
  const width = () => props.width ?? 96
  const height = () => props.height ?? 28
  const points = createMemo(() => {
    const values = props.values
    const max = Math.max(...values)
    const min = Math.min(...values)
    const range = max - min || 1
    return values.map((value, i) => ({
      x: values.length > 1 ? ((width() - 4) * i) / (values.length - 1) + 2 : width() / 2,
      y: height() - 3 - ((height() - 6) * (value - min)) / range,
    }))
  })
  const color = () => chartColor(props.color ?? 0)
  return (
    <svg class="ui-chart ui-spark" width={width()} height={height()} viewBox={`0 0 ${width()} ${height()}`} role="img" aria-label={props.label}>
      <polyline points={points().map((point) => `${point.x.toFixed(1)},${point.y.toFixed(1)}`).join(" ")} fill="none" stroke={color()} stroke-width={1.6} stroke-linejoin="round" stroke-linecap="round" />
      <Show when={points().at(-1)}>{(last) => <circle cx={last().x} cy={last().y} r={2.2} fill={color()} />}</Show>
    </svg>
  )
}

/**
 * 额度表:已用 / 总量。超过 warnAt 变警示色,超过 critAt 变错误色(文字同时给出百分比,颜色不单独承担信号)。
 * ring 用于空间紧凑处(例如上下文用量)。
 */
export function QuotaMeter(props: {
  label: string
  used: number
  total: number
  unit?: string
  variant?: "bar" | "ring"
  warnAt?: number
  critAt?: number
  footStart?: string
  footEnd?: string
  size?: number
}) {
  const ratio = () => (props.total > 0 ? Math.min(Math.max(props.used / props.total, 0), 1) : 0)
  const level = () => (ratio() >= (props.critAt ?? 0.95) ? "crit" : ratio() >= (props.warnAt ?? 0.8) ? "warn" : "")
  const percent = () => `${Math.round(ratio() * 100)}%`
  const valueText = () => `${formatValue(props.used, props.unit)} / ${formatValue(props.total, props.unit)}(${percent()})`
  const aria = () => ({ role: "meter" as const, "aria-label": props.label, "aria-valuemin": 0, "aria-valuemax": props.total, "aria-valuenow": props.used, "aria-valuetext": valueText() })
  return (
    <Show
      when={props.variant === "ring"}
      fallback={
        <div class="ui-meter" {...aria()}>
          <div class="ui-meter-h">
            <b>{props.label}</b>
            <span class="v">
              {formatValue(props.used, props.unit)} <small>/ {formatValue(props.total, props.unit)}</small>
            </span>
          </div>
          <div class="ui-meter-bar">
            <i class={level() || undefined} style={{ width: percent() }} />
          </div>
          <Show when={props.footStart || props.footEnd}>
            <div class="ui-meter-f">
              <span>{props.footStart}</span>
              <span>{props.footEnd}</span>
            </div>
          </Show>
        </div>
      }
    >
      <Ring ratio={ratio()} level={level()} size={props.size ?? 18} aria={aria()} />
    </Show>
  )
}

function Ring(props: { ratio: number; level: string; size: number; aria: JSX.AriaAttributes & { role: "meter" } }) {
  const stroke = () => Math.max(2, props.size / 8)
  const r = () => (props.size - stroke()) / 2
  const length = () => 2 * Math.PI * r()
  const color = () => (props.level === "crit" ? "var(--a-error)" : props.level === "warn" ? "var(--a-warning)" : "var(--a-text-secondary)")
  return (
    <svg class="ui-ring" width={props.size} height={props.size} viewBox={`0 0 ${props.size} ${props.size}`} {...props.aria}>
      <circle cx={props.size / 2} cy={props.size / 2} r={r()} fill="none" stroke="var(--a-bg-inset)" stroke-width={stroke()} />
      <circle
        cx={props.size / 2}
        cy={props.size / 2}
        r={r()}
        fill="none"
        stroke={color()}
        stroke-width={stroke()}
        stroke-linecap="round"
        stroke-dasharray={`${length() * props.ratio} ${length()}`}
        transform={`rotate(-90 ${props.size / 2} ${props.size / 2})`}
      />
    </svg>
  )
}
