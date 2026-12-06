// `#1910` 2b:renderer 原生引擎服务与同步 store。假引擎站在 `fetch` 后面(路由 + `/api/event` SSE),真原生客户端(makeEngineApi)
// 客户端照常序列化请求、解析事件流 —— 走的是生产的连线路径,只把引擎换成可控的内存实现。
import { describe, expect, test } from "bun:test"
import { withFailureCode } from "@opencode/schema/codepuppy-net-failure"
import type { EngineEvent, ServerConnection as Conn } from "../../shared/engine-types"
import { createEngineClient, mintMessageID, promptSubmission } from "./engine-client"
import { ELICITATION_DECLINED, mcpStatus } from "./engine-mcp-signin"
import { errorData, toMessages } from "./engine-shapes"
import { createEngineSync, emptyDirectory, reduceDirectory } from "../stores/engine-sync"
import { createApprovalFeed } from "../stores/engine-permissions"
import { createEngineServer } from "../stores/engine-server"
import { requestFingerprint } from "../../shared/permission-fingerprint"
import { toPermissionRequest } from "../../shared/engine-types"
import { turnDiffsOf } from "../codepuppy-ui/session-rail/review/review-turn-diffs"
import { SESSION_DEFAULT_AGENT_KEY } from "../../shared/permission-tier"

const D = "/work/app"
const S = "ses_1"
const sessionInfo = (id = S, directory = D) => ({ id, projectID: "prj_1", location: { directory }, title: "t", time: { created: 1, updated: 1 } })
const user = (id: string, text: string) => ({ id, type: "user", text, time: { created: 1 } })
const assistant = (id: string, content: unknown[]) => ({ id, type: "assistant", agent: "build", model: { id: "m", providerID: "p" }, content, time: { created: 2 } })
const permission = (id: string, sessionID = S) => ({ id, sessionID, action: "shell", resources: ["ls"], save: ["ls *"], source: { type: "tool", messageID: "msg_a", id: "call_1" } })

type Call = { method: string; path: string; query: URLSearchParams; headers: Headers; body: any }

function fakeEngine() {
  const encoder = new TextEncoder()
  const streams = new Set<ReadableStreamDefaultController<Uint8Array>>()
  const calls: Call[] = []
  const state = {
    messages: [] as unknown[],
    inbox: [] as unknown[],
    permissions: [] as unknown[],
    forms: [] as unknown[],
    projects: [] as unknown[],
    sessions: [sessionInfo()] as Array<ReturnType<typeof sessionInfo>>,
    mcp: [] as unknown[],
    diff: [] as unknown[],
    files: {} as Record<string, Array<{ name: string; type: "file" | "directory" }>>,
    active: {} as Record<string, unknown>,
    gate: undefined as Promise<void> | undefined,
    onReply: (_requestID: string) => {},
    skills: [] as Array<{ id: string }>,
    inboxGate: undefined as Promise<void> | undefined,
    /** 发送的处理:默认受理(回执带请求里的 id)。 */
    onPrompt: (call: Call): Response | Promise<Response> => Response.json({ data: { id: call.body.id ?? "msg_engine", sessionID: S, type: "user", delivery: call.body.delivery ?? "steer" } }),
  }
  const push = (event: Record<string, unknown>) => {
    for (const controller of streams) controller.enqueue(encoder.encode(`data: ${JSON.stringify(event)}\n\n`))
  }
  const json = (value: unknown, status = 200) => Response.json(value, { status })
  const empty = () => new Response(null, { status: 204 })
  const routes: Array<[string, RegExp, (call: Call, match: RegExpMatchArray) => Response | Promise<Response>]> = [
    ["GET", /^\/api\/event$/, () => {
      let own: ReadableStreamDefaultController<Uint8Array>
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          own = controller
          streams.add(controller)
          controller.enqueue(encoder.encode(`data: ${JSON.stringify({ type: "server.connected", data: {} })}\n\n`))
        },
        cancel: () => void streams.delete(own),
      })
      return new Response(body, { headers: { "content-type": "text/event-stream" } })
    }],
    ["GET", /^\/api\/info$/, () => json({ version: "2.2.6" })],
    ["GET", /^\/api\/location$/, () => json({ directory: D, project: { id: "prj_1", canonical: D } })],
    ["GET", /^\/api\/session$/, (call) => json({ data: state.sessions.filter((item) => !call.query.get("project") || item.projectID === call.query.get("project")), cursor: {} })],
    ["GET", /^\/api\/session\/active$/, () => json({ data: state.active })],
    ["GET", /^\/api\/session\/([^/]+)\/message$/, () => json({ data: [...state.messages].reverse(), cursor: {} })],
    ["GET", /^\/api\/session\/([^/]+)\/inbox$/, async () => {
      await state.inboxGate
      return json({ data: state.inbox })
    }],
    ["POST", /^\/api\/session\/([^/]+)\/prompt$/, (call) => state.onPrompt(call)],
    ["POST", /^\/api\/session\/([^/]+)\/command$/, () => empty()],
    ["GET", /^\/api\/skill$/, () => json({ data: state.skills })],
    ["GET", /^\/api\/session\/([^/]+)\/diff$/, () => json({ data: state.diff })],
    ["GET", /^\/api\/session\/([^/]+)\/permission\/([^/]+)$/, (_, m) => {
      const found = state.permissions.find((item: any) => item.id === m[2])
      return found ? json({ data: found }) : json({ _tag: "PermissionNotFoundError", requestID: m[2], message: "gone" }, 404)
    }],
    ["GET", /^\/api\/session\/([^/]+)\/permission$/, () => json({ data: state.permissions })],
    ["POST", /^\/api\/session\/([^/]+)\/permission\/([^/]+)\/reply$/, (call, m) => {
      state.permissions = state.permissions.filter((item: any) => item.id !== m[2])
      state.onReply(m[2]!)
      push({ type: "permission.replied", data: { sessionID: m[1], requestID: m[2], reply: call.body.decision } })
      return empty()
    }],
    ["GET", /^\/api\/session\/([^/]+)$/, (_, m) => {
      const found = state.sessions.find((item) => item.id === m[1])
      return found ? json({ data: found }) : json({ _tag: "SessionNotFoundError", message: "gone" }, 404)
    }],
    ["POST", /^\/api\/session\/([^/]+)\/form\/([^/]+)\/reply$/, () => empty()],
    ["DELETE", /^\/api\/session\/([^/]+)\/form\/([^/]+)$/, () => empty()],
    ["GET", /^\/api\/permission\/request$/, async () => {
      await state.gate
      return json({ data: state.permissions })
    }],
    ["GET", /^\/api\/form$/, () => json({ data: state.forms })],
    ["GET", /^\/api\/mcp$/, () => json({ data: state.mcp })],
    ["GET", /^\/api\/vcs$/, () => json({ data: { branch: { current: "main", default: "main" } } })],
    ["GET", /^\/api\/project$/, () => json(state.projects)],
    // 2.x fs.list:列出 `path`(相对请求的 location)的直接子项;条目 path 恒相对 location,不相对 `path`。
    ["GET", /^\/api\/fs\/list$/, (call) => {
      const sub = call.query.get("path") ?? ""
      const children = state.files[sub]
      return children ? json({ data: children.map((child) => ({ path: (sub ? `${sub}/` : "") + child.name + (child.type === "directory" ? "/" : ""), type: child.type })) }) : json({ _tag: "FileNotFoundError", message: "missing" }, 404)
    }],
  ]
  const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input))
    const method = init?.method ?? "GET"
    const call: Call = { method, path: url.pathname, query: url.searchParams, headers: new Headers(init?.headers), body: init?.body ? JSON.parse(String(init.body)) : undefined }
    calls.push(call)
    for (const [verb, pattern, handle] of routes) {
      const match = url.pathname.match(pattern)
      if (verb === method && match) return handle(call, match)
    }
    return Response.json({ message: `unrouted ${method} ${url.pathname}` }, { status: 500 })
  }) as typeof globalThis.fetch
  return { fetch, push, calls, state, connections: () => streams.size }
}

