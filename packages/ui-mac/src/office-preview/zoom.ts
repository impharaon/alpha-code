/**
 * #1926(DESIGN-v033-shell-layout-a11y §4.6):Office 宿主页的缩放模式。main 校验形状后经 executeJavaScript 调
 * `window.__codepuppyOfficeZoom(zoom)`;百分比的页面缩放因子由 main 设,这里只负责先停掉会抵消它的自动适配。
 *
 * - pptx:适合宽度 = 查看器的 contain 适配(用户缩放回到 100%);百分比 = 用户缩放取「所选值 / fitScale」。不经它的
 *   `setZoom`:那里先把入参夹到 [25, 300]、再把换算结果夹到 600,窄栏 + 大幻灯片时两头都会漂(适合宽度变成 120%,
 *   200% 变成 180%)。直接写用户缩放再 `refreshLayout()`(它只排一帧 `resize()`);查看器没有这个入口时才退回 `setZoom`。
 *   栏宽变化后查看器要到它自己那一帧 `resize()` 才更新 fitScale,所以这里排两帧再按新 fitScale 重写,连续改宽只留最后一次。
 * - docx:适合宽度用 CSS `zoom`(参与布局,不留未缩放的盒宽)把页缩到 `min(1, 可用宽 / 页宽)`;百分比把它置 1。
 * - xlsx:画布不缩放,只记模式。
 */

import { railPreviewZoomOf, type RailPreviewZoom } from "../shared/file-viewer"

/** 查看器的公开入口;另读写它的 fitScale / userZoomPercent 两个字段(见文件头)。 */
export type PptxZoomTarget = { setZoom(percent: number): Promise<void>; refreshLayout?(): void }

export type OfficeZoomOptions =
  | { subtype: "pptx"; root: HTMLElement; viewer: PptxZoomTarget }
  | { subtype: "docx"; root: HTMLElement; viewportWidth: () => number }
  | { subtype: "xlsx"; root: HTMLElement }

export type OfficeZoom = {
  /** 接受合法形状 ⇒ true;认不出 ⇒ false,模式不变。 */
  apply(zoom: RailPreviewZoom): boolean
  /** 宿主页的 ResizeObserver 回调。 */
  resized(): void
}

/** 一张页在不受祖先 CSS zoom 影响时的宽(computed style 给的是未缩放值),含左右内边距与边框。 */
function pageWidth(page: Element): number {
  const style = getComputedStyle(page)
  const px = (value: string) => {
    const n = Number.parseFloat(value)
    return Number.isFinite(n) ? n : 0
  }
  const width = px(style.width)
  if (style.boxSizing === "border-box") return width
  return width + px(style.paddingLeft) + px(style.paddingRight) + px(style.borderLeftWidth) + px(style.borderRightWidth)
}

export function createOfficeZoom(options: OfficeZoomOptions): OfficeZoom {
  let mode: RailPreviewZoom = { kind: "fit-width" }
  let pending = 0

  const fitDocx = () => {
    if (options.subtype !== "docx") return
    const widest = Math.max(0, ...Array.from(options.root.querySelectorAll("section"), pageWidth))
    const available = options.viewportWidth()
    const scale = widest > 0 && available > 0 ? Math.min(1, available / widest) : 1
    options.root.style.zoom = String(Math.round(scale * 10000) / 10000)
  }

  /** pptx:把实际缩放定到 `percent`(适合宽度 = 用户缩放 100%)。 */
  const pptxZoom = (zoom: RailPreviewZoom) => {
    if (options.subtype !== "pptx") return
    const viewer = options.viewer
    const internal = viewer as unknown as { fitScale?: number; userZoomPercent?: number }
    const fitScale = typeof internal.fitScale === "number" && internal.fitScale > 0 ? internal.fitScale : 1
    if (typeof viewer.refreshLayout === "function" && typeof internal.userZoomPercent === "number") {
      internal.userZoomPercent = zoom.kind === "fit-width" ? 100 : zoom.value / fitScale
      viewer.refreshLayout()
    } else void viewer.setZoom(zoom.kind === "fit-width" ? fitScale * 100 : zoom.value)
  }

  return {
    apply(input) {
      const zoom = railPreviewZoomOf(input)
      if (!zoom) return false
      mode = zoom
      if (pending) cancelAnimationFrame(pending)
      pending = 0
      if (options.subtype === "docx") {
        if (zoom.kind === "fit-width") fitDocx()
        else options.root.style.zoom = "1"
      } else pptxZoom(zoom)
      return true
    },
    resized() {
      if (options.subtype === "docx") {
        if (mode.kind === "fit-width") fitDocx()
        return
      }
      if (options.subtype !== "pptx" || mode.kind !== "percent") return
      const zoom = mode
      if (pending) cancelAnimationFrame(pending)
      pending = requestAnimationFrame(() => {
        pending = requestAnimationFrame(() => {
          pending = 0
          pptxZoom(zoom)
        })
      })
    },
  }
}

/** 宿主页挂载:装载完成后才调,入口挂到 window 上供 main 调用;栏宽变化交给控制器。 */
export function installOfficeZoom(options: OfficeZoomOptions): OfficeZoom {
  const zoom = createOfficeZoom(options)
  zoom.apply({ kind: "fit-width" })
  window.__codepuppyOfficeZoom = (input: unknown) => zoom.apply(input as RailPreviewZoom)
  if (typeof ResizeObserver !== "undefined") new ResizeObserver(() => zoom.resized()).observe(document.documentElement)
  return zoom
}

declare global {
  interface Window {
    /** #1926:main 经 executeJavaScript 调;合法形状 ⇒ true。 */
    __codepuppyOfficeZoom?: (zoom: unknown) => boolean
  }
}
