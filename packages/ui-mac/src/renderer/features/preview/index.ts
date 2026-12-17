// features/preview 唯一公开入口:右栏「审查 | 文件 | 终端」+ 唯一动态预览(ADR-058 决定 1～3,DESIGN §4.2)。
export * from "./preview-history"
export { createPreviewStore, type PreviewStore, type RailTab } from "./preview-store"
export { SessionRightRail, type SessionRightRailProps } from "./session-right-rail"
export { PreviewPane, DeliveryCard, railKindOf } from "./preview-pane"
export { CARD_STATUS, createFilesViewState, createFilesViewStore, FilesPanel, sessionFilesViews, relativeOf, sortNodes, type ArtifactScope, type FilesFilter, type FilesPanelProps, type FilesView, type FilesViewState, type FilesViewStore, type LocalWritesSource } from "./files-panel"
export {
  artifactSource,
  artifactTarget,
  checkedOf,
  deliveriesEmpty,
  loadRun,
  openable,
  readLocalDeliveries,
  runDeliveries,
  type CloudListState,
  type DeliveryEntry,
  type RunGroup,
  type TurnDeliveries,
} from "./turn-deliveries"
export { createArtifactDelivery, deliveryBusy, phaseOfVerify, windowDeliveryApi, type ArtifactDelivery, type DeliveryApi, type DeliveryPhase, type DeliveryTarget } from "./artifact-delivery"
export { createMediaSeekBridge, mediaKindOf, type MediaKind, type MediaSeekBridge } from "./media"
export { readWorkspaceBytes, refusalText, sanitizeSvg, type BytesResult, type WorkspaceReadApi } from "./preview-io"
export { NativeSlot, boundsOf, type NativeBounds, type NativeClaimer } from "./native-slot"
export { requestPreview, pendingPreview, takePreview, type PreviewRequest } from "./file-request"
export { NativeDocument, type NativeDocumentIO, type NativeDocumentOpenResult } from "./native-document"
