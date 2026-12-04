// 回答正文:流式 Markdown + 富块岛 + 公式(ADR-058 决定 4)。
//
// 切块与补丁复用 `services/markdown-stream.ts`(只重绘 hash 变了的块,岛按 hash 保留);这里在每次补丁后
// ① 把新出现或布局变了的岛交给 RichBlockRegistry 挂载,② 把含公式的文字块就地排版(块 hash 不变就不再碰),
// ③ 读者不在底部时保持他正在看的那一块不动 —— 上方的岛挂载、重绘导致的高度变化由滚动补偿抵消。
import { createEffect, onCleanup, onMount } from "solid-js"
import "./timeline.css"
import { patchMarkdown, splitMarkdownBlocks, type MarkdownBlock } from "../../services/markdown-stream"
import { renderProseWithMath, findMath } from "./math"
import { createRichBlockRegistry, type RichBlockRegistryOptions } from "./rich-block-registry"

export type RichMarkdownProps = {
  text: string
  streaming?: boolean
  class?: string
  /** 滚动容器:给出则在补丁前后保持阅读位置。 */
  scroller?: () => HTMLElement | undefined
} & Partial<RichBlockRegistryOptions>

const BOTTOM_SLACK = 4

/** 补丁前后保持阅读位置:在底部就跟随到底部;否则锁住视口顶端那一块。 */
export function keepReadingPosition(scroller: HTMLElement | undefined, run: () => void) {
  if (!scroller) return run()
  const atBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= BOTTOM_SLACK
  if (atBottom) {
    run()
    scroller.scrollTop = scroller.scrollHeight
    return
  }
  const top = scroller.getBoundingClientRect().top
  const anchor = Array.from(scroller.querySelectorAll<HTMLElement>(".md-block")).find((block) => block.getBoundingClientRect().bottom > top)
  const before = anchor?.getBoundingClientRect().top
  run()
  if (anchor && before !== undefined && anchor.isConnected) scroller.scrollTop += anchor.getBoundingClientRect().top - before
}

/** 含公式的文字块就地排版;块 hash 记在 `data-math-hash`,没变就跳过(morphdom 重绘会清掉它)。 */
export function typesetMath(container: HTMLElement, blocks: readonly MarkdownBlock[]) {
  blocks.forEach((block, index) => {
    if (block.kind !== "prose") return
    const element = container.children[index]
    if (!(element instanceof HTMLElement) || element.dataset.markdownHash !== block.hash) return
    if (element.dataset.mathHash === block.hash || findMath(block.raw).length === 0) return
    element.innerHTML = renderProseWithMath(block.raw).html
    element.dataset.mathHash = block.hash
  })
}

export function RichMarkdown(props: RichMarkdownProps) {
  let container: HTMLDivElement | undefined
  const registry = createRichBlockRegistry({
    layoutKey: () => props.layoutKey?.() ?? `w${Math.round((container?.clientWidth ?? 0) / 40)}`,
    owner: () => props.owner?.(),
    onExpand: (snapshot) => props.onExpand?.(snapshot),
    onExportCsv: props.onExportCsv ? (content, name) => props.onExportCsv?.(content, name) : undefined,
    onCopyError: (message) => props.onCopyError?.(message),
    heights: props.heights,
  })
  const hooks = { onIslandDiscard: (element: HTMLElement) => registry.discard(element) }
  onMount(() => {
    createEffect(() => {
      const target = container
      if (!target) return
      const blocks = splitMarkdownBlocks(props.text, props.streaming ?? false)
      keepReadingPosition(props.scroller?.(), () => {
        patchMarkdown(target, blocks, hooks)
        typesetMath(target, blocks)
        registry.mountAll(target)
      })
    })
  })
  onCleanup(() => {
    if (container) patchMarkdown(container, [], hooks)
    registry.disposeAll()
  })
  return <div ref={container} class={["md-root", "rich-md", props.class].filter(Boolean).join(" ")} data-streaming={props.streaming ? "" : undefined} />
}
