// 渲染文件名(ADR-045):main 写、ext 读,同一个函数。要 node:crypto,所以不放进零依赖的 memory-context.ts(renderer 也读那份)。
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { MEMORY_CONTEXT_LIMIT_FILE, MEMORY_CONTEXT_READ_LIMIT, MEMORY_USER_PRIVATE_KEY, memoryContextItems, memoryContextLimit, memoryProjectKey } from "./memory-context"

export const memoryContextFileName = (projectKey: string) => `${createHash("sha256").update(projectKey).digest("hex").slice(0, 32)}.md`

/**
 * 这个目录的对话带入的记忆正文:本项目那份的条目在前、「所有项目」那份在后(各自新的在前),一共最多 `limit.json`
 * 写的那么多条。读不到、超过读上限或没有条目的那份不带;都没有 ⇒ 空串。ext 拼进对话、main 量上下文用量,读的是同一份。
 */
export function readMemoryContext(contextDir: string, directory: string, read: (file: string) => Buffer = readFileSync): string {
  let limitText: string | undefined
  try {
    limitText = read(join(contextDir, MEMORY_CONTEXT_LIMIT_FILE)).toString("utf8")
  } catch {
    limitText = undefined
  }
  return [memoryProjectKey(directory), MEMORY_USER_PRIVATE_KEY]
    .flatMap((key) => {
      try {
        const raw = read(join(contextDir, memoryContextFileName(key)))
        if (raw.byteLength > MEMORY_CONTEXT_READ_LIMIT) return []
        return memoryContextItems(raw.toString("utf8"))
      } catch {
        return []
      }
    })
    .slice(0, memoryContextLimit(limitText))
    .join("\n\n")
}