const SIDECAR: Conn.Any = { type: "sidecar", variant: "base", http: { url: "http://127.0.0.1:4096", username: "opencode", password: "pw" } }

async function waitFor(check: () => boolean, label: string) {
  for (const deadline = Date.now() + 3_000; Date.now() < deadline; ) {
    if (check()) return
    await new Promise((resolve) => setTimeout(resolve, 5))
  }
  throw new Error(`timed out waiting for ${label}`)
}

async function connected(engine = fakeEngine()) {
  const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
  const sync = createEngineSync({ client })
  const seen: Array<{ directory: string; event: EngineEvent }> = []
  sync.on((directory, event) => seen.push({ directory, event }))
  const dir = sync.directory(D)
  await dir.ready()
  sync.start()
  await waitFor(() => sync.global.connected, "event stream")
  await waitFor(() => engine.connections() === 1, "single connection")
  const event = (type: string, data: Record<string, unknown>) => engine.push({ type, location: { directory: D }, data: { sessionID: S, ...data } })
  return { engine, client, sync, state: dir.state, seen, event }
}

describe("engine sync: live projection into the directory store", () => {
  test("text streams by delta, the step snapshot lands the messages and turn diff, the turn ends idle", async () => {
    const { engine, sync, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [])]
    event("session.execution.started", {})
    await waitFor(() => state.session_status[S]?.type === "busy", "busy")
    event("session.text.started", { assistantMessageID: "msg_a", ordinal: 0 })
    event("session.text.delta", { assistantMessageID: "msg_a", ordinal: 0, delta: "Hel" })
    event("session.text.delta", { assistantMessageID: "msg_a", ordinal: 0, delta: "lo" })
    await waitFor(() => state.part.msg_a?.[0]?.type === "text" && (state.part.msg_a[0] as { text: string }).text === "Hello", "streamed text")
    expect(state.part.msg_a![0]!.id).toBe("msg_a:0000")

    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [{ type: "text", text: "Hello" }])]
    engine.state.diff = [{ file: "a.txt", status: "added", patch: "+x", additions: 1, deletions: 0 }]
    event("session.step.ended", {})
    event("session.execution.succeeded", {})
    await waitFor(() => state.session_status[S]?.type === "idle", "idle")
    expect(state.message[S]!.map((message) => message.id)).toEqual(["msg_a", "msg_u"].sort())
    expect(state.session_diff[S]).toEqual(engine.state.diff as never)
    expect(state.message[S]!.find((message) => message.id === "msg_u")).toMatchObject({ summary: { diffs: engine.state.diff } })
    expect(seen.some(({ event }) => event.type === "file.watcher.updated" && event.properties.file === "a.txt")).toBe(true)
    expect(seen.filter(({ event }) => event.type === "session.idle")).toHaveLength(1)
    sync.dispose()
  })

  // `#1946`(DESIGN-v033 §4.8):阶段是 session.status busy 变体的一个字段,只在阶段换了时发一次。
  test("turn phases project from the stream: admitted, awaiting the first token, streaming, running a tool, then idle", async () => {
    const { engine, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [])]
    const phases = () =>
      seen.flatMap(({ event: frame }) =>
        frame.type === "session.status" && frame.properties.sessionID === S
          ? [frame.properties.status.type === "busy" ? (frame.properties.status.phase ? `${frame.properties.status.phase.kind}${"toolCallID" in frame.properties.status.phase ? `:${frame.properties.status.phase.toolCallID}` : ""}` : "busy") : frame.properties.status.type]
          : [],
      )
    engine.push({ type: "session.inbox.enqueued", created: 1_000, location: { directory: D }, data: { sessionID: S, inboxID: "msg_q", item: { type: "user", data: { text: "hi" } } } })
    await waitFor(() => phases().length === 1, "admitted")
    expect(state.session_status[S]).toEqual({ type: "busy", phase: { kind: "admitted", since: 1_000 } })
    event("session.execution.started", {})
    event("session.text.started", { assistantMessageID: "msg_a", ordinal: 0 })
    event("session.text.delta", { assistantMessageID: "msg_a", ordinal: 0, delta: "a" })
    event("session.text.delta", { assistantMessageID: "msg_a", ordinal: 0, delta: "b" })
    event("session.tool.input.started", { assistantMessageID: "msg_a", id: "call_1" })
    event("session.tool.success", { assistantMessageID: "msg_a", id: "call_1" })
    event("session.step.started", {})
    event("session.execution.succeeded", {})
    await waitFor(() => state.session_status[S]?.type === "idle", "idle")
    expect(phases()).toEqual(["admitted", "awaiting-first-token", "streaming", "running-tool:call_1", "awaiting-first-token", "idle"])
    // 忙碌会话的排队条目由停靠区呈现,不改阶段。
    event("session.execution.started", {})
    await waitFor(() => phases().at(-1) === "awaiting-first-token", "busy again")
    engine.push({ type: "session.inbox.enqueued", location: { directory: D }, data: { sessionID: S, inboxID: "msg_q2", item: { type: "user", data: { text: "more" } } } })
    event("session.execution.succeeded", {})
    await waitFor(() => phases().at(-1) === "idle", "idle again")
    expect(phases().slice(-2)).toEqual(["awaiting-first-token", "idle"])
  })

  // DESIGN-v033 §4.8 (R1 audit): the phases of one session as the store saw them (`busy:<kind>`, plain `busy`, `retry`, `idle`).
  const statusesOf = (seen: Array<{ event: EngineEvent }>, sessionID = S) =>
    seen.flatMap(({ event: frame }) => {
      if (frame.type !== "session.status" || frame.properties.sessionID !== sessionID) return []
      const status = frame.properties.status
      if (status.type !== "busy") return [status.type]
      return [status.phase ? `${status.phase.kind}${"toolCallID" in status.phase ? `:${status.phase.toolCallID}` : ""}` : "busy"]
    })
  const enqueue = (engine: ReturnType<typeof fakeEngine>, inboxID: string, type = "user", sessionID = S) =>
    engine.push({ type: "session.inbox.enqueued", created: 2_000, location: { directory: D }, data: { sessionID, inboxID, item: { type, data: { text: "queued" } } } })

  test("#1946 a queued send keeps a retrying session's retry, and a session the bootstrap found running stays busy", async () => {
    const { engine, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [])]
    event("session.execution.started", {})
    event("session.retry.scheduled", { attempt: 1, at: 9_000, error: { message: "overloaded" } })
    await waitFor(() => state.session_status[S]?.type === "retry", "retry")
    enqueue(engine, "msg_q")
    await waitFor(() => !!state.message[S]?.some((message) => message.id === "msg_q"), "queued bubble")
    expect(state.session_status[S]?.type).toBe("retry")
    expect(statusesOf(seen)).toEqual(["awaiting-first-token", "retry"])

    const running = fakeEngine()
    running.state.active = { [S]: {} }
    const bootstrapped = await connected(running)
    expect(bootstrapped.state.session_status[S]).toEqual({ type: "busy" })
    enqueue(running, "msg_r")
    await waitFor(() => !!bootstrapped.state.message[S]?.some((message) => message.id === "msg_r"), "queued bubble on a running session")
    expect(bootstrapped.state.session_status[S]).toEqual({ type: "busy" })
    expect(statusesOf(bootstrapped.seen)).toEqual([])
  })

  test("#1946 only a user send admits an idle session; cancelling the only queued send before it starts returns it to idle", async () => {
    const { engine, state, seen } = await connected()
    const other = "ses_2"
    // A synthetic item (a plan switch that does not resume, an idle subagent's completion) starts no turn.
    enqueue(engine, "msg_syn", "synthetic")
    enqueue(engine, "msg_o", "user", other)
    await waitFor(() => statusesOf(seen, other).length === 1, "the other session admitted")
    expect(statusesOf(seen)).toEqual([])
    expect(state.session_status[S]?.type ?? "idle").toBe("idle")

    enqueue(engine, "msg_a1")
    enqueue(engine, "msg_a2")
    await waitFor(() => statusesOf(seen).length === 1, "admitted")
    engine.push({ type: "session.inbox.cancelled", location: { directory: D }, data: { sessionID: S, inboxID: "msg_a1" } })
    await waitFor(() => !state.message[S]?.some((message) => message.id === "msg_a1"), "first cancel applied")
    expect(state.session_status[S]?.type).toBe("busy")
    engine.push({ type: "session.inbox.cancelled", location: { directory: D }, data: { sessionID: S, inboxID: "msg_a2" } })
    await waitFor(() => state.session_status[S]?.type === "idle", "idle after the last cancel")
    expect(statusesOf(seen)).toEqual(["admitted", "idle"])
  })

  test("#1946 with concurrent tool calls the phase stays on running a tool until the last one finishes", async () => {
    const { engine, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [])]
    event("session.execution.started", {})
    event("session.tool.input.started", { assistantMessageID: "msg_a", id: "call_slow" })
    event("session.tool.input.started", { assistantMessageID: "msg_a", id: "call_fast" })
    event("session.tool.success", { assistantMessageID: "msg_a", id: "call_fast" })
    event("session.tool.success", { assistantMessageID: "msg_a", id: "call_slow" })
    event("session.execution.succeeded", {})
    await waitFor(() => state.session_status[S]?.type === "idle", "idle")
    expect(statusesOf(seen)).toEqual(["awaiting-first-token", "running-tool:call_slow", "running-tool:call_fast", "running-tool:call_slow", "awaiting-first-token", "idle"])
  })

  test("review turn supply: at the turn boundary the 2.x diff from the turn's user message reaches the review panel's reader", async () => {
    const { engine, sync, state, event } = await connected()
    engine.state.messages = [user("msg_u", "edit b"), assistant("msg_a", [{ type: "text", text: "done" }])]
    engine.state.diff = [{ file: "b.txt", status: "added", patch: "+line", additions: 1, deletions: 0 }]
    event("session.text.ended", { assistantMessageID: "msg_a", ordinal: 0 })
    await waitFor(() => !!state.message[S]?.length, "messages")
    // 反向臂:回合边界之前没人去取 2.x 的逐回合 diff ⇒ 审阅面板读到空。
    expect(turnDiffsOf(state.message[S])).toEqual([])
    event("session.execution.succeeded", {})
    await waitFor(() => (turnDiffsOf(state.message[S]) ?? []).length === 1, "turn diff")
    expect(turnDiffsOf(state.message[S])).toEqual(engine.state.diff)
    const diffCall = engine.calls.find((call) => call.path === `/api/session/${S}/diff`)
    expect(diffCall?.query.get("from")).toBe("msg_u")
    sync.dispose()
  })

  test("a queued inbox input shows at once and is replaced by the delivered message, not duplicated", async () => {
    const { engine, sync, state, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [{ type: "text", text: "busy" }])]
    event("session.inbox.enqueued", { inboxID: "msg_z", item: { type: "user", payload: { text: "later" } } })
    await waitFor(() => !!state.message[S]?.some((message) => message.id === "msg_z"), "queued bubble")
    expect((state.part.msg_z?.[0] as { text?: string } | undefined)?.text).toBe("later")

    engine.state.messages = [...engine.state.messages, { ...user("msg_z", "later"), time: { created: 9 } }]
    event("session.inbox.delivered", { inboxID: "msg_z" })
    await waitFor(() => state.message[S]?.find((message) => message.id === "msg_z")?.time.created === 9, "delivered message")
    expect(state.message[S]!.filter((message) => message.id === "msg_z")).toHaveLength(1)

    // 冷打开同一会话:收件箱里排着的从读取接口来。
    engine.state.inbox = [{ id: "msg_q", type: "user", payload: { text: "queued" }, time: { created: 10 } }]
    const page = await sync.client.session.messages(S, { limit: 20 })
    expect(page.messages.map((item) => item.info.id)).toContain("msg_q")
    sync.dispose()
  })

  test("a cancelled queued input leaves the timeline; a delivery change refreshes the page", async () => {
    const { engine, sync, state, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [{ type: "text", text: "busy" }])]
    event("session.inbox.enqueued", { inboxID: "msg_z", item: { type: "user", payload: { text: "later" } } })
    await waitFor(() => !!state.message[S]?.some((message) => message.id === "msg_z"), "queued bubble")

    const reads = () => engine.calls.filter((call) => call.path === `/api/session/${S}/message`).length
    const before = reads()
    event("session.inbox.delivery.changed", { inboxID: "msg_z", delivery: "steer" })
    await waitFor(() => reads() > before, "snapshot after delivery change")

    event("session.inbox.cancelled", { inboxID: "msg_z" })
    await waitFor(() => !state.message[S]?.some((message) => message.id === "msg_z"), "cancelled bubble removed")
    // 撤回的那条改回输入框后重新排队:同一 id 再出现,不被「已发过」挡掉。
    event("session.inbox.enqueued", { inboxID: "msg_z", item: { type: "user", payload: { text: "later, edited" } } })
    await waitFor(() => (state.part.msg_z?.[0] as { text?: string } | undefined)?.text === "later, edited", "re-queued bubble")
    sync.dispose()
  })

  test("events that arrive while the bootstrap snapshot is in flight win over that snapshot", async () => {
    const engine = fakeEngine()
    engine.state.active = { [S]: {} }
    let release = () => {}
    engine.state.gate = new Promise<void>((resolve) => (release = resolve))
    const sync = createEngineSync({ client: createEngineClient(SIDECAR, { fetch: engine.fetch }) })
    const dir = sync.directory(D)
    await waitFor(() => engine.calls.some((call) => call.path === "/api/session/active") && engine.calls.some((call) => call.path === "/api/permission/request"), "bootstrap reads in flight")
    await new Promise((resolve) => setTimeout(resolve, 10))
    const session = (id: string, title: string) => ({ id, slug: id, projectID: "prj_1", directory: D, title, version: "2", time: { created: 1, updated: 2 } })
    sync.apply(D, { type: "session.status", properties: { sessionID: S, status: { type: "idle" } } })
    sync.apply(D, { type: "session.updated", properties: { info: session(S, "renamed") } })
    sync.apply(D, { type: "session.created", properties: { info: session("ses_2", "new") } })
    release()
    await dir.ready()
    expect(dir.state.session_status[S]).toEqual({ type: "idle" })
    expect(dir.state.session.map((item) => [item.id, item.title])).toEqual([[S, "renamed"], ["ses_2", "new"]])
  })
})

