// 长期记忆条目与读写结果的形状:宿主写、窗口与 ext 读,同一份。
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
