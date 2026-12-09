// RichBlockRegistry(ADR-058 决定 4,DESIGN-desktop-ux-standardization §4.4):回答里的富块岛的挂载与释放。
//
// `services/markdown-stream.ts` 把清单里的围栏渲染成岛占位(`data-island="<kind>:<hash>"`,里面先放原文);
// 这里按 shared 清单解析、校验,把设计系统的图表/表格/图示/提示/公式挂进去,每个岛一个可释放实例。
// 内容没变的岛 morphdom 不碰,挂载结果原样保留;被替换或移出的岛先 `discard` 释放(Solid 子根、尺寸观察器)。
// 校验失败只影响这一块:原文照旧显示,下面加一行可读原因。chart / datatable 只读结构化数据,不执行任何代码。
import { marked } from "marked"
import type { JSX } from "solid-js"
import { render } from "solid-js/web"
import { Chart, csvFileContent, DataTable, DiagramFrame, downloadCsvFile, Icon, IconButton, InlineNotice, type DataColumn, type IconName } from "../../design-system"
import { parseRichFence, type CalloutTone, type RichBlockKind, type RichBlockResult, type TableCell } from "../../../shared/rich-block-manifest"
import { sanitizeMarkdownHtml } from "../../services/markdown-stream"
import type { PreviewSource, WorkspaceIdentity } from "../preview"
import { richBlockHeights, type HeightCache } from "./height-cache"
import { renderMath } from "./math"
import { currentMermaidTheme, renderMermaid, type MermaidRenderer, type MermaidTheme } from "./mermaid"

export type RichBlockSnapshotSource = Extract<PreviewSource, { kind: "RichBlockSnapshot" }>

/** 岛所属的消息(展开到预览时生成可重开的快照来源)。 */
export type RichBlockOwner = { workspace: WorkspaceIdentity; sessionID: string; messageID: string }

export type RichBlockRegistryOptions = {
  /** 影响尺寸的布局输入(宽度档、主题、字号)。高度缓存按它分档。 */
  layoutKey: () => string
  owner?: () => RichBlockOwner | undefined
  /** 给出则每块出现「在预览中打开」。 */
  onExpand?: (snapshot: RichBlockSnapshotSource) => void
  /** 数据表导出 CSV(内容带 BOM、建议文件名);不给就存成本机文件(每张数据表都能导出)。 */
  onExportCsv?: (content: string, fileName: string) => void
  onCopyError?: (message: string) => void
  heights?: HeightCache
  /** 流程图排版(默认按需加载的离线排版器)。 */
  renderMermaid?: MermaidRenderer
  /** 流程图主题;默认跟随界面深浅色。 */
  mermaidTheme?: () => MermaidTheme
}

type Mounted = { identity: string; dispose(): void }

/** 从岛占位还原出它的原始围栏(语言行 + 内文)。内文取自兜底的原文代码块。 */
export function islandSource(element: HTMLElement): { kind: RichBlockKind; info: string; body: string; hash: string } | undefined {
  const [kind, hash] = (element.dataset.island ?? "").split(":")
  if (!kind || !hash) return undefined
  const body = element.querySelector("pre.md-code > code")?.textContent ?? ""
  return { kind: kind as RichBlockKind, info: element.dataset.islandInfo ?? kind, body, hash }
}

