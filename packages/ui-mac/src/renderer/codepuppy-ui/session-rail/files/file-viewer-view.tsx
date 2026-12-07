/**
 * REQ-108(#244)—— 文件查看器的呈现层(已批帧:docs/design/2026-08-28-req108-rail-file-viewer)。
 *
 * 骨架 = 恒定头部(返回 · 文件名 · 模式 · 更多)+ 九态主体。文本族内容复用 workbench 的
 * 内容积木(content-views:同一份净化模型渲染);html/pdf 是 main 持有的 WebContentsView
 * 叠放 —— 主文档 DOM 里**没有**它的节点,本组件只画头部、状态行与容器边界,并把内容区
 * bounds 上报给 main(证据形态见设计 §4:判「显示了」走主进程状态/截图,不走 DOM 探针)。
 *
 * 叠放生命周期由一个 effect 独占:进入 html/pdf 态且面板可见 → open;cleanup(返回树、
 * 切文件、切面板、收起右栏、切会话、卸载)→ close(销毁,不是隐藏)。
 *
 * #1994 design §4.7:宿主传了 `registerActions`(右栏唯一预览)时不画头部 —— 文件身份在页签栏,
 * 在系统中打开 / 所在目录 / 另存副本、Markdown 的源码 / 预览与原生载体的缩放都登记成查看器动作,由页签栏「⋯」呈现。
 */

import { createEffect, createSignal, Match, onCleanup, onMount, Show, Switch } from "solid-js"
import { t } from "../../../i18n"
import { rovingKey, rovingTabIndex } from "../../roving-focus"
import { formatBytes } from "../../artifact-workbench/workbench-core"
import {
  JsonNodeView,
  LinesView,
  MdBlockView,
  OfficeTextContent,
} from "../../artifact-workbench/renderers/content-views"
import { XlsxWorkbookView } from "../../artifact-workbench/renderers/xlsx-view"
import type { OfficeRejectionCategory } from "../../artifact-workbench/renderers/office-structure"
import { parseCsvModel } from "../../artifact-workbench/renderers/csv-model"
import { parseJsonModel } from "../../artifact-workbench/renderers/json-model"
import { parseMarkdownModel } from "../../artifact-workbench/renderers/markdown-model"
import { extensionOf } from "../../artifact-workbench/renderers/registry"
import { HTML_PREVIEW_MAX_BLOCKED_ENTRIES } from "../../../../shared/html-preview"
import { officeSubtypeOfKind, type FileViewerRefusal } from "../../../../shared/file-viewer"
import { NativeDocument, type NativeDocumentIO } from "../../../features/preview/native-document"
import type { RegisterViewerActions } from "../../../features/preview/preview-store"
import type { FileViewerOverlayIO } from "./file-viewer-io"
import type { FileViewerState, ViewerFilePhase } from "./file-viewer-state"

function BackIcon() {
  return (
    <svg class="a-fv-icon" viewBox="0 0 24 24" aria-hidden="true">
      <path d="M15 18l-6-6 6-6" />
    </svg>
  )
}

function KebabIcon() {
  return (
    <svg class="a-fv-icon" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="12" cy="5" r="1.4" />
      <circle cx="12" cy="12" r="1.4" />
      <circle cx="12" cy="19" r="1.4" />
    </svg>
  )
}

