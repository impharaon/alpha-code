import { BrowserWindow, ipcMain, nativeTheme } from "electron"
import type { McpTaskOwner, McpTaskView } from "@opencode/util/codepuppy-mcp-runtime"
import type { McpSkillConsentAction } from "../shared/mcp-extension-views"
import { mcpAppBindingKey, mcpToolIconsOf } from "./mcp-app-services"
import type { createMcpRuntimeClient } from "../../../ext/host/main/mcp-runtime-message"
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

/** Renderer ↔ main for the consent bar, task cards and the tool card's view trigger (design §4.9). */
export function registerMcpIpc(deps: {
  isAppRenderer(id: number): boolean
  consents: Pick<ReturnType<typeof createMcpSkillConsentHost>, "list" | "act" | "subscribe">
  runtime: () => Runtime | undefined
  onTaskChange: (listener: (event: { type: string; task?: McpTaskView }) => void) => () => void
  /** (directory, serverKey) pairs resolved from a project's tool card; a view opens only for one of these. */
  appBindings: Set<string>
}) {
  const broadcast = (channel: string, payload?: unknown) => {
    for (const win of BrowserWindow.getAllWindows()) if (deps.isAppRenderer(win.webContents.id)) win.webContents.send(channel, payload)
  }
  deps.consents.subscribe(() => broadcast("mcp-skill-consents-changed"))
  deps.onTaskChange((event) => {
    if (event.type === "mcp.task.changed" && event.task) broadcast("mcp-task-changed", event.task)
  })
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
    if (view) deps.appBindings.add(mcpAppBindingKey(raw.directory, view.serverKey))
    return view
  })
  ipcMain.handle("mcp-tool-icons", async (event, raw: unknown) => {
    const live = deps.runtime()
    if (!allowed(event.sender.id) || !live || !record(raw) || !text(raw.directory) || !text(raw.server)) return {}
    const icons = await live.request({ op: "apps.toolIcons", directory: raw.directory, server: raw.server }).catch(() => ({}))
    return mcpToolIconsOf(raw.server, icons, nativeTheme.shouldUseDarkColors ? "dark" : "light")
  })
}
