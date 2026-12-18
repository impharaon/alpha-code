import type { Session, WebContents } from "electron"
import type { DesktopMenuPlatform } from "../shared/desktop-menu-contract"
import { codepuppyDesktopMenu } from "../shared/desktop-menu-policy"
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

/** The key fields `before-input-event` hands over (Electron `Input`, minus what shortcuts never read). */
export type PreviewKeyInput = { type?: string; key?: string; code?: string; isAutoRepeat?: boolean; control?: boolean; meta?: boolean; shift?: boolean; alt?: boolean }
export type PreviewShortcut = { key: string; code: string; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; altKey: boolean }

// Text editing / clipboard stay with the page; they are never app shortcuts.
const PAGE_EDIT_KEYS = new Set(["c", "v", "x", "a", "z", "y"])
const MENU_MODIFIER: Record<string, string> = { cmd: "meta", command: "meta", ctrl: "ctrl", control: "ctrl", option: "alt", alt: "alt", shift: "shift" }
const signature = (mods: { meta?: boolean; ctrl?: boolean; alt?: boolean; shift?: boolean }, key: string) =>
  [mods.meta && "meta", mods.ctrl && "ctrl", mods.alt && "alt", mods.shift && "shift", key.toLowerCase()].filter(Boolean).join("+")

/** Accelerators the native application menu already fires (it still sees preview keys), so forwarding them would run the command twice. */
export function menuAcceleratorSignatures(platform: DesktopMenuPlatform | null): ReadonlySet<string> {
  const owned = new Set<string>()
  if (!platform) return owned
  for (const menu of codepuppyDesktopMenu(platform)) {
    for (const entry of menu.items ?? []) {
      const accelerator = entry.type === "item" ? entry.accelerator?.[platform] : undefined
      if (!accelerator) continue
      const parts = accelerator.split("+")
      const key = accelerator.endsWith("++") ? "+" : (parts.at(-1) ?? "")
      const mods: Record<string, boolean> = {}
      for (const part of accelerator.endsWith("++") ? parts.slice(0, -2) : parts.slice(0, -1)) mods[MENU_MODIFIER[part.toLowerCase()] ?? part] = true
      owned.add(signature(mods, key.toLowerCase() === "up" ? "arrowup" : key.toLowerCase() === "down" ? "arrowdown" : key))
    }
  }
  return owned
}

/**
 * A key pressed while a native preview view has keyboard focus that the window's renderer may own as an app shortcut:
 * a modified key-down that is not page text editing and not already fired by the application menu. Which of these
 * actually is a shortcut stays the renderer's decision (its keybind table is the only one); undefined = leave it to the page.
 */
export function previewAppShortcut(input: PreviewKeyInput, menuOwned: ReadonlySet<string>): PreviewShortcut | undefined {
  if (input.type !== "keyDown" || input.isAutoRepeat) return undefined
  if (!input.meta && !input.control && !input.alt) return undefined
  const key = input.key ?? ""
  if ((input.meta || input.control) && PAGE_EDIT_KEYS.has(key.toLowerCase())) return undefined
  if (menuOwned.has(signature({ meta: input.meta, ctrl: input.control, alt: input.alt, shift: input.shift }, key))) return undefined
  return { key, code: input.code ?? "", ctrlKey: !!input.control, metaKey: !!input.meta, shiftKey: !!input.shift, altKey: !!input.alt }
}
