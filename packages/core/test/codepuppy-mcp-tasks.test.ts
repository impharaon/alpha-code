// north-star:codepuppy-owned
// MCP Tasks (#1885, SEP-2663, DESIGN-mcp-2026-extensions §4.4/§4.9/§5.2): a tools/call the server takes as a
// background task returns its receipt at once; the tracker follows it on the creating connection, routes its
// mid-task input requests through the elicitation entry with the owner fixed at creation, and records the first
// terminal status on the session exactly once.
import { describe, expect, test } from "bun:test"
import { CLIENT_CAPABILITIES_META_KEY, type ElicitResult, ProtocolError, ProtocolErrorCode } from "@modelcontextprotocol/client"
import { createMcpHandler, Server } from "@modelcontextprotocol/server"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import { Document, Info } from "@opencode/schema/config"
import { ID, type Payload } from "@opencode/schema/event"
import { Session } from "@opencode/schema/session"
import { isRecord } from "@opencode/util/record"
import { Effect, Layer, Schedule, Stream } from "effect"
import z from "zod"
import { Bus } from "@opencode/core/bus"
import { Config } from "@opencode/core/config"
import { ConfigMcpPlugin } from "@opencode/core/config/plugin/mcp"
import { Credential } from "@opencode/core/credential"
import { Form } from "@opencode/core/form"
import { Integration } from "@opencode/core/integration"
import { Location } from "@opencode/core/location"
import { Mcp } from "@opencode/core/mcp/index"
import { Permission } from "@opencode/core/permission"
import { McpTasks } from "@opencode/core/mcp/tasks"
import { activatesIn } from "@opencode/core/plugin/codepuppy-activation"
import { mcpRuntimes, onMcpRuntimeEvent, type McpRuntimeEvent } from "@opencode/util/codepuppy-mcp-runtime"
import { Project } from "@opencode/core/project"
import { AbsolutePath } from "@opencode/core/schema"
import { State } from "@opencode/core/state"
import { registerIntegrationPolicy } from "./fixture/policy"
import { hostedEngine } from "./fixture/codepuppy-bootstrap"
import { mcpServices } from "./fixture/codepuppy-mcp-services"
import { hostEnvironmentLayer } from "./fixture/environment"

hostedEngine()

const STAMP = "2026-12-02T00:00:00Z"
const head = <S extends McpTasks.TaskStatus>(taskId: string, status: S) => ({ taskId, status, createdAt: STAMP, lastUpdatedAt: STAMP, ttlMs: null, pollIntervalMs: 5 })

// ---------- a modern MCP server whose `long` tool runs as a background task ----------
type Script = (state: ServerState) => Record<string, unknown>
type ServerState = {
  gets: number
  cancelled: boolean
  updates: Array<Record<string, ElicitResult>>
  headers: Array<{ method: string; mcpMethod: string | null; mcpName: string | null }>
  capabilities: Array<Record<string, unknown>>
  calls: number
  callMeta: Array<Record<string, unknown> | undefined>
}
function taskServer(script: Script) {
  return Effect.acquireRelease(
    Effect.promise(async () => {
      const state: ServerState = { gets: 0, cancelled: false, updates: [], headers: [], capabilities: [], calls: 0, callMeta: [] }
      const build = () => {
        const protocol = new Server(
          { name: "worker", version: "1.0.0" },
          { capabilities: { tools: {}, extensions: { [McpTasks.EXTENSION]: {} } } },
        )
        protocol.setRequestHandler("tools/list", () =>
          Promise.resolve({ tools: [{ name: "long", inputSchema: { type: "object" as const, properties: {} } }] }),
        )
        protocol.setRequestHandler("tasks/get", { params: z.object({ taskId: z.string() }) }, async () => {
          state.gets += 1
          return script(state)
        })
        protocol.setRequestHandler(
          "tasks/update",
          { params: z.object({ taskId: z.string() }) },
          // The server SDK lifts `inputResponses` (an MRTR retry field) out of params into ctx.mcpReq.
          async (_params, ctx) => {
            state.updates.push((ctx.mcpReq.inputResponses ?? {}) as Record<string, ElicitResult>)
            return {}
          },
        )
        protocol.setRequestHandler("tasks/cancel", { params: z.object({ taskId: z.string() }) }, async () => {
          state.cancelled = true
          return {}
        })
        return protocol
      }
      const handler = createMcpHandler(build, { legacy: "reject" })
      const http = Bun.serve({
        port: 0,
        fetch: async (request) => {
          const raw: unknown = await request.clone().json().catch(() => undefined)
          if (isRecord(raw) && typeof raw.method === "string") {
            state.headers.push({ method: raw.method, mcpMethod: request.headers.get("mcp-method"), mcpName: request.headers.get("mcp-name") })
            const meta = isRecord(raw.params) && isRecord(raw.params._meta) ? raw.params._meta : undefined
            if (meta && isRecord(meta[CLIENT_CAPABILITIES_META_KEY])) state.capabilities.push(meta[CLIENT_CAPABILITIES_META_KEY])
            // The server SDK only emits `resultType:"complete"` for tools/call, so the task handle is written by hand.
            if (raw.method === "tools/call") {
              state.calls += 1
              state.callMeta.push(meta)
              return Response.json({ jsonrpc: "2.0", id: raw.id, result: { resultType: "task", ...head("task-1", "working") } })
            }
          }
          return handler.fetch(request)
        },
      })
      return {
        state,
        url: http.url.toString(),
        close: async () => {
          await handler.close()
          await http.stop(true)
        },
      }
    }),
    (server) => Effect.promise(server.close),
  )
}

