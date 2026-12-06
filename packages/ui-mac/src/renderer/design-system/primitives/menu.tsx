// DropdownMenu / ContextMenu(Kobalte):同一份菜单项描述,两种触发方式。
import { ContextMenu as KContextMenu } from "@kobalte/core/context-menu"
import { DropdownMenu as KDropdownMenu } from "@kobalte/core/dropdown-menu"
import { createMemo, For, Match, Show, Switch, type JSX } from "solid-js"
import type { DisabledReason } from "../contracts"
import { Icon, type IconName } from "../icons"
import { KbdCombo } from "./kbd"

export type MenuEntry =
  | { kind?: "item"; label: string; icon?: IconName; shortcut?: string; danger?: boolean; disabledReason?: DisabledReason; onSelect: () => void }
  | { kind: "separator" }
  | { kind: "label"; label: string }

type MenuParts = typeof KDropdownMenu | typeof KContextMenu

/** 两项是不是同一项:每个字段都相同(禁用原因比文字),选中时调的是同一个函数。 */
function sameEntry(a: MenuEntry, b: MenuEntry): boolean {
  const left = a as Record<string, unknown>
  const right = b as Record<string, unknown>
  const keys = Object.keys(left)
  if (keys.length !== Object.keys(right).length) return false
  return keys.every(
    (key) =>
      left[key] === right[key] ||
      (key === "disabledReason" && (left[key] as DisabledReason | undefined)?.message === (right[key] as DisabledReason | undefined)?.message),
  )
}

/**
 * 菜单开着时条目被重算(例如账户现值回来):没变的项沿用上一次的对象。`For` 按对象认节点,
 * 换成新对象就拆掉重建 —— 键盘焦点所在的那一项一拆,焦点掉到页面上,回车不起作用。
 */
function stableEntries(entries: () => ReadonlyArray<MenuEntry>) {
  let previous: ReadonlyArray<MenuEntry> = []
  return createMemo(() => {
    const unused = [...previous]
    const next = entries().map((entry) => {
      const at = unused.findIndex((old) => sameEntry(old, entry))
      return at < 0 ? entry : unused.splice(at, 1)[0]!
    })
    previous = next
    return next
  })
}

function Entries(props: { parts: MenuParts; entries: ReadonlyArray<MenuEntry> }) {
  const Parts = props.parts
  const entries = stableEntries(() => props.entries)
  return (
    <For each={entries()}>
      {(entry) => (
        <Switch>
          <Match when={entry.kind === "separator"}>
            <Parts.Separator class="ui-pop-sep" />
          </Match>
          <Match when={entry.kind === "label" && entry}>
            {(label) => <div class="ui-pop-label">{(label() as { label: string }).label}</div>}
          </Match>
          <Match when={(entry.kind === undefined || entry.kind === "item") && (entry as Extract<MenuEntry, { onSelect: () => void }>)}>
            {(item) => (
              <Parts.Item
                class={["ui-option", item().danger ? "is-danger" : ""].filter(Boolean).join(" ")}
                disabled={Boolean(item().disabledReason)}
                onSelect={() => item().onSelect()}
              >
                <Show when={item().icon}>{(icon) => <Icon name={icon()} size={14} class="lead" />}</Show>
                <span class="grow">
                  {item().label}
                  <Show when={item().disabledReason}>{(reason) => <span class="ui-option-why">{reason().message}</span>}</Show>
                </span>
                <Show when={item().shortcut}>{(combo) => <KbdCombo combo={combo()} />}</Show>
              </Parts.Item>
            )}
          </Match>
        </Switch>
      )}
    </For>
  )
}

export function DropdownMenu(props: {
  trigger: JSX.Element
  triggerClass?: string
  label: string
  entries: ReadonlyArray<MenuEntry>
  placement?: "bottom-start" | "bottom-end"
  /** 菜单打开 / 关闭时回调(例如打开时取新菜单里要显示的数)。 */
  onOpenChange?: (open: boolean) => void
  /** 弹出层上多加的类(调用方按自己的位置约束弹层,例如输入框里的菜单不宽于窗口)。 */
  contentClass?: string
  /** false:菜单开着时不把页面其余部分标成读屏隐藏(与同一工具条上的弹层一样);缺省为模态。 */
  modal?: boolean
}) {
  return (
    <KDropdownMenu placement={props.placement ?? "bottom-end"} gutter={4} modal={props.modal} onOpenChange={props.onOpenChange}>
      <KDropdownMenu.Trigger class={props.triggerClass ?? "ui-iconbtn"} aria-label={props.label}>
        {props.trigger}
      </KDropdownMenu.Trigger>
      <KDropdownMenu.Portal>
        <KDropdownMenu.Content class={["ui-root ui-pop static", props.contentClass].filter(Boolean).join(" ")}>
          <Entries parts={KDropdownMenu} entries={props.entries} />
        </KDropdownMenu.Content>
      </KDropdownMenu.Portal>
    </KDropdownMenu>
  )
}

/** 右键菜单:包住的区域右键(或键盘菜单键)弹出同一份菜单项。 */
export function ContextMenu(props: { entries: ReadonlyArray<MenuEntry>; children: JSX.Element; class?: string }) {
  return (
    <KContextMenu>
      <KContextMenu.Trigger as="div" class={props.class}>
        {props.children}
      </KContextMenu.Trigger>
      <KContextMenu.Portal>
        <KContextMenu.Content class="ui-root ui-pop static">
          <Entries parts={KContextMenu} entries={props.entries} />
        </KContextMenu.Content>
      </KContextMenu.Portal>
    </KContextMenu>
  )
}