describe("approvals, questions and MCP input", () => {
  test("bootstrap racing live events neither resurrects a settled request nor drops a new one", async () => {
    const engine = fakeEngine()
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    const sync = createEngineSync({ client })
    sync.start()
    await waitFor(() => sync.global.connected, "stream")
    let release!: () => void
    engine.state.gate = new Promise<void>((resolve) => (release = resolve))
    engine.state.permissions = [permission("per_1"), permission("per_2")]
    const received: string[] = []
    sync.on((_, event) => event.type === "permission.asked" && received.push(event.properties.id))
    const dir = sync.directory(D)
    await waitFor(() => engine.calls.some((call) => call.path === "/api/permission/request"), "list in flight")
    engine.push({ type: "permission.replied", location: { directory: D }, data: { sessionID: S, requestID: "per_1", reply: "once" } })
    engine.push({ type: "permission.asked", location: { directory: D }, data: permission("per_3") })
    await waitFor(() => received.includes("per_3"), "live ask")
    // 引导快照落下之前,中途到达的事件只暂存,不进 store。
    expect(dir.state.permission[S]?.some((item) => item.id === "per_3")).toBeFalsy()
    release()
    await dir.ready()
    expect(dir.state.permission[S]!.map((item) => item.id)).toEqual(["per_2", "per_3"])
    expect(dir.state.permission[S]![0]).toMatchObject({ permission: "bash", patterns: ["ls"], always: ["ls *"], tool: { messageID: "msg_a", callID: "call_1" } })
    sync.dispose()
  })

  test("the feed announces each request once, settles it once, and replies through the receipt ledger", async () => {
    const { engine, sync, event } = await connected()
    engine.state.permissions = [permission("per_2")]
    await sync.directory(D).refresh()
    const feed = createApprovalFeed({ sync, directory: D, sessionID: () => S })
    const listed = await feed.list()
    expect(listed.map((item) => item.id)).toEqual(["per_2"])
    expect(listed[0]!.fingerprint).toMatch(/^[0-9a-f]{64}$/)
    const asked: string[] = []
    const settled: string[] = []
    feed.subscribe({ asked: (request) => asked.push(request.id), settled: (id) => settled.push(id), connected: () => {} })
    event("permission.asked", permission("per_2"))
    event("permission.asked", permission("per_4"))
    event("permission.asked", permission("per_4"))
    await waitFor(() => asked.length === 1, "announce")
    expect(asked).toEqual(["per_4"])

    let replies = 0
    engine.state.onReply = () => replies++
    const command = { decisionID: "dec_1", decision: "once" as const, requestFingerprint: listed[0]!.fingerprint }
    const outcome = await feed.decide("per_2", command)
    expect(outcome).toMatchObject({ type: "receipt", receipt: { requestID: "per_2", resolvedRequestIDs: ["per_2"], decision: "once" } })
    expect(await feed.decide("per_2", command)).toEqual(outcome)
    expect(await feed.decide("per_2", { ...command, decisionID: "dec_2" })).toEqual({ type: "conflict" })
    expect(replies).toBe(1)
    await waitFor(() => settled.includes("per_2"), "settled")

    engine.state.permissions = [{ ...permission("per_4"), resources: ["rm -rf /"] }]
    expect(await feed.decide("per_4", { decisionID: "dec_4", decision: "once", requestFingerprint: "0".repeat(64) })).toEqual({ type: "conflict" })
    expect(await feed.decide("per_9", { decisionID: "dec_9", decision: "once", requestFingerprint: "0".repeat(64) })).toEqual({ type: "expired" })
    sync.dispose()
  })

  test("receipt ledger (ADR-033): a reject lists the same session's cascade, another session's request stays, late replied frames still count", async () => {
    const { engine, sync } = await connected()
    engine.state.permissions = [permission("per_a1"), permission("per_a2"), permission("per_b1", "ses_2")]
    engine.state.onReply = (requestID) => {
      if (requestID !== "per_a1") return
      // 引擎按会话级联:A2 随 A1 一起被拒;它的 replied 帧晚于回复响应才到。
      engine.state.permissions = engine.state.permissions.filter((item: any) => item.id !== "per_a2")
      setTimeout(() => engine.push({ type: "permission.replied", data: { sessionID: S, requestID: "per_a2", reply: "reject" } }), 30)
    }
    await sync.directory(D).refresh()
    const feed = createApprovalFeed({ sync, directory: D, sessionID: () => S })
    const listed = await feed.list()
    const a1 = listed.find((item) => item.id === "per_a1")!
    const outcome = await feed.decide("per_a1", { decisionID: "dec_a1", decision: "reject", requestFingerprint: a1.fingerprint })
    expect(outcome).toMatchObject({ type: "receipt", receipt: { requestID: "per_a1", decision: "reject", resolvedRequestIDs: ["per_a1", "per_a2"] } })
    expect(engine.state.permissions.map((item: any) => item.id)).toEqual(["per_b1"])
    sync.dispose()
  })

  test("receipt ledger (ADR-033): the fingerprint is the displayed snapshot's sha256; one over the engine's raw fields is a conflict and no reply is sent", async () => {
    const { engine, sync } = await connected()
    const raw = permission("per_f")
    engine.state.permissions = [raw]
    await sync.directory(D).refresh()
    const feed = createApprovalFeed({ sync, directory: D, sessionID: () => S })
    const [shown] = await feed.list()
    expect(shown!.fingerprint).toBe(await requestFingerprint(toPermissionRequest(raw as never)))
    let replies = 0
    engine.state.onReply = () => replies++
    // 反向臂:按引擎原始字段(action / resources / save / source)算的指纹不是交出的那份快照。
    const rawFields = await requestFingerprint({ ...(raw as never), permission: raw.action, patterns: raw.resources, always: raw.save, metadata: {} })
    expect(rawFields).not.toBe(shown!.fingerprint)
    expect(await feed.decide("per_f", { decisionID: "dec_raw", decision: "once", requestFingerprint: rawFields })).toEqual({ type: "conflict" })
    expect(replies).toBe(0)
    expect(await feed.decide("per_f", { decisionID: "dec_ok", decision: "once", requestFingerprint: shown!.fingerprint })).toMatchObject({ type: "receipt" })
    expect(replies).toBe(1)
    sync.dispose()
  })

  test("questions and MCP elicitations project from forms and reply on the right route", async () => {
    const { engine, sync, state, event } = await connected()
    const question = { id: "frm_q", sessionID: S, title: "Q", metadata: { kind: "question" }, fields: [{ title: "Pick", description: "Which?", type: "select", options: [{ label: "A" }] }] }
    const ask = { id: "frm_e", sessionID: "global", title: "Token", metadata: { kind: "mcp-elicitation", server: "gh" }, fields: [{ key: "token", type: "string" }] }
    event("form.created", { form: question })
    engine.push({ type: "form.created", location: { directory: D }, data: { form: ask } })
    await waitFor(() => !!state.question[S]?.length && !!state.elicitation.global?.length, "forms")
    const feed = createApprovalFeed({ sync, directory: D, sessionID: () => S })
    expect(feed.questions()[0]).toMatchObject({ id: "frm_q", questions: [{ header: "Pick", question: "Which?", options: [{ label: "A", description: "" }] }] })
    expect(feed.elicitations()[0]).toMatchObject({ id: "frm_e", server: "gh", fields: [{ key: "token" }] })

    await feed.replyQuestion(feed.questions()[0]!, [["A"]])
    expect(engine.calls.at(-1)).toMatchObject({ method: "POST", path: `/api/session/${S}/form/frm_q/reply`, body: { answer: { q0: "A" } } })
    await feed.replyElicitation(feed.elicitations()[0]!, { action: "decline" })
    const declined = engine.calls.at(-1)!
    expect(declined).toMatchObject({ method: "DELETE", path: "/api/session/global/form/frm_e" })
    expect(declined.query.get("message") ?? declined.body?.message).toBe(ELICITATION_DECLINED)
    expect(declined.headers.get("x-opencode-directory")).toBe(encodeURIComponent(D))

    event("form.replied", { id: "frm_q", answer: { q0: "A" } })
    engine.push({ type: "form.cancelled", location: { directory: D }, data: { sessionID: "global", id: "frm_e" } })
    await waitFor(() => !state.question[S]?.length && !state.elicitation.global?.length, "settled forms")
    sync.dispose()
  })

  test("MCP elicitation replies: accept carries the answer, a plain cancel carries no reason", async () => {
    const { engine, sync, state, event } = await connected()
    event("form.created", { form: { id: "frm_a", sessionID: S, title: "Login", metadata: { kind: "mcp-elicitation", server: "gh", message: "Sign in" }, fields: [{ key: "user", type: "string" }] } })
    event("form.created", { form: { id: "frm_c", sessionID: S, title: "Open", metadata: { kind: "mcp-elicitation", server: "web" }, fields: [] } })
    await waitFor(() => state.elicitation[S]?.length === 2, "two elicitations")
    const feed = createApprovalFeed({ sync, directory: D, sessionID: () => S })
    const [accept, cancel] = feed.elicitations()
    expect(accept).toMatchObject({ id: "frm_a", server: "gh", message: "Sign in" })
    await feed.replyElicitation(accept!, { action: "accept", content: { user: "me" } })
    expect(engine.calls.at(-1)).toMatchObject({ method: "POST", path: `/api/session/${S}/form/frm_a/reply`, body: { answer: { user: "me" } } })
    await feed.replyElicitation(cancel!, { action: "cancel" })
    const cancelled = engine.calls.at(-1)!
    expect(cancelled).toMatchObject({ method: "DELETE", path: `/api/session/${S}/form/frm_c` })
    expect(cancelled.query.get("message") ?? cancelled.body?.message ?? null).toBeNull()
    sync.dispose()
  })
})

