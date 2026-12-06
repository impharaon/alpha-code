// 回答正文:流式 Markdown + 富块岛 + 公式(ADR-058 决定 4)。
//
// 切块与补丁复用 `services/markdown-stream.ts`(只重绘 hash 变了的块,岛按 hash 保留);这里在每次补丁后
// ① 把新出现或布局变了的岛交给 RichBlockRegistry 挂载,② 把含公式的文字块就地排版(块 hash 不变就不再碰),
// ③ 读者不在底部时保持他正在看的那一块不动 —— 上方的岛挂载、重绘导致的高度变化由滚动补偿抵消。
import { createEffect, onCleanup, onMount } from "solid-js"
import "./timeline.css"
import { findTimestamps, formatTime } from "../../design-system"
import { isExternalHref, patchMarkdown, splitMarkdownBlocks, type MarkdownBlock } from "../../services/markdown-stream"
import { workspaceLinkPath } from "../../services/workspace-path"
import { renderProseWithMath, findMath } from "./math"
import { currentMermaidTheme } from "./mermaid"
import { createRichBlockRegistry, type RichBlockRegistryOptions } from "./rich-block-registry"

export type RichMarkdownProps = {
  text: string
  streaming?: boolean
  class?: string
  /** 滚动容器:给出则在补丁前后保持阅读位置。 */
  scroller?: () => HTMLElement | undefined
  /** 给出则正文里的 [mm:ss] / [h:mm:ss] 成为跳转点,点了交给它(跳到当前预览中的音视频)。 */
  onSeekMedia?: (seconds: number) => void
  /**
   * 正文里的文件链接在哪个工作区解析、交给谁在预览里打开(DESIGN-v033-plugins-preview-office §4.11)。
   * 缺席时链接照样不让窗口导航,只在旁边说一句。
   */
  links?: { directory: string; onOpenWorkspaceFile(relPath: string): void }
} & Partial<RichBlockRegistryOptions>

const BOTTOM_SLACK = 4
const OUTSIDE_LINK_HINT = "这个链接指向的文件不在当前项目里"
const HINT_MS = 4000

/** 一次性提示:放在被点的链接后面;同一份正文里只留最新的一条,过一会儿自己消失。 */
function showLinkHint(container: HTMLElement, link: HTMLElement) {
  container.querySelectorAll(".md-link-hint").forEach((hint) => hint.remove())
  const hint = document.createElement("span")
  hint.className = "md-link-hint"
  hint.setAttribute("role", "status")
  hint.textContent = OUTSIDE_LINK_HINT
  link.after(hint)
  setTimeout(() => hint.remove(), HINT_MS)
}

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

/**
 * 文字块的就地加工:含公式的块排好公式;`timestamps` 时把 [mm:ss] 变成跳转点。块 hash 记在 `data-prose-hash`,
 * 没变就跳过(块一旦被 morphdom 重绘,这个标记也随之清掉,下一轮重新加工)。
 */
export function decorateProse(container: HTMLElement, blocks: readonly MarkdownBlock[], options: { timestamps: boolean }) {
  const mark = `${options.timestamps ? "t" : "-"}`
  blocks.forEach((block, index) => {
    if (block.kind !== "prose") return
    const element = container.children[index]
    if (!(element instanceof HTMLElement) || element.dataset.markdownHash !== block.hash) return
    if (element.dataset.proseHash === `${block.hash}${mark}`) return
    if (findMath(block.raw).length > 0) element.innerHTML = renderProseWithMath(block.raw).html
    if (options.timestamps) linkTimestamps(element)
    element.dataset.proseHash = `${block.hash}${mark}`
  })
}

const NO_LINK = "code, pre, a, .katex, [data-seek]"