/** 「更多」菜单:在系统中打开 / 打开所在目录 / 另存副本(与格式无关;不安全态整个头部动作隐藏)。 */
function KebabMenu(props: { state: FileViewerState }) {
  const [open, setOpen] = createSignal(false)
  const act = (fn: () => void) => {
    setOpen(false)
    fn()
  }
  return (
    <div class="a-fv-kebab-wrap">
      <button
        type="button"
        class="a-fv-iconbtn"
        aria-label={t("codepuppy.fileViewer.more")}
        aria-haspopup="menu"
        aria-expanded={open()}
        data-codepuppy-fv-kebab
        onClick={() => setOpen((value) => !value)}
      >
        <KebabIcon />
      </button>
      <Show when={open()}>
        <div class="a-fv-menu" role="menu" data-codepuppy-fv-menu>
          <button type="button" role="menuitem" onClick={() => act(() => props.state.openExternal())}>
            {t("codepuppy.fileViewer.openSystem")}
          </button>
          <button type="button" role="menuitem" onClick={() => act(() => props.state.reveal())}>
            {t("codepuppy.fileViewer.revealDir")}
          </button>
          <button type="button" role="menuitem" onClick={() => act(() => props.state.saveCopy())}>
            {t("codepuppy.fileViewer.saveCopy")}
          </button>
        </div>
      </Show>
    </div>
  )
}

/** 预览|源码 radiogroup:键盘契约走全 codepuppy-ui 唯一实现(rovingKey "radio" 表 + rovingTabIndex)。 */
function ModeSegment(props: { mode: "preview" | "source"; setMode: (mode: "preview" | "source") => void }) {
  const MODES = ["preview", "source"] as const
  const buttons = new Map<string, HTMLButtonElement>()
  const onKey = (event: KeyboardEvent) =>
    rovingKey(event, "radio", MODES, props.mode, (mode) => {
      props.setMode(mode)
      buttons.get(mode)?.focus()
    })
  return (
    <div class="a-fv-seg" role="radiogroup" aria-label={t("codepuppy.fileViewer.modeLabel")} data-codepuppy-fv-modes>
      <button
        type="button"
        role="radio"
        aria-checked={props.mode === "preview"}
        tabIndex={rovingTabIndex(props.mode === "preview")}
        ref={(el) => buttons.set("preview", el)}
        onKeyDown={onKey}
        onClick={() => props.setMode("preview")}
      >
        {t("codepuppy.fileViewer.modePreview")}
      </button>
      <button
        type="button"
        role="radio"
        aria-checked={props.mode === "source"}
        tabIndex={rovingTabIndex(props.mode === "source")}
        ref={(el) => buttons.set("source", el)}
        onKeyDown={onKey}
        onClick={() => props.setMode("source")}
      >
        {t("codepuppy.fileViewer.modeSource")}
      </button>
    </div>
  )
}

function CenterCard(props: {
  tone?: "warn" | "err"
  title: string
  detail: string
  fact?: string
  children?: import("solid-js").JSX.Element
}) {
  return (
    <div class="a-fv-center" data-codepuppy-fv-card>
      <div class="a-fv-card-title" data-tone={props.tone}>
        {props.title}
      </div>
      <p class="a-fv-card-detail">{props.detail}</p>
      <Show when={props.fact}>
        <div class="a-fv-card-fact">{props.fact}</div>
      </Show>
      <Show when={props.children}>
        <div class="a-fv-actions">{props.children}</div>
      </Show>
    </div>
  )
}

