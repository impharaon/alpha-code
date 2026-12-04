// Slider / NumberStepper(Kobalte)。数值在拖动结束 / 失焦 / 步进时确定,再回调 onChange。
import { NumberField } from "@kobalte/core/number-field"
import { Slider as KSlider } from "@kobalte/core/slider"
import { Show } from "solid-js"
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
}) {
  return (
    <KSlider
      class="ui-field"
      value={[props.value]}
      onChangeEnd={(values) => values[0] !== undefined && props.onChange(values[0])}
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
