// Slice 2c(#1910,ADR-056 决定 2「streaming markdown」、ADR-058 决定 4):流式 Markdown 的渲染与增量 DOM 补丁(services 层)。
//
// 取代冻结包 `冻结 session-ui 包/markdown` 的渲染通道:消息正文仍是 Markdown;切成顶层块,每块带内容 hash,
// 只重绘 hash 变了的块,块内用 morphdom 做最小 DOM 补丁。富块(`shared/rich-block-manifest.ts` 里的围栏语言)
// 渲染成 island 占位:`data-island="<kind>:<hash>"`,里面先放原文作兜底,由 Wave 3B 的 RichBlockRegistry 挂载。
// island 的契约(ADR-058 决定 4):内容没变的岛 `onBeforeElUpdated` 返回 false(挂载结果原样保留);被替换或删除的岛
// 先交 `onIslandDiscard` 释放,再动 DOM。流式中尚未闭合的富块围栏按普通代码块显示,不拿半截内容去挂岛。
// HTML 一律经 DOMPurify 净化;代码着色复用设计系统的 `tokenize`(不引第二套高亮器)。
import createDOMPurify from "dompurify"
import { marked, type Tokens } from "marked"
import morphdom from "morphdom"
import { RICH_BLOCK_KINDS, type RichBlockKind } from "../../shared/rich-block-manifest"
// 纯分词模块直取(与 design-system.test.ts 同一取法):设计系统总入口会带入 Kobalte 组件,services 不需要它们。
import { tokenize } from "../design-system/rich/code-tokens"

export type MarkdownBlock =
  | { kind: "prose"; key: string; hash: string; raw: string }
  | { kind: "code"; key: string; hash: string; raw: string; language?: string; code: string }
  | { kind: "island"; key: string; hash: string; raw: string; island: RichBlockKind; info: string; body: string }

export type MarkdownPatchHooks = {
  /** 岛即将被替换或移出 DOM:释放它挂载的实例。 */
  onIslandDiscard?(element: HTMLElement): void
}

/** FNV-1a 32 位,十六进制。只作块身份,不作安全用途。 */
export function markdownHash(text: string) {
  let hash = 0x811c9dc5
  for (let index = 0; index < text.length; index++) {
    hash ^= text.charCodeAt(index)
    hash = Math.imul(hash, 0x01000193)
  }
  return (hash >>> 0).toString(16).padStart(8, "0")
}