function TextContent(props: { state: FileViewerState; phase: Extract<ViewerFilePhase, { phase: "text" }> }) {
  const name = () => props.state.current()?.name ?? ""
  return (
    <div class="a-fv-content" data-codepuppy-fv-text>
      <Show when={props.phase.excerpt}>
        <div class="a-fv-notice" role="note">
          {t("codepuppy.fileViewer.excerptNotice", { total: formatBytes(props.phase.totalBytes) })}
        </div>
      </Show>
      <Switch>
        <Match when={props.phase.view === "markdown" && props.phase.mode === "preview"}>
          {(() => {
            const model = parseMarkdownModel(props.phase.text)
            return (
              <div class="a-wb-md" data-codepuppy-fv-markdown>
                <Show when={model.truncated}>
                  <div class="a-fv-notice" role="note">
                    {t("codepuppy.wb.mdTruncated", { count: model.blockCount })}
                  </div>
                </Show>
                <MdBlockView blocks={model.blocks} />
              </div>
            )
          })()}
        </Match>
        <Match when={props.phase.view === "markdown"}>
          <LinesView text={props.phase.text} lang="md" />
        </Match>
        <Match when={props.phase.view === "code"}>
          <LinesView text={props.phase.text} lang={extensionOf(name())} />
        </Match>
        <Match when={props.phase.view === "json"}>
          {(() => {
            const model = parseJsonModel(props.phase.text)
            if (!model.ok)
              return (
                <>
                  <div class="a-fv-notice" role="note">
                    {t("codepuppy.wb.jsonInvalid", { error: model.error })}
                  </div>
                  <LinesView text={props.phase.text} lang="json" />
                </>
              )
            return (
              <div class="a-wb-json">
                <JsonNodeView node={model.root} depth={0} />
              </div>
            )
          })()}
        </Match>
        <Match when={props.phase.view === "csv"}>
          {(() => {
            const forceTab = props.phase.effectiveMime === "text/tab-separated-values"
            const model = parseCsvModel(props.phase.text, { delimiter: forceTab ? "\t" : "auto" })
            return (
              <div class="a-wb-csv">
                <Show when={model.truncatedRows || props.phase.excerpt}>
                  <div class="a-fv-notice" role="note">
                    {t("codepuppy.wb.csvTruncated", { shown: model.rowCount })}
                  </div>
                </Show>
                <div class="a-wb-tablewrap" tabIndex={0}>
                  <table>
                    <thead>
                      <tr>{model.header.map((cell) => <th>{cell}</th>)}</tr>
                    </thead>
                    <tbody>{model.rows.map((row) => <tr>{row.map((cell) => <td>{cell}</td>)}</tr>)}</tbody>
                  </table>
                </div>
              </div>
            )
          })()}
        </Match>
        <Match when={true}>
          <LinesView text={props.phase.text} lang={null} />
        </Match>
      </Switch>
    </div>
  )
}

function ImageContent(props: { state: FileViewerState; phase: Extract<ViewerFilePhase, { phase: "image" }> }) {
  let url: string | null = null
  const revoke = () => {
    if (url) URL.revokeObjectURL(url)
    url = null
  }
  onCleanup(revoke)
  const [decodeError, setDecodeError] = createSignal(false)
  createEffect(() => {
    props.phase
    setDecodeError(false)
  })
  const src = () => {
    revoke()
    if ("url" in props.phase) return props.phase.url
    const blob = new Blob([props.phase.bytes as Uint8Array<ArrayBuffer>], { type: props.phase.mime })
    url = URL.createObjectURL(blob)
    return url
  }
  return (
    <Show
      when={!decodeError()}
      fallback={
        <CenterCard tone="err" title={t("codepuppy.wb.imgDecodeFailed")} detail={t("codepuppy.fileViewer.unsupportedDetail")}>
          <Show when={!props.state.current()?.media}>
            <button type="button" class="a-fv-btn" onClick={() => props.state.openExternal()}>
              {t("codepuppy.fileViewer.openSystem")}
            </button>
          </Show>
        </CenterCard>
      }
    >
      <figure class="a-fv-image" data-codepuppy-fv-image>
        <img src={src()} alt={props.state.current()?.name ?? ""} onError={() => setDecodeError(true)} />
        <figcaption>
          {props.state.current()?.name}
          <Show when={"totalBytes" in props.phase}>
            {" · "}{formatBytes("totalBytes" in props.phase ? props.phase.totalBytes : 0)}
          </Show>
        </figcaption>
      </figure>
    </Show>
  )
}

const OFFICE_REJECTION_KEYS = {
  "invalid-document": "codepuppy.wb.office.rejection.invalid",
  encrypted: "codepuppy.wb.office.rejection.encrypted",
  "safety-limit": "codepuppy.wb.office.rejection.limit",
  "unsafe-path": "codepuppy.wb.office.rejection.path",
  "incomplete-structure": "codepuppy.wb.office.rejection.incomplete",
  "type-mismatch": "codepuppy.wb.office.rejection.type",
} as const satisfies Record<OfficeRejectionCategory, Parameters<typeof t>[0]>

