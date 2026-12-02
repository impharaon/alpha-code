import { randomUUID } from "node:crypto"
import { isIP } from "node:net"
import { MCP_APP_SCHEME, type JsonRpcMessage, type HttpsOrigin, type McpAppNetworkPolicy, type McpAppOrigin, type McpViewAction, type McpViewBounds, type McpViewNotice, type McpViewOwner, type McpViewReply, type McpViewState, type McpViewToolData } from "../shared/mcp-app"
import { isNonPublicEgressAddress } from "./network-egress-grants"

// MCP 2026 design §4.5 / §5.3: zero-credential MCP App views. The Electron carrier is injected so
// lifecycle, generation and CSP rules stay testable; the real carrier is createElectronMcpAppCarrier.

/** Server-declared origins become exact public HTTPS origins; anything else is dropped (never widened). */
export function validateMcpAppOrigins(declared: unknown): { origins: HttpsOrigin[]; rejected: number } {
  const origins = new Set<HttpsOrigin>()
  let rejected = 0
  for (const value of Array.isArray(declared) ? declared : []) {
    const origin = httpsOrigin(value)
    if (origin) origins.add(origin)
    else rejected++
  }
  return { origins: [...origins], rejected }
}

function httpsOrigin(value: unknown): HttpsOrigin | undefined {
  if (typeof value !== "string" || value.includes("*")) return undefined
  let url: URL
  try { url = new URL(value) } catch { return undefined }
  if (url.protocol !== "https:" || url.username || url.password || url.search || url.hash) return undefined
  // Only the bare origin (optionally with one trailing slash): any path makes the value differ from it.
  if (value.replace(/\/$/, "") !== url.origin && value !== url.origin + "/") return undefined
  const host = url.hostname.replace(/^\[|\]$/g, "")
  if (!host.includes(".") && !isIP(host)) return undefined
  if (isIP(host) && isNonPublicEgressAddress(host)) return undefined
  if (/^(localhost|.*\.localhost|.*\.local|.*\.internal)$/i.test(host)) return undefined
  return url.origin as HttpsOrigin
}

/** App document CSP (§4.5 template). Only validated origins are ever interpolated. */
export function mcpAppDocumentCsp(policy: Pick<McpAppNetworkPolicy, "connectOrigins" | "resourceOrigins">) {
  const r = policy.resourceOrigins.length ? " " + policy.resourceOrigins.join(" ") : ""
  const c = policy.connectOrigins.length ? policy.connectOrigins.join(" ") : "'none'"
  return `default-src 'none'; script-src 'self' 'unsafe-inline'${r}; style-src 'self' 'unsafe-inline'${r}; ` +
    `img-src 'self' data: blob:${r}; font-src 'self' data:${r}; media-src 'self' data: blob:${r}; ` +
    `connect-src ${c}; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';`
}

/** Trusted shell CSP: the shell may only frame this view's exact app origin. */
export function mcpAppShellCsp(appOrigin: McpAppOrigin) {
  return `default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-src ${appOrigin}; ` +
    `connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';`
}

export type McpAppOpenInput = {
  owner: McpViewOwner
  resourceUri: `ui://${string}`
  title: string
  serverName: string
  /** HTML fetched by main over the original MCP connection; never a URL handed to loadURL. */
  html: string
  csp?: { connectDomains?: unknown; resourceDomains?: unknown }
  /** The view's closed JSON-RPC bridge (mcp-app-bridge.ts), bound to this owner. */
  bridge?: McpAppBridgeFactory
  /** Called with the new view's id before anything is published, so its owner is registered for the first event. */
  onViewId?: (viewId: string) => void
}
export type McpAppBridgeFactory = (send: (message: JsonRpcMessage) => void) => { receive(message: unknown): Promise<void>; teardown(): void }
export type McpAppCarrier = {
  open(input: { viewId: string; policy: McpAppNetworkPolicy; html: string; blocked(url: string): void; bridge?: McpAppBridgeFactory }): Promise<void>
  setBounds(viewId: string, bounds: McpViewBounds): void
  close(viewId: string): Promise<void>
}

const BLOCKED: McpViewNotice = { reason: "request-denied", message: "已阻止该应用访问未声明的地址" }

