// Switch / Checkbox / RadioGroup(Kobalte)。带禁用原因时用 readOnly:控件仍可聚焦,原因可读,值不可改。
import { Checkbox as KCheckbox } from "@kobalte/core/checkbox"
import { RadioGroup as KRadioGroup } from "@kobalte/core/radio-group"
import { Switch as KSwitch } from "@kobalte/core/switch"
import { For, Show, type JSX } from "solid-js"
import type { DisabledReason } from "../contracts"
import { Icon } from "../icons"
import { DisabledReasonTip } from "./tooltip"

type ToggleBase = {
  checked: boolean
  onChange: (checked: boolean) => void
  /** 可见标签;只放控件时用 ariaLabel 给出可读名称。 */
  label?: JSX.Element
  ariaLabel?: string
  disabled?: boolean
  disabledReason?: DisabledReason
  class?: string
}

export function Switch(props: ToggleBase & { pending?: boolean }) {
  return (
    <DisabledReasonTip reason={props.disabledReason}>
      <KSwitch
        class={["ui-choice", props.class ?? ""].filter(Boolean).join(" ")}
        checked={props.checked}
        onChange={props.onChange}
        disabled={props.disabled}
        readOnly={Boolean(props.disabledReason)}
        aria-label={props.ariaLabel}
      >
        <KSwitch.Input />
        <KSwitch.Control class={["ui-switch", props.pending ? "is-pending" : ""].filter(Boolean).join(" ")} aria-disabled={props.disabledReason ? "true" : undefined} />
        <Show when={props.label}>
          <KSwitch.Label>{props.label}</KSwitch.Label>
        </Show>
      </KSwitch>
    </DisabledReasonTip>
  )
}

export function Checkbox(props: ToggleBase & { indeterminate?: boolean }) {
  return (
    <DisabledReasonTip reason={props.disabledReason}>
      <KCheckbox
        class={["ui-choice", props.class ?? ""].filter(Boolean).join(" ")}
        checked={props.checked}
        indeterminate={props.indeterminate}
        onChange={props.onChange}
        disabled={props.disabled}
        readOnly={Boolean(props.disabledReason)}
        aria-label={props.ariaLabel}
      >
        <KCheckbox.Input />
        <KCheckbox.Control class="ui-check" aria-disabled={props.disabledReason ? "true" : undefined}>
          <KCheckbox.Indicator>
            <Show when={props.indeterminate} fallback={<Icon name="check" size={12} />}>
              <Icon name="minus" size={12} />
            </Show>
          </KCheckbox.Indicator>
        </KCheckbox.Control>
        <Show when={props.label}>
          <KCheckbox.Label>{props.label}</KCheckbox.Label>
        </Show>
      </KCheckbox>
    </DisabledReasonTip>
  )
}

export type RadioOption<V extends string> = { value: V; label: JSX.Element; description?: JSX.Element; disabledReason?: DisabledReason }

/** 单选组。`card` 变体用于带说明的大选项(例如运行权限档)。 */
export function RadioGroup<V extends string>(props: {
  value: V | undefined
  options: ReadonlyArray<RadioOption<V>>
  onChange: (value: V) => void
  label: string
  variant?: "list" | "card"
  orientation?: "vertical" | "horizontal"
  disabled?: boolean
}) {
  return (
    <KRadioGroup
      class="ui-radio-group"
      value={props.value}
      onChange={(value) => {
        // 带禁用原因的项保持可聚焦(原因才读得到),但不能被选中:这里拦下,受控值不变。
        if (props.options.some((option) => option.value === value && option.disabledReason)) return
        props.onChange(value as V)
      }}
      orientation={props.orientation ?? "vertical"}
      disabled={props.disabled}
      aria-label={props.label}
    >
      <For each={props.options}>
        {(option) => (
          <DisabledReasonTip reason={option.disabledReason}>
            {(describedBy) => (
            <KRadioGroup.Item
              value={option.value}
              class={props.variant === "card" ? "ui-radio-card" : "ui-choice"}
              classList={{ "is-on": props.variant === "card" && props.value === option.value, "is-disabled": Boolean(option.disabledReason) }}
            >
              <KRadioGroup.ItemInput aria-disabled={option.disabledReason ? "true" : undefined} aria-describedby={describedBy} />
              <KRadioGroup.ItemControl class="ui-radio" aria-disabled={option.disabledReason ? "true" : undefined} />
              <span class="grow">
                <KRadioGroup.ItemLabel>{option.label}</KRadioGroup.ItemLabel>
                <Show when={option.description}>
                  <KRadioGroup.ItemDescription class="ui-hint">{option.description}</KRadioGroup.ItemDescription>
                </Show>
              </span>
            </KRadioGroup.Item>
            )}
          </DisabledReasonTip>
        )}
      </For>
    </KRadioGroup>
  )
}
