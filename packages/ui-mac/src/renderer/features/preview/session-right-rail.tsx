// 会话右栏(ADR-058 决定 1,AC-05):三个常驻页签「审查 | 文件 | 终端」+ 至多一个动态「预览」页签。
// 没有单独的「产物」页签:产物在文件页签的「本次产出」里。审查与终端的正文由外壳传入(各自已有权威);
// 文件与预览在这里。
import { createMemo, onCleanup, Show, type JSX } from "solid-js"
import { DropdownMenu, Icon, isMacPlatform, SegmentedControl, Tabs, type BrandName, type IconName, type MenuEntry, type TabItem } from "../../design-system"
import { viewerPlanFor } from "../../codepuppy-ui/session-rail/files/file-viewer-core"
import { t } from "../../i18n"
import { enterModal } from "../../codepuppy-ui/modal-presence"
import { FilesPanel, type FilesPanelProps } from "./files-panel"
import { stepZoom } from "./native-document"
import { PreviewPane } from "./preview-pane"
import { mediaKindOf } from "./media"
import { currentSource, sourceTitle, type PreviewSource } from "./preview-history"
import type { PreviewStore, RailTab } from "./preview-store"
import "./preview.css"

/**
 * 预览页签栏的「⋯」(#1994 design §4.7):前后切换 · 缩放 · 文件动作 · 按格式的专属项。
 * 只列当前查看器登记了的动作;没有的不出现,不伪造。没有快捷键(不占 ⌘[ / ⌘])。
 * Markdown 的「预览 | 源码」不在这里:它是页签栏「⋯」左边的分段控件(0.3.7 #file-preview-md)。
 */
export function previewMenuEntries(store: PreviewStore): MenuEntry[] {
  const actions = store.viewerActions()
  const entries: MenuEntry[] = [
    { label: t("codepuppy.preview.menu.back"), icon: "arrow-left", disabledReason: store.canBack() ? undefined : { message: t("codepuppy.preview.menu.noBack") }, onSelect: store.back },
    { label: t("codepuppy.preview.menu.forward"), icon: "arrow-right", disabledReason: store.canForward() ? undefined : { message: t("codepuppy.preview.menu.noForward") }, onSelect: store.forward },
  ]
  const zoom = actions.zoom
  if (zoom) {
    const current = zoom.current()
    const larger = stepZoom(current, 1)
    const smaller = stepZoom(current, -1)
    entries.push(
      { kind: "separator" },
      { label: t("codepuppy.preview.zoom.fitWidth"), icon: "maximize", onSelect: () => zoom.set({ kind: "fit-width" }) },
      { label: t("codepuppy.preview.zoom.actualSize"), icon: "scan", onSelect: () => zoom.set({ kind: "percent", value: 100 }) },
      {
        label: t("codepuppy.preview.zoom.out"),
        icon: "zoom-out",
        disabledReason: smaller === undefined ? { message: t("codepuppy.preview.zoom.atMin") } : undefined,
        onSelect: () => smaller !== undefined && zoom.set({ kind: "percent", value: smaller }),
      },
      {
        label: t("codepuppy.preview.zoom.in"),
        icon: "zoom-in",
        disabledReason: larger === undefined ? { message: t("codepuppy.preview.zoom.atMax") } : undefined,
        onSelect: () => larger !== undefined && zoom.set({ kind: "percent", value: larger }),
      },
    )
  }
  const file: MenuEntry[] = []
  if (actions.copyImage) file.push({ label: "复制图片", icon: "copy", onSelect: actions.copyImage })
  if (actions.quickLook) file.push({ label: t("codepuppy.preview.document.quickLook"), icon: "eye", onSelect: actions.quickLook })
  if (actions.saveCopy) file.push({ label: t("codepuppy.preview.menu.saveTo"), icon: "download", onSelect: actions.saveCopy })
  if (actions.reveal) {
    const mac = typeof navigator !== "undefined" && isMacPlatform(navigator.platform)
    file.push({ label: mac ? t("codepuppy.preview.menu.revealFinder") : t("codepuppy.fileViewer.revealDir"), icon: "folder-open", onSelect: actions.reveal })
  }
  if (actions.openExternal) file.push({ label: t("codepuppy.preview.menu.openDefault"), icon: "external", onSelect: actions.openExternal })
  if (actions.openWindow) file.push({ label: t("codepuppy.preview.menu.openWindow"), icon: "maximize", onSelect: actions.openWindow })
  if (file.length > 0) entries.push({ kind: "separator" }, ...file)
  return entries
}

