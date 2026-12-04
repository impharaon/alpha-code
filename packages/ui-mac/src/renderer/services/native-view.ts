// ADR-056 决定 5 / ADR-058 决定 3:原生视图放置的 IPC 服务。只转发,不持状态。
import type { NativePlacement, NativePlacementResult } from "../../shared/native-view"

export function placeNativeView(placement: NativePlacement): Promise<NativePlacementResult> {
  return window.api.nativeView.place(placement)
}
