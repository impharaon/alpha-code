// MCP 2026 design §4.5: typed shapes for the isolated MCP App view. One fixed boot-registered scheme.
export const MCP_APP_SCHEME = "codepuppy-mcp-app"
export type McpAppOrigin = `codepuppy-mcp-app://${string}`
export type HttpsOrigin = `https://${string}`
export type McpAppNetworkPolicy = {
  shellOrigin: McpAppOrigin
  appOrigin: McpAppOrigin
  connectOrigins: readonly HttpsOrigin[]
  resourceOrigins: readonly HttpsOrigin[]
}
/** The card that opened a view: its project's engine Location (`directory`), server, session and tool call (§4.5 R-D). */
export type McpViewOwner = { directory: string; serverKey: string; sessionID: string; toolCallID: string }
/** The originating card's data for the view (§4.5): arguments, then its CallToolResult or cancellation. */
export type McpViewToolData = { input?: Record<string, unknown>; result?: Record<string, unknown>; cancelled?: { reason?: string } }
export type McpViewNotice = { reason: "external-link-blocked" | "request-denied"; message: string }
export type McpViewState = {
  viewId: string
  owner: McpViewOwner
  resourceUri: `ui://${string}`
  title: string
  serverName: string
  status: "open" | "closed"
  notice?: McpViewNotice
}
export type McpViewBounds = { x: number; y: number; width: number; height: number }
export type McpViewReply =
  | { ok: true; viewId: string; view: McpViewState }
  | { ok: false; reason: "invalid-resource" | "connection-closed" | "view-closed" | "denied" }
export type McpViewAction =
  | { action: "open"; owner: McpViewOwner; resourceUri: `ui://${string}`; tool?: McpViewToolData }
  /** The card moved on (result or cancellation) after its view opened. */
  | { action: "tool-update"; viewId: string; tool: McpViewToolData }
  | { action: "bounds"; viewId: string; bounds: McpViewBounds }
  | { action: "dismiss-notice"; viewId: string }
  | { action: "close"; viewId: string }
export type JsonRpcId = string | number
export type JsonRpcMessage = { jsonrpc: "2.0"; id?: JsonRpcId; method?: string; params?: unknown; result?: unknown; error?: { code: number; message: string; data?: unknown } }

/**
 * WHATWG `URL.origin` is the literal "null" for non-special schemes, so the registered custom scheme needs its own
 * canonical form. Main-process code must compare MCP App origins through this, never through `new URL(x).origin`.
 */
export function mcpAppOriginOf(value: string): McpAppOrigin | undefined {
  let url: URL
  try { url = new URL(value) } catch { return undefined }
  if (url.protocol !== `${MCP_APP_SCHEME}:` || !url.hostname || url.username || url.password) return undefined
  return `${url.protocol}//${url.host}` as McpAppOrigin
}
