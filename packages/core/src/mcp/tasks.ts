// north-star:codepuppy-owned
// MCP Tasks (SEP-2663, `io.modelcontextprotocol/tasks`): DESIGN-mcp-2026-extensions §4.4, §4.9, §5.2.
export * as McpTasks from "./tasks.js"

import type { ElicitResult } from "@modelcontextprotocol/client"
import z from "zod"

export const EXTENSION = "io.modelcontextprotocol/tasks"
/** Where the controlled client patch puts a decoded `resultType:"task"` handle on a `tools/call` result. */
export const TASK_RESULT = Symbol.for("codepuppy.mcp.task")

export type TaskStatus = "working" | "input_required" | "completed" | "failed" | "cancelled"
const terminal = new Set<TaskStatus>(["completed", "failed", "cancelled"])
export const isTerminal = (status: TaskStatus) => terminal.has(status)

const TaskHeadFields = {
  taskId: z.string().min(1),
  status: z.enum(["working", "input_required", "completed", "failed", "cancelled"]),
  statusMessage: z.string().optional(),
  createdAt: z.string(),
  lastUpdatedAt: z.string(),
  ttlMs: z.number().int().nonnegative().max(Number.MAX_SAFE_INTEGER).nullable(),
  pollIntervalMs: z.number().int().nonnegative().max(Number.MAX_SAFE_INTEGER).optional(),
}
export const TaskHeadSchema = z.object(TaskHeadFields)
export type TaskHead = z.infer<typeof TaskHeadSchema>

const InputRequestSchema = z.object({ method: z.string(), params: z.record(z.string(), z.unknown()).optional() })
const CallToolResultSchema = z.object({ content: z.array(z.unknown()), isError: z.boolean().optional() }).catchall(z.unknown())
const RpcFailureSchema = z.object({ code: z.number(), message: z.string(), data: z.unknown().optional() })
export const GetTaskResultSchema = z.discriminatedUnion("status", [
  z.object({ ...TaskHeadFields, status: z.literal("working") }),
  z.object({ ...TaskHeadFields, status: z.literal("input_required"), inputRequests: z.record(z.string(), InputRequestSchema) }),
  z.object({ ...TaskHeadFields, status: z.literal("completed"), result: CallToolResultSchema }),
  z.object({ ...TaskHeadFields, status: z.literal("failed"), error: RpcFailureSchema }),
  z.object({ ...TaskHeadFields, status: z.literal("cancelled") }),
])
export type DetailedTask = z.infer<typeof GetTaskResultSchema>
export type TerminalTask = Extract<DetailedTask, { status: "completed" | "failed" | "cancelled" }>
export const TaskAckSchema = z.object({}).catchall(z.unknown())

export type TaskOwner = {
  serverKey: string
  taskId: string
  sessionID: string
  messageID: string
  toolCallID: string
}
export type TaskCardPresentation = {
  title: string
  serverName: string
  progress?: { completed: number; total: number }
  resultSummary?: string
  artifacts?: { name: string; uri: string }[]
}
export type TaskTracking = {
  owner: TaskOwner
  task: DetailedTask
  presentation: TaskCardPresentation
  transport: "connected" | "reconnecting" | "needs-auth"
  cancelRequested: boolean
  revision: number
  /** A request the client cannot honour (an undeclared capability); shown on the card, the task keeps running. */
  inputError?: string
}
export type McpTaskFinished = { type: "mcp.task.finished"; owner: TaskOwner; task: TerminalTask }
/** An input request the client can never answer as sent (malformed parameters): shown once, not retried. */
export class InputProtocolError extends Error {}

/** The task methods of one live connection. */
export interface TaskWire {
  readonly get: (taskId: string, signal: AbortSignal) => Promise<DetailedTask>
  readonly update: (taskId: string, inputResponses: Record<string, ElicitResult>) => Promise<void>
  readonly cancel: (taskId: string) => Promise<void>
}

export interface TrackerInput {
  /** The current connection for the owner's server, or undefined while it is away (the handle is kept). */
  readonly wire: (tracking: TaskTracking) => TaskWire | undefined
  /** The existing elicitation entry (plugin hooks, then the native form), with the owner fixed at creation. */
  readonly elicit: (input: { server: string; params: Record<string, unknown>; owner: TaskOwner; signal: AbortSignal }) => Promise<ElicitResult>
  /** Publishes the durable terminal event; called once per (sessionID, serverKey, taskId). */
  readonly finished: (event: McpTaskFinished) => Promise<void>
  readonly changed?: (tracking: TaskTracking) => void
  readonly sleep?: (ms: number, signal: AbortSignal) => Promise<void>
  /** Poll cadence when the server gives no pollIntervalMs; failures back off from here. */
  readonly basePollMs?: number
}