describe("MCP failure codes, project filtering, server switching", () => {
  test("#1724: a registered failure code moves into `code` and leaves the text; net layers go to metadata", async () => {
    expect(mcpStatus({ status: "failed", error: withFailureCode("dependency_missing", "uv not found") } as never)).toEqual({ status: "failed", error: "uv not found", code: "dependency_missing" } as never)
    expect(mcpStatus({ status: "failed", error: "plain" } as never)).toEqual({ status: "failed", error: "plain" } as never)
    expect(errorData(withFailureCode("tcp", "refused"))).toEqual({ message: "refused", metadata: { codepuppyNetLayer: "tcp" } })
    const engine = fakeEngine()
    engine.state.mcp = [{ name: "fs", status: { status: "failed", error: withFailureCode("spawn_failed", "boom") } }]
    const sync = createEngineSync({ client: createEngineClient(SIDECAR, { fetch: engine.fetch }) })
    const dir = sync.directory(D)
    await dir.ready()
    expect(dir.state.mcp.fs).toEqual({ status: "failed", error: "boom", code: "spawn_failed" } as never)
  })

  test("Code Puppy's own directories are not projects; the default workspace is once it has a conversation", async () => {
    const engine = fakeEngine()
    engine.state.projects = [
      { id: "prj_s", canonical: "/scratch", time: { created: 0 }, sandboxes: [] },
      { id: "prj_d", canonical: "/home/Code Puppy", time: { created: 0 }, sandboxes: [] },
      { id: "prj_1", canonical: D, vcs: "git", time: { created: 0 }, sandboxes: [] },
    ]
    const internal = async () => ({ scratch: ["/scratch"], defaultWorkspace: ["/home/Code Puppy"] })
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch, internalDirectories: internal })
    expect((await client.project.list()).map((project) => project.worktree)).toEqual([D])
    engine.state.sessions.push({ ...sessionInfo("ses_d", "/home/Code Puppy"), projectID: "prj_d" })
    expect((await client.project.list()).map((project) => project.worktree)).toEqual(["/home/Code Puppy", D])
    expect(engine.calls.find((call) => call.path === "/api/project")!.headers.get("authorization")).toBe(`Basic ${btoa("opencode:pw")}`)
  })

  test("switching the active server switches the client; a changed password is a new connection", async () => {
    const wsl: Conn.Any = { type: "sidecar", variant: "wsl", distro: "Ubuntu", http: { url: "http://127.0.0.1:5000", password: "a" } }
    let servers: Conn.Any[] = [SIDECAR, wsl]
    const engine = fakeEngine()
    const server = createEngineServer({ defaultServer: "sidecar" as Conn.Key, servers: () => servers, client: { fetch: engine.fetch } })
    expect(server.key).toBe("sidecar" as Conn.Key)
    expect(server.isLocal()).toBe(true)
    expect(server.client()!.origin).toBe("http://127.0.0.1:4096")
    server.setActive("wsl:Ubuntu" as Conn.Key)
    const first = server.client()!
    expect(first.origin).toBe("http://127.0.0.1:5000")
    expect(server.client()).toBe(first)
    servers = [SIDECAR, { ...wsl, http: { ...wsl.http, password: "b" } }]
    expect(server.client()).not.toBe(first)
    expect(await server.checkHealth()).toBe(true)
    expect(server.healthy()).toBe(true)
  })

  test("listing a nested folder keeps each entry's own path: no folder name is joined twice (#1942)", async () => {
    const engine = fakeEngine()
    engine.state.files = {
      "": [{ name: "QA-Quality-R1", type: "directory" }, { name: "root.pdf", type: "file" }],
      "QA-Quality-R1": [{ name: "a", type: "directory" }, { name: "report.docx", type: "file" }],
      "QA-Quality-R1/a/b": [{ name: "c.pdf", type: "file" }],
    }
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    const pick = (nodes: Awaited<ReturnType<typeof client.file.list>>) => nodes.map(({ name, path, absolute, type }) => ({ name, path, absolute, type }))
    expect(pick(await client.file.list(D))).toEqual([
      { name: "QA-Quality-R1", path: "QA-Quality-R1", absolute: `${D}/QA-Quality-R1`, type: "directory" },
      { name: "root.pdf", path: "root.pdf", absolute: `${D}/root.pdf`, type: "file" },
    ])
    expect(pick(await client.file.list(D, "QA-Quality-R1"))).toEqual([
      { name: "a", path: "QA-Quality-R1/a", absolute: `${D}/QA-Quality-R1/a`, type: "directory" },
      { name: "report.docx", path: "QA-Quality-R1/report.docx", absolute: `${D}/QA-Quality-R1/report.docx`, type: "file" },
    ])
    expect(pick(await client.file.list(D, "QA-Quality-R1/a/b"))).toEqual([
      { name: "c.pdf", path: "QA-Quality-R1/a/b/c.pdf", absolute: `${D}/QA-Quality-R1/a/b/c.pdf`, type: "file" },
    ])
  })

  test("sessions listed when a folder loads are located before anyone opens them (#1957)", async () => {
    const engine = fakeEngine()
    engine.state.sessions = [sessionInfo(), sessionInfo("ses_unopened")]
    const sync = createEngineSync({ client: createEngineClient(SIDECAR, { fetch: engine.fetch }) })
    await sync.directory(D).ready()
    // 第一次点开同一工作区里没开过的会话:它所在的目录已经知道,工作区键不会短暂变成未知。
    expect(sync.session.directoryOf("ses_unopened")).toBe(D)
    expect(sync.session.state("ses_unopened")).toBe(sync.directory(D).state)
  })

  test("opening a session that no longer exists raises sessionNotFound instead of throwing", async () => {
    const engine = fakeEngine()
    const sync = createEngineSync({ client: createEngineClient(SIDECAR, { fetch: engine.fetch }) })
    await sync.directory(D).ready()
    await sync.session.sync(D, "ses_gone")
    expect(sync.global.sessionNotFound).toEqual({ directory: D, sessionID: "ses_gone" })
  })
})

