// 长期记忆进对话的共享约定(ADR-045;design §4.6 MemoryService)。零依赖:main(codepuppy-memory.ts 渲染)、ext(会话
// context 钩子读)与 renderer(记忆归属的 projectKey)都经相对路径 import 它,三处只有这一份规则。
// 文件名的 sha256 要 node:crypto,住在 memory-context-file.ts —— renderer 不能把 node 内置模块拖进 bundle。

/** `<globalRoot>/<MEMORY_CONTEXT_DIR>/<文件名>`:每个项目一份渲染文件,另有「所有项目」一份。 */
export const MEMORY_CONTEXT_DIR = "memory-context"
/** 每份渲染文件最多收的条目数与正文字节(用户的字);ext 读到超过 MEMORY_CONTEXT_READ_LIMIT 的文件不带入。 */
export const MEMORY_CONTEXT_MAX_ITEMS = 40
export const MEMORY_CONTEXT_MAX_BYTES = 24 * 1024
export const MEMORY_CONTEXT_READ_LIMIT = MEMORY_CONTEXT_MAX_BYTES + 4 * 1024
/** 「所有项目」(user-private)条目单独渲染成一份,键不含 `/`,与任何目录的 projectKey 都不同。 */
export const MEMORY_USER_PRIVATE_KEY = "user-private"
/** 渲染文件第一行:记下 projectKey,条目删光后 main 据此把文件写空。不进模型。 */
export const MEMORY_CONTEXT_HEADER = "<!-- codepuppy-memory projectKey:"

/** 目录 → 记忆归属键:反斜杠统一成 `/`,去掉尾部 `/`。界面保存时与 ext 读取时用同一个值。 */
export function memoryProjectKey(directory: string): string {
  const slashed = directory.replace(/\\/g, "/").replace(/\/+$/, "")
  return slashed === "" ? "/" : slashed
}

/** 渲染文件 → 进模型的正文:去掉第一行的 projectKey 注释;没有条目 ⇒ 空串。 */
export function memoryContextBody(text: string): string {
  const normalized = text.replace(/\r\n/g, "\n")
  const body = normalized.startsWith(MEMORY_CONTEXT_HEADER) ? normalized.slice(normalized.indexOf("\n") + 1 || normalized.length) : normalized
  return body.trim()
}
