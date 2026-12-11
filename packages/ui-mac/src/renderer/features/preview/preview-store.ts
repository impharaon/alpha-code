// 右栏状态(ADR-058 决定 1):三个常驻页签 + 至多一个动态「预览」页签。
//
// 打开文件、产物、MCP 应用或富块快照 = 在唯一预览位置替换内容并记入前后历史;关闭预览页签只是收起它,
// 历史保留,下次打开仍可前后翻。状态按会话持有(由调用方在会话作用域内创建),不跨会话串内容。
// #1994 design §4.7:预览正文没有自己的工具条;当前查看器把它能做的事登记在这里,页签栏的「⋯」读它与历史栈。
import { createMemo, createSignal } from "solid-js"
import type { RailPreviewZoom } from "../../../shared/file-viewer"
import { canGoBack, canGoForward, currentSource, EMPTY_HISTORY, goBack, goForward, openSource, type PreviewHistory, type PreviewSource } from "./preview-history"
import { createMediaSeekBridge } from "./media"

export type RailTab = "review" | "files" | "terminal" | "preview"

/**
 * 当前查看器能做的事(#1994 design §4.7):只登记现有通道真能做到的项,没有的不出现在菜单里。
 * 同一个预览可以有多处登记(外框登记保存 / 外开,原生载体登记缩放),菜单读它们的并集;卸载即注销。
 */
export type PreviewViewerActions = {
  /** 原生载体的缩放:当前值与设定(main 拒绝时留在原值,由登记方负责)。 */
  zoom?: { current: () => RailPreviewZoom; set: (zoom: RailPreviewZoom) => void }
  quickLook?: () => void
  copyImage?: () => void
  saveCopy?: () => void
  reveal?: () => void
  openExternal?: () => void
  /** 网页产物:在独立隔离窗口打开。 */
  openWindow?: () => void
  /** Markdown:源码 / 预览。 */
  markdownMode?: { current: () => "preview" | "source"; set: (mode: "preview" | "source") => void }
}
export type RegisterViewerActions = (actions: PreviewViewerActions) => () => void

export function createPreviewStore(initial: { tab?: Exclude<RailTab, "preview"> } = {}) {
  const [history, setHistory] = createSignal<PreviewHistory>(EMPTY_HISTORY)
  const [previewOpen, setPreviewOpen] = createSignal(false)
  const [tab, setTab] = createSignal<RailTab>(initial.tab ?? "files")
  const media = createMediaSeekBridge()
  const current = createMemo(() => (previewOpen() ? currentSource(history()) : undefined))
  const [registered, setRegistered] = createSignal<ReadonlyArray<PreviewViewerActions>>([])
  const viewerActions = createMemo((): PreviewViewerActions => Object.assign({}, ...registered()))
  const registerViewerActions: RegisterViewerActions = (actions) => {
    setRegistered((list) => [...list, actions])
    return () => setRegistered((list) => list.filter((entry) => entry !== actions))
  }

  return {
    history,
    current,
    tab,
    previewOpen,
    media,
    /** 当前查看器登记的动作(多处登记取并集)。 */
    viewerActions,
    registerViewerActions,
    selectTab(next: RailTab) {
      if (next === "preview" && !currentSource(history())) return
      if (next === "preview") setPreviewOpen(true)
      setTab(next)
    },
    /** 在唯一预览位置打开(替换当前内容),并切到预览页签。 */
    open(source: PreviewSource) {
      setHistory((prev) => openSource(prev, source))
      setPreviewOpen(true)
      setTab("preview")
    },
    back: () => setHistory(goBack),
    forward: () => setHistory(goForward),
    canBack: () => canGoBack(history()),
    canForward: () => canGoForward(history()),
    /** 收起预览页签,回到文件页签。 */
    closePreview() {
      // 先切走再移除页签:页签组件在当前值消失时会自行选第一个页签。
      if (tab() === "preview") setTab("files")
      setPreviewOpen(false)
    },
    /** 换了一段会话:清空预览与历史(状态按会话持有,上一段的文件、产出与应用不带进下一段)。 */
    reset() {
      if (tab() === "preview") setTab("files")
      setPreviewOpen(false)
      setHistory(EMPTY_HISTORY)
    },
    /** 回答里的 [mm:ss]:跳到当前预览中的音视频。 */
    seekMedia: (seconds: number) => media.seek(seconds),
  }
}

export type PreviewStore = ReturnType<typeof createPreviewStore>