// `#1918` / `#1932`(DESIGN-v033-core-reliability §4.7):客户端铸 messageID、普通发送一律排队;传输类失败只读对账,绝不自动重发。
describe("send admission: client messageID, queue delivery, read-only reconciliation", () => {
  const prompts = (engine: ReturnType<typeof fakeEngine>) => engine.calls.filter((call) => call.method === "POST" && call.path.endsWith("/prompt"))
  const text = (value: string) => [{ type: "text" as const, text: value }]

  test("an ordinary send carries the caller's messageID and queues; the skill and command entries queue too", async () => {
    const engine = fakeEngine()
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    const messageID = mintMessageID()
    expect(messageID.startsWith("msg_")).toBe(true)
    expect(await client.session.promptAsync(S, { messageID, delivery: "queue", parts: text("hi") })).toEqual({ admitted: true })
    expect(prompts(engine).map((call) => [call.body.id, call.body.delivery])).toEqual([[messageID, "queue"]])
    engine.state.skills = [{ id: "review" }]
    await client.session.command(S, { command: "review" })
    expect(prompts(engine).at(-1)!.body.delivery).toBe("queue")
    await client.session.command(S, { command: "deploy", arguments: "now" })
    expect(engine.calls.find((call) => call.method === "POST" && call.path.endsWith("/command"))!.body.delivery).toBe("queue")
  })

  test("the engine admitted it but the reply never arrived: the inbox confirms the same id, and nothing is sent twice", async () => {
    const engine = fakeEngine()
    engine.state.onPrompt = (call) => {
      engine.state.inbox.push({ id: call.body.id, sessionID: S, type: "user", delivery: "queue", time: { created: 1 }, data: { text: "hi" } })
      throw new TypeError("socket hang up")
    }
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", parts: text("hi") })).toEqual({ admitted: true })
    expect(prompts(engine)).toHaveLength(1)
  })

  test("already delivered when reconciliation looks: the newest message page confirms it", async () => {
    const engine = fakeEngine()
    engine.state.onPrompt = (call) => {
      engine.state.messages.push(user(call.body.id, "hi"))
      return Response.json({ message: "upstream reset" }, { status: 502 })
    }
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", parts: text("hi") })).toEqual({ admitted: true })
    expect(prompts(engine)).toHaveLength(1)
  })

  test("an enqueue event seen while reconciling confirms admission even when both reads miss it", async () => {
    const engine = fakeEngine()
    let open!: () => void
    engine.state.inboxGate = new Promise<void>((resolve) => (open = resolve))
    engine.state.onPrompt = () => {
      throw new TypeError("connection reset")
    }
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    const messageID = mintMessageID()
    const result = client.session.promptAsync(S, { messageID, delivery: "queue", parts: text("hi") })
    await waitFor(() => engine.connections() === 1 && engine.calls.some((call) => call.path.endsWith("/inbox")), "reconciliation watching")
    engine.push({ type: "session.inbox.enqueued", location: { directory: D }, data: { sessionID: S, inboxID: messageID, item: { type: "user", data: { text: "hi" } } } })
    await new Promise((resolve) => setTimeout(resolve, 20))
    open()
    expect(await result).toEqual({ admitted: true })
    expect(prompts(engine)).toHaveLength(1)
  })

  test("a typed engine refusal is definite and not reconciled; a selection failure never reaches the prompt", async () => {
    const engine = fakeEngine()
    engine.state.onPrompt = () => Response.json({ _tag: "SessionNotFoundError", message: "gone" }, { status: 404 })
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", parts: text("hi") })).toEqual({ admitted: false, failure: { kind: "definite", error: "session-not-found" } })
    expect(engine.calls.some((call) => call.path.endsWith("/inbox"))).toBe(false)
    engine.state.onPrompt = () => Response.json({ _tag: "ConflictError", message: "other type" }, { status: 409 })
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", parts: text("hi") })).toEqual({ admitted: false, failure: { kind: "definite", error: "conflict" } })
    const before = prompts(engine).length
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", agent: "plan", parts: text("hi") })).toEqual({ admitted: false, failure: { kind: "definite", error: "selection-failed" } })
    expect(prompts(engine)).toHaveLength(before)
  })

  test("a session gone while its agent or model is being selected stays session-not-found, and nothing is sent", async () => {
    const engine = fakeEngine()
    const gone = new Set<string>()
    const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input))
      const method = init?.method ?? "GET"
      if (gone.has(`${method} ${url.pathname}`)) return Response.json({ _tag: "SessionNotFoundError", message: "gone" }, { status: 404 })
      return engine.fetch(input, init)
    }) as typeof globalThis.fetch
    const client = createEngineClient(SIDECAR, { fetch })
    const notFound = { admitted: false, failure: { kind: "definite", error: "session-not-found" } }
    gone.add(`POST /api/session/${S}/agent`)
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", agent: "plan", parts: text("hi") })).toEqual(notFound)
    gone.add(`GET /api/session/${S}`)
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", parts: text("hi") })).toEqual(notFound)
    gone.clear()
    gone.add(`POST /api/session/${S}/model`)
    expect(await client.session.promptAsync(S, { messageID: mintMessageID(), delivery: "queue", model: { providerID: "p", modelID: "m" }, parts: text("hi") })).toEqual(notFound)
    expect(prompts(engine)).toHaveLength(0)
  })

  test("never seen by the engine: ambiguous failure, and the user's own resend with the same id is the only retry", async () => {
    const engine = fakeEngine()
    engine.state.onPrompt = () => {
      throw new TypeError("offline")
    }
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    const messageID = mintMessageID()
    expect(await client.session.promptAsync(S, { messageID, delivery: "queue", parts: text("hi") })).toEqual({ admitted: false, failure: { kind: "ambiguous", cause: "transport" } })
    expect(prompts(engine)).toHaveLength(1)
    engine.state.onPrompt = () => Response.json({ message: "boom" }, { status: 500 })
    expect(await client.session.promptAsync(S, { messageID, delivery: "queue", parts: text("hi") })).toEqual({ admitted: false, failure: { kind: "ambiguous", cause: "server-error" } })
    expect(prompts(engine).map((call) => call.body.id)).toEqual([messageID, messageID])
  })

  test("a submission keeps its messageID while the content is unchanged and mints a new one once it changes", () => {
    const base = { directory: D, sessionID: S, snapshot: { text: "hi", parts: text("hi") } }
    const first = promptSubmission(undefined, base)
    expect(promptSubmission(first, { ...base, snapshot: { text: "hi", parts: text("hi") } }).messageID).toBe(first.messageID)
    expect(promptSubmission(first, { ...base, snapshot: { text: "hi!", parts: text("hi!") } }).messageID).not.toBe(first.messageID)
    expect(promptSubmission(first, { ...base, snapshot: { ...base.snapshot, agent: "plan" } }).messageID).not.toBe(first.messageID)
    expect(promptSubmission(first, { ...base, sessionID: "ses_2" }).messageID).not.toBe(first.messageID)
  })
})

