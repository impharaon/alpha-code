import type { McpAppCallOwner, McpAppModelContext, McpLocationRuntime, McpRuntimeEvent, McpTaskOwner } from "@opencode/util/codepuppy-mcp-runtime"
import type { RemoteSkillRef } from "@opencode/util/codepuppy-skill-consent"

// Orchestrator ruling #1886 r2 (Option B): main reaches the engine Locations' MCP runtimes through the sidecar's parentPort.
// Plain data only; the sidecar resolves each request against the runtimes the engine published (util codepuppy-mcp-runtime).

export type McpRuntimeRequest =
  | { op: "tasks.list"; sessionID: string }
  | { op: "tasks.cancel"; owner: McpTaskOwner }
  | { op: "servers.isTakenBack"; directory: string; server: string }
  | { op: "apps.toolView"; directory: string; server: string; tool: string }
  | { op: "apps.resource"; directory: string; serverKey: string; uri: `ui://${string}` }
  | { op: "apps.toolIcons"; directory: string; server: string }
  | { op: "apps.toolVisibility"; directory: string; serverKey: string; name: string }
  | { op: "apps.callTool"; directory: string; owner: McpAppCallOwner; name: string; args: Record<string, unknown> }
  | { op: "apps.modelContext"; directory: string; sessionID: string; viewId: string; context: McpAppModelContext | undefined }
  | { op: "apps.readResource"; directory: string; serverKey: string; uri: string }
  | { op: "skills.readRoot"; ref: RemoteSkillRef }
export type McpRuntimeMainMessage =
  | { type: "codepuppy.mcp-runtime.request"; id: number; request: McpRuntimeRequest }
  | { type: "codepuppy.mcp-runtime.abort"; id: number }
export type McpRuntimeSidecarMessage =
  | { type: "codepuppy.mcp-runtime.reply"; id: number; ok: true; value: unknown }
  | { type: "codepuppy.mcp-runtime.reply"; id: number; ok: false; detail: string }
  | { type: "codepuppy.mcp-runtime.event"; event: McpRuntimeEvent }

const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const message = (error: unknown) => (error instanceof Error ? error.message : String(error))

/** Main side, one per sidecar generation. Exiting answers every waiter with an error, never with a fake result. */
export function createMcpRuntimeClient(post: (message: McpRuntimeMainMessage) => void, onEvent: (event: McpRuntimeEvent) => void) {
  const pending = new Map<number, { resolve(value: unknown): void; reject(error: Error): void }>()
  let next = 0
  let closed = false
  return {
    request<T = unknown>(request: McpRuntimeRequest, signal?: AbortSignal): Promise<T> {
      return new Promise<T>((resolve, reject) => {
        if (closed) return reject(new Error("The engine is not running."))
        if (signal?.aborted) return reject(new Error("aborted"))
        const id = ++next
        const abort = () => {
          if (!pending.delete(id)) return
          reject(new Error("aborted"))
          try {
            post({ type: "codepuppy.mcp-runtime.abort", id })
          } catch {
            /* An exited generation has nothing left to stop. */
          }
        }
        signal?.addEventListener("abort", abort, { once: true })
        pending.set(id, {
          resolve: (value) => {
            signal?.removeEventListener("abort", abort)
            resolve(value as T)
          },
          reject: (error) => {
            signal?.removeEventListener("abort", abort)
            reject(error)
          },
        })
        try {
          post({ type: "codepuppy.mcp-runtime.request", id, request })
        } catch (error) {
          pending.get(id)?.reject(new Error(message(error)))
          pending.delete(id)
        }
      })
    },
    receive(value: unknown): boolean {
      if (!record(value)) return false
      if (value.type === "codepuppy.mcp-runtime.event") {
        const event = value.event
        const known =
          record(event) &&
          typeof event.directory === "string" &&
          (event.type === "mcp.task.changed" ||
            event.type === "mcp.location.closed" ||
            (event.type === "mcp.server.closed" && typeof event.serverKey === "string"))
        if (known) onEvent(event as McpRuntimeEvent)
        return true
      }
      if (value.type !== "codepuppy.mcp-runtime.reply" || typeof value.id !== "number") return false
      const waiter = pending.get(value.id)
      pending.delete(value.id)
      if (value.ok === true) waiter?.resolve(value.value)
      else waiter?.reject(new Error(typeof value.detail === "string" ? value.detail : "The engine could not answer."))
      return true
    },
    close() {
      closed = true
      for (const waiter of pending.values()) waiter.reject(new Error("The engine stopped."))
      pending.clear()
    },
  }
}

