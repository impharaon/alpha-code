/**
 * alpha-code#1229 —— Office 版式预览宿主页的入口。
 *
 * 这段代码跑在**隔离 WebContentsView** 里(persist 分区、零 preload、`sandbox: true`、
 * 权限三面全拒、webRequest 只放行本协议),它拿得到的东西只有两样:自己那张固定资产表,
 * 和一份文档字节。没有 `window.api`、没有 Node、没有出网面 —— 渲染库即使被恶意文档带偏,
 * 能碰到的也只有这个空房间。
 *
 * 它与 renderer 主世界**没有任何共享代码**(除了 `wire.ts` 里的纯常量与缩放形状校验,零依赖),
 * 所以这里不 import i18n、不 import Solid:多引一样东西,就是往这个房间里多搬一件家具。
 * 界面文案由 main 在装载时经 query 传入(渲染失败时右栏会盖上自己的兜底卡,见 file-viewer)。
 */

import {
  OFFICE_PREVIEW_DOCUMENT_PATH,
  officeSubtypeFromSearch,
  type OfficePreviewSubtype,
} from "./wire"
import { chartsOutcome } from "./charts"
import { installOfficeZoom, type OfficeZoomOptions } from "./zoom"

/**
 * 宿主页的结局。`charts` / `missing`(#1964):图表占位全部落定才定稿;`missing` 是画不出来的
 * 能力名(渲染库的缺能力标记,或库已完成而占位仍空)。没有图表概念的子类型恒 `settled` + `[]`。
 */
export type OfficeHostOutcome =
  | {
      status: "rendered"
      subtype: OfficePreviewSubtype
      detail: string
      charts: "pending" | "settled"
      missing: string[]
    }
  | { status: "failed"; subtype: OfficePreviewSubtype | null; code: string; detail: string }

declare global {
  interface Window {
    __codepuppyOfficeOutcome?: OfficeHostOutcome
    /**
     * 结局落定时兑现(design §4.11)。宿主页没有 preload,main 在 did-finish-load 之后经现有的
     * executeJavaScript 读通道 await 它一次 —— 取代轮询。
     */
    __codepuppyOfficeSettled?: Promise<OfficeHostOutcome>
  }
}

const root = document.getElementById("root") as HTMLDivElement

let announce: (outcome: OfficeHostOutcome) => void = () => {}
window.__codepuppyOfficeSettled = new Promise<OfficeHostOutcome>((resolve) => {
  announce = resolve
})

function settle(outcome: OfficeHostOutcome) {
  window.__codepuppyOfficeOutcome = outcome
  document.documentElement.setAttribute("data-codepuppy-office-status", outcome.status)
  announce(outcome)
}

/** `zoom`:落定后交给缩放控制器(#1926)的载体。 */
type Rendered = { detail: string; missing: string[]; zoom: OfficeZoomOptions }

async function documentBytes(): Promise<Uint8Array> {
  // 文档只作为**数据**取回:同源 fetch,`connect-src 'self'`,永不作为脚本来源。
  const response = await fetch(`/${OFFICE_PREVIEW_DOCUMENT_PATH}`)
  if (!response.ok) throw new Error(`document fetch failed: ${response.status}`)
  return new Uint8Array(await response.arrayBuffer())
}

async function renderDocx(bytes: Uint8Array): Promise<Rendered> {
  const { renderAsync } = await import("docx-preview")
  await renderAsync(new Blob([bytes as BlobPart]), root, undefined, {
    className: "codepuppy-docx",
    inWrapper: true,
    breakPages: true,
    renderHeaders: true,
    renderFooters: true,
    renderFootnotes: true,
    renderEndnotes: true,
    // 图片走 data: URL —— CSP 的 img-src 放行 data:,不需要 blob 生命周期管理。
    useBase64URL: true,
    experimental: true,
  })
  const pages = root.querySelectorAll("section").length
  if (root.textContent!.trim().length === 0 && pages === 0) throw new Error("empty document")
  return {
    detail: `${pages} page(s)`,
    missing: [],
    zoom: { subtype: "docx", root, viewportWidth: () => document.documentElement.clientWidth },
  }
}