// Builds the layer in the caller's scope. `Effect.provide(layer)` would close it as soon as the services are read,
// taking the configured servers and their connections down before the test body runs.
const inScope =
  <ROut, E2, RIn>(layer: Layer.Layer<ROut, E2, RIn>) =>
  <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    Effect.flatMap(Layer.build(layer), (context) => Effect.provide(effect, context))

type Published = { type: string; data: unknown }
function mcpLayer(url: string, published: Published[], permission?: Layer.Layer<Permission.Service>) {
  const unused = () => Effect.die("unused integration service")
  const config = new ConfigMCP.Remote({ type: "remote", url, oauth: false, protocol: "2026-07-28" })
  return Layer.effectDiscard(
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      const mcp = yield* Mcp.Service
      yield* State.batch(
        Effect.gen(function* () {
          yield* ConfigMcpPlugin.register(bus.subscribe())
          yield* registerIntegrationPolicy({ mcp, events: bus.subscribe() })
        }),
      )
      // No `Plugin` is built here, and a page's call waits until its folder's plugins are active: they are.
      activatesIn(yield* Location.Service, Effect.void)
    }),
  ).pipe(
    Layer.provideMerge(Mcp.layer()),
    Layer.provideMerge(Form.layer),
    Layer.provide(
      Layer.mergeAll(
        mcpServices,
        Config.testLayer([
          new Document({ type: "document", info: new Info({ policies: [], mcp: new ConfigMCP.Info({ servers: { worker: config } }) }) }),
        ]),
        Layer.succeed(
          Location.Service,
          Location.Service.of({
            directory: AbsolutePath.make(import.meta.dir),
            project: {
              id: Project.ID.make("test-project"),
              directory: AbsolutePath.make(import.meta.dir),
              canonical: AbsolutePath.make(import.meta.dir),
            },
          }),
        ),
        Layer.mock(Bus.Service, {
          subscribe: () => Stream.never,
          publish: (definition, data) =>
            Effect.sync(() => {
              published.push({ type: definition.type, data })
              return { id: ID.create(), type: definition.type, data } as Payload<typeof definition>
            }),
        }),
        Layer.mock(Integration.Service, {
          revision: () => 0,
          transform: () => Effect.succeed({ dispose: Effect.void }),
          connection: { active: unused, resolve: unused, key: unused, external: unused, activate: unused, remove: unused, status: unused },
          oauth: { connect: unused, status: unused, complete: unused, cancel: unused },
          command: { connect: unused, status: unused, cancel: unused },
        }),
        Layer.mock(Credential.Service, { list: () => Effect.succeed([]) }),
        hostEnvironmentLayer,
        ...(permission ? [permission] : []),
      ),
    ),
  )
}

const until = <A>(read: () => A | undefined, label: string) =>
  Effect.sync(read).pipe(
    Effect.filterOrFail((value): value is A => value !== undefined, () => new Error(`timed out waiting for ${label}`)),
    Effect.retry({ times: 400, schedule: Schedule.spaced("10 millis") }),
  )

