import type { JsonRpcMessage, McpViewOwner } from "../shared/mcp-app"

// MCP 2026 design §4.5 closed method table. Untrusted app messages arrive here only through the shell
// preload's MessagePort; nothing else (no generic invoke, files, credentials or server selector) is reachable.

/** Engine-backed ports bound to the view's originating server (R-D). */
export type McpAppServices = {
  resource(owner: McpViewOwner, uri: `ui://${string}`): Promise<{ html: string; title?: string; serverName: string; csp?: { connectDomains?: unknown; resourceDomains?: unknown } } | undefined>
  toolVisibility(serverKey: string, name: string): Promise<readonly ("model" | "app")[] | undefined>
  callTool(serverKey: string, name: string, args: Record<string, unknown>, signal: AbortSignal): Promise<unknown>
  readResource(serverKey: string, uri: string, signal: AbortSignal): Promise<unknown>
  /** Untrusted view context for the owner's next user turn only; replaces the previous value. */
  setModelContext(owner: McpViewOwner, context: unknown): void
}
export type McpAppBridgeHost = {
  protocolVersion: string
  hostInfo: { name: string; version: string }
  hostContext: () => Record<string, unknown>
  maxSize: () => { width: number; height: number }
  resize: (size: { width?: number; height?: number }) => void
}

const NOT_FOUND = -32601, INVALID = -32602, DENIED = -32000
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

export function createMcpAppBridge(input: {
  owner: McpViewOwner
  services: McpAppServices
  host: McpAppBridgeHost
  send: (message: JsonRpcMessage) => void
}) {
  let initialized = false
  let busy = false
  let closed = false
  const abort = new AbortController()
  let resizeQueued: { width?: number; height?: number } | undefined

  const reply = (id: JsonRpcMessage["id"], result: unknown) => { if (id !== undefined && !closed) input.send({ jsonrpc: "2.0", id, result }) }
  const fail = (id: JsonRpcMessage["id"], code: number, message: string, data?: unknown) => {
    if (id !== undefined && !closed) input.send({ jsonrpc: "2.0", id, error: { code, message, ...(data === undefined ? {} : { data }) } })
  }

  async function dispatch(message: JsonRpcMessage): Promise<void> {
    const { id, method, params } = message
    switch (method) {
      case "ui/initialize":
        return reply(id, { protocolVersion: input.host.protocolVersion, hostInfo: input.host.hostInfo, hostCapabilities: { serverTools: {}, serverResources: {} }, hostContext: input.host.hostContext() })
      case "ui/notifications/initialized":
        initialized = true
        return
      case "ping":
        return reply(id, {})
      case "tools/call": {
        if (!record(params) || typeof params.name !== "string" || (params.arguments !== undefined && !record(params.arguments))) return fail(id, INVALID, "Invalid params")
        const visibility = (await input.services.toolVisibility(input.owner.serverKey, params.name)) ?? ["model", "app"]
        if (!visibility.includes("app")) return fail(id, DENIED, "Tool not available to this view", { reason: "denied" })
        return reply(id, await input.services.callTool(input.owner.serverKey, params.name, (params.arguments ?? {}) as Record<string, unknown>, abort.signal))
      }
      case "resources/read":
        if (!record(params) || typeof params.uri !== "string") return fail(id, INVALID, "Invalid params")
        return reply(id, await input.services.readResource(input.owner.serverKey, params.uri, abort.signal))
      case "ui/update-model-context":
        if (!record(params)) return fail(id, INVALID, "Invalid params")
        input.services.setModelContext(input.owner, params)
        return reply(id, {})
      case "ui/notifications/size-changed": {
        if (!record(params)) return
        const max = input.host.maxSize()
        const clamp = (value: unknown, limit: number) => typeof value === "number" && Number.isFinite(value) ? Math.max(0, Math.min(Math.round(value), limit)) : undefined
        const size = { width: clamp(params.width, max.width), height: clamp(params.height, max.height) }
        // Coalesce: keep only the newest size until the next tick applies it (messages arrive one per credit, never within one microtask).
        if (!resizeQueued) setTimeout(() => { const latest = resizeQueued; resizeQueued = undefined; if (latest && !closed) input.host.resize(latest) }, 0)
        resizeQueued = size
        return
      }
      default:
        return fail(id, NOT_FOUND, "Method not found")
    }
  }

  return {
    /** Resolves when the message is handled; the caller then returns one credit to the shell. */
    async receive(message: unknown): Promise<void> {
      // The shell forwards one message per credit; anything beyond that is a protocol violation and dropped.
      if (closed || busy) return
      if (!record(message) || message.jsonrpc !== "2.0" || typeof message.method !== "string" ||
        (message.id !== undefined && typeof message.id !== "string" && typeof message.id !== "number")) {
        if (record(message) && (typeof message.id === "string" || typeof message.id === "number")) fail(message.id, INVALID, "Invalid request")
        return
      }
      busy = true
      try { await dispatch(message as JsonRpcMessage) }
      catch { fail((message as JsonRpcMessage).id, DENIED, "Request failed", { reason: "denied" }) }
      finally { busy = false }
    },
    /** Host→view notifications; tool data is withheld until the view completed initialization. */
    notify(method: "ui/notifications/tool-input" | "ui/notifications/tool-result" | "ui/notifications/tool-cancelled" | "ui/notifications/host-context-changed", params: unknown) {
      if (closed || (!initialized && method !== "ui/notifications/host-context-changed")) return false
      input.send({ jsonrpc: "2.0", method, params })
      return true
    },
    /** Sends ui/resource-teardown, then refuses everything after (late responses are dropped). */
    teardown() {
      if (closed) return
      input.send({ jsonrpc: "2.0", id: "teardown", method: "ui/resource-teardown", params: {} })
      closed = true
      abort.abort()
    },
  }
}
