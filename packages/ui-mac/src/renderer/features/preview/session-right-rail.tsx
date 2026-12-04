// 会话右栏(ADR-058 决定 1,AC-05):三个常驻页签「审查 | 文件 | 终端」+ 至多一个动态「预览」页签。
// 没有单独的「产物」页签:产物在文件页签的「本次产出」里。审查与终端的正文由外壳传入(各自已有权威);
// 文件与预览在这里。
import { createMemo, type JSX } from "solid-js"
import { Tabs, type TabItem } from "../../design-system"
import { FilesPanel, type FilesPanelProps } from "./files-panel"
import { PreviewPane } from "./preview-pane"
import { currentSource, sourceTitle } from "./preview-history"
import type { PreviewStore, RailTab } from "./preview-store"
import "./preview.css"

export type SessionRightRailProps = {
  store: PreviewStore
  review: () => JSX.Element
  terminal: () => JSX.Element
  files: Omit<FilesPanelProps, "onOpen">
  /** 审查页签角标:本会话改动的文件数(0 / 缺省不显示)。 */
  reviewCount?: () => number | undefined
  /** 终端页签运行点:这个工作区开着终端。 */
  terminalActive?: () => boolean
}

export function SessionRightRail(props: SessionRightRailProps) {
  const previewTitle = createMemo(() => {
    const source = currentSource(props.store.history())
    return source ? sourceTitle(source) : "预览"
  })
  const items = createMemo((): TabItem<RailTab>[] => {
    const resident: TabItem<RailTab>[] = [
      { value: "review", label: "审查", icon: "git-compare", count: props.reviewCount?.() || undefined, content: props.review },
      { value: "files", label: "文件", icon: "folder", content: () => <FilesPanel {...props.files} onOpen={props.store.open} /> },
      { value: "terminal", label: "终端", icon: "terminal", active: props.terminalActive?.() === true, content: props.terminal },
    ]
    if (!props.store.previewOpen()) return resident
    return [...resident, { value: "preview", label: previewTitle(), icon: "eye", content: () => <PreviewPane store={props.store} />, onClose: props.store.closePreview }]
  })
  return (
    <div class="pv-rail-root" data-rail-tab={props.store.tab()}>
      <Tabs label="右栏" value={props.store.tab()} onChange={props.store.selectTab} items={items()} />
    </div>
  )
}