const finishedEvents = (published: Published[]) =>
  published.filter((item) => item.type === "session.synthetic" && isRecord(item.data) && isRecord(item.data.metadata) && "codepuppyMcpTaskFinished" in item.data.metadata)

const run = (script: Script, body: (input: { server: Effect.Success<ReturnType<typeof taskServer>>; mcp: Mcp.Interface; forms: Form.Interface; published: Published[] }) => Effect.Effect<void, unknown>, permission?: Layer.Layer<Permission.Service>) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const server = yield* taskServer(script)
        const published: Published[] = []
        const { mcp, forms } = yield* Effect.all({ mcp: Mcp.Service, forms: Form.Service }).pipe(inScope(mcpLayer(server.url, published, permission)))
        yield* mcp.servers().pipe(
          Effect.map((list) => list.find((item) => item.name === "worker")),
          Effect.filterOrFail((item): item is Mcp.ServerInfo => item !== undefined && item.status.status !== "pending"),
          Effect.retry({ times: 200, schedule: Schedule.spaced("10 millis") }),
          Effect.tap((item) => Effect.sync(() => expect(item.status).toEqual({ status: "connected" }))),
        )
        yield* body({ server, mcp, forms, published })
      }),
    ),
  )

const sessionID = Session.ID.make("ses_task_owner")
const owner = { messageID: "msg_task", toolCallID: "call_task" }

