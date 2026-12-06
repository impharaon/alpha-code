/**
 * #1926(DESIGN-v033-shell-layout-a11y §4.6):Office 宿主页的缩放模式。main 校验形状后经 executeJavaScript 调
 * `window.__codepuppyOfficeZoom(zoom)`;百分比的页面缩放因子由 main 设,这里只负责先停掉会抵消它的自动适配。
 *
 * - pptx:适合宽度 = 查看器的 contain 适配(用户缩放回到 100%);百分比走查看器自己的 `setZoom`。栏宽变化后
 *   查看器要到它自己那一帧 `resize()` 才更新 fitScale,所以这里排两帧再对同一值调 `setZoom`,连续改宽只留最后一次。
 * - docx:适合宽度用 CSS `zoom`(参与布局,不留未缩放的盒宽)把页缩到 `min(1, 可用宽 / 页宽)`;百分比把它置 1。
 * - xlsx:画布不缩放,只记模式。
 */

import { railPreviewZoomOf, type RailPreviewZoom } from "../shared/file-viewer"

/** 只用查看器的公开 `setZoom`;读它的 fitScale 只为算出「用户缩放 = 100%」那一档(contain 适配本身)。 */
export type PptxZoomTarget = { setZoom(percent: number): Promise<void> }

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

  const pptxFit = () => {
    if (options.subtype !== "pptx") return
    const fitScale = (options.viewer as unknown as { fitScale?: number }).fitScale
    void options.viewer.setZoom((typeof fitScale === "number" && fitScale > 0 ? fitScale : 1) * 100)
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
      } else if (options.subtype === "pptx") {
        if (zoom.kind === "fit-width") pptxFit()
        else void options.viewer.setZoom(zoom.value)
      }
      return true
    },
    resized() {
      if (options.subtype === "docx") {
        if (mode.kind === "fit-width") fitDocx()
        return
      }
      if (options.subtype !== "pptx" || mode.kind !== "percent") return
      const value = mode.value
      const viewer = options.viewer
      if (pending) cancelAnimationFrame(pending)
      pending = requestAnimationFrame(() => {
        pending = requestAnimationFrame(() => {
          pending = 0
          void viewer.setZoom(value)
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
