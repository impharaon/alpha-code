// 预览与图示的缩放档位:50%～300%,步长 25%。

export const ZOOM_MIN = 0.5
export const ZOOM_MAX = 3
export const ZOOM_STEP = 0.25

export function clampZoom(value: number): number {
  return Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, Math.round(value / ZOOM_STEP) * ZOOM_STEP))
}

export const zoomText = (zoom: number) => `${Math.round(zoom * 100)}%`