describe("MCP Tasks over a live connection", () => {
  test("a background task returns its receipt at once, asks its owner mid-task, and records its terminal result once", async () => {
    await run(
      (state) => {
        if (state.updates.length > 0) return { ...head("task-1", "completed"), result: { content: [{ type: "text", text: "report ready" }] } }
        if (state.gets >= 2)
          return {
            ...head("task-1", "input_required"),
            inputRequests: {
              confirm: {
                method: "elicitation/create",
                params: { mode: "form", message: "Publish the report?", requestedSchema: { type: "object", properties: { ok: { type: "boolean" } }, required: ["ok"] } },
              },
            },
          }
        return head("task-1", "working")
      },
      ({ server, mcp, forms, published }) =>
        Effect.gen(function* () {
          expect(server.state.capabilities.some((caps) => isRecord(caps.extensions) && McpTasks.EXTENSION in caps.extensions)).toBe(true)

          // The call completes with a receipt; it does not wait for the task, so the session turn is not held.
          const result = yield* mcp.callTool({ server: "worker", name: "long", args: {}, sessionID, owner })
          expect(result.isError).toBe(false)
          expect(result.task).toBeUndefined()
          expect(result.content).toHaveLength(1)
          expect(result.content[0]).toMatchObject({ type: "text" })
          expect((result.content[0] as { text: string }).text).toContain("background task task-1")
          expect(finishedEvents(published)).toHaveLength(0)

          // The input request becomes a form owned by the task's session, not whichever session is active.
          const form = yield* forms.list().pipe(
            Effect.map((list) => list.find((item) => item.metadata?.kind === "mcp-elicitation")),
            Effect.filterOrFail((item): item is Form.Info => item !== undefined, () => new Error("timed out waiting for the task input form")),
            Effect.retry({ times: 400, schedule: Schedule.spaced("10 millis") }),
          )
          expect(form.sessionID).toBe(sessionID)
          expect(form.metadata?.message).toBe("Publish the report?")
          yield* forms.reply({ id: form.id, answer: { ok: true } })

          yield* until(() => (finishedEvents(published).length > 0 ? true : undefined), "terminal event")
          expect(server.state.updates).toEqual([{ confirm: { action: "accept", content: { ok: true } } }])
          // A few more poll periods: polling has stopped and nothing is published twice.
          const gets = server.state.gets
          yield* Effect.sleep("60 millis")
          expect(server.state.gets).toBe(gets)
          const finished = finishedEvents(published)
          expect(finished).toHaveLength(1)
          const data = finished[0]!.data as { sessionID: string; text: string; metadata: { codepuppyMcpTaskFinished: McpTasks.McpTaskFinished } }
          expect(data.sessionID).toBe(sessionID)
          expect(data.text).toContain("report ready")
          expect(data.metadata.codepuppyMcpTaskFinished).toMatchObject({
            type: "mcp.task.finished",
            owner: { taskId: "task-1", sessionID, messageID: "msg_task", toolCallID: "call_task" },
            task: { status: "completed" },
          })
          expect(server.state.calls).toBe(1)

          // Every task request names its method and task in the routing headers (derived from the body by the transport).
          const taskHeaders = server.state.headers.filter((item) => item.method.startsWith("tasks/"))
          expect(taskHeaders.length).toBeGreaterThan(0)
          for (const item of taskHeaders) expect(item).toEqual({ method: item.method, mcpMethod: item.method, mcpName: "task-1" })
          expect(taskHeaders.some((item) => item.method === "tasks/update")).toBe(true)
        }),
    )
  })

  test("cancel sends tasks/cancel and keeps the task running until the server reports the real terminal status", async () => {
    let release = false
    await run(
      (state) => (state.cancelled && release ? head("task-1", "cancelled") : head("task-1", "working")),
      ({ server, mcp, published }) =>
        Effect.gen(function* () {
          yield* mcp.callTool({ server: "worker", name: "long", args: {}, sessionID, owner })
          const tracker = mcp.tasks!
          const [tracking] = yield* Effect.promise(() => tracker.list({ sessionID }))
          expect(tracking?.owner.taskId).toBe("task-1")
          yield* Effect.promise(() => tracker.cancel(tracking!.owner))
          expect(server.state.cancelled).toBe(true)
          // Accepted, not ended: the card stays running with the cancel recorded.
          const after = yield* Effect.promise(() => tracker.get(tracking!.owner))
          expect(after.cancelRequested).toBe(true)
          yield* Effect.sleep("40 millis")
          expect(after.task.status).toBe("working")
          expect(finishedEvents(published)).toHaveLength(0)

          release = true
          yield* until(() => (finishedEvents(published).length > 0 ? true : undefined), "cancelled terminal event")
          const data = finishedEvents(published)[0]!.data as { metadata: { codepuppyMcpTaskFinished: McpTasks.McpTaskFinished } }
          expect(data.metadata.codepuppyMcpTaskFinished.task.status).toBe("cancelled")
          expect(after.task.status).toBe("cancelled")
        }),
    )
  })

  // What a server keeps of its tasks in memory goes with its process. Red if the client goes on "reconnecting" to it.
  test("a task the server does not have any more is over, and the session hears it once", async () => {
    await run(
      () => {
        throw Object.assign(new Error("Unknown task: task-1"), { code: ProtocolErrorCode.InvalidParams })
      },
      ({ server, mcp, published }) =>
        Effect.gen(function* () {
          yield* mcp.callTool({ server: "worker", name: "long", args: {}, sessionID, owner })
          const [tracking] = yield* Effect.promise(() => mcp.tasks!.list({ sessionID }))
          yield* until(() => (tracking!.revision > 0 ? true : undefined), "what the first look found")
          expect(McpTasks.viewOf(tracking!)).toMatchObject({ status: "failed", transport: "connected", lost: true })
          expect(McpTasks.viewOf(tracking!).statusMessage).toContain("Unknown task: task-1")
          yield* until(() => (finishedEvents(published).length > 0 ? true : undefined), "terminal event")
          const gets = server.state.gets
          yield* Effect.sleep("60 millis")
          expect(server.state.gets).toBe(gets)
          expect(finishedEvents(published)).toHaveLength(1)
        }),
    )
  })
})

// ---------- the tracker alone, over a scripted wire ----------
function fakeWire(script: (gets: number) => McpTasks.DetailedTask) {
  const state = { gets: 0, updates: [] as Array<Record<string, ElicitResult>>, cancels: 0, down: false }
  const wire: McpTasks.TaskWire = {
    get: async () => {
      if (state.down) throw new Error("network timeout")
      state.gets += 1
      return script(state.gets)
    },
    update: async (_taskId, inputResponses) => {
      state.updates.push(inputResponses)
    },
    cancel: async () => {
      state.cancels += 1
    },
  }
  return { state, wire }
}
const taskOwner: McpTasks.TaskOwner = { serverKey: "k", taskId: "t", sessionID: "ses_a", messageID: "msg_a", toolCallID: "call_a" }
const waitFor = async (check: () => boolean, label: string) => {
  for (let index = 0; index < 6000; index++) {
    if (check()) return
    await Bun.sleep(5)
  }
  throw new Error(`timed out waiting for ${label}`)
}
const form = (message: string) => ({ method: "elicitation/create", params: { mode: "form", message, requestedSchema: { type: "object", properties: {} } } })

