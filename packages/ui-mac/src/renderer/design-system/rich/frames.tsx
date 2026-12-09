// DiagramFrame(图示:缩放、复制源码、展开到预览)与 DocumentPreviewFrame(唯一预览页签里铺满的正文外框)。
import { createSignal, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { IconButton } from "../primitives/button"
import { CopyButton } from "./code"
import { clampZoom, ZOOM_MAX, ZOOM_MIN, ZOOM_STEP, zoomText } from "./zoom"

export function DiagramFrame(props: {
  title: string
  source: string
  children: JSX.Element
  onExpand?: () => void
  onCopyError?: (message: string) => void
  /** 标题前的图标;缺省是流程图。 */
  icon?: IconName
  /** 放在复制源码之前的额外动作(例如图表的「下载数据」)。 */
  actions?: JSX.Element
  /** 内容铺满外框宽度(图表);缺省按内容自身大小(流程图)。 */
  fill?: boolean
}) {
  const [zoom, setZoom] = createSignal(1)
  return (
    <figure class="ui-frame ui-diagram" aria-label={props.title}>
      <div class="ui-frame-bar">
        <span class="nm">
          <Icon name={props.icon ?? "workflow"} size={14} />
          {props.title}
        </span>
        <span class="acts">
          <IconButton icon="zoom-out" label="缩小" size="sm" disabled={zoom() <= ZOOM_MIN} onClick={() => setZoom((z) => clampZoom(z - ZOOM_STEP))} />
          <button type="button" class="zoom" aria-label="恢复原始大小" onClick={() => setZoom(1)}>
            {zoomText(zoom())}
          </button>
          <IconButton icon="zoom-in" label="放大" size="sm" disabled={zoom() >= ZOOM_MAX} onClick={() => setZoom((z) => clampZoom(z + ZOOM_STEP))} />
          {props.actions}
          <CopyButton text={() => props.source} label="复制源码" onError={props.onCopyError} />
          <Show when={props.onExpand}>{(expand) => <IconButton icon="maximize" label="在预览中打开" size="sm" onClick={() => expand()()} />}</Show>
        </span>
      </div>
      <div class="ui-frame-body ui-diagram-body">
        <div class={props.fill ? "ui-zoom fill" : "ui-zoom"} style={{ transform: `scale(${zoom()})` }}>
          {props.children}
        </div>
      </div>
    </figure>
  )
}

/**
 * 预览正文外框(#1994 design §4.7):页签栏已经有文件身份,这里不再画历史、标题、缩放与动作行 —— 那些在页签栏的「⋯」里。
 * 只有调用方给了 `status`(校验、下载、失败)或 `isolated` 时,正文顶部才有一条紧凑的状态条;正文铺满到底。
 * `title` 只给读屏(区域名)。
 */
export function DocumentPreviewFrame(props: {
  title: string
  /** 内容在隔离环境中渲染(无网络、无脚本权限)。 */
  isolated?: boolean
  status?: JSX.Element
  children: JSX.Element
}) {
  return (
    <section class="ui-frame ui-preview" aria-label={props.title}>
      <Show when={props.status || props.isolated}>
        <div class="ui-preview-status">
          <Show when={props.isolated}>
            <span class="ui-iso">
              <Icon name="shield" size={12} />
              隔离
            </span>
          </Show>
          {props.status}
        </div>
      </Show>
      <div class="ui-frame-body ui-preview-body">{props.children}</div>
    </section>
  )
}