describe("reducer and message shapes", () => {
  test("a deleted session takes its messages, parts and pending requests with it; archived ones leave the list", () => {
    const state = emptyDirectory()
    const info = { id: S, slug: S, projectID: "p", directory: D, title: "t", version: "", time: { created: 1, updated: 1 } }
    reduceDirectory(state, { type: "session.created", properties: { info } })
    reduceDirectory(state, { type: "message.updated", properties: { info: { id: "m1", sessionID: S, role: "user", time: { created: 1 }, agent: "", model: { providerID: "", modelID: "" } } } })
    reduceDirectory(state, { type: "message.part.updated", properties: { part: { id: "m1:0000", sessionID: S, messageID: "m1", type: "text", text: "a" } } })
    reduceDirectory(state, { type: "message.part.delta", properties: { sessionID: S, messageID: "m1", partID: "m1:0000", field: "text", delta: "b" } })
    expect((state.part.m1![0] as { text: string }).text).toBe("ab")
    reduceDirectory(state, { type: "permission.asked", properties: { id: "per", sessionID: S, permission: "read", patterns: [], metadata: {}, always: [] } })
    reduceDirectory(state, { type: "session.deleted", properties: { sessionID: S } })
    expect([state.session, state.message[S], state.part.m1, state.permission[S]]).toEqual([[], undefined, undefined, undefined])
    reduceDirectory(state, { type: "session.updated", properties: { info } })
    reduceDirectory(state, { type: "session.updated", properties: { info: { ...info, time: { ...info.time, archived: 5 } } } })
    expect(state.session).toEqual([])
  })

  test("a turn that failed before its first step shows as the turn's assistant error with the 0.1.26 name", () => {
    const listed = toMessages(S, [
      user("msg_u", "hi") as never,
      { id: "msg_i", type: "idle", outcome: "failed", time: { created: 3 }, error: { type: "provider.auth", message: "no key" } } as never,
    ])
    expect(listed.map((item) => item.info.role)).toEqual(["user", "assistant"])
    expect(listed[1]!.info).toMatchObject({ parentID: "msg_u", error: { name: "ProviderAuthError", data: { message: "no key" } } })
  })
})

