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
  /** 审查页签正文;缺席 = 没有审查页签(首页右栏,DESIGN-v033-plugins-preview-office §4.11)。 */
  review?: () => JSX.Element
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
  // 页签对象只建一次,角标 / 运行点 / 预览标题用 getter 反应式读取:<For> 按对象身份复用页签正文,
  // 若每次角标或运行状态变化都重建对象,终端正文会被卸载重挂(终端面板一挂载就登记运行发布者,
  // 发布者变化又改运行点 —— 同步死循环)。
  const review = props.review
  const resident: TabItem<RailTab>[] = [
    ...(review
      ? [
          {
            value: "review" as const,
            label: "审查",
            icon: "git-compare" as const,
            get count() {
              return props.reviewCount?.() || undefined
            },
            content: () => review(),
          },
        ]
      : []),
    { value: "files", label: "文件", icon: "folder", content: () => <FilesPanel {...props.files} onOpen={props.store.open} /> },
    {
      value: "terminal",
      label: "终端",
      icon: "terminal",
      get active() {
        return props.terminalActive?.() === true
      },
      content: () => props.terminal(),
    },
  ]
  const preview: TabItem<RailTab> = {
    value: "preview",
    get label() {
      return previewTitle()
    },
    icon: "eye",
    content: () => <PreviewPane store={props.store} />,
    onClose: props.store.closePreview,
  }
  const items = createMemo((): TabItem<RailTab>[] => (props.store.previewOpen() ? [...resident, preview] : resident))
  return (
    <div class="pv-rail-root" data-rail-tab={props.store.tab()}>
      <Tabs label="右栏" value={props.store.tab()} onChange={props.store.selectTab} items={items()} fill />
    </div>
  )
}
