// Select / Combobox(Kobalte):触发器 + 弹出列表,键盘上下选择、回车确认、Esc 关闭;Combobox 可输入过滤。
import { Combobox as KCombobox } from "@kobalte/core/combobox"
import { Select as KSelect } from "@kobalte/core/select"
import { Show } from "solid-js"
import { Icon, ProviderMark, type IconName } from "../icons"

/** `brand`:服务商品牌标(模型选择这类选项);`image`:应用自己的图标(图片地址,如「打开文件用」的编辑器)。选项与触发器上都显示。 */
export type SelectOption<V extends string> = { value: V; label: string; meta?: string; icon?: IconName; brand?: string; image?: string; disabled?: boolean }

function OptionMark(props: { option: SelectOption<string> | null | undefined }) {
  return (
    <>
      <Show when={props.option?.brand}>{(brand) => <span class="lead brand"><ProviderMark id={brand()} /></span>}</Show>
      <Show when={props.option?.image}>{(image) => <span class="lead brand"><img src={image()} alt="" /></span>}</Show>
    </>
  )
}

function OptionBody(props: { option: SelectOption<string> }) {
  return (
    <>
      <Show when={props.option.icon}>{(icon) => <Icon name={icon()} size={14} class="lead" />}</Show>
      <OptionMark option={props.option} />
      <span class="grow ellipsis">{props.option.label}</span>
      <Show when={props.option.meta}>
        <span class="meta">{props.option.meta}</span>
      </Show>
    </>
  )
}

export function Select<V extends string>(props: {
  value: V | undefined
  options: ReadonlyArray<SelectOption<V>>
  onChange: (value: V) => void
  label: string
  /** 标签不可见时只作可读名称。 */
  hideLabel?: boolean
  placeholder?: string
  size?: "sm" | "md"
  width?: number
  disabled?: boolean
  /** 触发器上显示的文字(缺省 = 选中项的标签),例如选中「跟随整类」时触发器只写生效值。 */
  display?: string
}) {
  const selected = () => props.options.find((option) => option.value === props.value) ?? null
  return (
    <KSelect<SelectOption<V>>
      class="ui-field"
      options={[...props.options]}
      optionValue="value"
      optionTextValue="label"
      optionDisabled="disabled"
      value={selected()}
      onChange={(option) => option && props.onChange(option.value)}
      placeholder={props.placeholder}
      disabled={props.disabled}
      gutter={4}
      itemComponent={(item) => (
        <KSelect.Item item={item.item} class="ui-option">
          <OptionBody option={item.item.rawValue} />
          <KSelect.ItemIndicator class="ck">
            <Icon name="check" size={14} />
          </KSelect.ItemIndicator>
        </KSelect.Item>
      )}
    >
      <KSelect.Label class={props.hideLabel ? "ui-sr" : "ui-label"}>{props.label}</KSelect.Label>
      <KSelect.Trigger style={props.width ? { width: `${props.width}px` } : undefined} class={["ui-select", props.size === "sm" ? "sm" : ""].filter(Boolean).join(" ")}>
        <OptionMark option={selected()} />
        <KSelect.Value<SelectOption<V>> class="grow ellipsis">{(state) => props.display ?? state.selectedOption().label}</KSelect.Value>
        <KSelect.Icon class="chev">
          <Icon name="chevrons-up-down" size={14} />
        </KSelect.Icon>
      </KSelect.Trigger>
      <KSelect.Portal>
        <KSelect.Content style={props.width ? { width: `${props.width}px`, "min-width": `${props.width}px` } : undefined} class="ui-root ui-pop static">
          <KSelect.Listbox />
        </KSelect.Content>
      </KSelect.Portal>
    </KSelect>
  )
}

/** 可输入过滤的选择框;过滤按标签包含匹配。 */
export function Combobox<V extends string>(props: {
  value: V | undefined
  options: ReadonlyArray<SelectOption<V>>
  onChange: (value: V) => void
  label: string
  hideLabel?: boolean
  placeholder?: string
  disabled?: boolean
}) {
  const selected = () => props.options.find((option) => option.value === props.value) ?? null
  return (
    <KCombobox<SelectOption<V>>
      class="ui-field"
      options={[...props.options]}
      optionValue="value"
      optionTextValue="label"
      optionLabel="label"
      optionDisabled="disabled"
      defaultFilter="contains"
      value={selected()}
      onChange={(option) => option && props.onChange(option.value)}
      placeholder={props.placeholder}
      disabled={props.disabled}
      gutter={4}
      itemComponent={(item) => (
        <KCombobox.Item item={item.item} class="ui-option">
          <OptionBody option={item.item.rawValue} />
          <KCombobox.ItemIndicator class="ck">
            <Icon name="check" size={14} />
          </KCombobox.ItemIndicator>
        </KCombobox.Item>
      )}
    >
      <KCombobox.Label class={props.hideLabel ? "ui-sr" : "ui-label"}>{props.label}</KCombobox.Label>
      <KCombobox.Control class="ui-input">
        <KCombobox.Input />
        <KCombobox.Trigger class="ui-iconbtn sm" aria-label="展开">
          <KCombobox.Icon>
            <Icon name="chevrons-up-down" size={14} />
          </KCombobox.Icon>
        </KCombobox.Trigger>
      </KCombobox.Control>
      <KCombobox.Portal>
        <KCombobox.Content class="ui-root ui-pop static">
          <KCombobox.Listbox />
        </KCombobox.Content>
      </KCombobox.Portal>
    </KCombobox>
  )
}