/** Sidecar side: answers main from the published runtimes and forwards their events. */
export function serveMcpRuntime(input: {
  runtimes: () => McpLocationRuntime[]
  subscribe: (listener: (event: McpRuntimeEvent) => void) => () => void
  post: (message: McpRuntimeSidecarMessage) => void
}) {
  const running = new Map<number, AbortController>()
  const send = (value: McpRuntimeSidecarMessage) => {
    try {
      input.post(value)
    } catch {
      /* A stopped parent cannot receive. */
    }
  }
  const unsubscribe = input.subscribe((event) => send({ type: "codepuppy.mcp-runtime.event", event }))
  const at = (directory: string) => {
    const runtime = input.runtimes().find((item) => item.directory === directory)
    if (!runtime) throw new Error("That project is not open in the engine.")
    return runtime
  }
  async function answer(request: McpRuntimeRequest, signal: AbortSignal): Promise<unknown> {
    switch (request.op) {
      case "tasks.list":
        return (await Promise.all(input.runtimes().map((runtime) => runtime.tasks.list(request.sessionID)))).flat()
      case "tasks.cancel": {
        // The task belongs to exactly one Location's tracker; the others do not know it.
        let last: unknown = new Error("Unknown MCP task")
        for (const runtime of input.runtimes()) {
          try {
            return await runtime.tasks.cancel(request.owner)
          } catch (error) {
            last = error
          }
        }
        throw last
      }
      case "servers.isTakenBack":
        return at(request.directory).isTakenBack(request.server)
      case "apps.toolView":
        return at(request.directory).apps.toolView(request.server, request.tool)
      case "apps.toolIcons":
        return at(request.directory).apps.toolIcons(request.server)
      case "apps.resource":
        return at(request.directory).apps.resource(request.serverKey, request.uri)
      case "apps.toolVisibility":
        return at(request.directory).apps.toolVisibility(request.serverKey, request.name)
      case "apps.callTool":
        return at(request.directory).apps.callTool(request.owner, request.name, request.args, signal)
      case "apps.modelContext":
        return at(request.directory).modelContext({ sessionID: request.sessionID, viewId: request.viewId }, request.context)
      case "apps.readResource":
        return at(request.directory).apps.readResource(request.serverKey, request.uri, signal)
      case "skills.readRoot":
        for (const runtime of input.runtimes()) {
          const bytes = await runtime.skills.readRoot(request.ref).catch(() => undefined)
          if (bytes) return bytes
        }
        return undefined
    }
  }
  return {
    receive(value: unknown): boolean {
      if (!record(value)) return false
      if (value.type === "codepuppy.mcp-runtime.abort") {
        if (typeof value.id === "number") running.get(value.id)?.abort()
        return true
      }
      if (value.type !== "codepuppy.mcp-runtime.request" || typeof value.id !== "number" || !record(value.request)) return false
      const id = value.id
      const controller = new AbortController()
      running.set(id, controller)
      void answer(value.request as McpRuntimeRequest, controller.signal)
        .then(
          (result) => send({ type: "codepuppy.mcp-runtime.reply", id, ok: true, value: result }),
          (error) => send({ type: "codepuppy.mcp-runtime.reply", id, ok: false, detail: message(error) }),
        )
        .finally(() => running.delete(id))
      return true
    },
    close() {
      unsubscribe()
      for (const controller of running.values()) controller.abort()
      running.clear()
    },
  }
}
