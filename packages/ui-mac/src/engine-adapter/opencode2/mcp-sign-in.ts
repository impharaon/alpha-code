// I-01:进行中的 MCP 登录(contract/mcp-sign-in.ts)的登记处。由「去授权」长调用(routes.ts authenticateMcp)登记与撤销;
// 一个 renderer 一份(登录对话框只有一个)。
import type { McpSignIn, McpSignIns } from "../contract/mcp-sign-in"

type Tracked = McpSignIn & { readonly complete: (url: string) => Promise<void>; readonly cancel: () => void }

const tracked = new Map<string, Tracked>()
const listeners = new Set<() => void>()
const changed = () => listeners.forEach((listener) => listener())

export const mcpSignIns: McpSignIns = {
  list: () => [...tracked.values()].map(({ id, name, url, paste, expires }) => ({ id, name, url, paste, expires })),
  subscribe(listener) {
    listeners.add(listener)
    return () => listeners.delete(listener)
  },
  async complete(id, url) {
    const entry = tracked.get(id)
    if (!entry) throw new Error("This sign-in has already ended")
    await entry.complete(url)
  },
  cancel: (id) => tracked.get(id)?.cancel(),
}

/** 登记一次进行中的登录;交回撤销它的函数。 */
export function trackMcpSignIn(entry: Tracked) {
  tracked.set(entry.id, entry)
  changed()
  return () => {
    if (tracked.get(entry.id) === entry) tracked.delete(entry.id)
    changed()
  }
}
