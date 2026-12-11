// CatalogCard / DirectoryRow(目录两列) 与 EntityDetailHeader / KeyValueCard / KeyValueList(详情头与键值)。
import { For, Show, type JSX } from "solid-js"

/** 目录:两列的条目列表(定制中心、连接器、模型等)。 */
export function CatalogCard(props: { label: string; children: JSX.Element; columns?: 1 | 2 }) {
  return (
    <div class={["ui-catalog", props.columns === 1 ? "cols-1" : ""].filter(Boolean).join(" ")} role="list" aria-label={props.label}>
      {props.children}
    </div>
  )
}

/**
 * 目录条目:整行可点(打开详情),行尾动作独立可点。整行点击靠覆盖层按钮实现,
 * 不把动作按钮嵌在另一个按钮里。`meta`:名称与说明右侧、动作之前的状态(例如下次运行与上次结果),调用方自带版式。
 */
export function DirectoryRow(props: {
  name: string
  description?: string
  lead?: JSX.Element
  badge?: JSX.Element
  meta?: JSX.Element
  action?: JSX.Element
  onOpen?: () => void
}) {
  return (
    <div class="ui-dir" role="listitem">
      <Show when={props.onOpen}>
        {(open) => <button type="button" class="ui-dir-hit" aria-label={props.name} onClick={() => open()()} />}
      </Show>
      {props.lead}
      <div class="tx">
        <div class="nm">
          {props.name}
          {props.badge}
        </div>
        <Show when={props.description}>
          <div class="ds">{props.description}</div>
        </Show>
      </div>
      {props.meta}
      <Show when={props.action}>
        <span class="act">{props.action}</span>
      </Show>
    </div>
  )
}

export function EntityDetailHeader(props: { title: string; lead?: JSX.Element; badge?: JSX.Element; meta?: JSX.Element; actions?: JSX.Element; titleRef?: (element: HTMLHeadingElement) => void }) {
  return (
    <header class="ui-entity">
      {props.lead}
      <div class="tx">
        <div class="title-row"><h2 ref={props.titleRef}>{props.title}</h2>{props.badge}</div>
        <Show when={props.meta}>
          <div class="sub">{props.meta}</div>
        </Show>
      </div>
      <Show when={props.actions}>
        <div class="acts">{props.actions}</div>
      </Show>
    </header>
  )
}

export type KeyValue = { label: string; value: JSX.Element }

/** 横排键值卡(3～4 个关键数字)。 */
export function KeyValueCard(props: { items: ReadonlyArray<KeyValue>; columns?: number }) {
  return (
    <dl class="ui-kv" style={{ "--kv-cols": String(props.columns ?? props.items.length) }}>
      <For each={props.items}>
        {(item) => (
          <div>
            <dt>{item.label}</dt>
            <dd>{item.value}</dd>
          </div>
        )}
      </For>
    </dl>
  )
}

/** 竖排键值列表(详情页的属性表)。 */
export function KeyValueList(props: { items: ReadonlyArray<KeyValue> }) {
  return (
    <dl class="ui-kvlist">
      <For each={props.items}>
        {(item) => (
          <>
            <dt>{item.label}</dt>
            <dd>{item.value}</dd>
          </>
        )}
      </For>
    </dl>
  )
}
