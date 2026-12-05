// 渲染文件名(ADR-045):main 写、ext 读,同一个函数。要 node:crypto,所以不放进零依赖的 memory-context.ts(renderer 也读那份)。
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { MEMORY_CONTEXT_READ_LIMIT, MEMORY_USER_PRIVATE_KEY, memoryContextBody, memoryProjectKey } from "./memory-context"

export const memoryContextFileName = (projectKey: string) => `${createHash("sha256").update(projectKey).digest("hex").slice(0, 32)}.md`

/**
 * 这个目录的对话带入的记忆正文:「所有项目」那份 + 本项目那份(各自去掉文件头)。读不到、超过读上限或没有条目的那份不带;
 * 都没有 ⇒ 空串。ext 拼进对话、main 量上下文用量,读的是同一份。
 */
export function readMemoryContext(contextDir: string, directory: string, read: (file: string) => Buffer = readFileSync): string {
  return [MEMORY_USER_PRIVATE_KEY, memoryProjectKey(directory)]
    .flatMap((key) => {
      try {
        const raw = read(join(contextDir, memoryContextFileName(key)))
        if (raw.byteLength > MEMORY_CONTEXT_READ_LIMIT) return []
        const body = memoryContextBody(raw.toString("utf8"))
        return body ? [body] : []
      } catch {
        return []
      }
    })
    .join("\n\n")
}