export interface McpTaskTracker {
  track(owner: TaskOwner, seed: TaskHead, presentation: TaskCardPresentation): Promise<void>
  get(owner: TaskOwner): Promise<TaskTracking>
  list(input: { sessionID?: string; serverKey?: string }): Promise<TaskTracking[]>
  reply(owner: TaskOwner, inputKey: string, response: ElicitResult): Promise<void>
  cancel(owner: TaskOwner): Promise<void>
  close(): void
}

const handleKey = (owner: Pick<TaskOwner, "serverKey" | "taskId">) => JSON.stringify([owner.serverKey, owner.taskId])

const defaultSleep = (ms: number, signal: AbortSignal) =>
  new Promise<void>((resolve) => {
    if (signal.aborted) return resolve()
    const timer = setTimeout(done, ms)
    function done() {
      clearTimeout(timer)
      signal.removeEventListener("abort", done)
      resolve()
    }
    signal.addEventListener("abort", done, { once: true })
  })

/** Progress only when the server gives a finite, unit-bearing completion count; otherwise indeterminate. */
export function progressOf(meta: unknown): TaskCardPresentation["progress"] {
  if (!meta || typeof meta !== "object") return undefined
  const { completed, total } = meta as { completed?: unknown; total?: unknown }
  return typeof completed === "number" && typeof total === "number" && Number.isFinite(completed) && Number.isFinite(total) && total > 0 && completed >= 0 && completed <= total
    ? { completed, total }
    : undefined
}

export function makeTracker(input: TrackerInput): McpTaskTracker {
  const sleep = input.sleep ?? defaultSleep
  const base = input.basePollMs ?? 1_000
  const handles = new Map<string, TaskTracking>()
  const loops = new Map<string, AbortController>()
  const asked = new Set<string>()
  const published = new Set<string>()
  // Open input cards per task: a task that ends closes them (nothing is left for the user to answer).
  const inputs = new Map<string, Set<AbortController>>()
  const root = new AbortController()

  const notify = (tracking: TaskTracking, next: Partial<TaskTracking>) => {
    Object.assign(tracking, next, { revision: tracking.revision + 1 })
    input.changed?.(tracking)
  }

  const finish = async (tracking: TaskTracking, task: TerminalTask) => {
    const key = JSON.stringify([tracking.owner.sessionID, tracking.owner.serverKey, tracking.owner.taskId])
    if (published.has(key)) return
    published.add(key)
    await input.finished({ type: "mcp.task.finished", owner: tracking.owner, task }).catch((error) => {
      // Not acknowledged: forget it so the next observation retries the same terminal event.
      published.delete(key)
      throw error
    })
  }

  // Each input request gets its own lifetime: the card never holds the poll loop or a cancel behind it.
  const answer = (tracking: TaskTracking, inputKey: string, request: z.infer<typeof InputRequestSchema>) => {
    const key = JSON.stringify([tracking.owner.serverKey, tracking.owner.taskId, inputKey])
    if (asked.has(key)) return
    asked.add(key)
    if (request.method !== "elicitation/create") {
      // Sampling and roots were never declared for tasks: a protocol error, not something to fulfil or fake.
      notify(tracking, { inputError: `The server asked for "${request.method}", which this client did not declare; the request was not answered.` })
      return
    }
    const controller = new AbortController()
    const stop = () => controller.abort()
    root.signal.addEventListener("abort", stop, { once: true })
    const open = inputs.get(handleKey(tracking.owner)) ?? new Set<AbortController>()
    inputs.set(handleKey(tracking.owner), open)
    open.add(controller)
    void input
      .elicit({ server: tracking.presentation.serverName, params: request.params ?? {}, owner: tracking.owner, signal: controller.signal })
      .then((response) => reply(tracking.owner, inputKey, response))
      .catch((error) => {
        if (error instanceof InputProtocolError) return notify(tracking, { inputError: error.message })
        // The answer did not reach the server; the same inputKey may be asked and resent later.
        asked.delete(key)
      })
      .finally(() => {
        root.signal.removeEventListener("abort", stop)
        open.delete(controller)
      })
  }

  const closeInputs = (tracking: TaskTracking) => {
    const open = inputs.get(handleKey(tracking.owner))
    inputs.delete(handleKey(tracking.owner))
    for (const controller of open ?? []) controller.abort()
  }

  const poll = async (tracking: TaskTracking, signal: AbortSignal) => {
    let failures = 0
    while (!signal.aborted) {
      const wait = failures > 0 ? Math.min(base * 2 ** failures, 60_000) : (tracking.task.pollIntervalMs ?? base)
      await sleep(wait, signal)
      if (signal.aborted) return
      const wire = input.wire(tracking)
      if (!wire) {
        failures += 1
        if (tracking.transport !== "reconnecting") notify(tracking, { transport: "reconnecting" })
        continue
      }
      const task = await wire.get(tracking.owner.taskId, signal).catch(() => undefined)
      if (signal.aborted) return
      if (!task) {
        // A network timeout is not a failed task: keep the handle and try again.
        failures += 1
        if (tracking.transport !== "reconnecting") notify(tracking, { transport: "reconnecting" })
        continue
      }
      failures = 0
      notify(tracking, {
        task,
        transport: "connected",
        ...(task.status === "completed" ? { presentation: { ...tracking.presentation, ...summarize(task) } } : {}),
      })
      if (task.status === "input_required")
        for (const [inputKey, request] of Object.entries(task.inputRequests)) answer(tracking, inputKey, request)
      if (!isTerminal(task.status)) continue
      closeInputs(tracking)
      // Stop only once the terminal event is recorded; a failed publish re-reads the task and tries again.
      if (await finish(tracking, task as TerminalTask).then(() => true, () => false)) return
      failures += 1
    }
  }

  const reply = async (owner: TaskOwner, inputKey: string, response: ElicitResult) => {
    const tracking = handles.get(handleKey(owner))
    if (!tracking || tracking.owner.sessionID !== owner.sessionID) throw new Error("Unknown MCP task")
    const wire = input.wire(tracking)
    if (!wire) throw new Error(`MCP server "${tracking.presentation.serverName}" is not connected`)
    await wire.update(owner.taskId, { [inputKey]: response })
  }

  return {
    track: async (owner, seed, presentation) => {
      const key = handleKey(owner)
      if (handles.has(key)) return
      // The creation handle carries no result or inputRequests: it stands as "working" until the first tasks/get.
      const tracking: TaskTracking = {
        owner,
        task: { ...seed, status: "working" },
        presentation,
        transport: "connected",
        cancelRequested: false,
        revision: 0,
      }
      handles.set(key, tracking)
      input.changed?.(tracking)
      const controller = new AbortController()
      root.signal.addEventListener("abort", () => controller.abort(), { once: true })
      loops.set(key, controller)
      void poll(tracking, controller.signal).finally(() => loops.delete(key))
    },
    get: async (owner) => {
      const tracking = handles.get(handleKey(owner))
      if (!tracking) throw new Error("Unknown MCP task")
      return tracking
    },
    list: async (filter) =>
      Array.from(handles.values()).filter(
        (tracking) =>
          (filter.sessionID === undefined || tracking.owner.sessionID === filter.sessionID) &&
          (filter.serverKey === undefined || tracking.owner.serverKey === filter.serverKey),
      ),
    reply,
    cancel: async (owner) => {
      const tracking = handles.get(handleKey(owner))
      if (!tracking) throw new Error("Unknown MCP task")
      if (isTerminal(tracking.task.status)) return
      const wire = input.wire(tracking)
      if (!wire) throw new Error(`MCP server "${tracking.presentation.serverName}" is not connected`)
      await wire.cancel(owner.taskId)
      // Accepted, not ended: keep polling until the server reports the real terminal status.
      notify(tracking, { cancelRequested: true })
    },
    close: () => root.abort(),
  }
}