function fenceOpen(raw: string) {
  const mark = raw.match(/^[ \t]{0,3}(`{3,}|~{3,})/)?.[1]
  if (!mark) return false
  const last = raw.trimEnd().split("\n").at(-1)?.trim() ?? ""
  return !new RegExp(`^[\\t ]{0,3}${mark[0]}{${mark.length},}[\\t ]*$`).test(last) || raw.trimEnd().split("\n").length < 2
}

function islandKind(info: string): RichBlockKind | undefined {
  const head = info.trim().split(/\s+/, 1)[0] ?? ""
  return (RICH_BLOCK_KINDS as readonly string[]).includes(head) ? (head as RichBlockKind) : undefined
}

/** 切顶层块。`streaming` 时最后一个未闭合的富块围栏按普通代码块处理。 */
export function splitMarkdownBlocks(text: string, streaming: boolean): MarkdownBlock[] {
  const tokens = marked.lexer(text)
  const blocks: MarkdownBlock[] = []
  for (let index = 0; index < tokens.length; index++) {
    const token = tokens[index]!
    if (token.type === "space") continue
    let raw = token.raw
    while (tokens[index + 1]?.type === "space") raw += tokens[++index]!.raw
    const key = `b${blocks.length}`
    if (token.type !== "code") {
      blocks.push({ kind: "prose", key, hash: markdownHash(`p${raw}`), raw })
      continue
    }
    const code = token as Tokens.Code
    const info = code.lang ?? ""
    const island = islandKind(info)
    const open = streaming && index >= tokens.length - 1 && fenceOpen(code.raw)
    if (island && !open) {
      // 岛的身份只看围栏本身:后面接着写时并进来的空行不算内容变化,否则流式每起一段新内容就把上一个岛拆了重挂。
      blocks.push({ kind: "island", key, hash: markdownHash(`i${code.raw.trimEnd()}`), raw, island, info: info.trim(), body: code.text })
      continue
    }
    const language = info.trim().split(/\s+/, 1)[0] || undefined
    blocks.push({ kind: "code", key, hash: markdownHash(`c${raw}`), raw, language, code: code.text })
  }
  return blocks
}

function escape(text: string) {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;")
}

/** 网址 = 带 `//` 的 http(s);只有它交给全局外开(`http:report.md` 这种半截的不算)。 */
export function isExternalHref(href: string) {
  return /^https?:\/\//i.test(href)
}

/**
 * `file://` 只在 `<a href>` 上保留(DOMPurify 默认会删掉它):正文点击处理据此证明是不是项目里的文件,窗口照样不导航。
 * 图片等其他属性仍按默认规则处理,不放行本地文件。
 */
export function keepsWorkspaceFileHref(tagName: string, attrName: string, value: string) {
  return tagName.toUpperCase() === "A" && attrName === "href" && /^file:\/\//i.test(value)
}

let purifier: ReturnType<typeof createDOMPurify> | undefined
function purify() {
  if (purifier) return purifier
  purifier = createDOMPurify(window)
  purifier.addHook("uponSanitizeAttribute", (node, data) => {
    if (keepsWorkspaceFileHref(node.nodeName, data.attrName, data.attrValue)) data.forceKeepAttr = true
  })
  purifier.addHook("afterSanitizeAttributes", (node) => {
    if (node.tagName !== "A") return
    if (!isExternalHref(node.getAttribute("href") ?? "")) return node.classList.remove("external-link")
    node.classList.add("external-link")
    node.setAttribute("rel", "noopener noreferrer")
  })
  return purifier
}

/** 净化模型给出的 HTML:去脚本、事件属性、内联样式与可嵌入外部内容的标签。 */
export function sanitizeMarkdownHtml(html: string) {
  return purify().sanitize(html, {
    FORBID_TAGS: ["style", "script", "iframe", "object", "embed", "form", "input", "button", "textarea", "select"],
    // 岛与块的身份只能由渲染器写:模型给的 HTML 不得伪造它们,否则能让注册表去挂一个没经清单校验的岛。
    FORBID_ATTR: ["style", "data-island", "data-island-kind", "data-island-info", "data-markdown-key", "data-markdown-hash"],
  })
}

function codeHtml(code: string, language: string | undefined) {
  const lines = tokenize(code, language ?? "")
  const body = lines
    .map((line) => line.map((token) => (token.cls ? `<span class="${token.cls}">${escape(token.text)}</span>` : escape(token.text))).join(""))
    .join("\n")
  const attr = language ? ` data-language="${escape(language)}"` : ""
  return `<pre class="md-code"${attr}><code>${body}</code></pre>`
}

/** 一块的 HTML(已净化)。 */
export function renderMarkdownBlock(block: MarkdownBlock) {
  if (block.kind === "prose") return sanitizeMarkdownHtml(marked.parse(block.raw, { async: false, gfm: true }))
  if (block.kind === "code") return codeHtml(block.code, block.language)
  return `<div data-island="${block.island}:${block.hash}" data-island-kind="${block.island}" data-island-info="${escape(block.info)}">${codeHtml(block.body, block.island)}</div>`
}

function islandsIn(node: Node): HTMLElement[] {
  if (!(node instanceof Element)) return []
  const nested = Array.from(node.querySelectorAll<HTMLElement>("[data-island]"))
  return node instanceof HTMLElement && node.dataset.island ? [node, ...nested] : nested
}

function discard(node: Node, hooks: MarkdownPatchHooks) {
  for (const island of islandsIn(node)) hooks.onIslandDiscard?.(island)
}

/** 把块列表补丁进容器:hash 未变的块不碰;变了的块 morphdom;多出的旧块移除。 */
export function patchMarkdown(container: HTMLElement, blocks: readonly MarkdownBlock[], hooks: MarkdownPatchHooks = {}) {
  const islandHashes = new Set(blocks.flatMap((block) => (block.kind === "island" ? [block.hash] : [])))
  blocks.forEach((block, index) => {
    const current = container.children[index]
    if (current instanceof HTMLElement && current.dataset.markdownKey === block.key && current.dataset.markdownHash === block.hash) return
    // 前面插入/合并了块,岛整体后移:原样搬过去,挂载结果不重建。
    if (block.kind === "island") {
      const moved = Array.from(container.children)
        .slice(index)
        .find((child): child is HTMLElement => child instanceof HTMLElement && child.dataset.markdownHash === block.hash)
      if (moved) {
        moved.dataset.markdownKey = block.key
        container.insertBefore(moved, current ?? null)
        return
      }
    }
    const next = document.createElement("div")
    next.dataset.markdownKey = block.key
    next.dataset.markdownHash = block.hash
    next.className = "md-block"
    next.innerHTML = renderMarkdownBlock(block)
    if (!(current instanceof HTMLElement)) {
      container.appendChild(next)
      return
    }
    // 当前位置是一个后面还要用的岛:新块插在它前面,岛留给后面的块搬用。
    if (current.dataset.markdownHash && islandHashes.has(current.dataset.markdownHash)) {
      container.insertBefore(next, current)
      return
    }
    morphdom(current, next, {
      onBeforeElUpdated(from, to) {
        if (from instanceof HTMLElement && from.dataset.island) {
          if (to instanceof HTMLElement && to.dataset.island === from.dataset.island) return false
          discard(from, hooks)
          return true
        }
        return !from.isEqualNode(to)
      },
      onBeforeNodeDiscarded(node) {
        discard(node, hooks)
        return true
      },
    })
  })
  while (container.children.length > blocks.length) {
    const last = container.lastElementChild!
    discard(last, hooks)
    last.remove()
  }
}