export function createRichBlockRegistry(options: RichBlockRegistryOptions) {
  const heights = options.heights ?? richBlockHeights
  const mounted = new Map<HTMLElement, Mounted>()

  const discard = (element: HTMLElement) => {
    const instance = mounted.get(element)
    if (!instance) return
    mounted.delete(element)
    instance.dispose()
  }

  const mount = (element: HTMLElement) => {
    const source = islandSource(element)
    if (!source) return
    const layoutKey = options.layoutKey()
    const identity = `${source.hash}|${layoutKey}`
    if (mounted.get(element)?.identity === identity) return
    discard(element)
    const fallback = element.firstElementChild as HTMLElement | null
    const cached = heights.get({ contentHash: source.hash, layoutKey })
    if (cached) element.style.minHeight = `${cached}px`
    const parsed = parseRichFence(source.info, source.body)
    const host = document.createElement("div")
    host.className = "rich-island"
    host.dataset.richKind = source.kind
    const snapshot = (): RichBlockSnapshotSource | undefined => {
      const owner = options.owner?.()
      if (!owner) return undefined
      const block = element.closest<HTMLElement>("[data-markdown-key]")
      return {
        kind: "RichBlockSnapshot",
        ...owner,
        blockKey: block?.dataset.markdownKey ?? source.hash,
        contentHash: source.hash,
        markdown: `\`\`\`${source.info}\n${source.body}\n\`\`\`\n`,
      }
    }
    const expand = options.onExpand && options.owner?.() ? () => snapshot() && options.onExpand!(snapshot()!) : undefined
    let disposeView = () => {}
    let alive = true
    const showReady = (view: () => JSX.Element) => {
      if (fallback) fallback.hidden = true
      element.dataset.richState = "ready"
      disposeView = render(view, host)
    }
    // 原文(兜底代码块)保持可见,下面说明为什么没渲染。
    const showError = (reason: string) => {
      element.dataset.richState = "error"
      disposeView = render(() => <RichBlockError kind={source.kind} reason={reason} />, host)
    }
    if (parsed?.ok && parsed.kind === "mermaid") {
      // 排版是异步的:排好之前原文照常显示;岛在此期间被替换或移出,结果直接丢弃。
      element.dataset.richState = "pending"
      const theme = options.mermaidTheme?.() ?? currentMermaidTheme()
      void (options.renderMermaid ?? renderMermaid)(parsed.spec.source, theme).then((result) => {
        if (!alive) return
        if (result.ok) showReady(() => <MermaidView svg={result.svg} source={source.body} onExpand={expand} options={options} />)
        else showError(result.error)
      })
    } else {
      const reason = unrenderable(parsed)
      if (parsed?.ok && reason === undefined) showReady(() => <RichBlockView result={parsed} source={source.body} onExpand={expand} options={options} />)
      else showError(reason ?? "")
    }
    element.appendChild(host)
    const observer = typeof ResizeObserver === "function" ? new ResizeObserver(() => record()) : undefined
    const record = () => {
      const height = element.getBoundingClientRect().height
      if (height <= 0) return
      heights.set({ contentHash: source.hash, layoutKey }, height)
      element.style.minHeight = ""
    }
    observer?.observe(element)
    queueMicrotask(record)
    mounted.set(element, {
      identity,
      dispose() {
        alive = false
        observer?.disconnect()
        disposeView()
        host.remove()
        if (fallback) fallback.hidden = false
        delete element.dataset.richState
        element.style.minHeight = ""
      },
    })
  }

  return {
    /** 挂载容器里所有尚未挂载(或布局变了)的岛。 */
    mountAll(container: HTMLElement) {
      for (const element of Array.from(container.querySelectorAll<HTMLElement>("[data-island]"))) mount(element)
    },
    mount,
    /** 交给 `patchMarkdown` 的 `onIslandDiscard`。 */
    discard,
    /** 释放全部(容器卸载)。 */
    disposeAll() {
      for (const element of Array.from(mounted.keys())) discard(element)
    },
    get size() {
      return mounted.size
    },
  }
}

export type RichBlockRegistry = ReturnType<typeof createRichBlockRegistry>

/** 解析成功但仍不能渲染的原因;能渲染返回 undefined(流程图另走异步排版)。 */
function unrenderable(parsed: RichBlockResult | null): string | undefined {
  if (!parsed) return "不是受支持的富块"
  if (!parsed.ok) return parsed.error
  if (parsed.kind === "math") {
    const result = renderMath(parsed.spec.tex, parsed.spec.display)
    return result.ok ? undefined : result.error
  }
  return undefined
}

