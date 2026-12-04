// ToolCallCard(工具调用:来源标记、状态、可折叠输出)、ProvenanceBadge、TerminalView 外框与 Callout。
import { Collapsible } from "@kobalte/core/collapsible"
import { createSignal, For, Show, type JSX } from "solid-js"
import type { Status } from "../contracts"
import { StatusIndicator } from "../cross-cutting"
import { BrandIcon, Icon, type BrandName, type IconName } from "../icons"

export type Provenance = { kind: "local" | "cloud" | "connector" | "unknown"; label: string; brand?: BrandName }

const PROVENANCE_ICON: Record<Provenance["kind"], IconName> = { local: "monitor", cloud: "cloud", connector: "plug", unknown: "circle-help" }

/** 这一步在哪里执行:本机 / 云端 / 某个连接器。不确定就写「位置未知」,不猜。 */
export function ProvenanceBadge(props: { provenance: Provenance }) {
  return (
    <span class="ui-prov" data-kind={props.provenance.kind}>
      <Show when={props.provenance.brand} fallback={<Icon name={PROVENANCE_ICON[props.provenance.kind]} size={12} />}>
        {(brand) => <BrandIcon name={brand()} size={14} class="brand" />}
      </Show>
      {props.provenance.label}
    </span>
  )
}

export function ToolCallCard(props: {
  name: string
  /** 关键参数的一行摘要(命令、文件名、查询)。 */
  argument?: string
  icon?: IconName
  status: Status
  provenance?: Provenance
  duration?: string
  /** 输出;有输出时整卡可展开。 */
  output?: () => JSX.Element
  defaultOpen?: boolean
}) {
  const [open, setOpen] = createSignal(props.defaultOpen ?? false)
  return (
    <Collapsible class="ui-tool" open={open()} onOpenChange={setOpen} data-status={props.status}>
      <div class="ui-tool-h">
        <Icon name={props.icon ?? "wrench"} size={14} class="faint" />
        <span class="nm">{props.name}</span>
        <Show when={props.argument}>
          <span class="arg">{props.argument}</span>
        </Show>
        <span class="acts">
          <Show when={props.provenance}>{(provenance) => <ProvenanceBadge provenance={provenance()} />}</Show>
          <Show when={props.duration}>
            <span class="faint num">{props.duration}</span>
          </Show>
          <StatusIndicator status={props.status} variant="only" />
          <Show when={props.output}>
            <Collapsible.Trigger class="ui-iconbtn sm" aria-label={open() ? "收起输出" : "展开输出"}>
              <Icon name={open() ? "chevron-up" : "chevron-down"} size={14} />
            </Collapsible.Trigger>
          </Show>
        </span>
      </div>
      <Show when={props.output}>{(output) => <Collapsible.Content class="ui-tool-b">{output()()}</Collapsible.Content>}</Show>
    </Collapsible>
  )
}

export type TerminalLine = { text: string; tone?: "prompt" | "dim" | "warn" | "error" | "info" }
const TONE_CLASS: Record<NonNullable<TerminalLine["tone"]>, string> = { prompt: "p", dim: "d", warn: "w", error: "e", info: "b" }

/** 终端外框:静态输出摘录(实时终端由引擎侧终端组件渲染,放进同一外框)。 */
export function TerminalView(props: { label: string; lines?: ReadonlyArray<TerminalLine>; cursor?: boolean; children?: JSX.Element }) {
  return (
    <div class="ui-term" role="log" aria-label={props.label}>
      <Show when={props.lines} fallback={props.children}>
        {(lines) => (
          <For each={lines()}>
            {(line, i) => (
              <div class={line.tone ? TONE_CLASS[line.tone] : undefined}>
                {line.text}
                <Show when={props.cursor && i() === lines().length - 1}>
                  <span class="cur" aria-hidden="true" />
                </Show>
              </div>
            )}
          </For>
        )}
      </Show>
    </div>
  )
}

export type CalloutTone = "info" | "success" | "warning" | "error"
const CALLOUT_ICON: Record<CalloutTone, IconName> = { info: "info", success: "circle-check", warning: "alert", error: "circle-alert" }

/** 时间线里的提示块(```callout 富块渲染到这里)。 */
export function Callout(props: { tone: CalloutTone; title?: string; children: JSX.Element }) {
  return (
    <aside class={`ui-callout ${props.tone}`}>
      <Icon name={CALLOUT_ICON[props.tone]} class="ic" />
      <div>
        <Show when={props.title}>
          <b>{props.title}</b>
        </Show>
        {props.children}
      </div>
    </aside>
  )
}
