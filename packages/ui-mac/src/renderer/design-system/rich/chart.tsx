// Chart(SVG:柱/线/面/环)与 QuotaMeter(条/环)。颜色只用 --a-chart-1..6 与语义令牌。
// 图表对读屏是一张带标题的图,同时附一张隐藏的数据表,数字可被逐格读到。
import { createMemo, createSignal, For, Show, type JSX } from "solid-js"
import { areaPath, barRects, bandCenter, chartColor, columnTotals, compactNumber, donutArcs, formatValue, linePath, niceScale, stackedRects, textWidth, valueY, type Plot } from "./chart-geometry"
import { Icon } from "../icons"

export type ChartKind = "bar" | "line" | "area" | "donut"
export type ChartSeriesData = { name: string; values: ReadonlyArray<number> }

const WIDTH = 600
const AXIS_FONT = 10.5

/**
 * 图表上方的关键数字(#timeline-rich-blocks `.ui-kpi`):每个系列的最新值,以及比上一个点涨了(↗)还是跌了(↘)多少。
 * 色块与系列名同时充当图例。环形图与只有一个点的系列没有「上一个点」,不给涨跌。
 */
function ChartSummary(props: { series: ReadonlyArray<ChartSeriesData>; unit?: string }) {
  return (
    <div class="ui-chart-kpis">
      <For each={props.series}>
        {(series, i) => {
          const last = () => series.values.at(-1)
          const change = () => (series.values.length > 1 ? last()! - series.values.at(-2)! : 0)
          return (
            <Show when={last() !== undefined}>
              <div class="ui-kpi">
                <span class="k">
                  <i class="sw" style={{ background: chartColor(i()) }} />
                  {series.name}
                </span>
                <span class="v">{formatValue(last()!, props.unit)}</span>
                <Show when={change() !== 0}>
                  <span class={`dt ${change() > 0 ? "up" : "down"}`} aria-label={`${change() > 0 ? "比上一个点高" : "比上一个点低"} ${formatValue(Math.abs(change()))}`}>
                    <Icon name={change() > 0 ? "arrow-up-right" : "arrow-down-right"} size={12} />
                    {formatValue(Math.abs(change()))}
                  </span>
                </Show>
              </div>
            </Show>
          )
        }}
      </For>
    </div>
  )
}

type ChartProps = {
  type: ChartKind
  labels: ReadonlyArray<string>
  series: ReadonlyArray<ChartSeriesData>
  title?: string
  unit?: string
  max?: number
  height?: number
  /** 在图上方给出关键数字(各系列最新值与涨跌);给了就不再画单独的图例。环形图不适用。 */
  summary?: boolean
  /** 柱状图把各序列叠成一根(构成,例如花费按来源);不给则并排。 */
  stacked?: boolean
  /** 数值的读法(悬停读数、读屏数据表、环心合计);不给则按 unit 写。 */
  format?: (value: number) => string
  /** 纵轴刻度的读法;不给则上万写「万」、上亿写「亿」。 */
  tickFormat?: (value: number) => string
  /** 图例行尾(例如合计);给了就总显示图例行。 */
  legendEnd?: JSX.Element
}

export function Chart(props: ChartProps) {
  const height = () => props.height ?? 220
  const label = () => props.title ?? "图表"
  const summary = () => props.summary === true && props.type !== "donut"
  const read = (value: number) => (props.format ? props.format(value) : formatValue(value, props.unit))
  const showLegend = () => !summary() && (props.type === "donut" || props.series.length > 1 || props.legendEnd !== undefined)
  const legend = () =>
    props.type === "donut" ? props.labels.map((name, i) => ({ name, color: chartColor(i) })) : props.series.length > 1 ? props.series.map((s, i) => ({ name: s.name, color: chartColor(i) })) : []
  return (
    <figure class="ui-chart-fig">
      <Show when={summary()}>
        <ChartSummary series={props.series} unit={props.unit} />
      </Show>
      <svg class="ui-chart" viewBox={`0 0 ${WIDTH} ${height()}`} width="100%" role="img" aria-label={label()}>
        <Show when={props.type === "donut"} fallback={<Cartesian {...props} height={height()} read={read} />}>
          <Donut labels={props.labels} values={props.series[0]?.values ?? []} read={read} height={height()} />
        </Show>
      </svg>
      <Show when={showLegend()}>
        <div class="ui-legend">
          <For each={legend()}>
            {(item) => (
              <span aria-hidden="true">
                <i style={{ background: item.color }} />
                {item.name}
              </span>
            )}
          </For>
          <Show when={props.legendEnd}>
            <span class="grow" />
            {props.legendEnd}
          </Show>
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
                <For each={props.series}>{(s) => <td>{read(s.values[i()] ?? 0)}</td>}</For>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </figure>
  )
}

