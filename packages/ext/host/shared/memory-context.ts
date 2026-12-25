// 长期记忆进对话的共享约定(ADR-045;design §4.6 MemoryService)。零依赖:main(codepuppy-memory.ts 渲染)、ext(会话
// context 钩子读)与 renderer(记忆归属的 projectKey)都经相对路径 import 它,三处只有这一份规则。
// 文件名的 sha256 要 node:crypto,住在 memory-context-file.ts —— renderer 不能把 node 内置模块拖进 bundle。

/** `<globalRoot>/<MEMORY_CONTEXT_DIR>/<文件名>`:每个项目一份渲染文件,另有「所有项目」一份。 */
export const MEMORY_CONTEXT_DIR = "memory-context"
/** 每份渲染文件最多收的条目数与正文字节(用户的字);ext 读到超过 MEMORY_CONTEXT_READ_LIMIT 的文件不带入。 */
export const MEMORY_CONTEXT_MAX_ITEMS = 40
export const MEMORY_CONTEXT_MAX_BYTES = 24 * 1024
export const MEMORY_CONTEXT_READ_LIMIT = MEMORY_CONTEXT_MAX_BYTES + 4 * 1024
/**
 * 每次对话最多带入几条(设置 `memory.maxItems`,样张 #settings-memory-storage「每次最多带入」默认 5 条)。
 * main 每次渲染把它写进 `<MEMORY_CONTEXT_DIR>/<MEMORY_CONTEXT_LIMIT_FILE>`;ext 读那两份文件时按它截:本项目的先、
 * 「所有项目」的后,各自新的在前。
 */
export const MEMORY_DEFAULT_MAX_ITEMS = 5
export const MEMORY_CONTEXT_LIMIT_FILE = "limit.json"
/** 渲染文件里每一条前面的那一行:读的一侧按它分条(正文里自己写的 `##` 不会被当成新的一条);不进模型。 */
export const MEMORY_CONTEXT_ITEM_MARK = "<!-- codepuppy-memory item -->"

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

/** 渲染文件 → 一条一条的正文(按渲染顺序,即新的在前);分条记号不留在正文里。 */
export function memoryContextItems(text: string): string[] {
  return memoryContextBody(text)
    .split(MEMORY_CONTEXT_ITEM_MARK)
    .map((item) => item.trim())
    .filter(Boolean)
}

/** `limit.json` 的内容 → 条数;读不到、写法不对、越界都按默认。 */
export function memoryContextLimit(text: string | undefined): number {
  try {
    const value = text === undefined ? undefined : (JSON.parse(text) as { maxItems?: unknown }).maxItems
    return typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= MEMORY_CONTEXT_MAX_ITEMS ? value : MEMORY_DEFAULT_MAX_ITEMS
  } catch {
    return MEMORY_DEFAULT_MAX_ITEMS
  }
}
