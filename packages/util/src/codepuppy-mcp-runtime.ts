// MCP 2026 runtime bridge (DESIGN-mcp-2026-extensions §4.4/§4.5/§4.9, orchestrator ruling #1886 r2 Option B).
// Each engine Location publishes what the desktop host may ask of its MCP connections; the sidecar relays requests from
// main over its parentPort and forwards the events. Payloads are plain data; nothing here carries a credential.
import type { RemoteSkillRef } from "./codepuppy-skill-consent.js"

export type McpTaskStatus = "working" | "input_required" | "completed" | "failed" | "cancelled"
export type McpTaskOwner = { serverKey: string; taskId: string; sessionID: string; messageID: string; toolCallID: string }
/** What a tool card shows for one background task: the tracker's projection, without the stored answers or full result. */
export type McpTaskView = {
  owner: McpTaskOwner
  status: McpTaskStatus
  statusMessage?: string
  transport: "connected" | "reconnecting" | "needs-auth"
  cancelRequested: boolean
  revision: number
  presentation: {
    title: string
    serverName: string
    progress?: { completed: number; total: number }
    resultSummary?: string
    artifacts?: { name: string; uri: string }[]
  }
  inputError?: string
  /** The server has no such task any more; what became of it is not known. Its status is `failed`. */
  lost?: true
  /** How often the server refused to cancel the task although it has it. The task goes on; it can be asked for again. */
  cancelRefusals?: number
}
/** The view an App request comes from: the card that opened it, in its session (§4.5). */
export type McpAppCallOwner = { serverKey: string; sessionID: string; toolCallID: string }
/** `ui/update-model-context`: untrusted data for the session's next user turn; the latest value replaces the earlier one. */
export type McpAppModelContext = { content?: unknown; structuredContent?: unknown }
export type McpUiResourceRead = {
  html: string
  title?: string
  serverName: string
  csp?: { connectDomains?: unknown; resourceDomains?: unknown }
}

/** One Location's MCP surface for the desktop host. Every call is bound to a connection this Location owns. */
export interface McpLocationRuntime {
  readonly directory: string
  /** Whether the service of this server confirmed that it took back what the last sign-out logged out of. */
  isTakenBack(server: string): Promise<boolean>
  readonly tasks: {
    list(sessionID: string): Promise<McpTaskView[]>
    /** Accepted is not ended: the card keeps following the task until the server reports its terminal status. */
    cancel(owner: McpTaskOwner): Promise<void>
  }
  readonly apps: {
    /** The `ui://` view declared by a listed tool of this server, with the server's identity; undefined when none. */
    toolView(server: string, tool: string): Promise<{ serverKey: string; resourceUri: `ui://${string}` } | undefined>
    resource(serverKey: string, uri: `ui://${string}`): Promise<McpUiResourceRead | undefined>
    /** Raw `icons` of each listed tool of this server; only the host's safe-icon entry may make them displayable (§4.6). */
    toolIcons(server: string): Promise<Record<string, readonly unknown[]>>
    toolVisibility(serverKey: string, name: string): Promise<readonly ("model" | "app")[] | undefined>
    /** Goes through the same permission path as the model's call of this tool, in the owner's session. */
    callTool(owner: McpAppCallOwner, name: string, args: Record<string, unknown>, signal: AbortSignal): Promise<unknown>
    readResource(serverKey: string, uri: string, signal: AbortSignal): Promise<unknown>
  }
  /** Stores (or with `undefined` clears) one view's context for its session's next user turn. */
  modelContext(owner: { sessionID: string; viewId: string }, context: McpAppModelContext | undefined): Promise<void>
  readonly skills: {
    /** Reads a dynamic skill's root `SKILL.md` bytes for the consent preview; undefined when this Location cannot. */
    readRoot(ref: RemoteSkillRef): Promise<Uint8Array | undefined>
  }
}

export type McpRuntimeEvent =
  | { type: "mcp.task.changed"; directory: string; task: McpTaskView }
  /** A server connection of this Location closed; its App views close with it (§5.3). */
  | { type: "mcp.server.closed"; directory: string; serverKey: string }
  /** The Location was disposed; every App view bound to it closes. */
  | { type: "mcp.location.closed"; directory: string }

type Slot = { runtimes: Map<string, McpLocationRuntime>; listeners: Set<(event: McpRuntimeEvent) => void> }
const slotKey = Symbol.for("codepuppy.mcp.runtime")
function slot(): Slot {
  const target = globalThis as { [slotKey]?: Slot }
  return (target[slotKey] ??= { runtimes: new Map(), listeners: new Set() })
}

/** Registers a Location's runtime; the returned function removes it only if it is still the registered one. */
export function publishMcpRuntime(runtime: McpLocationRuntime): () => void {
  const { runtimes } = slot()
  runtimes.set(runtime.directory, runtime)
  return () => {
    if (runtimes.get(runtime.directory) === runtime) runtimes.delete(runtime.directory)
  }
}
export function mcpRuntimes(): McpLocationRuntime[] {
  return Array.from(slot().runtimes.values())
}
export function emitMcpRuntimeEvent(event: McpRuntimeEvent) {
  for (const listener of slot().listeners) {
    try {
      listener(event)
    } catch {
      /* A host listener never breaks the engine. */
    }
  }
}
export function onMcpRuntimeEvent(listener: (event: McpRuntimeEvent) => void): () => void {
  const { listeners } = slot()
  listeners.add(listener)
  return () => listeners.delete(listener)
}
