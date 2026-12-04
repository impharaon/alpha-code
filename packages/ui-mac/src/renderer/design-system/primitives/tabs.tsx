// Tabs 只切异质子面板(不承载顶层页面路由);SegmentedControl 只筛选/切换同一数据集的视图(ADR-057 决定 3)。
import { Tabs as KTabs } from "@kobalte/core/tabs"
import { ToggleGroup } from "@kobalte/core/toggle-group"
import { For, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { StatusIndicator } from "../cross-cutting"

/** `count`:页签上的数字角标(0 或缺省不显示);`active`:页签里有东西在跑(运行状态点)。 */
export type TabItem<V extends string> = { value: V; label: string; icon?: IconName; count?: number; active?: boolean; content: () => JSX.Element; onClose?: () => void }

export function Tabs<V extends string>(props: { value: V; onChange: (value: V) => void; items: ReadonlyArray<TabItem<V>>; label: string; class?: string }) {
  return (
    <KTabs value={props.value} onChange={(value) => props.onChange(value as V)} class={props.class}>
      <KTabs.List class="ui-tabs" aria-label={props.label}>
        <For each={props.items}>
          {(item) => (
            <KTabs.Trigger value={item.value} class="ui-tab">
              <Show when={item.icon}>{(icon) => <Icon name={icon()} size={14} />}</Show>
              {item.label}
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
