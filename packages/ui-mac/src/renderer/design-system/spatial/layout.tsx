// PageScaffold / Breadcrumb / SplitPane / ResizableRail。
import { createSignal, For, Show, type JSX } from "solid-js"
import { Icon } from "../icons"

/** 页面版心:fluid = 工作台(1040),centered = 设置等阅读型页面(720 居中)。 */
export function PageScaffold(props: { title: string; variant?: "fluid" | "centered"; actions?: JSX.Element; breadcrumb?: JSX.Element; children: JSX.Element }) {
  return (
    <div class="page ui-scroll-y">
      <div class={["page-in", props.variant ?? "fluid"].join(" ")}>
        {props.breadcrumb}
        <div class="page-h">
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

/** 键盘与指针共用的拖拽宽度逻辑:钳在 [min, max],方向键每次 16px。 */
function useDragWidth(initial: () => number, min: number, max: number, onCommit?: (width: number) => void, invert = false) {
  const [width, setWidth] = createSignal(initial())
  const clamp = (value: number) => Math.min(max, Math.max(min, Math.round(value)))
  const start = (event: PointerEvent) => {
    event.preventDefault()
    const origin = event.clientX
    const base = width()
    const move = (e: PointerEvent) => setWidth(clamp(base + (invert ? origin - e.clientX : e.clientX - origin)))
    const up = () => {
      window.removeEventListener("pointermove", move)
      window.removeEventListener("pointerup", up)
      onCommit?.(width())
    }
    window.addEventListener("pointermove", move)
    window.addEventListener("pointerup", up)
  }
  const key = (event: KeyboardEvent) => {
    const step = event.shiftKey ? 64 : 16
    const sign = event.key === "ArrowLeft" ? (invert ? 1 : -1) : event.key === "ArrowRight" ? (invert ? -1 : 1) : 0
    if (!sign) return
    event.preventDefault()
    setWidth(clamp(width() + sign * step))
    onCommit?.(width())
  }
  return { width, start, key }
}

/** 右栏:左缘拖拽改宽(默认 360–720),宽度由调用方持有(onWidthChange 在松手 / 键盘时回调)。 */
export function ResizableRail(props: { width: number; onWidthChange?: (width: number) => void; min?: number; max?: number; label: string; children: JSX.Element }) {
  const min = props.min ?? 360
  const max = props.max ?? 720
  const drag = useDragWidth(() => props.width, min, max, props.onWidthChange, true)
  return (
    <aside class="rr" style={{ width: `${drag.width()}px` }} aria-label={props.label}>
      <div
        class="rr-handle"
        role="separator"
        aria-orientation="vertical"
        aria-label={`调整${props.label}宽度`}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={drag.width()}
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
  const drag = useDragWidth(() => props.startWidth, props.min ?? 200, props.max ?? 640, props.onWidthChange)
  return (
    <div class="ui-split">
      <div class="ui-split-start" style={{ width: `${drag.width()}px` }}>
        {props.start}
      </div>
      <div
        class="ui-split-handle"
        role="separator"
        aria-orientation="vertical"
        aria-label={props.label}
        aria-valuenow={drag.width()}
        tabIndex={0}
        onPointerDown={drag.start}
        onKeyDown={drag.key}
      />
      <div class="ui-split-end">{props.end}</div>
    </div>
  )
}
