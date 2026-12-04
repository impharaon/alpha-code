// ADR-045 在 OpenCode 2 上的落点:长期记忆进对话。
//
// v1 的接缝是插件 `config` 钩子往本实例 `cfg.instructions` 推一条路径;2.x 的插件 Context 没有 config 钩子,而注入配置里的
// `instructions` 是整个引擎共用的(core config/plugin/instruction.ts 按配置文档读),给不出「每个项目一份」。所以改走本插件已在用的
// 每次请求的 `session.context` 钩子:按本 Location 的目录算 projectKey,现读 main 同步渲染的那份文件,读到正文就在 system 末尾
// 追加一段登记过的外框(context-injection.ts 的 `user.memory-context`)。每次请求现读 ⇒ main 删除 / 改写之后的下一次请求即生效
// (v1「每一步重读」的同一语义);文件缺席、为空、过大 ⇒ 什么都不加,对话照常(ADR-031 §5b:记忆源不可达只降级,不阻断)。
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { MEMORY_CONTEXT_DIR, MEMORY_CONTEXT_READ_LIMIT, memoryContextBody, memoryProjectKey } from "../../ui-mac/src/shared/memory-context"
import { memoryContextFileName } from "../../ui-mac/src/shared/memory-context-file"
import { USER_MEMORY_CONTEXT_ID, renderWrapper } from "./context-injection"

/** 本 Location 要带进对话的那一段;没有 ⇒ undefined。 */
export function memoryContextSegment(globalRoot: string, directory: string, read: (file: string) => Buffer = readFileSync): string | undefined {
  const projectKey = memoryProjectKey(directory)
  let raw: Buffer
  try {
    raw = read(join(globalRoot, MEMORY_CONTEXT_DIR, memoryContextFileName(projectKey)))
  } catch {
    return undefined
  }
  if (raw.byteLength > MEMORY_CONTEXT_READ_LIMIT) return undefined
  const body = memoryContextBody(raw.toString("utf8"))
  return body ? renderWrapper(USER_MEMORY_CONTEXT_ID, { label: projectKey, body }) : undefined
}
