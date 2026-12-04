// DESIGN-desktop-ux-standardization §4.6(U-06)冻结的五个前后端领域接口的数据形状。main 持有数据与凭据,
// preload 转口,renderer 只经 `renderer/services/` 消费。类型只在这里定义一次(engineering-standards:契约不复制)。
// `Status` 的唯一定义在设计系统横切契约(§4.1),这里只做类型导入,运行时零依赖。
import type { Status } from "../renderer/design-system/contracts"

export type { Status }

// ── activity ──────────────────────────────────────────────────────────────
export type ActivityKind = "cloud-run" | "artifact-download" | "runtime-download" | "mcp-task"
export type ActivityItem = {
  id: string
  kind: ActivityKind
  title: string
  status: Status
  progress?: { done: number; total?: number; unit: "bytes" | "steps" }
  origin?: { directory: string; sessionID?: string }
  cancellable: boolean
  startedAt: number
  updatedAt: number
  error?: string
}
export type ActivitySnapshot = { revision: number; items: ActivityItem[] }
export type ActivityDelta = { revision: number; upserts: ActivityItem[]; removed: string[] }
export type ActivityCancelResult = { ok: true } | { ok: false; code: "not-found" | "not-cancellable" | "failed"; message?: string }

// ── account ───────────────────────────────────────────────────────────────
export type DailyUsageDay = { date: string; tokens: number; spendFen: number }

// ── memory ────────────────────────────────────────────────────────────────
export type MemoryScope = { kind: "project"; projectKey: string } | { kind: "user-private" } | { kind: "unassigned" }
export type MemoryItem = {
  id: string
  title: string
  scope: MemoryScope
  revision: string
  relPath: string
  updatedAt: number
  state: "active" | "candidate"
}
export type MemoryError = { ok: false; code: "not-found" | "conflict" | "invalid" | "io"; message: string }
export type MemoryReadResult = { ok: true; item: MemoryItem; body: string } | MemoryError
export type MemoryUpsertInput = { id?: string; title: string; body: string; scope: MemoryScope; baseRevision?: string }
export type MemoryItemResult = { ok: true; item: MemoryItem } | MemoryError
export type MemoryDeleteResult = { ok: true; deleted: string[] } | MemoryError

// ── sessionInspector ──────────────────────────────────────────────────────
export type ContextSource = { kind: "instruction" | "skill" | "mcp" | "memory"; id: string; label: string; bytes: number }
export type SessionRef = { directory: string; sessionID: string }
export type ContextBreakdownResult =
  | { ok: true; sources: ContextSource[]; usedTokens: number; windowTokens: number | null }
  | { ok: false; code: "not-found" | "unavailable"; message: string }
export type SessionStatsResult =
  | {
      ok: true
      messages: number
      userTurns: number
      toolCalls: number
      tokens: { input: number; output: number; cacheRead: number }
      startedAt: number
      updatedAt: number
    }
  | { ok: false; code: "not-found"; message: string }
export type SessionExportFormat = "markdown" | "json"
export type SessionExportResult = { ok: true; savedTo: string } | { ok: false; code: "cancelled" | "not-found" | "io"; message?: string }

// ── runtimes ──────────────────────────────────────────────────────────────
export type RuntimeId = "libreoffice" | "sensevoice" | "cli" | "wsl"
export type RuntimeAction = "install" | "update" | "repair" | "open-settings"
export type RuntimeStatus = {
  id: RuntimeId
  state: "ready" | "missing" | "installing" | "error" | "unsupported"
  version?: string
  detail?: string
  progress?: { done: number; total?: number }
  actions: RuntimeAction[]
}
export type RuntimeInstallResult = { ok: true } | { ok: false; code: "unsupported" | "busy" | "failed"; message?: string }
export const RUNTIME_IDS: readonly RuntimeId[] = ["libreoffice", "sensevoice", "cli", "wsl"]

/** 记忆的项目归属键 = 项目目录的规范绝对路径(与引擎 `location.project.canonical` 同一种值)。纯函数,renderer 与 main 共用。 */
export function memoryProjectKey(directory: string): string {
  const slashed = directory.replace(/\\/g, "/").replace(/\/+$/, "")
  return slashed === "" ? "/" : slashed
}
