import type { Session, WebContents } from "electron"
import { mcpAppOriginOf, type McpAppNetworkPolicy } from "../shared/mcp-app"

/** Shared preview/export invariants. Protocol handlers and resource maps remain with each job. */
export function hardenPreviewSession(
  session: Session,
  input:
    | { scheme: string; packaged: boolean; kind: "html" | "pdf"; blocked: (url: string) => void; download?: () => void }
    | { scheme: "codepuppy-mcp-app"; packaged: boolean; kind: "mcp-app"; network: McpAppNetworkPolicy; blocked: (url: string) => void; download?: () => void },
) {
  session.setPermissionRequestHandler((_contents, _permission, callback) => callback(false))
  session.setPermissionCheckHandler(() => false)
  session.setDevicePermissionHandler?.(() => false)
  session.on("will-download", (event) => {
    event.preventDefault()
    input.download?.()
  })
  if (input.kind === "mcp-app") {
    const network = input.network
    const own = new Set<string>([network.shellOrigin, network.appOrigin])
    const connect = new Set<string>(network.connectOrigins)
    const resource = new Set<string>(network.resourceOrigins)
    session.webRequest.onBeforeRequest((details, callback) => {
      const origin = originOf(details.url)
      const allowed = origin !== undefined && (own.has(origin) ||
        (details.resourceType === "xhr" || details.resourceType === "webSocket" ? connect.has(origin) : details.resourceType !== "subFrame" && details.resourceType !== "mainFrame" && resource.has(origin)) ||
        (!input.packaged && details.url.startsWith("devtools://")))
      if (!allowed) input.blocked(details.url)
      callback({ cancel: !allowed })
    })
    // Zero credentials: nothing the partition (or a script in it) holds ever leaves with a request.
    session.webRequest.onBeforeSendHeaders((details, callback) => {
      const headers = Object.fromEntries(Object.entries(details.requestHeaders).filter(([name]) => !STRIPPED_REQUEST.has(name.toLowerCase())))
      callback({ requestHeaders: headers })
    })
    session.webRequest.onHeadersReceived((details, callback) => {
      const headers = Object.fromEntries(Object.entries(details.responseHeaders ?? {}).filter(([name]) => name.toLowerCase() !== "set-cookie"))
      callback({ responseHeaders: headers })
    })
    return
  }
  session.webRequest.onBeforeRequest((details, callback) => {
    const allowed =
      details.url.startsWith(`${input.scheme}://`) ||
      (!input.packaged && details.url.startsWith("devtools://")) ||
      (input.kind === "pdf" &&
        (details.url.startsWith("chrome-extension://") || details.url.startsWith("chrome://resources/")))
    if (!allowed) input.blocked(details.url)
    callback({ cancel: !allowed })
  })
}
const STRIPPED_REQUEST = new Set(["cookie", "authorization", "proxy-authorization", "referer"])
function originOf(url: string) {
  const custom = mcpAppOriginOf(url)
  if (custom) return custom
  try { return new URL(url).origin } catch { return undefined }
}

export function hardenPreviewContents(contents: WebContents, carrier: "html-preview" | "rail-preview" | "document"): void
export function hardenPreviewContents(contents: WebContents, carrier: "mcp-app", origins: Pick<McpAppNetworkPolicy, "shellOrigin" | "appOrigin">): void
export function hardenPreviewContents(contents: WebContents, carrier: "html-preview" | "rail-preview" | "document" | "mcp-app", origins?: Pick<McpAppNetworkPolicy, "shellOrigin" | "appOrigin">) {
  contents.setWindowOpenHandler(() => ({ action: "deny" }))
  contents.on("will-navigate", (event) => event.preventDefault())
  contents.on("will-redirect", (event) => event.preventDefault())
  // mcp-app: only the app iframe may navigate, and only to this view's exact app origin.
  if (carrier === "mcp-app") contents.on("will-frame-navigate", (event) => {
    if (event.isMainFrame || originOf(event.url) !== origins?.appOrigin) event.preventDefault()
  })
  else if (carrier !== "rail-preview") contents.on("will-frame-navigate", (event) => event.preventDefault())
  contents.on("will-attach-webview", (event) => event.preventDefault())
}
