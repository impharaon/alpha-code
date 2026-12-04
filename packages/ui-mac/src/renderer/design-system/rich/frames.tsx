// DiagramFrame(图示:缩放、复制源码、展开到预览)与 DocumentPreviewFrame(唯一预览页签的工具条外框)。
import { createSignal, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { IconButton } from "../primitives/button"
import { CopyButton } from "./code"

export const ZOOM_MIN = 0.5
export const ZOOM_MAX = 3
export const ZOOM_STEP = 0.25

export function clampZoom(value: number): number {
  return Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, Math.round(value / ZOOM_STEP) * ZOOM_STEP))
}

const zoomText = (zoom: number) => `${Math.round(zoom * 100)}%`

export function DiagramFrame(props: { title: string; source: string; children: JSX.Element; onExpand?: () => void; onCopyError?: (message: string) => void }) {
  const [zoom, setZoom] = createSignal(1)
  return (
    <figure class="ui-frame ui-diagram" aria-label={props.title}>
      <div class="ui-frame-bar">
        <span class="nm">
          <Icon name="workflow" size={14} />
          {props.title}
        </span>
        <span class="acts">
          <IconButton icon="zoom-out" label="缩小" size="sm" disabled={zoom() <= ZOOM_MIN} onClick={() => setZoom((z) => clampZoom(z - ZOOM_STEP))} />
          <button type="button" class="zoom" aria-label="恢复原始大小" onClick={() => setZoom(1)}>
            {zoomText(zoom())}
          </button>
          <IconButton icon="zoom-in" label="放大" size="sm" disabled={zoom() >= ZOOM_MAX} onClick={() => setZoom((z) => clampZoom(z + ZOOM_STEP))} />
          <CopyButton text={() => props.source} label="复制源码" onError={props.onCopyError} />
          <Show when={props.onExpand}>{(expand) => <IconButton icon="maximize" label="在预览中打开" size="sm" onClick={() => expand()()} />}</Show>
        </span>
      </div>
      <div class="ui-frame-body ui-diagram-body">
        <div class="ui-zoom" style={{ transform: `scale(${zoom()})` }}>
          {props.children}
        </div>
      </div>
    </figure>
  )
}

export type PreviewHistory = { canBack: boolean; canForward: boolean; onBack: () => void; onForward: () => void }

/**
 * 预览外框:前后历史、标题、缩放与页码(有就显示)、快速查看、另存副本、用外部应用打开、隔离标记。
 * 正文(原生视图占位、HTML、文档)由调用方放进 children。
 */
export function DocumentPreviewFrame(props: {
  title: string
  icon?: IconName
  history?: PreviewHistory
  zoom?: number
  onZoom?: (zoom: number) => void
  page?: { current: number; total: number }
  onQuickLook?: () => void
  onSaveCopy?: () => void
  onOpenExternal?: () => void
  /** 内容在隔离环境中渲染(无网络、无脚本权限)。 */
  isolated?: boolean
  status?: JSX.Element
  children: JSX.Element
}) {
  return (
    <section class="ui-frame ui-preview" aria-label={props.title}>
      <div class="ui-frame-bar">
        <Show when={props.history}>
          {(history) => (
            <>
              <IconButton icon="chevron-left" label="上一个预览" size="sm" disabled={!history().canBack} onClick={() => history().onBack()} />
              <IconButton icon="chevron-right" label="下一个预览" size="sm" disabled={!history().canForward} onClick={() => history().onForward()} />
            </>
          )}
        </Show>
        <span class="nm">
          <Icon name={props.icon ?? "file"} size={14} />
          <span class="ui-ellipsis">{props.title}</span>
        </span>
        <Show when={props.isolated}>
          <span class="ui-iso">
            <Icon name="shield" size={12} />
            隔离
          </span>
        </Show>
        {props.status}
        <span class="acts">
          <Show when={props.page}>
            {(page) => (
              <span class="zoom" aria-label={`第 ${page().current} 页,共 ${page().total} 页`}>
                {page().current} / {page().total}
              </span>
            )}
          </Show>
          <Show when={props.onZoom && props.zoom !== undefined}>
            <IconButton icon="zoom-out" label="缩小" size="sm" disabled={(props.zoom ?? 1) <= ZOOM_MIN} onClick={() => props.onZoom!(clampZoom((props.zoom ?? 1) - ZOOM_STEP))} />
            <button type="button" class="zoom" aria-label="恢复原始大小" onClick={() => props.onZoom!(1)}>
              {zoomText(props.zoom ?? 1)}
            </button>
            <IconButton icon="zoom-in" label="放大" size="sm" disabled={(props.zoom ?? 1) >= ZOOM_MAX} onClick={() => props.onZoom!(clampZoom((props.zoom ?? 1) + ZOOM_STEP))} />
          </Show>
          <Show when={props.onQuickLook}>{(open) => <IconButton icon="eye" label="快速查看" size="sm" onClick={() => open()()} />}</Show>
          <Show when={props.onSaveCopy}>{(save) => <IconButton icon="download" label="另存副本" size="sm" onClick={() => save()()} />}</Show>
          <Show when={props.onOpenExternal}>{(open) => <IconButton icon="external" label="用其他应用打开" size="sm" onClick={() => open()()} />}</Show>
        </span>
      </div>
      <div class="ui-frame-body ui-preview-body">{props.children}</div>
    </section>
  )
}