// S-11(DESIGN-local-plugin-install §4.14):新默认助手(包默认、用户 default_agent)只带新会话,不强切已运行会话。ext 在会话第一条
// 消息时把当时的默认钉进会话 metadata;这里判 renderer 的一半:不带 agent 的消息回到钉住的那个,不跟随助手列表后来的第一项。
// 假 2.x 引擎按引擎的规则选助手(会话记着 agent 就用它),经生产的 createEngineClient → promptAsync 发消息,看每一轮由哪个助手跑。
test("a session keeps the default it started with when a later default appears", async () => {
  const sessions: Record<string, { agent?: string; pinned?: string }> = { ses_running: { agent: "build", pinned: "build" }, ses_led: { agent: "adlc-orchestrator", pinned: "adlc-orchestrator" } }
  const state = { agents: ["adlc-orchestrator", "build", "plan"], turns: [] as string[] }
  const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = new Request(input, init)
    const path = new URL(request.url).pathname
    if (path === "/api/agent") return Response.json({ data: state.agents.map((id) => ({ id })) })
    const match = /^\/api\/session\/([^/]+)(\/agent|\/prompt)?$/.exec(path)
    const session = match && sessions[match[1]!]
    if (!match || !session) return new Response(`unexpected ${request.method} ${path}`, { status: 500 })
    if (request.method === "GET")
      return Response.json({ data: { ...sessionInfo(match[1]), agent: session.agent, ...(session.pinned ? { metadata: { [SESSION_DEFAULT_AGENT_KEY]: session.pinned } } : {}) } })
    const body = (await request.json()) as { agent?: string }
    if (match[2] === "/agent") session.agent = body.agent
    if (match[2] !== "/prompt") return new Response(null, { status: 204 })
    state.turns.push(session.agent ?? state.agents[0]!)
    return Response.json({ data: { id: "msg_turn" } })
  }) as typeof globalThis.fetch
  const client = createEngineClient(SIDECAR, { fetch })
  const send = async (sessionID: string, agent?: string) => {
    await client.session.promptAsync(sessionID, { messageID: mintMessageID(), delivery: "queue", parts: [{ type: "text", text: "work" }], ...(agent ? { agent } : {}) })
    return state.turns.at(-1)
  }
  expect(await send("ses_running")).toBe("build")
  expect(await send("ses_running", "codepuppy-ask")).toBe("codepuppy-ask")
  expect(await send("ses_running")).toBe("build")
  expect(await send("ses_running", "plan")).toBe("plan")
  expect(await send("ses_running")).toBe("build")
  expect(await send("ses_led", "codepuppy-readonly")).toBe("codepuppy-readonly")
  expect(await send("ses_led")).toBe("adlc-orchestrator")
  // The pinned package agent left with its package: the session takes today's default instead of a missing agent.
  state.agents = ["build", "plan"]
  expect(await send("ses_led", "codepuppy-ask")).toBe("codepuppy-ask")
  expect(await send("ses_led")).toBe("build")
})
