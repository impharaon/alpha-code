// Sheet(Drawer)/ Tree / VirtualList / ScrollArea。
import Drawer from "@corvu/drawer"
import { createVirtualizer } from "@tanstack/solid-virtual"
import { createMemo, createSignal, For, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { IconButton } from "../primitives/button"
import { trackModalPresence } from "../modal-presence"

/** 侧边抽屉:非阻塞的详情/编辑面板,可拖动关闭;Esc 与遮罩点击关闭。 */
export function Sheet(props: { open: boolean; onOpenChange: (open: boolean) => void; title: string; children: JSX.Element; footer?: JSX.Element; side?: "right" | "left" }) {
  // 抽屉从右边盖住右栏:原生预览要让开(#2000 UX-08)。
  trackModalPresence(() => props.open)
  return (
    <Drawer open={props.open} onOpenChange={props.onOpenChange} side={props.side ?? "right"}>
      <Drawer.Portal>
        <Drawer.Overlay class="ui-root ui-scrim is-fixed ui-sheet-scrim" />
        <Drawer.Content class="ui-root ui-sheet is-fixed">
          <div class="ui-sheet-h">
            <Drawer.Label as="h3" class="grow">
              {props.title}
            </Drawer.Label>
            <Drawer.Close as={IconButton} icon="x" label="关闭" />
          </div>
          <div class="ui-sheet-b ui-scroll-y">{props.children}</div>
          <Show when={props.footer}>
            <div class="ui-sheet-f">{props.footer}</div>
          </Show>
        </Drawer.Content>
      </Drawer.Portal>
    </Drawer>
  )
}

export type TreeNode = { id: string; label: string; icon?: IconName; meta?: string; children?: ReadonlyArray<TreeNode> }

/**
 * 可折叠树:上下移动焦点,右展开/进入子项,左折叠/回到父项,回车选择。展开状态由组件持有(初值 defaultExpanded)。
 */
export function Tree(props: {
  nodes: ReadonlyArray<TreeNode>
  label: string
  selected?: string
  onSelect: (id: string) => void
  defaultExpanded?: ReadonlyArray<string>
  /** 密度修饰类(如右栏文件页签的 32px `ui-filelist`,#1994 design §4.7)。 */
  class?: string
}) {
  const [expanded, setExpanded] = createSignal<ReadonlySet<string>>(new Set(props.defaultExpanded ?? []))
  const [focused, setFocused] = createSignal<string>()
  type Row = { node: TreeNode; depth: number; parent?: string }
  // 调用方刷新列表时节点对象会换新:显示上没变的行沿用上一次的行对象,<For> 不拆掉重建(列表不闪、焦点不丢)。
  let previous = new Map<string, Row>()
  const sameRow = (a: Row, b: Row) =>
    a.depth === b.depth &&
    a.parent === b.parent &&
    a.node.label === b.node.label &&
    a.node.icon === b.node.icon &&
    a.node.meta === b.node.meta &&
    (a.node.children?.length ?? 0) === (b.node.children?.length ?? 0)
  const visible = createMemo(() => {
    const rows: Row[] = []
    const walk = (nodes: ReadonlyArray<TreeNode>, depth: number, parent?: string) => {
      for (const node of nodes) {
        const next: Row = { node, depth, parent }
        const before = previous.get(node.id)
        rows.push(before && sameRow(before, next) ? before : next)
        if (node.children?.length && expanded().has(node.id)) walk(node.children, depth + 1, node.id)
      }
    }
    walk(props.nodes, 0)
    previous = new Map(rows.map((row) => [row.node.id, row]))
    return rows
  })
  // 唯一在 Tab 序里的行:有焦点记录且那一行还在 ⇒ 它;否则选中的那一行;再否则第一行。刷新后原来那一行没了,
  // Tab 照样进得了树(#1994)。
  const tabStop = createMemo(() => {
    const rows = visible()
    const present = (id: string | undefined) => id !== undefined && rows.some((row) => row.node.id === id)
    const focus = focused()
    if (present(focus)) return focus
    return present(props.selected) ? props.selected : rows[0]?.node.id
  })
  const toggle = (id: string, open?: boolean) => {
    const next = new Set(expanded())
    if (open ?? !next.has(id)) next.add(id)
    else next.delete(id)
    setExpanded(next)
  }
  let root: HTMLDivElement | undefined
  const focusRow = (id: string | undefined) => {
    if (!id) return
    setFocused(id)
    root?.querySelector<HTMLElement>(`[data-tree-id="${CSS.escape(id)}"]`)?.focus()
  }
  const onKeyDown = (event: KeyboardEvent, index: number) => {
    const rows = visible()
    const row = rows[index]
    if (!row) return
    const hasChildren = Boolean(row.node.children?.length)
    const open = expanded().has(row.node.id)
    const keys: Record<string, () => void> = {
      ArrowDown: () => focusRow(rows[index + 1]?.node.id),
      ArrowUp: () => focusRow(rows[index - 1]?.node.id),
      ArrowRight: () => (hasChildren && !open ? toggle(row.node.id, true) : focusRow(rows[index + 1]?.node.id)),
      ArrowLeft: () => (hasChildren && open ? toggle(row.node.id, false) : focusRow(row.parent)),
      Enter: () => props.onSelect(row.node.id),
      " ": () => props.onSelect(row.node.id),
    }
    const action = keys[event.key]
    if (!action) return
    event.preventDefault()
    action()
  }
  return (
    <div class={["ui-tree", props.class ?? ""].filter(Boolean).join(" ")} role="tree" aria-label={props.label} ref={root}>
      <For each={visible()}>
        {(row, index) => (
          <div
            class={["ui-tree-row", props.selected === row.node.id ? "is-on" : ""].filter(Boolean).join(" ")}
            role="treeitem"
            data-tree-id={row.node.id}
            aria-level={row.depth + 1}
            aria-selected={props.selected === row.node.id}
            aria-expanded={row.node.children?.length ? expanded().has(row.node.id) : undefined}
            tabIndex={tabStop() === row.node.id ? 0 : -1}
            style={{ "padding-left": `${8 + row.depth * 16}px` }}
            onClick={() => {
              setFocused(row.node.id)
              if (row.node.children?.length) toggle(row.node.id)
              props.onSelect(row.node.id)
            }}
            onKeyDown={(event) => onKeyDown(event, index())}
          >
            <span class="tw" aria-hidden="true">
              <Show when={row.node.children?.length}>
                <Icon name={expanded().has(row.node.id) ? "chevron-down" : "chevron-right"} size={12} />
              </Show>
            </span>
            <Icon name={row.node.icon ?? (row.node.children?.length ? "folder" : "file")} size={14} class={row.node.children?.length ? "folder" : ""} />
            <span class="grow ellipsis">{row.node.label}</span>
            <Show when={row.node.meta}>
              <span class="meta">{row.node.meta}</span>
            </Show>
          </div>
        )}
      </For>
    </div>
  )
}

/** 大列表只渲染可见行。estimateSize 是行高估计,实际高度由测量修正。 */
export function VirtualList<T>(props: { items: ReadonlyArray<T>; estimateSize: number; label: string; children: (item: T, index: number) => JSX.Element; class?: string }) {
  let scroller: HTMLDivElement | undefined
  const virtualizer = createVirtualizer({
    get count() {
      return props.items.length
    },
    getScrollElement: () => scroller ?? null,
    estimateSize: () => props.estimateSize,
    overscan: 8,
  })
  return (
    <div ref={scroller} class={["ui-virtual ui-scroll-y", props.class ?? ""].filter(Boolean).join(" ")} role="list" aria-label={props.label}>
      <div style={{ height: `${virtualizer.getTotalSize()}px`, position: "relative" }}>
        <For each={virtualizer.getVirtualItems()}>
          {(row) => (
            <div
              role="listitem"
              data-index={row.index}
              ref={(el) => queueMicrotask(() => virtualizer.measureElement(el))}
              style={{ position: "absolute", top: "0", left: "0", right: "0", transform: `translateY(${row.start}px)` }}
            >
              {props.children(props.items[row.index] as T, row.index)}
            </div>
          )}
        </For>
      </div>
    </div>
  )
}

/** 滚动区域:原生滚动 + 统一细滚动条样式。 */
export function ScrollArea(props: { children: JSX.Element; label?: string; class?: string; maxHeight?: string }) {
  return (
    <div class={["ui-scroll-y", props.class ?? ""].filter(Boolean).join(" ")} aria-label={props.label} style={props.maxHeight ? { "max-height": props.maxHeight } : undefined} tabIndex={props.label ? 0 : undefined}>
      {props.children}
    </div>
  )
}