const TONE_ICON: Record<CalloutTone, IconName> = { info: "info", success: "circle-check", warning: "alert", error: "circle-alert" }
const KIND_LABEL: Record<RichBlockKind, string> = { mermaid: "流程图", chart: "图表", datatable: "数据表", callout: "提示", math: "公式" }

function RichBlockView(props: { result: Extract<RichBlockResult, { ok: true }>; source: string; onExpand?: () => void; options: RichBlockRegistryOptions }) {
  const value = props.result
  switch (value.kind) {
    case "chart": {
      // #timeline-rich-blocks:图表带关键数字(各系列最新值与涨跌),标题栏可以把图背后的数据下载成表格。
      const title = value.spec.title ?? "图表"
      const downloadData = () => {
        const columns = [{ key: "label", label: "项目" }, ...value.spec.series.map((series, i) => ({ key: `s${i}`, label: series.name }))]
        const rows = value.spec.labels.map((label, row) => Object.fromEntries([["label", label], ...value.spec.series.map((series, i) => [`s${i}`, series.values[row] ?? null])]))
        ;(props.options.onExportCsv ?? downloadCsvFile)(csvFileContent(columns, rows), `${title}.csv`)
      }
      return (
        <DiagramFrame
          title={title}
          icon="chart"
          fill
          source={props.source}
          onExpand={props.onExpand}
          onCopyError={props.options.onCopyError}
          actions={<IconButton icon="download" label="下载数据" size="sm" onClick={downloadData} />}
        >
          <Chart type={value.spec.type} labels={value.spec.labels} series={value.spec.series} title={value.spec.title} unit={value.spec.unit} max={value.spec.max} summary />
        </DiagramFrame>
      )
    }
    case "datatable": {
      const columns: DataColumn<Record<string, TableCell>>[] = value.spec.columns.map((column) => ({
        key: column.key,
        label: column.label,
        align: column.align,
        sortable: column.sortable ?? true,
      }))
      return (
        <DataTable
          label="数据表"
          columns={columns}
          rows={value.spec.rows}
          rowKey={(_, index) => String(index)}
          dense
          onExportCsv={props.options.onExportCsv ?? downloadCsvFile}
          exportName="数据表"
          actions={props.onExpand ? <ExpandButton onExpand={props.onExpand} /> : undefined}
        />
      )
    }
    case "callout":
      return (
        <div class={`ui-callout ${value.spec.tone}`} role="note">
          <Icon name={TONE_ICON[value.spec.tone]} class="ic" size={16} />
          <div>
            {value.spec.title ? <b>{value.spec.title}</b> : null}
            <div class="md-root" innerHTML={sanitizeMarkdownHtml(marked.parse(value.spec.body, { async: false, gfm: true }))} />
          </div>
        </div>
      )
    case "math": {
      const result = renderMath(value.spec.tex, value.spec.display)
      return <div class="ui-math-block" data-math="display" innerHTML={result.ok ? result.html : ""} />
    }
    case "mermaid":
      return null
  }
}

/** 已净化的流程图 SVG,放进带缩放、复制源码、展开的图示外框。 */
function MermaidView(props: { svg: string; source: string; onExpand?: () => void; options: RichBlockRegistryOptions }) {
  return (
    <DiagramFrame title="流程图" source={props.source} onExpand={props.onExpand} onCopyError={props.options.onCopyError}>
      <div class="rich-mermaid" role="img" aria-label="流程图" innerHTML={props.svg} />
    </DiagramFrame>
  )
}

function ExpandButton(props: { onExpand: () => void }) {
  return <IconButton icon="maximize" label="在预览中打开" size="sm" onClick={() => props.onExpand()} />
}

function RichBlockError(props: { kind: RichBlockKind; reason: string }) {
  return (
    <InlineNotice tone="warning" title={`${KIND_LABEL[props.kind]}无法显示`}>
      <span class="rich-island-error">{props.reason}</span>
    </InlineNotice>
  )
}
