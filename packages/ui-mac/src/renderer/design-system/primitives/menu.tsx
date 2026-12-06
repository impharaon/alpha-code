// DropdownMenu / ContextMenu(Kobalte):同一份菜单项描述,两种触发方式。
import { ContextMenu as KContextMenu } from "@kobalte/core/context-menu"
import { DropdownMenu as KDropdownMenu } from "@kobalte/core/dropdown-menu"
import { For, Match, Show, Switch, type JSX } from "solid-js"
import type { DisabledReason } from "../contracts"
import { Icon, type IconName } from "../icons"
import { KbdCombo } from "./kbd"

export type MenuEntry =
  | { kind?: "item"; label: string; icon?: IconName; shortcut?: string; danger?: boolean; disabledReason?: DisabledReason; onSelect: () => void }
  | { kind: "separator" }
  | { kind: "label"; label: string }

type MenuParts = typeof KDropdownMenu | typeof KContextMenu

function Entries(props: { parts: MenuParts; entries: ReadonlyArray<MenuEntry> }) {
  const Parts = props.parts
  return (
    <For each={props.entries}>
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
}) {
  return (
    <KDropdownMenu placement={props.placement ?? "bottom-end"} gutter={4} onOpenChange={props.onOpenChange}>
      <KDropdownMenu.Trigger class={props.triggerClass ?? "ui-iconbtn"} aria-label={props.label}>
        {props.trigger}
      </KDropdownMenu.Trigger>
      <KDropdownMenu.Portal>
        <KDropdownMenu.Content class="ui-root ui-pop static">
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
