// ContextualSidebar:每个顶层模式自己的左栏(Header / 可见搜索条 / Filter / Section / Item / Footer)。
// 搜索条只是「搜索… ⌘K」的可见入口,打开的是同一个命令面板(由 shell/ 层注入 onOpen)。
import { Show, type JSX } from "solid-js"
import { BrandIcon, Icon, type BrandName, type IconName } from "../icons"
import { IconButton } from "../primitives/button"
import { KbdCombo } from "../primitives/kbd"
import { Tooltip } from "../primitives/tooltip"

export function ContextualSidebar(props: { label: string; children: JSX.Element }) {
  return (
    <aside class="cs" aria-label={props.label}>
      {props.children}
    </aside>
  )
}

/** `lead`:标题前的标记(例如对话左栏的品牌标,#2000)。 */
export function SidebarHeader(props: { title: string; lead?: JSX.Element; onBack?: () => void; actions?: JSX.Element }) {
  return (
    <div class="cs-h">
      <Show when={props.onBack}>{(back) => <IconButton icon="arrow-left" label="返回" class="back" onClick={() => back()()} />}</Show>
      {props.lead}
      <b class="grow ellipsis">{props.title}</b>
      {props.actions}
    </div>
  )
}

export function SidebarSearchTrigger(props: { onOpen: () => void; shortcut?: string; placeholder?: string }) {
  return (
    <button type="button" class="cs-search" aria-keyshortcuts={props.shortcut ?? "Mod+K"} onClick={() => props.onOpen()}>
      <Icon name="search" size={14} />
      <span>{props.placeholder ?? "搜索…"}</span>
      <KbdCombo combo={props.shortcut ?? "Mod+K"} />
    </button>
  )
}

export function SidebarFilter(props: { children: JSX.Element }) {
  return <div class="cs-filter">{props.children}</div>
}

export function SidebarBody(props: { children: JSX.Element }) {
  return <div class="cs-body ui-scroll-y">{props.children}</div>
}

/**
 * 左栏分组。`collapsible`(#1927):只有标题区变成带 aria-expanded 的按钮(操作仍是它的兄弟,不嵌套),
 * 收起时不渲染子项;`hint` 是标题按钮的悬停提示(例如项目的完整路径)。
 */
export function SidebarSection(props: {
  title: string
  actions?: JSX.Element
  collapsible?: { collapsed: boolean; onToggle: () => void }
  hint?: string
  children: JSX.Element
}) {
  return (
    <section aria-label={props.title}>
      <div class={["cs-sec", props.collapsible ? "toggle" : ""].filter(Boolean).join(" ")}>
        <Show when={props.collapsible} fallback={<span class="grow">{props.title}</span>}>
          {(collapsible) => (
            <span class="grow cs-sec-title">
              <Tooltip content={props.hint ?? props.title} placement="right">
                <button type="button" class="cs-sec-btn" aria-expanded={collapsible().collapsed ? "false" : "true"} onClick={() => collapsible().onToggle()}>
                  <Icon name={collapsible().collapsed ? "folder" : "folder-open"} size={14} />
                  <span class="ellipsis">{props.title}</span>
                </button>
              </Tooltip>
            </span>
          )}
        </Show>
        {props.actions}
      </div>
      <Show when={!props.collapsible?.collapsed}>{props.children}</Show>
    </section>
  )
}

/**
 * 左栏一行:整行可点(行内主按钮铺满整行),悬停/聚焦时右侧出现行操作(与主按钮并列,不嵌套)。
 * description 给出第二行(两行样式);sub 为缩进子项。
 */
export function SidebarItem(props: {
  label: string
  onSelect: () => void
  active?: boolean
  icon?: IconName
  brand?: BrandName
  /** 行首的小标记(例如状态点),与 icon / brand 同位。 */
  lead?: JSX.Element
  meta?: JSX.Element
  description?: JSX.Element
  sub?: boolean
  /** 弱一档的小字行(例如「显示另外 N 个」)。 */
  muted?: boolean
  actions?: JSX.Element
}) {
  return (
    <div class={["cs-item", props.active ? "is-on" : "", props.sub ? "sub" : "", props.description ? "two" : "", props.muted ? "faint" : ""].filter(Boolean).join(" ")}>
      <button type="button" class="cs-hit" aria-current={props.active ? "page" : undefined} onClick={() => props.onSelect()}>
        <Show when={props.icon}>{(icon) => <Icon name={icon()} />}</Show>
        <Show when={props.brand}>{(brand) => <BrandIcon name={brand()} size={16} />}</Show>
        {props.lead}
        <Show when={props.description} fallback={<span class="lbl">{props.label}</span>}>
          <span class="stack">
            <span class="lbl">{props.label}</span>
            <small>{props.description}</small>
          </span>
        </Show>
      </button>
      <Show when={props.meta !== undefined}>
        <span class="meta">{props.meta}</span>
      </Show>
      <Show when={props.actions}>
        <span class="hov">{props.actions}</span>
      </Show>
    </div>
  )
}

export function SidebarFooter(props: { children: JSX.Element }) {
  return <div class="cs-foot">{props.children}</div>
}
