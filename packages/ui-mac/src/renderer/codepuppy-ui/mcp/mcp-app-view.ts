import type { McpViewOwner, McpViewToolData } from "../../../shared/mcp-app"

// ADR-058 决定 1:连接器应用视图只在右栏唯一「预览」页签里打开(预览历史里存的是可重开的描述,不是视图编号)。
// 时间线卡片只发「请打开这个描述」;会话工作区把它放进预览页签,由预览页签向 main 打开视图(每个描述只开一次)。
// 打开后的视图编号登记在这里,卡片后续的工具数据更新按调用 id 找到它。

export type McpViewRequest = { owner: McpViewOwner; resourceUri: `ui://${string}`; tool?: McpViewToolData }

const listeners = new Set<(request: McpViewRequest) => void>()
const opened = new Map<string, string>()

/** 时间线卡片「打开应用」:交给当前会话工作区的预览页签。 */
export function requestMcpView(request: McpViewRequest): void {
  for (const listener of listeners) listener(request)
}

/** 会话工作区订阅打开请求;返回退订。 */
export function onMcpViewRequest(listener: (request: McpViewRequest) => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

/** 预览页签打开(或关闭)了某张卡片的视图。 */
export function recordMcpView(toolCallID: string, viewId: string | undefined): void {
  if (viewId) opened.set(toolCallID, viewId)
  else opened.delete(toolCallID)
}

/** 卡片当前在预览里打开着的视图编号。 */
export function openedMcpView(toolCallID: string): string | undefined {
  return opened.get(toolCallID)
}
