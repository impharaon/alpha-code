// 右栏状态(ADR-058 决定 1):三个常驻页签 + 至多一个动态「预览」页签。
//
// 打开文件、产物、MCP 应用或富块快照 = 在唯一预览位置替换内容并记入前后历史;关闭预览页签只是收起它,
// 历史保留,下次打开仍可前后翻。状态按会话持有(由调用方在会话作用域内创建),不跨会话串内容。
import { createMemo, createSignal } from "solid-js"
import { canGoBack, canGoForward, currentSource, EMPTY_HISTORY, goBack, goForward, openSource, type PreviewHistory, type PreviewSource } from "./preview-history"
import { createMediaSeekBridge } from "./media"

export type RailTab = "review" | "files" | "terminal" | "preview"

export function createPreviewStore(initial: { tab?: Exclude<RailTab, "preview"> } = {}) {
  const [history, setHistory] = createSignal<PreviewHistory>(EMPTY_HISTORY)
  const [previewOpen, setPreviewOpen] = createSignal(false)
  const [tab, setTab] = createSignal<RailTab>(initial.tab ?? "files")
  const media = createMediaSeekBridge()
  const current = createMemo(() => (previewOpen() ? currentSource(history()) : undefined))

  return {
    history,
    current,
    tab,
    previewOpen,
    media,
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