/**
 * Office(#1227):结构闸过了就画内容(docx/pptx 文本、xlsx 工作表),没过就诚实说为什么。
 * 内容装配在 file-viewer-state 完成 —— 本组件只挑分支,不碰字节、不做第二次判定。
 */
function OfficeContent(props: {
  state: FileViewerState
  phase: Extract<ViewerFilePhase, { phase: "office" }>
}) {
  const rejected = () => (props.phase.structure.status === "rejected" ? props.phase.structure : undefined)
  const mismatched = () =>
    props.phase.subtype !== null && props.phase.subtype !== props.phase.claimedSubtype
      ? props.phase.subtype
      : undefined
  return (
    <div class="a-fv-content a-wb-office" data-codepuppy-fv-office={props.phase.subtype ?? props.phase.claimedSubtype}>
      <Show when={props.phase.layoutFailure}>
        {(reason) => (
          <div class="a-fv-notice" data-kind="warn" role="status" data-codepuppy-fv-office-degraded>
            {t("codepuppy.fileViewer.officeLayoutFailed")}
            <code>{reason()}</code>
          </div>
        )}
      </Show>
      <Show when={rejected()} keyed>
        {(rejection) => (
          <CenterCard
            tone="err"
            title={t("codepuppy.wb.office.rejectedTitle")}
            detail={t("codepuppy.wb.office.rejectedDetail", { reason: t(OFFICE_REJECTION_KEYS[rejection.category]) })}
            fact={`${props.state.current()?.name} · ${rejection.code}`}
          >
            <button type="button" class="a-fv-btn" onClick={() => props.state.openExternal()}>
              {t("codepuppy.fileViewer.openSystem")}
            </button>
            <button type="button" class="a-fv-btn" onClick={() => props.state.reveal()}>
              {t("codepuppy.fileViewer.revealDir")}
            </button>
          </CenterCard>
        )}
      </Show>
      <Show when={mismatched()}>
        {(subtype) => (
          <div class="a-fv-notice" data-kind="warn" role="note" data-codepuppy-fv-office-mismatch>
            {t("codepuppy.fileViewer.officeMismatch", { claimed: props.phase.claimedSubtype, detected: subtype() })}
          </div>
        )}
      </Show>
      <Show when={props.phase.content} keyed>
        {(content) => (
          <Switch>
            <Match when={content.status === "text" ? content.model : undefined} keyed>
              {(model) => <OfficeTextContent model={model} />}
            </Match>
            <Match when={content.status === "sheets" ? content.workbook : undefined} keyed>
              {(workbook) => (
                <>
                  <p class="a-wb-office-fidelity" data-office-fidelity>{t("codepuppy.wb.office.fidelityNote")}</p>
                  <XlsxWorkbookView workbook={workbook} />
                </>
              )}
            </Match>
            <Match when={content.status === "failed" ? content.code : undefined} keyed>
              {(code) => (
                <CenterCard
                  tone="warn"
                  title={t("codepuppy.wb.office.extractFailed")}
                  detail={t("codepuppy.fileViewer.officeExtractFailedDetail")}
                  fact={code}
                >
                  <button type="button" class="a-fv-btn" onClick={() => props.state.openExternal()}>
                    {t("codepuppy.fileViewer.openSystem")}
                  </button>
                </CenterCard>
              )}
            </Match>
          </Switch>
        )}
      </Show>
    </div>
  )
}

/**
 * 叠放内容区:打开、状态推送、认领与关闭由 NativeDocument 独占(#1936:不轮询;装载就绪才认领位置)。
 * DOM 里只有这个占位容器 —— 真内容画在 main 的 WebContentsView 上。
 */
