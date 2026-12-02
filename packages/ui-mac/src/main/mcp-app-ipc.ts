import { BrowserWindow, ipcMain, type IpcMainInvokeEvent } from "electron"
import type { McpViewReply, McpViewState } from "../shared/mcp-app"
import { createMcpAppBridge, type McpAppServices } from "./mcp-app-bridge"
import { createMcpAppHost, parseMcpViewAction, type McpAppCarrier } from "./mcp-app-host"

const PROTOCOL_VERSION = "2026-01-26"
/**
 * Main↔renderer wiring for MCP App views (§4.5 McpViewAction). Each view belongs to the renderer that
 * opened it; other renderers cannot move, dismiss or close it.
 */
export function registerMcpViewIpc(deps: { carrier: McpAppCarrier; services: McpAppServices; isAppRenderer(id: number): boolean }) {
  const owners = new Map<string, number>()
  const bounds = new Map<string, { width: number; height: number }>()
  const host = createMcpAppHost(deps.carrier, (view: McpViewState) => {
    const id = owners.get(view.viewId)
    for (const win of BrowserWindow.getAllWindows()) if (win.webContents.id === id) win.webContents.send("mcp-view-changed", view)
    if (view.status === "closed") { owners.delete(view.viewId); bounds.delete(view.viewId) }
  })

  async function act(event: IpcMainInvokeEvent, raw: unknown): Promise<McpViewReply> {
    if (!deps.isAppRenderer(event.sender.id)) return { ok: false, reason: "denied" }
    const action = parseMcpViewAction(raw)
    if (!action) return { ok: false, reason: "invalid-resource" }
    if (action.action === "open") {
      const resource = await deps.services.resource(action.owner, action.resourceUri).catch(() => undefined)
      if (!resource) return { ok: false, reason: "connection-closed" }
      let viewId = ""
      const reply = await host.open({
        owner: action.owner, resourceUri: action.resourceUri, title: resource.title ?? action.resourceUri, serverName: resource.serverName,
        html: resource.html, csp: resource.csp,
        bridge: (send) => createMcpAppBridge({
          owner: action.owner, services: deps.services, send,
          host: {
            protocolVersion: PROTOCOL_VERSION,
            hostInfo: { name: "Code Puppy", version: "1" },
            hostContext: () => ({}),
            maxSize: () => bounds.get(viewId) ?? { width: 0, height: 0 },
            resize: () => {},
          },
        }),
      })
      if (reply.ok) { viewId = reply.viewId; owners.set(reply.viewId, event.sender.id) }
      return reply
    }
    if (owners.get(action.viewId) !== event.sender.id) return { ok: false, reason: "view-closed" }
    if (action.action === "bounds") {
      bounds.set(action.viewId, { width: action.bounds.width, height: action.bounds.height })
      return host.setBounds(action.viewId, action.bounds)
    }
    if (action.action === "dismiss-notice") return host.dismissNotice(action.viewId)
    return host.close(action.viewId)
  }

  ipcMain.handle("mcp-view-act", act)
  return host
}
