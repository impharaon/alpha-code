// ADR-058 决定 3 / design §4.3:主窗口内两类原生视图(右栏预览、MCP 应用视图)的放置契约。
// renderer 只报「哪个模式、要显示谁、有没有强模态、占位矩形(CSS 像素)」;显不显示、乘多少缩放
// 由 main 的协调器一处决定。独立外开的 HTML 预览窗口不在此列。

export type NativeHost = "railPreview" | "mcpView"
export type DesktopMode = "chat" | "extensions" | "automations" | "settings"
export type NativeCssBounds = { x: number; y: number; width: number; height: number }
export type NativePlacement = {
  mode: DesktopMode
  host: NativeHost | null
  targetId: string | null
  modalOccluded: boolean
  cssBounds: NativeCssBounds
}
export type NativePlacementResult = { ok: true } | { ok: false; code: "invalid-placement" | "host-unavailable" }

const HOSTS: readonly NativeHost[] = ["railPreview", "mcpView"]
const MODES: readonly DesktopMode[] = ["chat", "extensions", "automations", "settings"]

const finite = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value)

/** IPC 进来的放置是不可信输入:字段齐全、矩形为有限数且宽高非负才算数,否则 undefined。 */
export function parseNativePlacement(value: unknown): NativePlacement | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined
  const raw = value as Record<string, unknown>
  if (!MODES.includes(raw.mode as DesktopMode)) return undefined
  if (raw.host !== null && !HOSTS.includes(raw.host as NativeHost)) return undefined
  if (raw.targetId !== null && (typeof raw.targetId !== "string" || raw.targetId.length === 0)) return undefined
  if (typeof raw.modalOccluded !== "boolean") return undefined
  const b = raw.cssBounds as Record<string, unknown> | null
  if (!b || typeof b !== "object") return undefined
  if (!finite(b.x) || !finite(b.y) || !finite(b.width) || !finite(b.height) || b.width < 0 || b.height < 0) return undefined
  return {
    mode: raw.mode as DesktopMode,
    host: raw.host as NativeHost | null,
    targetId: raw.targetId as string | null,
    modalOccluded: raw.modalOccluded,
    cssBounds: { x: b.x, y: b.y, width: b.width, height: b.height },
  }
}