function OverlayRegion(props: {
  state: FileViewerState
  overlayIO: FileViewerOverlayIO
  phase: Extract<ViewerFilePhase, { phase: "overlay" }>
  active: () => boolean
  /** 仅 office 载体使用:宿主页报渲染失败时的回调。 */
  onLayoutFailed?: (reason: string) => void
  registerActions?: RegisterViewerActions
}) {
  const [blocked, setBlocked] = createSignal<number>(0)
  const ioFor = (path: string): NativeDocumentIO => ({
    open: (bounds) => props.overlayIO.open(path, props.phase.overlay, bounds),
    close: (previewId) => props.overlayIO.close(previewId),
    status: (previewId) => props.overlayIO.status(previewId),
    onStatusChanged: (cb) => props.overlayIO.onStatusChanged(cb),
    onClosed: (cb) => props.overlayIO.onClosed(cb),
    setZoom: (previewId, zoom) => props.overlayIO.setZoom(previewId, zoom),
    // 叠放层活在原生层级上,DOM 的 z-index/inert 对它无效:强模态、切模块时的让位由窗口级放置源统一并入。
    claim: (_host, previewId, bounds) => props.overlayIO.claim(previewId, bounds),
    highFidelity: {
      plan: () => props.overlayIO.plan(path),
      open: (bounds) => props.overlayIO.openHighFidelity(path, bounds),
    },
  })

  const blockedLabel = () =>
    blocked() >= HTML_PREVIEW_MAX_BLOCKED_ENTRIES
      ? t("codepuppy.fileViewer.isolationBlockedAtLeast", { count: blocked() })
      : t("codepuppy.fileViewer.isolationBlocked", { count: blocked() })

  return (
    <div class="a-fv-overlay" data-codepuppy-fv-overlay={props.phase.overlay}>
      <Show when={props.phase.overlay === "html"}>
        <div class="a-fv-isobar" role="status">
          <span class="a-fv-isodot" aria-hidden="true" />
          {t("codepuppy.fileViewer.isolationHtml")}
          <Show when={blocked() > 0}> · {blockedLabel()}</Show>
        </div>
      </Show>
      <div class="a-fv-isoregion" data-codepuppy-fv-overlay-region aria-label={t("codepuppy.fileViewer.overlayRegion")}>
        <Show when={props.active() ? props.state.current()?.path : undefined} keyed>
          {(path) => (
            <NativeDocument
              io={ioFor(path)}
              kind={props.phase.overlay}
              label={t("codepuppy.fileViewer.overlayRegion")}
              // 载体守卫拒绝 → 与读取路径同一套四态映射(main 已 fail-closed)。
              onRefused={(result) => props.state.applyRefusal(result.code as FileViewerRefusal)}
              onCrashed={() => props.state.applyRefusal("read-failed")}
              // #1229:版式宿主页报「失败」就换回文字提取那块画布 —— 不让用户对着空白等下去。
              onOfficeFailed={(detail) => props.onLayoutFailed?.(detail)}
              onBlocked={setBlocked}
              // 工作区文件没有快速查看通道;缺项时给「用其他应用打开」。
              openWith={officeSubtypeOfKind(props.phase.overlay) ? () => props.state.openExternal() : undefined}
              registerActions={props.registerActions}
            />
          )}
        </Show>
      </div>
    </div>
  )
}

