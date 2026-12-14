// 右栏 Markdown 预览的正文(0.3.7 样张 #file-preview-md):同一份净化模型(REQ-095,只经 Solid 文本节点,不拼 HTML 字符串)按 Prose 排版 ——
// 标题、GFM 表格、提示块(`> [!NOTE]` 等)、带复制的代码块、列表;链接一律交系统外部打开,绝不让窗口导航。
// 图片:同一工作区里的相对路径经受控读取成对象 URL,换文件或卸载时 revoke;http(s) 远程图不发任何请求。
import { createMemo, createResource, For, Match, onCleanup, Show, Switch, untrack, type JSX } from "solid-js"
import { Callout, CodeBlock, Icon, Prose, type CalloutTone } from "../../design-system"
import { t } from "../../i18n"
import { parseMarkdownModel, type MdAlign, type MdBlock, type MdInline } from "../../codepuppy-ui/artifact-workbench/renderers/markdown-model"
import { viewerPlanFor } from "../../codepuppy-ui/session-rail/files/file-viewer-core"
import { objectUrlOf, READ_CANCELLED, sanitizeSvg, type BytesResult } from "./preview-io"
import { resolveMarkdownImage } from "./markdown-image-path"

export { resolveMarkdownImage }

export type MarkdownProseProps = {
  text: string
  /** 这份 Markdown 的工作区相对路径:相对图片按它所在的目录解析。 */
  path: string
  /** 读同一工作区里另一个文件的全部字节(受控读取,有上限);`signal` 取消即停读并关闭句柄。 */
  read: (relPath: string, signal?: AbortSignal) => Promise<BytesResult>
  /** 网址(http/https/mailto)交给谁打开;缺省走系统外部打开。 */
  openLink?: (href: string) => void
}

const ALERT_TONE: Record<string, CalloutTone> = { NOTE: "info", IMPORTANT: "info", TIP: "success", WARNING: "warning", CAUTION: "error" }

/** GitHub 提示块:`> [!NOTE]` 开头的引用块 → 语气 + 去掉标记后的内容;别的引用块照常是引用。 */
function alertOf(blocks: MdBlock[]): { tone: CalloutTone; blocks: MdBlock[] } | undefined {
  const first = blocks[0]
  const head = first?.kind === "paragraph" ? first.children[0] : undefined
  if (first?.kind !== "paragraph" || head?.kind !== "text") return undefined
  const hit = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][ \t]*\n?/i.exec(head.text)
  if (!hit) return undefined
  const rest = head.text.slice(hit[0].length)
  const inlines: MdInline[] = [...(rest ? [{ kind: "text" as const, text: rest }] : []), ...first.children.slice(1)]
  while (inlines[0]?.kind === "br") inlines.shift()
  return { tone: ALERT_TONE[hit[1]!.toUpperCase()]!, blocks: inlines.length > 0 ? [{ kind: "paragraph", children: inlines }, ...blocks.slice(1)] : blocks.slice(1) }
}

/** GFM 列对齐 → 单元格的对齐类(没写 = 默认左对齐,不加类)。 */
function alignClass(align: MdAlign | undefined) {
  return align === "center" ? "ac" : align === "right" ? "ar" : undefined
}

type Context = { path: string; read: (relPath: string) => Promise<BytesResult>; openLink: (href: string) => void }

export function MarkdownProse(props: MarkdownProseProps) {
  const model = createMemo(() => parseMarkdownModel(props.text, { localImages: true }))
  // 每份渲染出来的文档一个取消信号:换文件、内容变了、切到源码或卸载时取消,还没轮到的图片不再读,
  // 正在读的那张在分块之间停下并关掉句柄 —— main 侧同时打开的读取有上限,不能让看不见的图片占着。
  const reads = createMemo(() => {
    model()
    const controller = new AbortController()
    onCleanup(() => controller.abort())
    return controller.signal
  })
  // 受控读取同时打开的数量有上限:图片一张一张读。
  let queue: Promise<unknown> = Promise.resolve()
  const read = (relPath: string) => {
    const signal = untrack(reads)
    const next = queue.then((): Promise<BytesResult> | BytesResult => (signal.aborted ? { ok: false, reason: READ_CANCELLED } : props.read(relPath, signal)))
    queue = next.catch(() => undefined)
    return next
  }
  const ctx: Context = { get path() { return props.path }, read, openLink: (href) => (props.openLink ? props.openLink(href) : window.api.openLink(href)) }
  return (
    <Prose label={props.path.split("/").pop()}>
      <Blocks blocks={model().blocks} ctx={ctx} />
      <Show when={model().truncated}>
        <p class="img-off">{t("codepuppy.wb.mdTruncated", { count: model().blockCount })}</p>
      </Show>
    </Prose>
  )
}

