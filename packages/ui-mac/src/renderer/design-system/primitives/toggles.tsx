// Switch / Checkbox / RadioGroup(Kobalte)。带禁用原因时用 readOnly:控件仍可聚焦,原因可读,值不可改。
import { Checkbox as KCheckbox } from "@kobalte/core/checkbox"
import { RadioGroup as KRadioGroup } from "@kobalte/core/radio-group"
import { Switch as KSwitch } from "@kobalte/core/switch"
import { children, createContext, For, Show, useContext, type JSX } from "solid-js"
import type { DisabledReason } from "../contracts"
import { Icon } from "../icons"
import { DisabledReasonTip } from "./tooltip"

type ToggleBase = {
  checked: boolean
  onChange: (checked: boolean) => void
  /** 可见标签;只放控件时用 ariaLabel 给出可读名称,或用 ariaLabelledBy 指向页面上已有的标题。 */
  label?: JSX.Element
  ariaLabel?: string
  ariaLabelledBy?: string
  disabled?: boolean
  disabledReason?: DisabledReason
  class?: string
}

/**
 * 设置行交给行内控件的标题 id 与说明 id(#1941,由 SettingRow 提供)。行内开关自己没有名字时以行标题为名;
 * 行的说明总是落到 aria-describedby。
 */
export type SettingRowLabel = { titleId: string; descriptionId: string | undefined }
export const SettingRowLabelContext = createContext<SettingRowLabel>()

/**
 * 读屏读的是 Kobalte 那个真正的 <input>(根元素只是分组),所以名字与说明都落在 Input 上(#1941)。
 * 说明 = 禁用原因(DisabledReasonTip 交出的 id)+ 所在设置行的说明。
 */
function inputNaming(props: ToggleBase, hasLabel: () => boolean, describedBy: string | undefined) {
  const row = useContext(SettingRowLabelContext)
  return {
    get "aria-label"() {
      return props.ariaLabel
    },
    get "aria-labelledby"() {
      if (props.ariaLabelledBy) return props.ariaLabelledBy
      return hasLabel() || props.ariaLabel ? undefined : row?.titleId
    },
    get "aria-describedby"() {
      return [describedBy, row?.descriptionId].filter(Boolean).join(" ") || undefined
    },
  }
}

export function Switch(props: ToggleBase & { pending?: boolean }) {
  // 标签只解析一次:既要判断「有没有自己的名字」,又要渲染出来。
  const label = children(() => props.label)
  return (
    <DisabledReasonTip reason={props.disabledReason}>
      {(describedBy) => (
        <KSwitch
          class={["ui-choice", props.class ?? ""].filter(Boolean).join(" ")}
          checked={props.checked}
          onChange={props.onChange}
          disabled={props.disabled}
          readOnly={Boolean(props.disabledReason)}
        >
          <KSwitch.Input {...inputNaming(props, () => Boolean(label()), describedBy)} />
          <KSwitch.Control class={["ui-switch", props.pending ? "is-pending" : ""].filter(Boolean).join(" ")} aria-disabled={props.disabledReason ? "true" : undefined} />
          <Show when={label()}>
            <KSwitch.Label>{label()}</KSwitch.Label>
          </Show>
        </KSwitch>
      )}
    </DisabledReasonTip>
  )
}

export function Checkbox(props: ToggleBase & { indeterminate?: boolean }) {
  const label = children(() => props.label)
  return (
    <DisabledReasonTip reason={props.disabledReason}>
      {(describedBy) => (
        <KCheckbox
          class={["ui-choice", props.class ?? ""].filter(Boolean).join(" ")}
          checked={props.checked}
          indeterminate={props.indeterminate}
          onChange={props.onChange}
          disabled={props.disabled}
          readOnly={Boolean(props.disabledReason)}
        >
          <KCheckbox.Input {...inputNaming(props, () => Boolean(label()), describedBy)} />
          <KCheckbox.Control class="ui-check" aria-disabled={props.disabledReason ? "true" : undefined}>
            <KCheckbox.Indicator>
              <Show when={props.indeterminate} fallback={<Icon name="check" size={12} />}>
                <Icon name="minus" size={12} />
              </Show>
            </KCheckbox.Indicator>
          </KCheckbox.Control>
          <Show when={label()}>
            <KCheckbox.Label>{label()}</KCheckbox.Label>
          </Show>
        </KCheckbox>
      )}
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
