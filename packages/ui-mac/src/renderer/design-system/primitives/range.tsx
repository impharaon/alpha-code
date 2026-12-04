// Slider / NumberStepper(Kobalte)。数值在拖动结束 / 失焦 / 步进时确定,再回调 onChange。
import { NumberField } from "@kobalte/core/number-field"
import { Slider as KSlider } from "@kobalte/core/slider"
import { createEffect, createSignal, on, Show } from "solid-js"
import { Icon } from "../icons"

export function Slider(props: {
  value: number
  onChange: (value: number) => void
  label: string
  min: number
  max: number
  step?: number
  format?: (value: number) => string
  disabled?: boolean
  /** 拖动 / 按键过程中的实时值(可选,只用于预览);确定值仍只经 onChange。 */
  onInput?: (value: number) => void
}) {
  // Kobalte 在拖动结束或失焦时用自己的 values() 回调 onChangeEnd;受控值不随按键变化的话,它回调的
  // 永远是初值(按 → 再失焦会弹回去)。所以这里持有实时值,外部值变了再同步进来。
  const [live, setLive] = createSignal(props.value)
  createEffect(on(() => props.value, (value) => setLive(value), { defer: true }))
  return (
    <KSlider
      class="ui-field"
      value={[live()]}
      onChange={(values) => {
        if (values[0] === undefined) return
        setLive(values[0])
        props.onInput?.(values[0])
      }}
      onChangeEnd={(values) => values[0] !== undefined && values[0] !== props.value && props.onChange(values[0])}
      minValue={props.min}
      maxValue={props.max}
      step={props.step ?? 1}
      disabled={props.disabled}
      getValueLabel={(params) => (props.format ? props.format(params.values[0] ?? props.min) : String(params.values[0]))}
    >
      <div class="sec-h">
        <KSlider.Label class="ui-label">{props.label}</KSlider.Label>
        <KSlider.ValueLabel class="num muted" />
      </div>
      <div class="ui-slider">
        <KSlider.Track class="track">
          <KSlider.Fill class="range" />
          <KSlider.Thumb class="thumb">
            <KSlider.Input />
          </KSlider.Thumb>
        </KSlider.Track>
      </div>
    </KSlider>
  )
}

export function NumberStepper(props: {
  value: number
  onChange: (value: number) => void
  label: string
  min?: number
  max?: number
  step?: number
  unit?: string
  disabled?: boolean
}) {
  return (
    <NumberField
      class="ui-field"
      rawValue={props.value}
      onRawValueChange={(value) => Number.isFinite(value) && value !== props.value && props.onChange(value)}
      minValue={props.min}
      maxValue={props.max}
      step={props.step ?? 1}
      disabled={props.disabled}
    >
      <NumberField.Label class="ui-sr">{props.label}</NumberField.Label>
      <div class="ui-stepper">
        <NumberField.DecrementTrigger aria-label={`减少 ${props.label}`}>
          <Icon name="minus" size={14} />
        </NumberField.DecrementTrigger>
        <span class="v">
          <NumberField.Input class="num" size={4} />
          <Show when={props.unit}>
            <span class="unit">{props.unit}</span>
          </Show>
        </span>
        <NumberField.IncrementTrigger aria-label={`增加 ${props.label}`}>
          <Icon name="plus" size={14} />
        </NumberField.IncrementTrigger>
      </div>
    </NumberField>
  )
}
