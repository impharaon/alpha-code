// ⌘K 统一搜索与命令(#1911 3A,AC-13,已批样张 #command-palette)。
//
// 一个入口搜对话、项目文件、已装扩展、设置与快捷操作;结果分组,行尾说明回车后会发生什么。上下键选择、回车打开、
// Esc 关闭 —— 关闭后焦点回到打开前的位置:面板是受控对话框、没有触发器,Kobalte 默认只会把焦点还给触发器(落到页面根上),
// 所以打开时记下当时的焦点、关闭时自己还;选中的结果会自己接管焦点(`claimsFocus`,如打开会话)时不还(#1959)。
// 打开期间声明强模态,右栏原生预览让位。
import { Dialog as KDialog } from "@kobalte/core/dialog"
import { TextField } from "@kobalte/core/text-field"
import { createEffect, createMemo, createSignal, createUniqueId, For, onCleanup, Show } from "solid-js"
import { enterModal } from "../../codepuppy-ui/modal-presence"
import { Button, EmptyState, Icon, Kbd } from "../../design-system"
import { highlight, moveActive, rankItems, type PaletteGroup, type PaletteItem, type PaletteSource } from "./search"
import "./command-palette.css"

/** 输入停稳多久后才查异步来源(项目文件)。 */
export const REMOTE_DEBOUNCE_MS = 120

