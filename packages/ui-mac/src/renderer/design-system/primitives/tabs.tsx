// Tabs 只切异质子面板(不承载顶层页面路由);SegmentedControl 只筛选/切换同一数据集的视图(ADR-057 决定 3)。
import { Tabs as KTabs } from "@kobalte/core/tabs"
import { ToggleGroup } from "@kobalte/core/toggle-group"
import { For, Show, splitProps, type JSX } from "solid-js"
import { BrandIcon, Icon, type BrandName, type IconName } from "../icons"
import { StatusIndicator } from "../cross-cutting"

/** `count`:页签上的数字角标(0 或缺省不显示);`active`:页签里有东西在跑(运行状态点)。 */
/** `brand`:真实品牌标记(Word / Excel / PPT / PDF 等),有它就不画线性图标。 */
export type TabItem<V extends string> = { value: V; label: string; icon?: IconName; brand?: BrandName; count?: number; active?: boolean; content: () => JSX.Element; onClose?: () => void }

const ARROWS = new Set(["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End"])

/**
 * 页签条不该接管的键(C21 AC2,WAI-ARIA APG):横排页签条的 ↑↓ 属于页面 / 时间线滚动,纵排的 ←→ 同理;
 * 带修饰键的方向键归系统(⌘⌥←→、VoiceOver 的 ⌃⌥ + 方向键)。Kobalte 0.13 的页签条把它们都当导航处理并
 * preventDefault,这里不把它们交给它 —— 既不切页签,也不阻止默认行为,照常冒泡给外层与窗口监听。
 */
export function tabsPassThroughKey(event: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey">, orientation: string | undefined): boolean {
  if (!ARROWS.has(event.key)) return false
  if (event.ctrlKey || event.metaKey || event.altKey) return true
  return orientation === "vertical" ? event.key === "ArrowLeft" || event.key === "ArrowRight" : event.key === "ArrowUp" || event.key === "ArrowDown"
}

/** KTabs.List 的渲染元素:拿到 Kobalte 合成好的 onKeyDown,对不归页签条的键直接不调用它。 */
function TabList(props: JSX.HTMLAttributes<HTMLDivElement> & { "aria-orientation"?: string }) {
  const [local, rest] = splitProps(props, ["onKeyDown"])
  return (
    <div
      {...rest}
      onKeyDown={(event) => {
        if (tabsPassThroughKey(event, props["aria-orientation"])) return
        const handler = local.onKeyDown
        if (typeof handler === "function") handler(event)
        else if (Array.isArray(handler)) handler[0](handler[1], event)
      }}
    />
  )
}

/**
 * `fill`(#1929):页签根撑满父级的剩余高度,面板再撑满页签根 —— 面板里的内容(终端)有确定的高度可参照。
 * `trailing`(#1994 design §4.7):页签列表右侧的动作位(不在页签的方向键序里);传了这个键,头部结构就固定带它,
 * 值变成 undefined 只是那个位置空着,页签列表不重挂。
 */
export function Tabs<V extends string>(props: {
  value: V
  onChange: (value: V) => void
  items: ReadonlyArray<TabItem<V>>
  label: string
  class?: string
  fill?: boolean
  trailing?: JSX.Element
}) {
  const withTrailing = "trailing" in props
  const list = () => (
    <KTabs.List as={TabList} class="ui-tabs" aria-label={props.label}>
      <For each={props.items}>
        {(item) => (
          <KTabs.Trigger value={item.value} class="ui-tab" classList={{ shrink: !!item.onClose }}>
            <Show when={item.brand} fallback={<Show when={item.icon}>{(icon) => <Icon name={icon()} size={14} />}</Show>}>
              {(brand) => <BrandIcon name={brand()} size={16} />}
            </Show>
            <span class="ellipsis">{item.label}</span>
            <Show when={item.active}>
              <StatusIndicator status="running" variant="only" label="运行中" />
            </Show>
            <Show when={item.count !== undefined}>
              <span class="ui-badge count">{item.count}</span>
            </Show>
            <Show when={item.onClose}>
              {(close) => (
                <span
                  class="x"
                  role="button"
                  tabIndex={-1}
                  aria-label={`关闭 ${item.label}`}
                  onClick={(event) => {
                    event.stopPropagation()
                    close()()
                  }}
                >
                  <Icon name="x" size={12} />
                </span>
              )}
            </Show>
          </KTabs.Trigger>
        )}
      </For>
    </KTabs.List>
  )
  return (
    <KTabs
      value={props.value}
      onChange={(value) => props.onChange(value as V)}
      class={["ui-tabs-root", props.fill ? "fill" : "", props.class ?? ""].filter(Boolean).join(" ")}
    >
      {withTrailing ? (
        <div class="ui-tabs-h">
          {list()}
          <span class="ui-tabs-acts">{props.trailing}</span>
        </div>
      ) : (
        list()
      )}
      <For each={props.items}>{(item) => <KTabs.Content value={item.value}>{item.content()}</KTabs.Content>}</For>
    </KTabs>
  )
}

export type SegmentItem<V extends string> = { value: V; label: string; icon?: IconName; count?: number }

export function SegmentedControl<V extends string>(props: {
  value: V
  onChange: (value: V) => void
  items: ReadonlyArray<SegmentItem<V>>
  label: string
  size?: "sm" | "md"
}) {
  return (
    <ToggleGroup
      class={["ui-seg", props.size === "sm" ? "sm" : ""].filter(Boolean).join(" ")}
      value={props.value}
      // 再点已选中项会让 ToggleGroup 给出 null;筛选总有一个当前值,所以忽略它。
      onChange={(value) => value !== null && props.onChange(value as V)}
      aria-label={props.label}
    >
      <For each={props.items}>
        {(item) => (
          <ToggleGroup.Item value={item.value} class="ui-seg-item">
            <Show when={item.icon}>{(icon) => <Icon name={icon()} size={14} />}</Show>
            {item.label}
            <Show when={item.count !== undefined}>
              <span class="cnt num">{item.count}</span>
            </Show>
          </ToggleGroup.Item>
        )}
      </For>
    </ToggleGroup>
  )
}
