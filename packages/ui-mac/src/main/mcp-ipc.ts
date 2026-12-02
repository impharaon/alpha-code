import { BrowserWindow, ipcMain } from "electron"
import type { McpTaskOwner, McpTaskView, McpUiResourceRead } from "@opencode/util/codepuppy-mcp-runtime"
import type { McpSkillConsentAction } from "../shared/mcp-extension-views"
import type { McpAppServices } from "./mcp-app-bridge"
import type { createMcpRuntimeClient, McpRuntimeRequest } from "./mcp-runtime-message"
import type { createMcpSkillConsentHost } from "./mcp-skill-consent-host"

type Runtime = Pick<ReturnType<typeof createMcpRuntimeClient>, "request">
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const text = (value: unknown): value is string => typeof value === "string" && value.length > 0

function parseRef(value: unknown) {
  if (!record(value) || !text(value.serverKey) || !text(value.uri) || !record(value.scope)) return
  if (value.scope.kind === "global") return { scope: { kind: "global" as const }, serverKey: value.serverKey, uri: value.uri }
  if (value.scope.kind === "project" && text(value.scope.projectKey))
    return { scope: { kind: "project" as const, projectKey: value.scope.projectKey }, serverKey: value.serverKey, uri: value.uri }
}

export function parseMcpSkillConsentAction(value: unknown): McpSkillConsentAction | undefined {
  if (!record(value)) return
  const ref = parseRef(value.ref)
  if (!ref) return
  if (value.action === "preview") return { action: "preview", ref }
  if (value.action !== "decide" || (value.decision !== "allow" && value.decision !== "not-now")) return
  if (typeof value.expectedSha256 !== "string" || !/^[0-9a-f]{64}$/.test(value.expectedSha256) || !Number.isSafeInteger(value.expectedRevision)) return
  return { action: "decide", ref, expectedSha256: value.expectedSha256, expectedRevision: value.expectedRevision as number, decision: value.decision }
}

export function parseMcpTaskOwner(value: unknown): McpTaskOwner | undefined {
  if (!record(value)) return
  const { serverKey, taskId, sessionID, messageID, toolCallID } = value
  if (!text(serverKey) || !text(taskId) || !text(sessionID) || typeof messageID !== "string" || typeof toolCallID !== "string") return
  return { serverKey, taskId, sessionID, messageID, toolCallID }
}

/**
 * App services over the runtime relay (§4.5 R-D). A view is opened from a tool card whose project main resolved, so each
 * serverKey is bound to that project's Location; a serverKey never seen through a tool card reaches nothing.
 */
export function createMcpAppServices(runtime: () => Runtime | undefined, directories: ReadonlyMap<string, string>): McpAppServices {
  const ask = <T>(serverKey: string, request: (directory: string) => McpRuntimeRequest, signal?: AbortSignal) => {
    const directory = directories.get(serverKey)
    const live = runtime()
    if (!directory || !live) return Promise.reject(new Error("This MCP server is no longer connected."))
    return live.request<T>(request(directory), signal)
  }
  return {
    resource: (owner, uri) => ask<McpUiResourceRead | undefined>(owner.serverKey, (directory) => ({ op: "apps.resource", directory, serverKey: owner.serverKey, uri })),
    toolVisibility: (serverKey, name) =>
      ask<readonly ("model" | "app")[] | undefined>(serverKey, (directory) => ({ op: "apps.toolVisibility", directory, serverKey, name })),
    callTool: (serverKey, name, args, signal) => ask(serverKey, (directory) => ({ op: "apps.callTool", directory, serverKey, name, args }), signal),
    readResource: (serverKey, uri, signal) => ask(serverKey, (directory) => ({ op: "apps.readResource", directory, serverKey, uri }), signal),
    // The host does not advertise model-context updates (hostCapabilities); nothing consumes them yet.
    setModelContext: () => {},
  }
}

/** Renderer ↔ main for the consent bar, task cards and the tool card's view trigger (design §4.9). */
export function registerMcpIpc(deps: {
  isAppRenderer(id: number): boolean
  consents: Pick<ReturnType<typeof createMcpSkillConsentHost>, "list" | "act" | "subscribe">
  runtime: () => Runtime | undefined
  onTaskChange: (listener: (event: { directory: string; task: McpTaskView }) => void) => () => void
  /** serverKey → project directory, filled when a tool card resolves its view; read by the App services. */
  appDirectories: Map<string, string>
}) {
  const broadcast = (channel: string, payload?: unknown) => {
    for (const win of BrowserWindow.getAllWindows()) if (deps.isAppRenderer(win.webContents.id)) win.webContents.send(channel, payload)
  }
  deps.consents.subscribe(() => broadcast("mcp-skill-consents-changed"))
  deps.onTaskChange((event) => broadcast("mcp-task-changed", event.task))
  const allowed = (id: number) => deps.isAppRenderer(id)

  ipcMain.handle("mcp-skill-consents", (event) => (allowed(event.sender.id) ? deps.consents.list() : []))
  ipcMain.handle("mcp-skill-consent-act", (event, raw: unknown) => {
    const action = allowed(event.sender.id) ? parseMcpSkillConsentAction(raw) : undefined
    return action ? deps.consents.act(action) : { ok: false, reason: "integrity-error" }
  })
  ipcMain.handle("mcp-tasks", async (event, sessionID: unknown) => {
    const live = deps.runtime()
    if (!allowed(event.sender.id) || !text(sessionID) || !live) return []
    return live.request<McpTaskView[]>({ op: "tasks.list", sessionID }).catch(() => [])
  })
  ipcMain.handle("mcp-task-cancel", async (event, raw: unknown) => {
    const owner = allowed(event.sender.id) ? parseMcpTaskOwner(raw) : undefined
    const live = deps.runtime()
    if (!owner || !live) return { ok: false }
    return live.request({ op: "tasks.cancel", owner }).then(() => ({ ok: true }), () => ({ ok: false }))
  })
  ipcMain.handle("mcp-tool-view", async (event, raw: unknown) => {
    const live = deps.runtime()
    if (!allowed(event.sender.id) || !live || !record(raw) || !text(raw.directory) || !text(raw.server) || !text(raw.tool)) return undefined
    const view = await live
      .request<{ serverKey: string; resourceUri: `ui://${string}` } | undefined>({ op: "apps.toolView", directory: raw.directory, server: raw.server, tool: raw.tool })
      .catch(() => undefined)
    if (view) deps.appDirectories.set(view.serverKey, raw.directory)
    return view
  })
}
