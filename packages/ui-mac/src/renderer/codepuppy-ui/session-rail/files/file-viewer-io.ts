/**
 * REQ-108(#244)—— 查看器的生产 IO(唯一与 window.api 对话的文件;files 面板的路径纪律
 * 不变:这里只递 workspace **相对**路径 + opaque id,绝对路径由 main 解析并圈禁)。
 */

import type {
  RailPreviewBounds,
  RailPreviewClosedEvent,
  RailPreviewKind,
  RailPreviewOpenResult,
  RailPreviewStatus,
  RailPreviewStatusChangedEvent,
  RailPreviewZoom,
} from "../../../../shared/file-viewer"
import type { HighFidelityOpenResult, PptxPreviewPlan } from "../../../../shared/office-preview"
import type { FileViewerIO } from "./file-viewer-state"
import { claimNativeView, type NativeViewClaim } from "../../../stores/native-view"

export interface FileViewerOverlayIO {
  open: (path: string, kind: RailPreviewKind, bounds: RailPreviewBounds) => Promise<RailPreviewOpenResult>
  /**
   * 认领窗口唯一的原生视图位置(design §4.3)。强模态、切到扩展/自动化/设置时由放置源统一让位
   * (隐藏而非销毁 —— 回来原样恢复,用户不必重开文件);显隐与坐标只由 main 的协调器决定。
   */
  claim: (previewId: string, bounds: RailPreviewBounds) => NativeViewClaim
  close: (previewId: string) => void
  status: (previewId: string) => Promise<RailPreviewStatus>
  onClosed: (cb: (event: RailPreviewClosedEvent) => void) => () => void
  /** #1936:main 推送状态变化,收到再读一次 status(取代轮询)。 */
  onStatusChanged: (cb: (event: RailPreviewStatusChangedEvent) => void) => () => void
  /** #1964 design §4.12:PPTX 的零成本计划与转换暂存(工作区文件身份)。 */
  plan: (path: string) => Promise<PptxPreviewPlan>
  openHighFidelity: (path: string, bounds: RailPreviewBounds) => Promise<HighFidelityOpenResult>
  /** #1926:缩放已装载的视图。 */
  setZoom: (previewId: string, zoom: RailPreviewZoom) => Promise<{ ok: boolean }>
}

export function createFileViewerIO(directory: string): FileViewerIO {
  return {
    openRead: (path) => window.api.workspaceFile.openRead(directory, path),
    readChunk: (readId, offset, length) => window.api.workspaceFile.readChunk(readId, offset, length),
    closeRead: (readId) => void window.api.workspaceFile.closeRead(readId),
    openExternal: (path, kind) => void window.api.workspaceFile.openExternal(directory, path, kind),
    reveal: (path) => void window.api.workspaceFile.reveal(directory, path),
    saveCopy: (path) => void window.api.workspaceFile.saveCopy(directory, path),
  }
}

export function createFileViewerOverlayIO(directory: string): FileViewerOverlayIO {
  return {
    open: (path, kind, bounds) => window.api.railPreview.open(directory, path, kind, bounds),
    claim: (previewId, bounds) => claimNativeView("railPreview", previewId, bounds),
    close: (previewId) => void window.api.railPreview.close(previewId),
    status: (previewId) => window.api.railPreview.status(previewId),
    onClosed: (cb) => window.api.railPreview.onClosed(cb),
    onStatusChanged: (cb) => window.api.railPreview.onStatusChanged(cb),
    plan: (path) => window.api.railPreview.plan({ kind: "workspace", directory, relPath: path }),
    openHighFidelity: (path, bounds) =>
      window.api.railPreview.openHighFidelity({ kind: "workspace", directory, relPath: path }, bounds),
    setZoom: (previewId, zoom) => window.api.railPreview.setZoom(previewId, zoom),
  }
}