async function renderPptx(bytes: Uint8Array): Promise<Rendered> {
  const { PptxViewer } = await import("@file-viewer/pptx")
  // #1964:在 open 之前登记图表加载器(能力包经 `registerPptxChartLibraryLoader` 登记在它依赖的
  // `@file-viewer/pptx` 上;两者精确同版,打包后是同一份模块状态,构建脚本自检版本相等)。
  // billboard.js 与 d3-format 随能力包进 app.js 的离线 chunk,CSP 不放宽。
  const { enableFileViewerPptxCharts } = await import("@file-viewer/capability-pptx-charts")
  enableFileViewerPptxCharts()
  const css = (await import("@file-viewer/pptx/styles.css", { with: { type: "text" } })).default
  const style = document.createElement("style")
  style.textContent = css
  document.head.append(style)
  // 渲染库在全部图表后处理(Promise.allSettled)之后回调 onRenderComplete;失败走 onError。
  // 以它为落定信号 —— 不设计时器。
  let done!: () => void
  let failed!: (error: unknown) => void
  const finished = new Promise<void>((resolve, reject) => {
    done = resolve
    failed = reject
  })
  const viewer = await PptxViewer.open(bytes.buffer as ArrayBuffer, root, {
    fitMode: "contain",
    zoomPercent: 100,
    lazySlides: false,
    lazyMedia: false,
    // worker 必须显式给地址:默认解析会落到打包器写死的路径,在自定义协议下取不到。
    workerUrl: new URL("./pptx.worker.js", location.href).href,
    onRenderComplete: () => done(),
    onError: (error) => failed(error),
  })
  await finished
  if (viewer.slideCount === 0) throw new Error("no slides rendered")
  return {
    detail: `${viewer.slideCount} slide(s)`,
    missing: chartsOutcome(root, true).missing,
    zoom: { subtype: "pptx", root, viewer },
  }
}

/** 这么大起的工作簿在 worker 里解析,页面照样能动。 */
const WORKER_FROM = 1024 * 1024
/** worker 报错时渲染库自己退回页面里解析;一声不响时它会一直等,表格永远是空的。所以先问一句空的:能用的 worker 立刻就答,与工作簿多大、要解析多久无关。 */
const SILENT_AFTER = 5_000

function answers(workerUrl: string): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    const worker = new Worker(workerUrl, { type: "module" })
    const limit = setTimeout(() => end(false), SILENT_AFTER)
    const end = (answered: boolean) => {
      clearTimeout(limit)
      worker.terminate()
      resolve(answered)
    }
    worker.onmessage = () => end(true)
    worker.onerror = () => end(false)
    worker.postMessage({ type: "parseWorkbook" })
  }).catch(() => false)
}

async function renderXlsx(bytes: Uint8Array): Promise<Rendered> {
  const { renderFileViewerSpreadsheet } = await import("@file-viewer/renderer-spreadsheet")
  // 地址同 pptx 一样要显式给。
  const workerUrl = new URL("./sheet.worker.js", location.href).href
  const isUsable = bytes.byteLength < WORKER_FROM || (await answers(workerUrl))
  if (!isUsable) console.warn("[file-viewer] sheet.worker.js 没有回答,改在页面里解析。")
  // 渲染库建好空表就返回,工作簿此时还没解析;它的截图钩子等到第一屏单元格,解析失败时抛出原因。
  let firstCells: ((signal: AbortSignal) => void | Promise<void>) | undefined
  await renderFileViewerSpreadsheet(bytes.buffer as ArrayBuffer, root, "xlsx", {
    options: { spreadsheet: isUsable ? { workerUrl, workerAutoThreshold: WORKER_FROM } : { worker: false } },
    registerThumbnailAdapter: (adapter) => {
      firstCells = (signal) =>
        adapter?.beforeCapture?.({ width: 0, height: 0, format: "png", quality: 1, fit: "contain", background: "", signal })
    },
  })
  for (let i = 0; i < 100 && root.querySelectorAll("canvas").length === 0; i++)
    await new Promise((r) => setTimeout(r, 100))
  if (root.querySelectorAll("canvas").length === 0) throw new Error("no sheet surface rendered")
  // 十秒还没解析完的大表照旧先显示,由渲染库自己接着载入。
  const limit = AbortSignal.timeout(10_000)
  await Promise.resolve(firstCells?.(limit)).catch((error: unknown) => {
    if (!limit.aborted) throw error
  })
  return { detail: "workbook", missing: [], zoom: { subtype: "xlsx", root } }
}

const RENDERERS: Record<OfficePreviewSubtype, (bytes: Uint8Array) => Promise<Rendered>> = {
  docx: renderDocx,
  pptx: renderPptx,
  xlsx: renderXlsx,
}

async function main() {
  const subtype = officeSubtypeFromSearch(location.search)
  if (!subtype) {
    settle({ status: "failed", subtype: null, code: "UNKNOWN_SUBTYPE", detail: "no renderable subtype in url" })
    return
  }
  // 高度链要在渲染**之前**定下来:表格载体按容器的确定高度算 canvas 尺寸(见 host.html)。
  document.documentElement.setAttribute("data-codepuppy-office-kind", subtype)
  try {
    const bytes = await documentBytes()
    const { detail, missing, zoom } = await RENDERERS[subtype](bytes)
    // 缩放入口在落定之前挂上:docx 的适合宽度要在第一眼就生效。
    installOfficeZoom(zoom)
    settle({ status: "rendered", subtype, detail, charts: "settled", missing })
  } catch (error) {
    // 诚实失败:宿主页不画半成品,右栏据此换回文字提取兜底(见 file-viewer)。
    root.replaceChildren()
    settle({
      status: "failed",
      subtype,
      code: "RENDER_FAILED",
      detail: String((error as Error)?.message ?? error).slice(0, 200),
    })
  }
}

void main()