function Cartesian(props: ChartProps & { height: number; read: (value: number) => string }) {
  const values = () => props.series.map((s) => s.values)
  const stacked = () => props.type === "bar" && props.stacked === true
  const scale = createMemo(() => {
    const all = stacked() ? columnTotals(values()) : props.series.flatMap((s) => [...s.values])
    return niceScale(Math.min(0, ...all), props.max ?? Math.max(0, ...all))
  })
  const tick = (value: number) => (props.tickFormat ?? compactNumber)(value)
  // 左侧留白按最长的刻度文字定:「12.5 万」「¥1,200」都不压到图上,也不留一大片空。
  const gutter = createMemo(() => Math.ceil(Math.max(...scale().ticks.map((value) => textWidth(tick(value), AXIS_FONT)), 0)) + 14)
  const plot = (): Plot => ({ x: gutter(), y: 18, width: WIDTH - gutter() - 10, height: props.height - 42 })
  const rects = createMemo(() => (stacked() ? stackedRects(plot(), values(), scale().min, scale().max) : barRects(plot(), values(), scale().min, scale().max)))
  // 悬停一个类目:柱顶写出读数(叠加柱 / 单序列写这一根的总数,并排多序列每根各写)。
  const [hover, setHover] = createSignal<number>()
  const count = () => Math.max(props.labels.length, ...values().map((series) => series.length))
  const band = () => plot().width / Math.max(count(), 1)
  const segment = (rect: { series: number; index: number; value: number }) =>
    `${props.labels[rect.index] ?? ""}${props.series.length > 1 ? ` · ${props.series[rect.series]?.name ?? ""}` : ""}:${props.read(rect.value)}`
  const readouts = () => {
    const index = hover()
    if (index === undefined) return []
    if (stacked() || props.series.length === 1) {
      const total = stacked() ? (columnTotals(values())[index] ?? 0) : (values()[0]?.[index] ?? 0)
      return [{ x: bandCenter(plot(), count(), index), y: valueY(plot(), Math.max(total, 0), scale().min, scale().max) - 6, text: props.read(total) }]
    }
    return rects()
      .filter((rect) => rect.index === index)
      .map((rect) => ({ x: rect.x + rect.width / 2, y: rect.y - 6, text: props.read(rect.value) }))
  }
  return (
    <>
      <For each={scale().ticks}>
        {(value) => (
          <>
            <line class="grid" x1={plot().x} x2={plot().x + plot().width} y1={valueY(plot(), value, scale().min, scale().max)} y2={valueY(plot(), value, scale().min, scale().max)} />
            <text class="axis" x={plot().x - 8} y={valueY(plot(), value, scale().min, scale().max) + 3.5} text-anchor="end">
              {tick(value)}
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
        <For each={rects()}>
          {(rect) => (
            <rect class="bar" classList={{ dim: hover() !== undefined && hover() !== rect.index }} x={rect.x} y={rect.y} width={rect.width} height={rect.height} rx={2} fill={chartColor(rect.series)}>
              <title>{segment(rect)}</title>
            </rect>
          )}
        </For>
        <For each={Array.from({ length: count() }, (_, i) => i)}>
          {(index) => (
            <rect class="hit" x={plot().x + band() * index} y={plot().y} width={band()} height={plot().height} onPointerEnter={() => setHover(index)} onPointerLeave={() => setHover(undefined)}>
              <title>{`${props.labels[index] ?? ""}:${props.read(stacked() ? (columnTotals(values())[index] ?? 0) : (values()[0]?.[index] ?? 0))}`}</title>
            </rect>
          )}
        </For>
        <For each={readouts()}>
          {(readout) => (
            <text class="val" x={readout.x} y={readout.y} text-anchor="middle" data-chart-readout>
              {readout.text}
            </text>
          )}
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

function Donut(props: { labels: ReadonlyArray<string>; values: ReadonlyArray<number>; read: (value: number) => string; height: number }) {
  const r = () => Math.min(props.height / 2 - 8, 90)
  const total = () => props.values.reduce((sum, value) => sum + Math.max(value, 0), 0)
  return (
    <>
      <For each={donutArcs(props.values, WIDTH / 2, props.height / 2, r(), r() * 0.62)}>{(arc) => <path d={arc.path} fill={chartColor(arc.index)} />}</For>
      <text class="val" x={WIDTH / 2} y={props.height / 2 + 4} text-anchor="middle">
        {props.read(total())}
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
 * ring 用于空间紧凑处(例如上下文用量);track 只画一条进度条,名字与读数只给读屏 —— 数字已经由旁边的文字说过一次
 * (下载进度「86 MB / 212 MB」)时用它,同一个状态不重复显示。
 */
export function QuotaMeter(props: {
  label: string
  used: number
  total: number
  unit?: string
  variant?: "bar" | "ring" | "track"
  warnAt?: number
  critAt?: number
  footStart?: string
  footEnd?: string
  /** 标题行右侧的读数:`amount` = 已用 / 总量(默认);`percent` = 百分比,后面可跟一句 note(例如「16:40 重置」)。 */
  readout?: "amount" | "percent"
  note?: string
  size?: number
}) {
  const ratio = () => (props.total > 0 ? Math.min(Math.max(props.used / props.total, 0), 1) : 0)
  const level = () => (ratio() >= (props.critAt ?? 0.95) ? "crit" : ratio() >= (props.warnAt ?? 0.8) ? "warn" : "")
  const percent = () => `${Math.round(ratio() * 100)}%`
  // track 的数字由旁边的文字给出,读屏只读百分比。
  const valueText = () => (props.variant === "track" ? percent() : `${formatValue(props.used, props.unit)} / ${formatValue(props.total, props.unit)}(${percent()})`)
  const aria = () => ({ role: "meter" as const, "aria-label": props.label, "aria-valuemin": 0, "aria-valuemax": props.total, "aria-valuenow": props.used, "aria-valuetext": valueText() })
  return (
    <Show
      when={props.variant === "ring"}
      fallback={
        <div class="ui-meter" {...aria()}>
          <Show when={props.variant !== "track"}>
            <div class="ui-meter-h">
              <b>{props.label}</b>
              <Show
                when={props.readout === "percent"}
                fallback={
                  <span class="v">
                    {formatValue(props.used, props.unit)} <small>/ {formatValue(props.total, props.unit)}</small>
                  </span>
                }
              >
                <span class="v">
                  {percent()}
                  <Show when={props.note}>
                    <small> · {props.note}</small>
                  </Show>
                </span>
              </Show>
            </div>
          </Show>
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

export type MeterSegment = { label: string; value: number }

/**
 * 分段占用条(#2000 样张:上下文的规则 / 技能 / 对话,本机存储的各类占用):一条条按顺序取图表色,剩下的是底色;
 * 图例逐段写名字与数(`format` 由调用方给单位),`remaining` 给了就多一行「剩余」。`legend="columns"` 排成一行几列,每列「名字 数」在同一行。
 */
export function StackedMeter(props: {
  label: string
  total: number
  segments: readonly MeterSegment[]
  format: (value: number) => string
  remaining?: string
  legend?: "rows" | "columns"
}) {
  const width = (value: number) => (props.total > 0 ? `${Math.min(Math.max(value / props.total, 0), 1) * 100}%` : "0%")
  const used = () => props.segments.reduce((sum, segment) => sum + Math.max(segment.value, 0), 0)
  const valueText = () => props.segments.map((segment) => `${segment.label} ${props.format(segment.value)}`).join(",")
  return (
    <div class="ui-meter ui-stacked">
      <div
        class="ui-meter-bar stack"
        role="meter"
        aria-label={props.label}
        aria-valuemin={0}
        aria-valuemax={props.total}
        aria-valuenow={used()}
        aria-valuetext={valueText()}
      >
        <For each={props.segments}>{(segment, index) => <i data-segment={segment.label} style={{ width: width(segment.value), background: chartColor(index()) }} />}</For>
      </div>
      <Show
        when={props.legend === "columns"}
        fallback={
          <div class="ui-legend rows" aria-hidden="true">
            <For each={props.segments}>
              {(segment, index) => (
                <>
                  <span>
                    <i style={{ background: chartColor(index()) }} />
                    {segment.label}
                  </span>
                  <b class="num">{props.format(segment.value)}</b>
                </>
              )}
            </For>
            <Show when={props.remaining}>
              {(label) => (
                <>
                  <span>
                    <i class="rest" />
                    {label()}
                  </span>
                  <b class="num">{props.format(Math.max(props.total - used(), 0))}</b>
                </>
              )}
            </Show>
          </div>
        }
      >
        {/* 横排(样张 #settings-memory-storage 本机存储):一类一列,名字与数在同一行。 */}
        <div class="ui-legend cols" aria-hidden="true">
          <For each={props.segments}>
            {(segment, index) => (
              <span>
                <i style={{ background: chartColor(index()) }} />
                {segment.label} <b class="num">{props.format(segment.value)}</b>
              </span>
            )}
          </For>
          <Show when={props.remaining}>
            {(label) => (
              <span>
                <i class="rest" />
                {label()} <b class="num">{props.format(Math.max(props.total - used(), 0))}</b>
              </span>
            )}
          </Show>
        </div>
      </Show>
    </div>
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
