// ContextualSidebar:每个顶层模式自己的左栏(Header / 可见搜索条 / Filter / Section / Item / Footer)。
// 搜索条只是「搜索… ⌘K」的可见入口,打开的是同一个命令面板(由 shell/ 层注入 onOpen)。
import { Show, type JSX } from "solid-js"
import { BrandIcon, Icon, type BrandName, type IconName } from "../icons"
import { IconButton } from "../primitives/button"
import { KbdCombo } from "../primitives/kbd"

export function ContextualSidebar(props: { label: string; children: JSX.Element }) {
  return (
    <aside class="cs" aria-label={props.label}>
      {props.children}
    </aside>
  )
}

export function SidebarHeader(props: { title: string; onBack?: () => void; actions?: JSX.Element }) {
  return (
    <div class="cs-h">
      <Show when={props.onBack}>{(back) => <IconButton icon="arrow-left" label="返回" class="back" onClick={() => back()()} />}</Show>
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

export function SidebarSection(props: { title: string; actions?: JSX.Element; children: JSX.Element }) {
  return (
    <section aria-label={props.title}>
      <div class="cs-sec">
        <span class="grow">{props.title}</span>
        {props.actions}
      </div>
      {props.children}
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
  meta?: JSX.Element
  description?: JSX.Element
  sub?: boolean
  actions?: JSX.Element
}) {
  return (
    <div class={["cs-item", props.active ? "is-on" : "", props.sub ? "sub" : "", props.description ? "two" : ""].filter(Boolean).join(" ")}>
      <button type="button" class="cs-hit" aria-current={props.active ? "page" : undefined} onClick={() => props.onSelect()}>
        <Show when={props.icon}>{(icon) => <Icon name={icon()} />}</Show>
        <Show when={props.brand}>{(brand) => <BrandIcon name={brand()} size={16} />}</Show>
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