export function CommandPalette(props: {
  open: boolean
  onOpenChange: (open: boolean) => void
  sources: readonly PaletteSource[]
  placeholder?: string
  /** 测试可调。 */
  debounceMs?: number
}) {
  const [query, setQuery] = createSignal("")
  const [remote, setRemote] = createSignal<readonly PaletteItem[]>([])
  /** 异步来源这一轮还没回来(含等输入停稳);没回来之前不说「没有找到」(U11)。 */
  const [searching, setSearching] = createSignal(false)
  /** 这一次查询里出错的异步来源;全空时如实说没搜成、给「重试」,不冒充「没有找到」。 */
  const [failed, setFailed] = createSignal<readonly PaletteGroup[]>([])
  const [attempt, setAttempt] = createSignal(0)
  let searched = ""
  const [active, setActive] = createSignal(0)
  const listId = createUniqueId()
  /** 打开面板前焦点所在的元素(面板外);关闭时还给它。 */
  let opener: HTMLElement | undefined
  /** 面板关了,Kobalte 推迟到下一个宏任务的还焦点还没轮到。 */
  let restorePending = false
  /** 本次关闭由一个自己接管焦点的结果触发。 */
  let claimed = false
  const outsidePalette = (element: Element | null) =>
    element instanceof HTMLElement && element !== document.body && !element.closest("[data-command-palette]") ? element : undefined

  createEffect(() => {
    if (!props.open) return
    // 关了马上又打开:上一次的还焦点还没轮到,焦点此刻在页面根上(或还在退场的面板里)—— 沿用上一次记下的位置。
    opener = outsidePalette(document.activeElement) ?? (restorePending ? opener : undefined)
    restorePending = false
    claimed = false
    setQuery("")
    setRemote([])
    setFailed([])
    setActive(0)
    onCleanup(enterModal())
    onCleanup(() => (restorePending = true))
  })

  // 异步来源:输入停稳后查询;新输入作废上一次。
  createEffect(() => {
    const q = query().trim()
    attempt()
    const searchers = props.sources.filter((source) => source.search)
    if (!props.open || !q || searchers.length === 0) {
      setRemote([])
      setSearching(false)
      setFailed([])
      return
    }
    // 换了查询才清掉上一次的失败;同一查询点「重试」时失败提示与按钮留在原地转圈。
    if (q !== searched) setFailed([])
    searched = q
    setSearching(true)
    const controller = new AbortController()
    const timer = setTimeout(() => {
      const runs = searchers.map((source) =>
        source.search!(q, controller.signal).then(
          (items) => ({ items, failed: undefined }),
          () => ({ items: [] as readonly PaletteItem[], failed: source.group }),
        ),
      )
      void Promise.all(runs).then((results) => {
        if (controller.signal.aborted) return
        setRemote(results.flatMap((result) => result.items))
        setFailed(results.flatMap((result) => (result.failed ? [result.failed] : [])))
        setSearching(false)
      })
    }, props.debounceMs ?? REMOTE_DEBOUNCE_MS)
    onCleanup(() => {
      clearTimeout(timer)
      controller.abort()
    })
  })

  const groups = createMemo(() => rankItems(query(), props.sources.flatMap((source) => source.items?.() ?? []), remote()))
  const flat = createMemo(() => groups().flatMap((group) => group.items))
  createEffect(() => {
    flat()
    setActive(0)
  })
  const optionId = (index: number) => `${listId}-${index}`

  const choose = (item: PaletteItem | undefined) => {
    if (!item) return
    claimed = item.claimsFocus === true
    props.onOpenChange(false)
    // 先关面板(焦点回到原处),再执行 —— 执行里的导航/打开预览拿到的是正常的焦点与模态状态。
    queueMicrotask(() => item.run())
  }

  // 执行反馈 AC-14:打开即在 focus scope 挂载的同一拍把焦点交给搜索框 —— 不等 Kobalte 的 setTimeout(0)
  // 去找第一个可聚焦项,快捷键后立刻粘贴的中文就不会落回背后的草稿。
  let queryInput: HTMLInputElement | undefined
  const focusQuery = (event: Event) => {
    event.preventDefault()
    queryInput?.focus({ preventScroll: true })
  }

  const restoreFocus = (event: Event) => {
    event.preventDefault()
    // 面板已经又打开了:这是上一轮关闭推迟下来的回调,不动焦点(新一轮关闭时再还)。
    if (props.open) return
    restorePending = false
    if (claimed) return
    if (opener?.isConnected) opener.focus({ preventScroll: true })
  }

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault()
      setActive((current) => moveActive(current, event.key === "ArrowDown" ? 1 : -1, flat().length))
      document.getElementById(optionId(active()))?.scrollIntoView({ block: "nearest" })
      return
    }
    if (event.key === "Enter") {
      event.preventDefault()
      choose(flat()[active()])
    }
  }

  return (
    <KDialog open={props.open} onOpenChange={props.onOpenChange} modal>
      <KDialog.Portal>
        <div class="ui-root ui-scrim is-fixed ui-cmdk-scrim">
          <KDialog.Content class="ui-cmdk" data-command-palette onOpenAutoFocus={focusQuery} onCloseAutoFocus={restoreFocus}>
            <KDialog.Title class="ui-sr">搜索与命令</KDialog.Title>
            <TextField class="ui-cmdk-in" value={query()} onChange={setQuery}>
              <TextField.Label class="ui-sr">搜索对话、文件、扩展、设置与操作</TextField.Label>
              <Icon name="search" size={18} class="muted" />
              <TextField.Input
                ref={queryInput}
                class="ui-cmdk-q"
                type="text"
                role="combobox"
                autocomplete="off"
                spellcheck={false}
                placeholder={props.placeholder ?? "搜索对话、文件、扩展、设置与操作"}
                aria-expanded={flat().length > 0}
                aria-controls={listId}
                aria-activedescendant={flat().length > 0 ? optionId(active()) : undefined}
                onKeyDown={onKeyDown}
              />
              <Kbd>esc</Kbd>
            </TextField>
            <div class="ui-cmdk-body" role="listbox" id={listId} aria-label="结果">
              <Show
                when={flat().length > 0}
                fallback={
                  <Show when={query().trim()} fallback={<EmptyState icon="search" title="输入以搜索" />}>
                    <Show
                      when={failed().length > 0}
                      fallback={<EmptyState icon="search" title={searching() ? "正在搜索…" : "没有找到匹配的内容"} />}
                    >
                      <EmptyState
                        icon="search"
                        title={`没能搜索${failed().join("、")}`}
                        actions={
                          <Button size="sm" loading={searching()} onClick={() => setAttempt((n) => n + 1)}>
                            重试
                          </Button>
                        }
                      />
                    </Show>
                  </Show>
                }
              >
                <For each={groups()}>
                  {(group) => (
                    <div role="group" aria-label={group.group}>
                      <div class="ui-cmdk-g" aria-hidden="true">
                        {group.group}
                      </div>
                      <For each={group.items}>
                        {(item) => {
                          const index = () => flat().indexOf(item)
                          return (
                            <div
                              id={optionId(index())}
                              role="option"
                              aria-selected={index() === active()}
                              class={["ui-cmdk-i", index() === active() ? "is-active" : ""].filter(Boolean).join(" ")}
                              data-palette-item={item.id}
                              onMouseMove={() => setActive(index())}
                              onClick={() => choose(item)}
                            >
                              <Icon name={item.icon ?? "circle"} size={16} class="ic" />
                              <span class="ellipsis">
                                <For each={highlight(item.label, query())}>{(part) => (part.mark ? <mark>{part.text}</mark> : part.text)}</For>
                              </span>
                              <Show when={item.sub}>
                                <span class="sub ellipsis">{item.sub}</span>
                              </Show>
                              <span class="end">{index() === active() ? <Kbd>⏎</Kbd> : item.end}</span>
                            </div>
                          )
                        }}
                      </For>
                    </div>
                  )}
                </For>
              </Show>
            </div>
            <div class="ui-cmdk-f" aria-hidden="true">
              <span>
                <Kbd>↑</Kbd>
                <Kbd>↓</Kbd>
                选择
              </span>
              <span>
                <Kbd>⏎</Kbd>
                打开
              </span>
              <span class="ui-cmdk-f-end">
                <Kbd>esc</Kbd>
                关闭
              </span>
            </div>
          </KDialog.Content>
        </div>
      </KDialog.Portal>
    </KDialog>
  )
}