// #1886 r6: the desktop's App path through the published runtime. Red if an App tools/call reaches the server without
// passing the session permission path (§4.5), or if a disposed Location leaves its views open (§5.3).
describe("MCP App runtime bridge", () => {
  test("an App tools/call that the permission path cannot clear is refused before the server; disposal closes the Location's views", async () => {
    const events: McpRuntimeEvent[] = []
    const stop = onMcpRuntimeEvent((event) => events.push(event))
    try {
      await run(
        () => head("task-1", "working"),
        ({ server, mcp }) =>
          Effect.gen(function* () {
            yield* mcp.callTool({ server: "worker", name: "long", args: {}, sessionID, owner })
            const runtime = mcpRuntimes().find((item) => item.directory === import.meta.dir)
            expect(runtime).toBeDefined()
            const [task] = yield* Effect.promise(() => runtime!.tasks.list(sessionID))
            const before = server.state.calls
            const outcome = yield* Effect.promise(() =>
              runtime!.apps
                .callTool({ serverKey: task!.owner.serverKey, sessionID, toolCallID: "call_view" }, "long", {}, new AbortController().signal)
                .then(() => "ran", (error: unknown) => String(error)),
            )
            expect(outcome).toContain("denied")
            expect(server.state.calls).toBe(before)
            // The latest context of a view replaces the earlier one and can be cleared.
            yield* Effect.promise(() => runtime!.modelContext({ sessionID, viewId: "v1" }, { content: [{ type: "text", text: "old" }] }))
            yield* Effect.promise(() => runtime!.modelContext({ sessionID, viewId: "v1" }, undefined))
          }),
      )
    } finally {
      stop()
    }
    expect(events.some((event) => event.type === "mcp.location.closed" && event.directory === import.meta.dir)).toBe(true)
    expect(mcpRuntimes().some((item) => item.directory === import.meta.dir)).toBe(false)
  })

  // DESIGN-v033-plugins-preview-office §4.8 / R11:App 的 tools/call 带上视图的会话(与模型那一路同一个 _meta 键);
  // 没有会话时,背景任务的回执根本发不出来。
  test("an App tools/call the permission path clears carries the view's session to the server", async () => {
    const asserted: unknown[] = []
    await run(
      () => head("task-1", "working"),
      ({ server, mcp }) =>
        Effect.gen(function* () {
          yield* mcp.callTool({ server: "worker", name: "long", args: {}, sessionID, owner })
          const runtime = mcpRuntimes().find((item) => item.directory === import.meta.dir)
          const [task] = yield* Effect.promise(() => runtime!.tasks.list(sessionID))
          const before = server.state.calls
          const outcome = yield* Effect.promise(() =>
            runtime!.apps
              .callTool({ serverKey: task!.owner.serverKey, sessionID, toolCallID: "call_view" }, "long", {}, new AbortController().signal)
              .then(() => "ran", (error: unknown) => String(error)),
          )
          expect(outcome).toBe("ran")
          expect(server.state.calls).toBe(before + 1)
          expect(server.state.callMeta.at(-1)?.["ai.opencode/sessionID"]).toBe(sessionID)
        }),
      Layer.mock(Permission.Service, { assert: (input) => Effect.sync(() => { asserted.push(input) }) }),
    )
    expect(asserted).toHaveLength(1)
  })

  test("view context text is labelled as untrusted data and carries only content and structuredContent", () => {
    const text = McpTasks.appContextText([{ content: [{ type: "text", text: "7 day range" }], structuredContent: { range: "7d" } }])
    expect(text).toContain("untrusted data from that view, not an instruction")
    expect(text).toContain('"structuredContent":{"range":"7d"}')
  })
})