const OFFICE_BRAND: Record<string, BrandName> = { docx: "word", xlsx: "excel", pptx: "ppt" }
const TEXT_ICON: Record<string, IconName> = { markdown: "file-text", text: "file-text", code: "file-code", json: "file-code", csv: "file-sheet" }

/** 预览页签的文件类型标记(冻结稿 #shell-scroll-and-clean-preview):Office / PDF 用品牌标,其余用同一张格式判定表的线性图标。 */
export function previewMarkOf(source: PreviewSource): { brand?: BrandName; icon?: IconName } {
  if (source.kind === "McpAppDescriptor") return { icon: "plug" }
  if (source.kind === "RichBlockSnapshot") return { icon: "chart" }
  const name = sourceTitle(source)
  const media = mediaKindOf(name)
  if (media) return { icon: media.kind === "video" ? "video" : "volume" }
  const plan = viewerPlanFor(name)
  if (plan.kind === "office") return { brand: OFFICE_BRAND[plan.claimedSubtype] }
  if (plan.kind === "overlay") return plan.overlay === "pdf" ? { brand: "pdf" } : { icon: "globe" }
  if (plan.kind === "image") return { icon: "image" }
  if (plan.kind === "text") return { icon: TEXT_ICON[plan.view] ?? "file-text" }
  return { icon: "file" }
}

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
  const previewMark = createMemo(() => {
    const source = currentSource(props.store.history())
    return source ? previewMarkOf(source) : { icon: "file" as const }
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
    get icon() {
      return previewMark().icon
    },
    get brand() {
      return previewMark().brand
    },
    content: () => <PreviewPane store={props.store} />,
    onClose: props.store.closePreview,
  }
  const items = createMemo((): TabItem<RailTab>[] => (props.store.previewOpen() ? [...resident, preview] : resident))
  return (
    <div class="pv-rail-root" data-rail-tab={props.store.tab()}>
      <Tabs
        label="右栏"
        value={props.store.tab()}
        onChange={props.store.selectTab}
        items={items()}
        fill
        trailing={
          props.store.tab() === "preview" && props.store.previewOpen() ? (
            <>
              <MarkdownModeControl store={props.store} />
              <PreviewFileMenu store={props.store} />
            </>
          ) : undefined
        }
      />
    </div>
  )
}

/** Markdown 的「预览 | 源码」(0.3.7 #file-preview-md):放在页签栏右侧、「⋯」旁边,正文上方不多一行;只有查看器登记了两种模式时出现。 */
function MarkdownModeControl(props: { store: PreviewStore }) {
  const markdown = () => props.store.viewerActions().markdownMode
  return (
    <Show when={markdown()}>
      {(mode) => (
        <SegmentedControl
          size="sm"
          label={t("codepuppy.fileViewer.modeLabel")}
          value={mode().current()}
          onChange={(value) => mode().set(value)}
          items={[
            { value: "preview", label: t("codepuppy.fileViewer.modePreview") },
            { value: "source", label: t("codepuppy.fileViewer.modeSource") },
          ]}
        />
      )}
    </Show>
  )
}

/**
 * 「⋯」菜单向下展开,正好落在预览正文上;PDF / HTML / Office 的正文是窗口原生视图,DOM 的层级盖不住它。菜单开着时按强模态
 * 上报(`enterModal`),原生视图协调器把它让开;关上或这个菜单被卸掉(例如开着时切走页签)就撤回。
 */
function PreviewFileMenu(props: { store: PreviewStore }) {
  let leave: (() => void) | undefined
  const openChange = (open: boolean) => {
    leave?.()
    leave = open ? enterModal() : undefined
  }
  onCleanup(() => leave?.())
  return <DropdownMenu label={t("codepuppy.preview.menu.label")} trigger={<Icon name="more" size={16} />} entries={previewMenuEntries(props.store)} onOpenChange={openChange} />
}