export function createMcpAppHost(carrier: McpAppCarrier, publish: (view: McpViewState) => void) {
  const views = new Map<string, { state: McpViewState; generation: number }>()
  let generation = 0

  function update(viewId: string, change: Partial<McpViewState>) {
    const view = views.get(viewId)
    if (!view) return
    view.state = { ...view.state, ...change }
    if (change.notice === undefined && "notice" in change) delete view.state.notice
    publish(view.state)
  }

  return {
    async open(input: McpAppOpenInput): Promise<McpViewReply> {
      if (!input.resourceUri.startsWith("ui://") || typeof input.html !== "string") return { ok: false, reason: "invalid-resource" }
      const viewId = randomUUID()
      const id = randomUUID()
      const connect = validateMcpAppOrigins(input.csp?.connectDomains)
      const resource = validateMcpAppOrigins(input.csp?.resourceDomains)
      const policy: McpAppNetworkPolicy = {
        shellOrigin: `${MCP_APP_SCHEME}://shell-${id}`,
        appOrigin: `${MCP_APP_SCHEME}://app-${id}`,
        connectOrigins: connect.origins,
        resourceOrigins: resource.origins,
      }
      const state: McpViewState = { viewId, owner: input.owner, resourceUri: input.resourceUri, title: input.title, serverName: input.serverName, status: "open" }
      if (connect.rejected + resource.rejected > 0) state.notice = BLOCKED
      views.set(viewId, { state, generation: ++generation })
      input.onViewId?.(viewId)
      try {
        await carrier.open({ viewId, policy, html: input.html, blocked: () => update(viewId, { notice: BLOCKED }), bridge: input.bridge })
      } catch {
        views.delete(viewId)
        return { ok: false, reason: "invalid-resource" }
      }
      if (!views.has(viewId)) return { ok: false, reason: "view-closed" }
      publish(state)
      return { ok: true, viewId, view: state }
    },
    setBounds(viewId: string, bounds: McpViewBounds): McpViewReply {
      const view = views.get(viewId)
      if (!view) return { ok: false, reason: "view-closed" }
      carrier.setBounds(viewId, bounds)
      return { ok: true, viewId, view: view.state }
    },
    dismissNotice(viewId: string): McpViewReply {
      const view = views.get(viewId)
      if (!view) return { ok: false, reason: "view-closed" }
      update(viewId, { notice: undefined })
      return { ok: true, viewId, view: view.state }
    },
    async close(viewId: string): Promise<McpViewReply> {
      const view = views.get(viewId)
      if (!view) return { ok: false, reason: "view-closed" }
      views.delete(viewId)
      await carrier.close(viewId)
      const closed: McpViewState = { ...view.state, status: "closed" }
      publish(closed)
      return { ok: true, viewId, view: closed }
    },
    /** Closes every view of a session (session switch / connection removed). */
    async closeOwnedBy(match: (owner: McpViewOwner) => boolean) {
      for (const [viewId, view] of [...views]) if (match(view.state.owner)) await this.close(viewId)
    },
    stateOf(viewId: string) { return views.get(viewId)?.state },
    generationOf(viewId: string) { return views.get(viewId)?.generation },
    /** Late bridge messages carry the generation they were bound to; a closed or reopened view rejects them. */
    accepts(viewId: string, messageGeneration: number) { return views.get(viewId)?.generation === messageGeneration },
  }
}

const isRecord = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const finite = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value)
const text = (value: unknown): value is string => typeof value === "string" && value.length > 0

/** The card's data as plain records; undefined when absent, null when malformed. */
function parseToolData(value: unknown): McpViewToolData | undefined | null {
  if (value === undefined) return undefined
  if (!isRecord(value)) return null
  const out: McpViewToolData = {}
  if (value.input !== undefined) {
    if (!isRecord(value.input)) return null
    out.input = value.input
  }
  if (value.result !== undefined) {
    if (!isRecord(value.result)) return null
    out.result = value.result
  }
  if (value.cancelled !== undefined) {
    if (!isRecord(value.cancelled) || (value.cancelled.reason !== undefined && typeof value.cancelled.reason !== "string")) return null
    out.cancelled = typeof value.cancelled.reason === "string" ? { reason: value.cancelled.reason } : {}
  }
  return out
}

/** Parses the renderer's untrusted action into the typed McpViewAction, or undefined. */
export function parseMcpViewAction(value: unknown): McpViewAction | undefined {
  if (!isRecord(value)) return undefined
  if (value.action === "open") {
    const owner = value.owner
    if (!isRecord(owner) || !text(owner.directory) || !text(owner.serverKey) || !text(owner.sessionID) || !text(owner.toolCallID)) return undefined
    if (typeof value.resourceUri !== "string" || !value.resourceUri.startsWith("ui://")) return undefined
    const tool = parseToolData(value.tool)
    if (tool === null) return undefined
    return {
      action: "open",
      owner: { directory: owner.directory, serverKey: owner.serverKey, sessionID: owner.sessionID, toolCallID: owner.toolCallID },
      resourceUri: value.resourceUri as `ui://${string}`,
      ...(tool ? { tool } : {}),
    }
  }
  if (typeof value.viewId !== "string") return undefined
  if (value.action === "tool-update") {
    const tool = parseToolData(value.tool)
    return tool ? { action: "tool-update", viewId: value.viewId, tool } : undefined
  }
  if (value.action === "bounds") {
    const b = value.bounds
    if (!isRecord(b) || !finite(b.x) || !finite(b.y) || !finite(b.width) || !finite(b.height) || b.width < 0 || b.height < 0) return undefined
    return { action: "bounds", viewId: value.viewId, bounds: { x: Math.round(b.x), y: Math.round(b.y), width: Math.round(b.width), height: Math.round(b.height) } }
  }
  if (value.action === "dismiss-notice" || value.action === "close") return { action: value.action, viewId: value.viewId }
  return undefined
}