/** 把文字里的 [mm:ss] 换成可点、可键盘触发的跳转链接(不改代码、公式与已有链接里的文字)。 */
export function linkTimestamps(element: HTMLElement) {
  const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT)
  const targets: Text[] = []
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const text = node as Text
    if (text.parentElement?.closest(NO_LINK)) continue
    if (findTimestamps(text.data).length > 0) targets.push(text)
  }
  for (const text of targets) {
    const fragment = document.createDocumentFragment()
    let last = 0
    for (const hit of findTimestamps(text.data)) {
      fragment.append(text.data.slice(last, hit.index))
      const link = document.createElement("a")
      link.href = "#"
      link.className = "ui-ts"
      link.dataset.seek = String(hit.seconds)
      link.setAttribute("aria-label", `跳到 ${formatTime(hit.seconds)}`)
      link.textContent = hit.text
      fragment.append(link)
      last = hit.index + hit.length
    }
    fragment.append(text.data.slice(last))
    text.replaceWith(fragment)
  }
}

export function RichMarkdown(props: RichMarkdownProps) {
  let container: HTMLDivElement | undefined
  const registry = createRichBlockRegistry({
    layoutKey: () => props.layoutKey?.() ?? `w${Math.round((container?.clientWidth ?? 0) / 40)}|${currentMermaidTheme()}`,
    owner: () => props.owner?.(),
    onExpand: (snapshot) => props.onExpand?.(snapshot),
    onExportCsv: props.onExportCsv ? (content, name) => props.onExportCsv?.(content, name) : undefined,
    onCopyError: (message) => props.onCopyError?.(message),
    heights: props.heights,
    renderMermaid: props.renderMermaid,
    mermaidTheme: props.mermaidTheme,
  })
  const hooks = { onIslandDiscard: (element: HTMLElement) => registry.discard(element) }
  onMount(() => {
    createEffect(() => {
      const target = container
      if (!target) return
      const blocks = splitMarkdownBlocks(props.text, props.streaming ?? false)
      keepReadingPosition(props.scroller?.(), () => {
        patchMarkdown(target, blocks, hooks)
        decorateProse(target, blocks, { timestamps: props.onSeekMedia !== undefined })
        registry.mountAll(target)
      })
    })
    // 深浅色切换进了布局键:流程图按新主题重排,其余岛按新布局重挂。
    if (typeof MutationObserver !== "function") return
    const themeWatch = new MutationObserver(() => container && keepReadingPosition(props.scroller?.(), () => registry.mountAll(container!)))
    themeWatch.observe(document.documentElement, { attributes: true, attributeFilter: ["data-color-scheme"] })
    onCleanup(() => themeWatch.disconnect())
  })
  onCleanup(() => {
    if (container) patchMarkdown(container, [], hooks)
    registry.disposeAll()
  })
  // 点击顺序固定(§4.11):时间点 → 网址交给全局外开 → 邮件交给系统 → 纯锚点 → 其余一律当工作区文件,解析不了只提示。
  // 任何链接都不在窗口里导航。
  const onClick = (event: MouseEvent) => {
    const target = event.target as Element | null
    const root = container
    if (!root) return
    const seek = target?.closest?.<HTMLElement>("[data-seek]")
    if (seek && root.contains(seek)) {
      event.preventDefault()
      props.onSeekMedia?.(Number(seek.dataset.seek))
      return
    }
    const link = target?.closest?.<HTMLAnchorElement>("a[href]")
    if (!link || !root.contains(link)) return
    const href = link.getAttribute("href") ?? ""
    // 只有带 // 的网址走全局外开(它认 a.external-link;没标的这里补上)。现成的外开标记不算数:本处处理的链接先摘掉它,
    // 全局外开就不会再碰。
    if (isExternalHref(href)) return void link.classList.add("external-link")
    link.classList.remove("external-link")
    event.preventDefault()
    root.querySelectorAll(".md-link-hint").forEach((hint) => hint.remove())
    if (/^mailto:/i.test(href)) return window.api.openLink(href)
    if (href.startsWith("#")) return
    const relPath = props.links ? workspaceLinkPath(href, props.links.directory) : undefined
    if (relPath !== undefined) props.links!.onOpenWorkspaceFile(relPath)
    else showLinkHint(root, link)
  }
  return <div ref={container} class={["md-root", "rich-md", props.class].filter(Boolean).join(" ")} data-streaming={props.streaming ? "" : undefined} onClick={onClick} />
}