export function FileViewerView(props: {
  state: FileViewerState
  overlayIO: FileViewerOverlayIO
  /** 面板可见性(切面板即 false;收起右栏/切会话直接卸载)。 */
  active: () => boolean
  onExit: () => void
  /** 右栏唯一预览:不画头部,动作登记给页签栏「⋯」;缺席 = 恒定头部(返回 · 文件名 · 模式 · 更多)。 */
  registerActions?: RegisterViewerActions
}) {
  let backButton: HTMLButtonElement | undefined
  onMount(() => backButton?.focus())

  const phase = () => props.state.filePhase()
  const entry = () => props.state.current()
  const textPhase = () => {
    const current = phase()
    return current?.phase === "text" ? current : undefined
  }

  // 与头部同一组条件:不安全态与音视频不给文件动作;有两种模式的文本才有源码 / 预览。
  createEffect(() => {
    const register = props.registerActions
    if (!register) return
    const fileActions = phase()?.phase !== "unsafe" && !entry()?.media
    const modes = textPhase()?.hasModes === true
    if (!fileActions && !modes) return
    onCleanup(
      register({
        ...(fileActions ? { openExternal: () => props.state.openExternal(), reveal: () => props.state.reveal(), saveCopy: () => props.state.saveCopy() } : {}),
        ...(modes ? { markdownMode: { current: () => textPhase()?.mode ?? "preview", set: (mode: "preview" | "source") => props.state.setMode(mode) } } : {}),
      }),
    )
  })

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Escape") return
    event.preventDefault()
    props.onExit()
  }

  return (
    <div class="a-fv-root" data-codepuppy-file-viewer={entry()?.path} onKeyDown={onKeyDown}>
      <Show when={!props.registerActions}>
      <header class="a-fv-head">
        <button
          type="button"
          class="a-fv-iconbtn"
          data-codepuppy-fv-back
          aria-label={t("codepuppy.fileViewer.back")}
          ref={backButton}
          onClick={() => props.onExit()}
        >
          <BackIcon />
        </button>
        <div class="a-fv-title">
          <span class="a-fv-name">{entry()?.name}</span>
          <Show when={entry()?.dir}>
            <span class="a-fv-dir">{entry()?.dir}</span>
          </Show>
        </div>
        <Show when={phase()?.phase === "text" && (phase() as Extract<ViewerFilePhase, { phase: "text" }>).hasModes}>
          <ModeSegment
            mode={(phase() as Extract<ViewerFilePhase, { phase: "text" }>).mode}
            setMode={(mode) => props.state.setMode(mode)}
          />
        </Show>
        <Show when={phase()?.phase !== "unsafe" && !entry()?.media}>
          <KebabMenu state={props.state} />
        </Show>
      </header>
      </Show>
      <div class="a-fv-body" aria-live="polite">
        <Switch>
          <Match when={phase()?.phase === "loading"}>
            <div class="a-fv-center" data-codepuppy-fv-loading role="status">
              <div class="a-fv-prog" aria-hidden="true">
                <i />
              </div>
              <div class="a-fv-progcap">
                {t("codepuppy.fileViewer.loadingBytes", {
                  read: formatBytes((phase() as Extract<ViewerFilePhase, { phase: "loading" }>).bytesRead),
                })}
              </div>
              <p class="a-fv-card-detail">{t("codepuppy.fileViewer.loading")}</p>
              <div class="a-fv-actions">
                <button type="button" class="a-fv-btn" data-codepuppy-fv-cancel onClick={() => props.onExit()}>
                  {t("codepuppy.fileViewer.cancel")}
                </button>
              </div>
            </div>
          </Match>
          <Match when={phase()?.phase === "text"}>
            <TextContent state={props.state} phase={phase() as Extract<ViewerFilePhase, { phase: "text" }>} />
          </Match>
          <Match when={phase()?.phase === "image"}>
            <ImageContent state={props.state} phase={phase() as Extract<ViewerFilePhase, { phase: "image" }>} />
          </Match>
          <Match when={phase()?.phase === "office"}>
            {(() => {
              const office = () => phase() as Extract<ViewerFilePhase, { phase: "office" }>
              const overlayKind = () => {
                const subtype = office().subtype
                return subtype ? (`office-${subtype}` as const) : null
              }
              return (
                <Show
                  when={office().carrier === "layout" ? overlayKind() : undefined}
                  keyed
                  fallback={<OfficeContent state={props.state} phase={office()} />}
                >
                  {(kind) => (
                    <OverlayRegion
                      state={props.state}
                      overlayIO={props.overlayIO}
                      phase={{ phase: "overlay", overlay: kind }}
                      active={props.active}
                      onLayoutFailed={(reason) => props.state.demoteOfficeToText(reason)}
                      registerActions={props.registerActions}
                    />
                  )}
                </Show>
              )
            })()}
          </Match>
          <Match when={phase()?.phase === "overlay"}>
            <OverlayRegion
              state={props.state}
              overlayIO={props.overlayIO}
              phase={phase() as Extract<ViewerFilePhase, { phase: "overlay" }>}
              active={props.active}
              registerActions={props.registerActions}
            />
          </Match>
          <Match when={phase()?.phase === "oversize"}>
            <CenterCard
              tone="warn"
              title={t("codepuppy.fileViewer.oversizeTitle")}
              detail={t("codepuppy.fileViewer.oversizeDetail")}
              fact={`${entry()?.name} · ${formatBytes((phase() as Extract<ViewerFilePhase, { phase: "oversize" }>).totalBytes)}`}
            >
              <Show when={(phase() as Extract<ViewerFilePhase, { phase: "oversize" }>).excerptAvailable}>
                <button type="button" class="a-fv-btn" data-variant="primary" data-codepuppy-fv-excerpt onClick={() => props.state.loadExcerpt()}>
                  {t("codepuppy.fileViewer.oversizeExcerpt")}
                </button>
              </Show>
              <button type="button" class="a-fv-btn" onClick={() => props.state.openExternal()}>
                {t("codepuppy.fileViewer.openSystem")}
              </button>
            </CenterCard>
          </Match>
          <Match when={phase()?.phase === "unsafe"}>
            {/* 零动作:不读取,也不给任何转交通道(AC4/AC6;帧 §不安全)。 */}
            <CenterCard
              tone="err"
              title={t("codepuppy.fileViewer.unsafeTitle")}
              detail={t("codepuppy.fileViewer.unsafeDetail")}
              fact={entry()?.path}
            />
          </Match>
          <Match when={phase()?.phase === "fail"}>
            <CenterCard
              tone="err"
              title={t("codepuppy.fileViewer.failTitle")}
              detail={t("codepuppy.fileViewer.failDetail")}
              fact={(phase() as Extract<ViewerFilePhase, { phase: "fail" }>).code}
            >
              <button type="button" class="a-fv-btn" data-variant="primary" data-codepuppy-fv-retry onClick={() => props.state.retry()}>
                {t("codepuppy.fileViewer.retry")}
              </button>
              <button type="button" class="a-fv-btn" onClick={() => props.state.openExternal()}>
                {t("codepuppy.fileViewer.openSystem")}
              </button>
            </CenterCard>
          </Match>
          <Match when={phase()?.phase === "unsupported"}>
            <CenterCard
              title={t("codepuppy.fileViewer.unsupportedTitle")}
              detail={
                (phase() as Extract<ViewerFilePhase, { phase: "unsupported" }>).binary
                  ? t("codepuppy.fileViewer.unsupportedBinary")
                  : t("codepuppy.fileViewer.unsupportedDetail")
              }
              fact={`${entry()?.name}${(phase() as Extract<ViewerFilePhase, { phase: "unsupported" }>).totalBytes !== null ? ` · ${formatBytes((phase() as Extract<ViewerFilePhase, { phase: "unsupported" }>).totalBytes!)}` : ""}`}
            >
              <button type="button" class="a-fv-btn" onClick={() => props.state.openExternal()}>
                {t("codepuppy.fileViewer.openSystem")}
              </button>
              <button type="button" class="a-fv-btn" onClick={() => props.state.reveal()}>
                {t("codepuppy.fileViewer.revealDir")}
              </button>
            </CenterCard>
          </Match>
        </Switch>
      </div>
    </div>
  )
}
