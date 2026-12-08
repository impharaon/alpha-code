// PageScaffold / Breadcrumb / SplitPane / ResizableRail。
import { createSignal, For, Show, type JSX } from "solid-js"
import { Icon } from "../icons"

/**
 * 页面版心:fluid = 工作台(1040),centered = 设置等阅读型页面(720 居中)。
 * sticky = 长列表页:页头(标题 + 操作)吸在顶部,滚到底时范围切换与搜索仍在手边。
 */
export function PageScaffold(props: { title: string; variant?: "fluid" | "centered"; sticky?: boolean; actions?: JSX.Element; breadcrumb?: JSX.Element; children: JSX.Element }) {
  return (
    <div class="page ui-scroll-y">
      <div class={["page-in", props.variant ?? "fluid", props.sticky ? "sticky-top" : ""].filter(Boolean).join(" ")}>
        {props.breadcrumb}
        <div class={props.sticky ? "page-h sticky" : "page-h"}>
          <h1>{props.title}</h1>
          <Show when={props.actions}>
            <div class="acts">{props.actions}</div>
          </Show>
        </div>
        {props.children}
      </div>
    </div>
  )
}

export type Crumb = { label: string; onSelect?: () => void }

export function Breadcrumb(props: { items: ReadonlyArray<Crumb> }) {
  return (
    <nav class="ui-crumbs" aria-label="位置">
      <For each={props.items}>
        {(item, index) => (
          <>
            <Show when={index() > 0}>
              <Icon name="chevron-right" size={12} />
            </Show>
            <Show when={item.onSelect && index() < props.items.length - 1} fallback={<span class="cur" aria-current="page">{item.label}</span>}>
              <a
                href="#"
                onClick={(event) => {
                  event.preventDefault()
                  item.onSelect?.()
                }}
              >
                {item.label}
              </a>
            </Show>
          </>
        )}
      </For>
    </nav>
  )
}

/**
 * 键盘与指针共用的拖拽宽度逻辑(受控):宽度由调用方持有。拖动中每一步 onMove(实时),松手 onCommit;
 * 方向键每次 16px(Shift 64px),每按一次既 onMove 又 onCommit。结果钳在 [min, max()]。
 */
export function useDragWidth(options: {
  width: () => number
  min: number
  max: () => number
  onMove: (width: number) => void
  onCommit: (width: number) => void
  /** 分隔条在面板左缘(右栏):往左拖变宽。 */
  invert?: boolean
}) {
  const clamp = (value: number) => Math.min(options.max(), Math.max(options.min, Math.round(value)))
  const start = (event: PointerEvent) => {
    event.preventDefault()
    const origin = event.clientX
    const base = options.width()
    let last = base
    const move = (e: PointerEvent) => {
      last = clamp(base + (options.invert ? origin - e.clientX : e.clientX - origin))
      options.onMove(last)
    }
    const up = () => {
      window.removeEventListener("pointermove", move)
      window.removeEventListener("pointerup", up)
      options.onCommit(last)
    }
    window.addEventListener("pointermove", move)
    window.addEventListener("pointerup", up)
  }
  const key = (event: KeyboardEvent) => {
    const step = event.shiftKey ? 64 : 16
    const sign = event.key === "ArrowLeft" ? (options.invert ? 1 : -1) : event.key === "ArrowRight" ? (options.invert ? -1 : 1) : 0
    if (!sign) return
    event.preventDefault()
    const next = clamp(options.width() + sign * step)
    options.onMove(next)
    options.onCommit(next)
  }
  return { start, key }
}

/** 右栏:左缘拖拽改宽(默认 360–720),宽度由调用方持有(onWidthChange 在松手 / 键盘时回调)。 */
export function ResizableRail(props: { width: number; onWidthChange?: (width: number) => void; min?: number; max?: number; label: string; children: JSX.Element }) {
  const min = () => props.min ?? 360
  const max = () => props.max ?? 720
  const [width, setWidth] = createSignal(props.width)
  const drag = useDragWidth({ width, min: min(), max, onMove: setWidth, onCommit: (next) => props.onWidthChange?.(next), invert: true })
  return (
    <aside class="rr" style={{ width: `${width()}px` }} aria-label={props.label}>
      <div
        class="rr-handle"
        role="separator"
        aria-orientation="vertical"
        aria-label={`调整${props.label}宽度`}
        aria-valuemin={min()}
        aria-valuemax={max()}
        aria-valuenow={width()}
        tabIndex={0}
        onPointerDown={drag.start}
        onKeyDown={drag.key}
      />
      {props.children}
    </aside>
  )
}

/** 左右两栏,中间可拖分隔。 */
export function SplitPane(props: { start: JSX.Element; end: JSX.Element; startWidth: number; min?: number; max?: number; label: string; onWidthChange?: (width: number) => void }) {
  const [width, setWidth] = createSignal(props.startWidth)
  const drag = useDragWidth({ width, min: props.min ?? 200, max: () => props.max ?? 640, onMove: setWidth, onCommit: (next) => props.onWidthChange?.(next) })
  return (
    <div class="ui-split">
      <div class="ui-split-start" style={{ width: `${width()}px` }}>
        {props.start}
      </div>
      <div
        class="ui-split-handle"
        role="separator"
        aria-orientation="vertical"
        aria-label={props.label}
        aria-valuemin={props.min ?? 200}
        aria-valuemax={props.max ?? 640}
        aria-valuenow={width()}
        tabIndex={0}
        onPointerDown={drag.start}
        onKeyDown={drag.key}
      />
      <div class="ui-split-end">{props.end}</div>
    </div>
  )
}
