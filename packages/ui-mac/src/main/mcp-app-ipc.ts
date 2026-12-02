import { BrowserWindow, ipcMain, nativeTheme, type IpcMainInvokeEvent } from "electron"
import type { McpViewOwner, McpViewReply, McpViewState } from "../shared/mcp-app"
import { createMcpAppBridge, type McpAppServices } from "./mcp-app-bridge"
import { createMcpAppHost, parseMcpViewAction, type McpAppCarrier } from "./mcp-app-host"

const PROTOCOL_VERSION = "2026-01-26"
type Bridge = ReturnType<typeof createMcpAppBridge>

/**
 * Main↔renderer wiring for MCP App views (§4.5 McpViewAction). Each view belongs to the renderer that
 * opened it; other renderers cannot move, dismiss or close it. A view opens only for an owner main
 * verified (the card's project Location really exposes that server), and closes with its renderer.
 */
export function registerMcpViewIpc(deps: {
  carrier: McpAppCarrier
  services: McpAppServices
  isAppRenderer(id: number): boolean
  /** True only for a (directory, serverKey) main resolved from a tool card of that project. */
  verifiedOwner?: (owner: McpViewOwner) => boolean
  /** Engine-side closes: a closed connection or Location closes the views bound to it (§5.3). */
  onClosed?: (listener: (match: (owner: McpViewOwner) => boolean) => void) => void
}) {
  const owners = new Map<string, number>()
  const bounds = new Map<string, { x: number; y: number; width: number; height: number }>()
  const bridges = new Map<string, Bridge>()
  const watched = new Set<number>()
  const host = createMcpAppHost(deps.carrier, (view: McpViewState) => {
    const id = owners.get(view.viewId)
    for (const win of BrowserWindow.getAllWindows()) if (win.webContents.id === id) win.webContents.send("mcp-view-changed", view)
    if (view.status === "closed") {
      owners.delete(view.viewId)
      bounds.delete(view.viewId)
      bridges.delete(view.viewId)
    }
  })
  const closeAll = (rendererId: number) => {
    for (const [viewId, owner] of [...owners]) if (owner === rendererId) void host.close(viewId)
  }
  deps.onClosed?.((match) => void host.closeOwnedBy(match))

  async function act(event: IpcMainInvokeEvent, raw: unknown): Promise<McpViewReply> {
    if (!deps.isAppRenderer(event.sender.id)) return { ok: false, reason: "denied" }
    const action = parseMcpViewAction(raw)
    if (!action) return { ok: false, reason: "invalid-resource" }
    if (action.action === "open") {
      if (deps.verifiedOwner && !deps.verifiedOwner(action.owner)) return { ok: false, reason: "denied" }
      const resource = await deps.services.resource(action.owner, action.resourceUri).catch(() => undefined)
      if (!resource) return { ok: false, reason: "connection-closed" }
      const sender = event.sender
      if (!watched.has(sender.id)) {
        watched.add(sender.id)
        // A closed or destroyed window takes its views, ports, resource maps and egress leases with it.
        sender.once("destroyed", () => {
          watched.delete(sender.id)
          closeAll(sender.id)
        })
      }
      let viewId = ""
      const reply = await host.open({
        owner: action.owner, resourceUri: action.resourceUri, title: resource.title ?? action.resourceUri, serverName: resource.serverName,
        html: resource.html, csp: resource.csp,
        onViewId: (id) => {
          viewId = id
          owners.set(id, sender.id)
        },
        bridge: (send) => {
          const bridge = createMcpAppBridge({
            owner: action.owner, viewId: () => viewId, services: deps.services, send, ...(action.tool ? { tool: action.tool } : {}),
            host: {
              protocolVersion: PROTOCOL_VERSION,
              hostInfo: { name: "Code Puppy", version: "1" },
              hostContext: () => {
                const rail = bounds.get(viewId)
                return { theme: nativeTheme.shouldUseDarkColors ? "dark" : "light", ...(rail ? { containerDimensions: { maxWidth: rail.width, maxHeight: rail.height } } : {}) }
              },
              maxSize: () => bounds.get(viewId) ?? { width: 0, height: 0 },
              // The app may only shrink within the rail; the renderer stays the owner of the rail rectangle.
              resize: (size) => {
                const rail = bounds.get(viewId)
                if (rail) host.setBounds(viewId, { ...rail, width: size.width ?? rail.width, height: size.height ?? rail.height })
              },
            },
          })
          if (viewId) bridges.set(viewId, bridge)
          return bridge
        },
      })
      if (!reply.ok && viewId) {
        owners.delete(viewId)
        bridges.delete(viewId)
      }
      return reply
    }
    if (owners.get(action.viewId) !== event.sender.id) return { ok: false, reason: "view-closed" }
    if (action.action === "bounds") {
      bounds.set(action.viewId, action.bounds)
      return host.setBounds(action.viewId, action.bounds)
    }
    if (action.action === "tool-update") {
      const state = host.stateOf(action.viewId)
      if (!state) return { ok: false, reason: "view-closed" }
      bridges.get(action.viewId)?.deliver(action.tool)
      return { ok: true, viewId: action.viewId, view: state }
    }
    if (action.action === "dismiss-notice") return host.dismissNotice(action.viewId)
    return host.close(action.viewId)
  }

  ipcMain.handle("mcp-view-act", act)
  return host
}
