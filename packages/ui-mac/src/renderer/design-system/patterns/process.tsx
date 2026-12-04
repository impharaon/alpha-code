// StepProcessRow / CollapsibleGroup(Kobalte Collapsible):过程默认折叠,一行摘要;展开看逐步记录。
import { Collapsible } from "@kobalte/core/collapsible"
import { createSignal, For, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"

export type ProcessStep = { id: string; icon?: IconName; label: JSX.Element; time?: string; state: "done" | "running" | "pending" }

const STEP_CLASS: Record<ProcessStep["state"], string> = { done: "ok", running: "run", pending: "" }
const STEP_STATE_LABEL: Record<ProcessStep["state"], string> = { done: "已完成", running: "进行中", pending: "等待中" }

export function StepProcessRow(props: { summary: JSX.Element; steps: ReadonlyArray<ProcessStep>; defaultOpen?: boolean }) {
  const [open, setOpen] = createSignal(props.defaultOpen ?? false)
  return (
    <Collapsible class="ui-step" open={open()} onOpenChange={setOpen}>
      <Collapsible.Trigger class="ui-step-h">
        <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} />
        {props.summary}
      </Collapsible.Trigger>
      <Collapsible.Content class="ui-step-list" as="ol">
        <For each={props.steps}>
          {(step) => (
            <li class={["ui-step-i", STEP_CLASS[step.state]].filter(Boolean).join(" ")} data-state={step.state}>
              <span class="ui-sr">{STEP_STATE_LABEL[step.state]}:</span>
              <Show when={step.icon}>{(icon) => <Icon name={icon()} size={14} class="ic" />}</Show>
              <span>{step.label}</span>
              <span class="t">
                <Show when={step.state === "running"} fallback={step.time}>
                  <Icon name="loader" size={12} class="spin" />
                </Show>
              </span>
            </li>
          )}
        </For>
      </Collapsible.Content>
    </Collapsible>
  )
}

/** 通用折叠组:标题行 + 可选右侧信息,内容按需展开。 */
export function CollapsibleGroup(props: { title: JSX.Element; meta?: JSX.Element; defaultOpen?: boolean; children: JSX.Element }) {
  const [open, setOpen] = createSignal(props.defaultOpen ?? false)
  return (
    <Collapsible class="ui-collapse" open={open()} onOpenChange={setOpen}>
      <Collapsible.Trigger class="ui-collapse-h">
        <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} />
        <span class="grow">{props.title}</span>
        <Show when={props.meta}>
          <span class="faint">{props.meta}</span>
        </Show>
      </Collapsible.Trigger>
      <Collapsible.Content class="ui-collapse-b">{props.children}</Collapsible.Content>
    </Collapsible>
  )
}