function summarize(task: Extract<DetailedTask, { status: "completed" }>): Partial<TaskCardPresentation> {
  const text = task.result.content.flatMap((part) =>
    part && typeof part === "object" && (part as { type?: unknown }).type === "text" ? [String((part as { text?: unknown }).text ?? "")] : [],
  )
  const artifacts = task.result.content.flatMap((part) => {
    if (!part || typeof part !== "object") return []
    const { type, uri, name } = part as { type?: unknown; uri?: unknown; name?: unknown }
    return type === "resource_link" && typeof uri === "string" ? [{ name: typeof name === "string" ? name : uri, uri }] : []
  })
  return {
    ...(text.length > 0 ? { resultSummary: text.join("\n").slice(0, 500) } : {}),
    ...(artifacts.length > 0 ? { artifacts } : {}),
  }
}

/** The model-facing text of a terminal task: background result data for the next user turn. */
export function finishedText(event: McpTaskFinished, serverName: string) {
  const head = `Background MCP task ${event.task.taskId} on "${serverName}" (tool call ${event.owner.toolCallID}) ended: ${event.task.status}.`
  if (event.task.status === "completed") {
    const text = event.task.result.content.flatMap((part) =>
      part && typeof part === "object" && (part as { type?: unknown }).type === "text" ? [String((part as { text?: unknown }).text ?? "")] : [],
    )
    const structured = event.task.result["structuredContent"]
    return [head, ...text, ...(structured === undefined ? [] : [JSON.stringify(structured)])].join("\n")
  }
  if (event.task.status === "failed") return `${head}\nError ${event.task.error.code}: ${event.task.error.message}`
  return head
}
