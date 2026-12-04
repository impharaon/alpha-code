// design §4.6 MemoryService:本机长期记忆(真源 Memory/*.md,ADR-025/031/045)。重渲与监听都在 main,这里只转发。
import type { MemoryDeleteResult, MemoryItem, MemoryItemResult, MemoryReadResult, MemoryUpsertInput } from "../../shared/domain-services"

export type { MemoryError, MemoryItem, MemoryScope } from "../../shared/domain-services"
export { memoryProjectKey } from "../../shared/domain-services"

export type MemoryService = {
  list(): Promise<MemoryItem[]>
  read(id: string): Promise<MemoryReadResult>
  upsert(input: MemoryUpsertInput): Promise<MemoryItemResult>
  delete(ids: string[]): Promise<MemoryDeleteResult>
  confirmCandidate(id: string): Promise<MemoryItemResult>
  openFolder(): Promise<void>
  onChange(cb: () => void): () => void
}

export const memoryService: MemoryService = {
  list: () => window.api.memory.list(),
  read: (id) => window.api.memory.read(id),
  upsert: (input) => window.api.memory.upsert(input),
  delete: (ids) => window.api.memory.delete(ids),
  confirmCandidate: (id) => window.api.memory.confirmCandidate(id),
  openFolder: () => window.api.memory.openFolder(),
  onChange: (cb) => window.api.memory.onChange(cb),
}
