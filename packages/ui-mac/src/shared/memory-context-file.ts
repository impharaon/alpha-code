// 渲染文件名(ADR-045):main 写、ext 读,同一个函数。要 node:crypto,所以不放进零依赖的 memory-context.ts(renderer 也读那份)。
import { createHash } from "node:crypto"

export const memoryContextFileName = (projectKey: string) => `${createHash("sha256").update(projectKey).digest("hex").slice(0, 32)}.md`