function Blocks(props: { blocks: MdBlock[]; ctx: Context }): JSX.Element {
  return (
    <For each={props.blocks}>
      {(block) => {
        switch (block.kind) {
          case "heading": {
            const inner = <Inlines nodes={block.children} ctx={props.ctx} />
            if (block.depth === 1) return <h1>{inner}</h1>
            if (block.depth === 2) return <h2>{inner}</h2>
            if (block.depth === 3) return <h3>{inner}</h3>
            if (block.depth === 4) return <h4>{inner}</h4>
            if (block.depth === 5) return <h5>{inner}</h5>
            return <h6>{inner}</h6>
          }
          case "paragraph": {
            const only = block.children.filter((node) => !(node.kind === "text" && node.text.trim() === ""))
            if (only.length === 1 && only[0]!.kind === "image") return <Figure image={only[0] as Extract<MdInline, { kind: "image" }>} ctx={props.ctx} />
            return (
              <p>
                <Inlines nodes={block.children} ctx={props.ctx} />
              </p>
            )
          }
          case "code":
            return <CodeBlock code={block.text} language={block.lang ?? undefined} />
          case "blockquote": {
            const alert = alertOf(block.children)
            if (alert)
              return (
                <Callout tone={alert.tone}>
                  <Blocks blocks={alert.blocks} ctx={props.ctx} />
                </Callout>
              )
            return (
              <blockquote>
                <Blocks blocks={block.children} ctx={props.ctx} />
              </blockquote>
            )
          }
          case "list": {
            const items = <For each={block.items}>{(item) => <li><Blocks blocks={item} ctx={props.ctx} /></li>}</For>
            return block.ordered ? <ol start={block.start ?? undefined}>{items}</ol> : <ul>{items}</ul>
          }
          case "table":
            return (
              <div class="tbl">
                <table>
                  <thead>
                    <tr>
                      <For each={block.header}>
                        {(cell, index) => (
                          <th class={alignClass(block.align[index()])}>
                            <Inlines nodes={cell} ctx={props.ctx} />
                          </th>
                        )}
                      </For>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={block.rows}>
                      {(row) => (
                        <tr>
                          <For each={row}>
                            {(cell, index) => (
                              <td class={alignClass(block.align[index()])}>
                                <Inlines nodes={cell} ctx={props.ctx} />
                              </td>
                            )}
                          </For>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
            )
          case "hr":
            return <hr />
          case "rawhtml":
            // 内嵌 HTML 只显示原文(构造性净化,零解释)。
            return <CodeBlock code={block.text} language="html" title="HTML" />
        }
      }}
    </For>
  )
}

function Inlines(props: { nodes: MdInline[]; ctx: Context }): JSX.Element {
  return (
    <For each={props.nodes}>
      {(node) => {
        switch (node.kind) {
          case "text":
            return <>{node.text}</>
          case "strong":
            return <strong><Inlines nodes={node.children} ctx={props.ctx} /></strong>
          case "em":
            return <em><Inlines nodes={node.children} ctx={props.ctx} /></em>
          case "del":
            return <del><Inlines nodes={node.children} ctx={props.ctx} /></del>
          case "codespan":
            return <code>{node.text}</code>
          case "br":
            return <br />
          case "link": {
            const href = node.href
            if (!href) return <span><Inlines nodes={node.children} ctx={props.ctx} /></span>
            return (
              <a
                href={href}
                rel="noopener noreferrer"
                onClick={(event) => {
                  event.preventDefault()
                  props.ctx.openLink(href)
                }}
              >
                <Inlines nodes={node.children} ctx={props.ctx} />
              </a>
            )
          }
          case "image":
            return <Picture image={node} ctx={props.ctx} />
        }
      }}
    </For>
  )
}

/** 独占一段的图片:图 + 图注(替代文字与它在项目里的路径)。 */
function Figure(props: { image: Extract<MdInline, { kind: "image" }>; ctx: Context }) {
  const resolved = props.image.blocked === "local" && props.image.src ? resolveMarkdownImage(props.ctx.path, props.image.src) : undefined
  // 没加载的图(远程 / 不安全 / 越出项目)只留一枚说明,不画空图框,也不重复图注。
  if (!resolved) return <p><Picture image={props.image} ctx={props.ctx} /></p>
  return (
    <figure>
      <div class="img">
        <Picture image={props.image} ctx={props.ctx} />
      </div>
      <Show when={props.image.alt || resolved}>
        <figcaption>
          <Icon name="image" size={12} />
          <Show when={props.image.alt}>{(alt) => <span>{alt()}</span>}</Show>
          <Show when={resolved}>{(path) => <span class="mono">{path()}</span>}</Show>
        </figcaption>
      </Show>
    </figure>
  )
}

/** 一张图:项目里的相对路径读成对象 URL;远程与不安全的地址只说没加载,不发请求。 */
function Picture(props: { image: Extract<MdInline, { kind: "image" }>; ctx: Context }) {
  const path = props.image.blocked === "local" && props.image.src ? resolveMarkdownImage(props.ctx.path, props.image.src) : undefined
  const blocked = <span class="img-off"><Icon name="image" size={12} />{t("codepuppy.wb.imgBlocked", { alt: props.image.alt || (props.image.src ?? "") })}</span>
  if (!path) return blocked
  return <LocalPicture path={path} alt={props.image.alt} ctx={props.ctx} />
}

function LocalPicture(props: { path: string; alt: string; ctx: Context }) {
  let disposed = false
  let made: string | undefined
  onCleanup(() => {
    disposed = true
    if (made) URL.revokeObjectURL(made)
  })
  const [image] = createResource(async (): Promise<{ url: string } | { reason: string }> => {
    const plan = viewerPlanFor(props.path)
    const svg = /\.svg$/i.test(props.path)
    if (plan.kind !== "image" && !svg) return { reason: "不是图片" }
    // 读取被拒(含通道本身出错)只落成这张图的说明,不抛给外层边界。
    const result = await props.ctx.read(props.path).catch((error: unknown): BytesResult => ({ ok: false, reason: error instanceof Error ? error.message : "读取失败" }))
    // 已经卸载:不净化、不建对象 URL。
    if (disposed) return { reason: READ_CANCELLED }
    if (!result.ok) return { reason: result.reason }
    const url = svg
      ? objectUrlOf(new TextEncoder().encode(sanitizeSvg(new TextDecoder().decode(result.bytes))), "image/svg+xml")
      : objectUrlOf(result.bytes, plan.kind === "image" ? plan.mime : "application/octet-stream")
    if (disposed) {
      URL.revokeObjectURL(url)
      return { reason: READ_CANCELLED }
    }
    made = url
    return { url }
  })
  return (
    <Switch>
      <Match when={image.loading}>
        <span class="img-off"><Icon name="image" size={12} />{props.alt || props.path}</span>
      </Match>
      <Match when={image() && "url" in image()! && (image() as { url: string })}>
        {(loaded) => <img src={loaded().url} alt={props.alt} data-workspace-image={props.path} />}
      </Match>
      <Match when={image() && "reason" in image()! && (image() as { reason: string })}>
        {(failed) => <span class="img-off"><Icon name="image" size={12} />{`${props.alt || props.path} · ${failed().reason}`}</span>}
      </Match>
    </Switch>
  )
}