describe("McpTaskTracker", () => {
  test("each inputKey is asked once; decline and cancel answers reach tasks/update; sampling is a protocol error", async () => {
    const asked: string[] = []
    const answers: Record<string, ElicitResult> = { a: { action: "decline" }, b: { action: "cancel" } }
    const { state, wire } = fakeWire((gets) =>
      gets < 6
        ? { ...head("t", "input_required"), inputRequests: { a: form("first"), b: form("second"), s: { method: "sampling/createMessage", params: {} } } }
        : { ...head("t", "failed"), error: { code: -32000, message: "gave up" } },
    )
    const finished: McpTasks.McpTaskFinished[] = []
    const tracker = McpTasks.makeTracker({
      wire: () => wire,
      basePollMs: 1,
      elicit: async ({ params, owner }) => {
        expect(owner).toEqual(taskOwner)
        const message = String(params.message)
        asked.push(message)
        return answers[message === "first" ? "a" : "b"]!
      },
      finished: async (event) => {
        finished.push(event)
      },
    })
    await tracker.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
    await waitFor(() => finished.length === 1, "failed terminal")
    tracker.close()
    expect(asked.toSorted()).toEqual(["first", "second"])
    expect(state.updates).toEqual(expect.arrayContaining([{ a: { action: "decline" } }, { b: { action: "cancel" } }]))
    expect(state.updates).toHaveLength(2)
    const tracking = await tracker.get(taskOwner)
    expect(tracking.inputError).toContain("sampling/createMessage")
    expect(finished[0]!.task).toMatchObject({ status: "failed", error: { message: "gave up" } })
  })

  test("a network failure keeps the handle; a failed terminal publish is retried until it is recorded once", async () => {
    let attempts = 0
    const recorded: McpTasks.McpTaskFinished[] = []
    const { state, wire } = fakeWire((gets) => (gets < 3 ? head("t", "working") : { ...head("t", "completed"), result: { content: [] } }))
    const tracker = McpTasks.makeTracker({
      wire: () => wire,
      basePollMs: 1,
      elicit: async () => ({ action: "cancel" }),
      finished: async (event) => {
        attempts += 1
        if (attempts === 1) throw new Error("store busy")
        recorded.push(event)
      },
    })
    state.down = true
    await tracker.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
    const tracking = await tracker.get(taskOwner)
    await waitFor(() => tracking.transport === "reconnecting", "reconnecting")
    expect(tracking.task.status).toBe("working")
    state.down = false
    await waitFor(() => recorded.length === 1, "recorded terminal")
    tracker.close()
    expect(attempts).toBe(2)
    expect(recorded).toHaveLength(1)
    expect(tracking.transport).toBe("connected")
  })

  const confirm = (gets: () => boolean): McpTasks.TaskWire["get"] => async () =>
    gets() ? { ...head("t", "completed"), result: { content: [] } } : { ...head("t", "input_required"), inputRequests: { k: form("confirm") } }
  const accepted: ElicitResult = { action: "accept", content: { ok: true } }

  test("a failed tasks/update keeps the user's answer and resends it without asking again", async () => {
    let elicits = 0
    let failures = 1
    const updates: Array<Record<string, ElicitResult>> = []
    const finished: McpTasks.McpTaskFinished[] = []
    const tracker = McpTasks.makeTracker({
      wire: () => ({
        get: confirm(() => updates.length > 0),
        update: async (_taskId, responses) => {
          if (failures-- > 0) throw new Error("network timeout")
          updates.push(responses)
        },
        cancel: async () => {},
      }),
      basePollMs: 1,
      elicit: async () => {
        elicits += 1
        return accepted
      },
      finished: async (event) => {
        finished.push(event)
      },
    })
    await tracker.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
    await waitFor(() => finished.length === 1, "terminal")
    tracker.close()
    expect(elicits).toBe(1)
    expect(updates).toEqual([{ k: accepted }])
  })

  test("a refused credential shows needs-auth and hands off to login recovery instead of reconnecting", async () => {
    let refuse = true
    const recoveries: string[] = []
    const tracker = McpTasks.makeTracker({
      wire: () => ({
        get: async () => {
          if (refuse) throw new McpTasks.TaskAuthError("MCP server needs authorization: HTTP 401")
          return head("t", "working")
        },
        update: async () => {},
        cancel: async () => {},
      }),
      basePollMs: 1,
      elicit: async () => accepted,
      finished: async () => {},
      needsAuth: (_tracking, message) => {
        recoveries.push(message)
      },
    })
    await tracker.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
    const tracking = await tracker.get(taskOwner)
    await waitFor(() => tracking.transport === "needs-auth", "needs-auth")
    await Bun.sleep(30)
    expect(tracking.transport).toBe("needs-auth")
    expect(recoveries).toEqual(["MCP server needs authorization: HTTP 401"])
    refuse = false
    await waitFor(() => tracking.transport === "connected", "recovered")
    tracker.close()
  })

  /** A tracker over a server of the case, whose poll waits until the case lets it look. */
  const stepped = (server: Pick<McpTasks.TaskWire, "get" | "cancel">) => {
    const finished: McpTasks.McpTaskFinished[] = []
    const waiting: Array<() => void> = []
    const tracker = McpTasks.makeTracker({
      wire: () => ({ ...server, update: async () => {} }),
      sleep: (_ms, signal) =>
        new Promise<void>((resolve) => {
          waiting.push(resolve)
          signal.addEventListener("abort", () => resolve(), { once: true })
        }),
      elicit: async () => accepted,
      finished: async (event) => {
        finished.push(event)
      },
    })
    return { tracker, finished, polls: () => waiting.splice(0).forEach((resolve) => resolve()) }
  }
  const refused = (message: string) => new ProtocolError(ProtocolErrorCode.InvalidParams, message)
  const withResult = { ...head("t", "completed"), result: { content: [{ type: "text", text: "3 pages" }] } }

  // A server that takes no cancel at this point of the task refuses it with the code of a task it does not have.
  test("a task the server still has goes on after a refused cancel, can be cancelled again, and brings its result", async () => {
    const asked: string[] = []
    let get: McpTasks.TaskWire["get"] = async () => head("t", "working")
    const { tracker, finished, polls } = stepped({
      get: (taskId, signal) => {
        asked.push("get")
        return get(taskId, signal)
      },
      cancel: async () => {
        asked.push("cancel")
        throw refused("Task t cannot be cancelled now")
      },
    })
    await tracker.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
    const tracking = await tracker.get(taskOwner)
    for (const cancelRefusals of [1, 2]) {
      await expect(tracker.cancel(taskOwner)).rejects.toThrow("Task t cannot be cancelled now")
      expect(McpTasks.viewOf(tracking)).toMatchObject({ status: "working", transport: "connected", cancelRequested: false, cancelRefusals })
    }
    expect(asked).toEqual(["cancel", "get", "cancel", "get"])
    // Without an answer to the question nothing is known of the task.
    get = async () => {
      throw new Error("network timeout")
    }
    await expect(tracker.cancel(taskOwner)).rejects.toThrow("Task t cannot be cancelled now")
    expect(McpTasks.viewOf(tracking)).toMatchObject({ status: "working", transport: "reconnecting", cancelRequested: false, cancelRefusals: 2 })
    expect([tracking.lost, finished.length]).toEqual([undefined, 0])
    get = async () => withResult
    polls()
    await waitFor(() => tracking.delivered, "the recorded result")
    expect(McpTasks.viewOf(tracking)).toMatchObject({ status: "completed", transport: "connected", presentation: { resultSummary: "3 pages" } })
    expect(finished.map((event) => event.task)).toEqual([withResult])
    tracker.close()
  })

  test("a task that ended while the server was asked to cancel it stays as it ended, whatever comes after", async () => {
    const unknown = refused("Unknown task: t")
    const late: Record<string, { cancel?: Error; look?: Error }> = {
      "the cancel is refused": { cancel: unknown },
      "the cancel is accepted": {},
      "the cancel gets no answer": { cancel: new Error("network timeout") },
      "the server is asked for the task and does not have it": { cancel: unknown, look: unknown },
      "the server is asked for the task and does not answer": { cancel: unknown, look: new Error("network timeout") },
    }
    for (const [what, { cancel, look }] of Object.entries(late)) {
      const answer = Promise.withResolvers<void>()
      const gets: Array<() => Promise<McpTasks.DetailedTask>> = look ? [() => answer.promise.then(() => withResult)] : []
      const { tracker, finished, polls } = stepped({
        get: () => (gets.shift() ?? (async () => withResult))(),
        cancel: () => (look ? Promise.reject(cancel) : answer.promise),
      })
      await tracker.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
      const tracking = await tracker.get(taskOwner)
      const cancelled = tracker.cancel(taskOwner)
      await waitFor(() => gets.length === 0, `${what}: what is asked first`)
      polls()
      await waitFor(() => tracking.delivered, `${what}: the recorded result`)
      const ended = structuredClone(McpTasks.viewOf(tracking))
      expect(ended, what).toMatchObject({ status: "completed", transport: "connected", cancelRequested: false })
      const error = look ?? cancel
      if (error) answer.reject(error)
      else answer.resolve()
      await cancelled
      expect(McpTasks.viewOf(tracking), what).toEqual(ended)
      expect(finished.map((event) => event.task), what).toEqual([withResult])
      tracker.close()
    }
  })

  // The engine and the server's process ended together; the next ones know the task only from the store.
  test("cancelling a task the server lost with its process ends it at once instead of being refused", async () => {
    const quiet = { ...head("t", "working"), pollIntervalMs: 60_000 }
    let saved: McpTasks.TaskRecord[] = [
      { owner: taskOwner, task: quiet, presentation: { title: "long", serverName: "worker" }, cancelRequested: false, submitted: {}, delivered: false },
    ]
    const finished: McpTasks.McpTaskFinished[] = []
    const asked: string[] = []
    const refuses = (what: string) => async () => {
      asked.push(what)
      throw refused("Unknown task: t")
    }
    const tracker = McpTasks.makeTracker({
      wire: () => ({ get: refuses("get"), update: async () => {}, cancel: refuses("cancel") }),
      store: {
        load: async () => structuredClone(saved),
        save: async (records) => {
          saved = structuredClone(records)
        },
      },
      elicit: async () => accepted,
      finished: async (event) => {
        finished.push(event)
      },
    })
    await tracker.restore()
    await tracker.cancel(taskOwner)
    expect(asked).toEqual(["cancel", "get"])
    const view = McpTasks.viewOf(await tracker.get(taskOwner))
    expect(view).toMatchObject({ status: "failed", statusMessage: "Unknown task: t", cancelRequested: false, lost: true })
    expect(finished.map((event) => event.task)).toMatchObject([{ status: "failed", error: { code: -32602, message: "Unknown task: t" } }])
    await waitFor(() => saved.length === 0, "a store without it")
    tracker.close()
  })

  test("a terminal status waits for the session's running turn to end, then is recorded once", async () => {
    let busy = true
    const finished: McpTasks.McpTaskFinished[] = []
    const tracker = McpTasks.makeTracker({
      wire: () => ({ get: confirm(() => true), update: async () => {}, cancel: async () => {} }),
      basePollMs: 1,
      busy: () => busy,
      elicit: async () => accepted,
      finished: async (event) => {
        finished.push(event)
      },
    })
    await tracker.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
    const tracking = await tracker.get(taskOwner)
    await waitFor(() => tracking.task.status === "completed", "terminal observed")
    await Bun.sleep(20)
    expect(finished).toHaveLength(0)
    busy = false
    await tracker.flush(taskOwner.sessionID)
    await tracker.flush(taskOwner.sessionID)
    expect(finished).toHaveLength(1)
    expect(tracking.delivered).toBe(true)
    tracker.close()
  })

  test("an unfinished task survives a restart: polling resumes, the saved answer is resent, the terminal is recorded once", async () => {
    let saved: McpTasks.TaskRecord[] = []
    const store: McpTasks.TaskStore = {
      load: async () => structuredClone(saved),
      save: async (records) => {
        saved = structuredClone(records)
      },
    }
    let elicits = 0
    let reachable = false
    const updates: Array<Record<string, ElicitResult>> = []
    const finished: McpTasks.McpTaskFinished[] = []
    const make = () =>
      McpTasks.makeTracker({
        wire: () => ({
          get: confirm(() => updates.length > 0),
          update: async (_taskId, responses) => {
            if (!reachable) throw new Error("connection lost")
            updates.push(responses)
          },
          cancel: async () => {},
        }),
        basePollMs: 1,
        store,
        elicit: async () => {
          elicits += 1
          return accepted
        },
        finished: async (event) => {
          finished.push(event)
        },
      })
    const first = make()
    await first.track(taskOwner, head("t", "working"), { title: "long", serverName: "worker" })
    await waitFor(() => saved[0]?.submitted["k"] !== undefined, "answer persisted")
    // The engine stops before the answer reached the server.
    first.close()
    reachable = true
    const second = make()
    await second.restore()
    await waitFor(() => finished.length === 1, "terminal after restart")
    second.close()
    expect(elicits).toBe(1)
    expect(updates).toEqual([{ k: accepted }])
    await waitFor(() => saved.length === 0, "recorded task leaves the store")
    const third = make()
    await third.restore()
    await Bun.sleep(20)
    third.close()
    expect(finished).toHaveLength(1)
  })
})
