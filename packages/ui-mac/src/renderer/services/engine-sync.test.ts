// `#1910` 2b:renderer 原生引擎服务与同步 store。假引擎站在 `fetch` 后面(路由 + `/api/event` SSE),真原生客户端(makeEngineApi)
// 客户端照常序列化请求、解析事件流 —— 走的是生产的连线路径,只把引擎换成可控的内存实现。
import { describe, expect, test } from "bun:test"
import { withFailureCode } from "@opencode/schema/codepuppy-net-failure"
import type { EngineEvent, ServerConnection as Conn } from "../../shared/engine-types"
import { createEngineClient, mintMessageID, promptSubmission } from "./engine-client"
import { ELICITATION_DECLINED, mcpStatus, windowMcpSignIns } from "./engine-mcp-signin"
import { errorData, toMessages } from "./engine-shapes"
import { createEngineSync, emptyDirectory, reduceDirectory } from "../stores/engine-sync"
import { createApprovalFeed } from "../stores/engine-permissions"
import { createPendingRequests, resolveRequestAgent } from "../stores/pending-requests"
import { cancelForm, replyForm } from "./engine-approvals"
import { createEngineServer, HEALTH_TIMEOUT_MS, SERVER_HEARTBEAT_MS, STREAM_STALL_MS } from "../stores/engine-server"
import { subscribeSseReconnected } from "../runtime-recovery"
import { requestFingerprint } from "../../shared/permission-fingerprint"
import { toPermissionRequest } from "../../shared/engine-types"
import { turnDiffsOf } from "../codepuppy-ui/session-rail/review/review-turn-diffs"
import { SESSION_DEFAULT_AGENT_KEY } from "../../../../ext/host/shared/permission-tier"
import { createInboxQueue, inboxEventOf } from "../features/session-dock/inbox-queue"
import { remindsFor } from "../shell/notifications"

const D = "/work/app"
const S = "ses_1"
const sessionInfo = (id = S, directory = D, parentID?: string, agent?: string) => ({ id, projectID: "prj_1", location: { directory }, title: "t", time: { created: 1, updated: 1 }, ...(parentID ? { parentID } : {}), ...(agent ? { agent } : {}) })
const user = (id: string, text: string) => ({ id, type: "user", text, time: { created: 1 } })
const assistant = (id: string, content: unknown[]) => ({ id, type: "assistant", agent: "build", model: { id: "m", providerID: "p" }, content, time: { created: 2 } })
const permission = (id: string, sessionID = S) => ({ id, sessionID, action: "shell", resources: ["ls"], save: ["ls *"], source: { type: "tool", messageID: "msg_a", id: "call_1" } })

type Call = { method: string; path: string; query: URLSearchParams; headers: Headers; body: any; signal?: AbortSignal | null }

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
    /** 探活失败(引擎忙或死,`/api/info` 回 503)。 */
    infoDown: false,
    /** 事件流订不上(`/api/event` 回 503)。 */
    eventDown: false,
    /** 下一次 GET `path` 等到 `release` 才答,答的是 `data`;它不理会请求的中止 —— 迟到的应答照样送达(一次性)。 */
    hold: undefined as { path: string; release: Promise<void>; data: unknown } | undefined,
    onReply: (_requestID: string) => {},
    skills: [] as Array<{ id: string }>,
    inboxGate: undefined as Promise<void> | undefined,
    /** 消息列表一页最多给几条(最新在前);缺省给全部。 */
    pageLimit: undefined as number | undefined,
    /** 发送的处理:默认受理(回执带请求里的 id)。 */
    onPrompt: (call: Call): Response | Promise<Response> => Response.json({ data: { id: call.body.id ?? "msg_engine", sessionID: S, type: "user", delivery: call.body.delivery ?? "steer" } }),
  }
  const push = (event: Record<string, unknown>) => {
    for (const controller of streams) controller.enqueue(encoder.encode(`data: ${JSON.stringify(event)}\n\n`))
  }
  const json = (value: unknown, status = 200) => Response.json(value, { status })
  const empty = () => new Response(null, { status: 204 })
  const routes: Array<[string, RegExp, (call: Call, match: RegExpMatchArray) => Response | Promise<Response>]> = [
    ["GET", /^\/api\/event$/, (call) => {
      if (state.eventDown) return json({ message: "down" }, 503)
      let own: ReadableStreamDefaultController<Uint8Array>
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          own = controller
          streams.add(controller)
          controller.enqueue(encoder.encode(`data: ${JSON.stringify({ type: "server.connected", data: {} })}\n\n`))
          // 真 fetch 在请求被中止时断开响应体;假引擎照做,否则被中止的旧流会一直算在连接数里。
          call.signal?.addEventListener("abort", () => {
            if (streams.delete(controller)) controller.error(new DOMException("aborted", "AbortError"))
          }, { once: true })
        },
        cancel: () => void streams.delete(own),
      })
      return new Response(body, { headers: { "content-type": "text/event-stream" } })
    }],
    ["GET", /^\/api\/info$/, () => (state.infoDown ? json({ message: "busy" }, 503) : json({ version: "2.2.6" }))],
    ["GET", /^\/api\/location$/, () => json({ directory: D, project: { id: "prj_1", canonical: D } })],
    ["GET", /^\/api\/session$/, (call) => {
      const parent = call.query.get("parentID")
      const underParent = (item: { parentID?: string }) => parent === null || (parent === "null" ? !item.parentID : item.parentID === parent)
      return json({ data: state.sessions.filter((item) => (!call.query.get("project") || item.projectID === call.query.get("project")) && underParent(item)), cursor: {} })
    }],
    ["GET", /^\/api\/session\/active$/, () => json({ data: state.active })],
    // 新的在前按 limit 分页(cursor = 偏移);不带 limit 或按 asc 读时原样整段返回。pageLimit 把一页再压小(精确读那一条才找得到页外的)。
    ["GET", /^\/api\/session\/([^/]+)\/message$/, (call) => {
      const desc = [...state.messages].reverse()
      const limit = Number(call.query.get("limit") ?? 0)
      if (!limit || call.query.get("order") === "asc") return json({ data: desc.slice(0, state.pageLimit), cursor: {} })
      const size = Math.min(limit, state.pageLimit ?? limit)
      const start = Number(call.query.get("cursor") ?? 0)
      return json({ data: desc.slice(start, start + size), cursor: start + size < desc.length ? { next: String(start + size) } : {} })
    }],
    ["GET", /^\/api\/session\/([^/]+)\/message\/([^/]+)$/, (_, m) => {
      const found = state.messages.find((item: any) => item.id === m[2])
      return found ? json({ data: found }) : json({ _tag: "MessageNotFoundError", messageID: m[2], message: "not found" }, 404)
    }],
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
    ["POST", /^\/api\/rpc\/([^/]+)\/([^/]+)$/, () => json({ output: null })],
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
    const call: Call = { method, path: url.pathname, query: url.searchParams, headers: new Headers(init?.headers), body: init?.body ? JSON.parse(String(init.body)) : undefined, signal: init?.signal }
    calls.push(call)
    const hold = state.hold
    if (hold && method === "GET" && url.pathname === hold.path) {
      state.hold = undefined
      await hold.release
      return json({ data: hold.data })
    }
    for (const [verb, pattern, handle] of routes) {
      const match = url.pathname.match(pattern)
      if (verb === method && match) return handle(call, match)
    }
    return Response.json({ message: `unrouted ${method} ${url.pathname}` }, { status: 500 })
  }) as typeof globalThis.fetch
  /** 服务端心跳(注释帧,不带事件)。 */
  const heartbeat = () => {
    for (const controller of streams) controller.enqueue(encoder.encode(": heartbeat\n\n"))
  }
  /** 服务端把现有事件流全部断开。 */
  const drop = () => {
    for (const controller of [...streams]) {
      streams.delete(controller)
      controller.close()
    }
  }
  return { fetch, push, calls, state, heartbeat, drop, connections: () => streams.size, subscriptions: () => calls.filter((call) => call.path === "/api/event").length }
}

const SIDECAR: Conn.Any = { type: "sidecar", variant: "base", http: { url: "http://127.0.0.1:4096", username: "opencode", password: "pw" } }

async function waitFor(check: () => boolean, label: string) {
  for (const deadline = Date.now() + 30_000; Date.now() < deadline; ) {
    if (check()) return
    await new Promise((resolve) => setTimeout(resolve, 5))
  }
  throw new Error(`timed out waiting for ${label}`)
}

async function connected(engine = fakeEngine(), sleep?: (ms: number, signal: AbortSignal) => Promise<void>) {
  const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
  const sync = createEngineSync({ client, sleep })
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

  // DESIGN-desktop-execution-feedback §4.1 系统通知:通用完成/出错提醒按终态 idle 锚前的原输入归属排除自动化回合。
  describe("turn owner: the idle anchor of the turn-end event and the input before it", () => {
    const idleOf = (eventID: string, outcome = "succeeded") => ({ id: eventID.replace(/^evt_/, "msg_"), type: "idle", outcome, time: { created: 9 } })
    const automationInput = (id: string, runId: string) => ({ ...user(id, "定时任务"), metadata: { codepuppyAutomationRunId: runId } })
    const synthetic = (id: string) => ({ id, type: "synthetic", text: "cloud job finished", time: { created: 5 } })
    const end = (engine: ReturnType<typeof fakeEngine>, id: string, type = "session.execution.succeeded", extra: Record<string, unknown> = {}) =>
      engine.push({ id, type, location: { directory: D }, data: { sessionID: S, ...extra } })
    const owners = (seen: Array<{ event: EngineEvent }>, type: "session.idle" | "session.error") =>
      seen.flatMap(({ event }) => (event.type === type ? [(event.properties as { owner: string }).owner] : []))
    const reminds = (seen: Array<{ event: EngineEvent }>) => seen.filter(({ event }) => event.type === "session.idle" || event.type === "session.error").map(({ event }) => remindsFor(event, () => undefined))

    test("a person's own input owns its turn and reminds", async () => {
      const { engine, seen } = await connected()
      engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [{ type: "text", text: "Hello" }]), idleOf("evt_t1")]
      end(engine, "evt_t1")
      await waitFor(() => owners(seen, "session.idle").length === 1, "idle")
      expect(owners(seen, "session.idle")).toEqual(["user"])
      expect(reminds(seen)).toEqual([true])
    })

    test("an automation run's turn, and the synthetic flow-back after it, do not remind; the next human input does", async () => {
      const { engine, seen } = await connected()
      engine.state.messages = [automationInput("msg_run", "auto-t-1"), assistant("msg_a", [{ type: "text", text: "dispatched" }]), idleOf("evt_t1")]
      end(engine, "evt_t1")
      await waitFor(() => owners(seen, "session.idle").length === 1, "automation idle")
      engine.state.messages = [...engine.state.messages, synthetic("msg_syn"), assistant("msg_b", [{ type: "text", text: "report" }]), idleOf("evt_t2")]
      end(engine, "evt_t2")
      await waitFor(() => owners(seen, "session.idle").length === 2, "flow-back idle")
      engine.state.messages = [...engine.state.messages, user("msg_h", "thanks"), assistant("msg_c", [{ type: "text", text: "ok" }]), idleOf("evt_t3")]
      end(engine, "evt_t3")
      await waitFor(() => owners(seen, "session.idle").length === 3, "human idle")
      expect(owners(seen, "session.idle")).toEqual(["automation", "automation", "user"])
      expect(reminds(seen)).toEqual([false, false, true])
    })

    test("negative: the steer landed but the input was withdrawn before delivery — the empty settlement owns no input and does not remind", async () => {
      const { engine, seen } = await connected()
      engine.state.messages = [idleOf("evt_empty")]
      end(engine, "evt_empty")
      // A turn end whose anchor is not in the store (no idle message for this event) is not trusted either.
      engine.state.messages = [user("msg_u", "hi")]
      end(engine, "evt_missing", "session.execution.interrupted")
      await waitFor(() => owners(seen, "session.idle").length === 2, "idles")
      expect(owners(seen, "session.idle")).toEqual(["unknown", "unknown"])
      expect(reminds(seen)).toEqual([false, false])
    })

    test("a failure whose 20-message window starts exactly at a described synthetic flow-back pages back (past one 200-message page) to the automation input: no error or completion reminder; a later human turn reminds", async () => {
      const { engine, seen } = await connected()
      const described = { id: "msg_syn", type: "synthetic", text: "cloud job finished", description: "云任务结果", time: { created: 5 } }
      const work = Array.from({ length: 18 }, (_, index) => assistant(`msg_w${String(index).padStart(2, "0")}`, [{ type: "text", text: `step ${index}` }]))
      // 原输入与回流之间还有一长段工作:原输入落在逐页读的第二页(每页 200 条)。
      const earlier = Array.from({ length: 200 }, (_, index) => assistant(`msg_e${String(index).padStart(3, "0")}`, [{ type: "text", text: `work ${index}` }]))
      engine.state.messages = [automationInput("msg_run", "auto-t-3"), ...earlier, idleOf("evt_t1"), described, ...work, idleOf("evt_f1", "failed")]
      end(engine, "evt_f1", "session.execution.failed", { error: { message: "boom" } })
      await waitFor(() => owners(seen, "session.idle").length === 1, "automation failure idle")
      engine.state.messages = [...engine.state.messages, user("msg_h", "again"), idleOf("evt_f2", "failed")]
      end(engine, "evt_f2", "session.execution.failed", { error: { message: "boom" } })
      await waitFor(() => owners(seen, "session.idle").length === 2, "human failure idle")
      expect(owners(seen, "session.error")).toEqual(["automation", "user"])
      expect(owners(seen, "session.idle")).toEqual(["automation", "user"])
      expect(reminds(seen)).toEqual([false, false, true, true])
    })

    test("negative: the backward owner pages fail (503) on a stopped turn whose window starts at a described flow-back — the session still settles idle, with no completion reminder", async () => {
      const engine = fakeEngine()
      const base = engine.fetch
      // 只让归属的逐页读(每页 200 条、从新往旧)失败;快照的 20 条窗口照常读到。
      engine.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(String(input))
        if (/\/message$/.test(url.pathname) && url.searchParams.get("limit") === "200") return Response.json({ message: "busy" }, { status: 503 })
        return base(input, init)
      }) as typeof globalThis.fetch
      const { state, seen, event } = await connected(engine)
      const described = { id: "msg_syn", type: "synthetic", text: "cloud job finished", description: "云任务结果", time: { created: 5 } }
      const work = Array.from({ length: 18 }, (_, index) => assistant(`msg_w${String(index).padStart(2, "0")}`, [{ type: "text", text: `step ${index}` }]))
      engine.state.messages = [automationInput("msg_run", "auto-t-4"), idleOf("evt_t1"), described, ...work]
      event("session.execution.started", {})
      await waitFor(() => state.session_status[S]?.type === "busy", "busy")
      engine.state.messages = [...engine.state.messages, idleOf("evt_stop", "interrupted")]
      end(engine, "evt_stop", "session.execution.interrupted")
      await waitFor(() => state.session_status[S]?.type === "idle", "idle after a failed owner read")
      expect(owners(seen, "session.idle")).toEqual(["unknown"])
      expect(reminds(seen)).toEqual([false])
    })

    test("an automation run's failure raises no chat error reminder; a person's failure still does", async () => {
      const { engine, seen } = await connected()
      engine.state.messages = [automationInput("msg_run", "auto-t-2"), idleOf("evt_f1", "failed")]
      end(engine, "evt_f1", "session.execution.failed", { error: { message: "boom" } })
      await waitFor(() => owners(seen, "session.error").length === 1, "automation error")
      engine.state.messages = [...engine.state.messages, user("msg_h", "again"), idleOf("evt_f2", "failed")]
      end(engine, "evt_f2", "session.execution.failed", { error: { message: "boom" } })
      await waitFor(() => owners(seen, "session.error").length === 2, "human error")
      expect(owners(seen, "session.error")).toEqual(["automation", "user"])
      expect(seen.filter(({ event }) => event.type === "session.error").map(({ event }) => remindsFor(event, () => undefined))).toEqual([false, true])
    })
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
  const inboxSeen = (seen: Array<{ event: EngineEvent }>, inboxID: string) =>
    seen.some(({ event }) => event.type === "session.inbox.enqueued" && (event.properties as { inboxID?: string }).inboxID === inboxID)
  const enqueue = (engine: ReturnType<typeof fakeEngine>, inboxID: string, type = "user", sessionID = S) =>
    engine.push({ type: "session.inbox.enqueued", created: 2_000, location: { directory: D }, data: { sessionID, inboxID, item: { type, data: { text: "queued" } } } })

  test("#1946 a queued send keeps a retrying session's retry, and a session the bootstrap found running stays busy", async () => {
    const { engine, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [])]
    event("session.execution.started", {})
    event("session.retry.scheduled", { attempt: 1, at: 9_000, error: { message: "overloaded" } })
    await waitFor(() => state.session_status[S]?.type === "retry", "retry")
    enqueue(engine, "msg_q")
    await waitFor(() => inboxSeen(seen, "msg_q"), "queued send projected")
    expect(state.session_status[S]?.type).toBe("retry")
    expect(statusesOf(seen)).toEqual(["awaiting-first-token", "retry"])

    const running = fakeEngine()
    running.state.active = { [S]: {} }
    const bootstrapped = await connected(running)
    expect(bootstrapped.state.session_status[S]).toEqual({ type: "busy" })
    enqueue(running, "msg_r")
    await waitFor(() => inboxSeen(bootstrapped.seen, "msg_r"), "queued send on a running session projected")
    expect(bootstrapped.state.session_status[S]).toEqual({ type: "busy" })
    expect(statusesOf(bootstrapped.seen)).toEqual([])
  })

  // SPEC-desktop-execution-feedback AC-06(DESIGN §4.3):原轮被停止(或结束)之后,它迟到的流 / 工具帧不把会话重新标成生成中;
  // 下一轮开始照常进入阶段,下一条仍可发送。变异验证:去掉 settled 判断 ⇒ 迟到帧把状态翻回 busy,本条转红。
  test("after a turn is interrupted, late frames of that turn do not mark it generating again; the next turn still does", async () => {
    const { engine, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [])]
    event("session.execution.started", {})
    event("session.text.delta", { assistantMessageID: "msg_a", ordinal: 0, delta: "a" })
    await waitFor(() => statusesOf(seen).at(-1) === "streaming", "streaming")
    event("session.execution.interrupted", {})
    await waitFor(() => state.session_status[S]?.type === "idle", "interrupted")
    event("session.text.delta", { assistantMessageID: "msg_a", ordinal: 0, delta: "late" })
    event("session.tool.input.started", { assistantMessageID: "msg_a", id: "call_late" })
    event("session.inbox.delivery.changed", { inboxID: "msg_none", delivery: "queue" })
    await waitFor(() => seen.some(({ event }) => event.type === "session.inbox.delivery.changed"), "late frames processed")
    expect(state.session_status[S]?.type).toBe("idle")
    expect(statusesOf(seen)).toEqual(["awaiting-first-token", "streaming", "idle"])

    event("session.execution.started", {})
    await waitFor(() => state.session_status[S]?.type === "busy", "next turn")
    expect(statusesOf(seen).at(-1)).toBe("awaiting-first-token")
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
    await waitFor(() => seen.some(({ event }) => event.type === "session.inbox.cancelled" && (event.properties as { inboxID?: string }).inboxID === "msg_a1"), "first cancel applied")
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

  // SPEC-desktop-execution-feedback AC-06(DESIGN §4.3):排着的输入只在停靠区(它自己读收件箱),送达后才进时间线,同一条不在两处各显示一次。
  test("a queued inbox input stays out of the timeline until it is delivered, then shows exactly once", async () => {
    const { engine, sync, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [{ type: "text", text: "busy" }])]
    event("session.inbox.enqueued", { inboxID: "msg_z", item: { type: "user", payload: { text: "later" } } })
    await waitFor(() => seen.some(({ event }) => event.type === "session.inbox.enqueued"), "enqueue reached the dock's subscription")
    await waitFor(() => !!state.message[S]?.some((message) => message.id === "msg_a"), "the running turn")
    expect(state.message[S]!.some((message) => message.id === "msg_z")).toBe(false)

    engine.state.messages = [...engine.state.messages, { ...user("msg_z", "later"), time: { created: 9 } }]
    event("session.inbox.delivered", { inboxID: "msg_z" })
    await waitFor(() => state.message[S]?.find((message) => message.id === "msg_z")?.time.created === 9, "delivered message")
    expect(state.message[S]!.filter((message) => message.id === "msg_z")).toHaveLength(1)

    // 冷打开同一会话:收件箱里排着的只给停靠区(读取接口不把它当消息)。
    engine.state.inbox = [{ id: "msg_q", type: "user", payload: { text: "queued" }, time: { created: 10 } }]
    const page = await sync.client.session.messages(S, { limit: 20 })
    expect(page.messages.map((item) => item.info.id)).not.toContain("msg_q")
    sync.dispose()
  })

  test("a cancelled or re-queued input never enters the timeline; a delivery change refreshes the page", async () => {
    const { engine, sync, state, seen, event } = await connected()
    engine.state.messages = [user("msg_u", "hi"), assistant("msg_a", [{ type: "text", text: "busy" }])]
    event("session.inbox.enqueued", { inboxID: "msg_z", item: { type: "user", payload: { text: "later" } } })
    await waitFor(() => seen.some(({ event }) => event.type === "session.inbox.enqueued"), "enqueue")

    const reads = () => engine.calls.filter((call) => call.path === `/api/session/${S}/message`).length
    const before = reads()
    event("session.inbox.delivery.changed", { inboxID: "msg_z", delivery: "steer" })
    await waitFor(() => reads() > before, "snapshot after delivery change")

    event("session.inbox.cancelled", { inboxID: "msg_z" })
    event("session.inbox.enqueued", { inboxID: "msg_z", item: { type: "user", payload: { text: "later, edited" } } })
    await waitFor(() => seen.filter(({ event }) => event.type === "session.inbox.enqueued").length === 2, "re-queued")
    expect(state.message[S]?.some((message) => message.id === "msg_z") ?? false).toBe(false)
    sync.dispose()
  })

  // #1994 design §4.6:排队栏只听 sync.on;四类收件箱事件原样到达订阅者,排队栏不再等别的事件才刷新。
  test("#1994 the four inbox events reach sync.on subscribers, and the queue bar follows them", async () => {
    const { sync, seen, event } = await connected()
    const queue = createInboxQueue({ api: { list: async () => [], cancel: async () => {}, setDelivery: async () => {}, interrupt: async () => {} }, sessionID: S, onChange: () => {} })
    const off = sync.on((_directory, engineEvent) => {
      const inbox = inboxEventOf(engineEvent)
      if (inbox) queue.apply(inbox)
    })
    const inbox = () => seen.filter((item) => item.event.type.startsWith("session.inbox.")).map((item) => [item.directory, item.event.type])
    event("session.inbox.enqueued", { inboxID: "msg_z", item: { type: "user", payload: { text: "later" }, delivery: "queue" } })
    event("session.inbox.enqueued", { inboxID: "msg_y", item: { type: "user", payload: { text: "second" }, delivery: "queue" } })
    await waitFor(() => queue.items().length === 2, "two queued")
    event("session.inbox.delivery.changed", { inboxID: "msg_z", delivery: "steer" })
    await waitFor(() => queue.items()[0]?.delivery === "steer", "steer")
    event("session.inbox.delivered", { inboxID: "msg_z" })
    event("session.inbox.cancelled", { inboxID: "msg_y" })
    await waitFor(() => queue.items().length === 0, "delivered and cancelled leave")
    expect(inbox()).toEqual([
      [D, "session.inbox.enqueued"],
      [D, "session.inbox.enqueued"],
      [D, "session.inbox.delivery.changed"],
      [D, "session.inbox.delivered"],
      [D, "session.inbox.cancelled"],
    ])
    off()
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

// DESIGN-v033-plugins-preview-office §4.1(#1954):子助手在等回答时,父会话的停靠区要看见、能代答。后代只按 parentID 认,
// 子树读取并进目录的引导代次(重连随引导恢复);两个转换器都不认的表单走 form.asked / form.settled,不再静默丢弃。
describe("subagent tree, pending requests and generic forms (#1954)", () => {
  const C = "ses_child"
  const G = "ses_grand"
  const ids = (list: ReadonlyArray<{ id: string }>) => list.map((item) => item.id).sort()

  test("a tracked session's subtree is read with parentID inside the bootstrap and survives the reconnect re-bootstrap", async () => {
    // 重连时同步 store 会广播「传输已恢复」(runtime-recovery 用 window 事件)。
    ;(globalThis as { window?: unknown }).window ??= new EventTarget()
    const engine = fakeEngine()
    engine.state.sessions = [sessionInfo(S), sessionInfo(C, D, S, "explore"), sessionInfo(G, D, C)]
    const { sync, state } = await connected(engine, async () => {})
    expect(ids(state.session)).toEqual([S])
    const release = sync.trackTree(D, S)
    await sync.directory(D).refresh()
    expect(ids(state.session)).toEqual(ids([{ id: S }, { id: C }, { id: G }]))
    expect(engine.calls.filter((call) => call.path === "/api/session" && call.query.get("parentID") === S)).toHaveLength(1)
    expect(sync.session.directoryOf(G)).toBe(D)
    const before = engine.calls.length
    engine.drop()
    await waitFor(() => engine.calls.slice(before).some((call) => call.path === "/api/session" && call.query.get("parentID") === C), "re-bootstrap reads the subtree again")
    await sync.directory(D).ready()
    expect(ids(state.session)).toEqual(ids([{ id: S }, { id: C }, { id: G }]))
    release()
    await sync.directory(D).refresh()
    expect(ids(state.session)).toEqual([S])
    sync.dispose()
  })

  test("a session tracked after an in-flight bootstrap took its subtree snapshot still gets its descendants, with no manual refresh", async () => {
    ;(globalThis as { window?: unknown }).window ??= new EventTarget()
    const B = "ses_b"
    const BC = "ses_bc"
    const engine = fakeEngine()
    engine.state.sessions = [sessionInfo(S), sessionInfo(B), sessionInfo(BC, D, B)]
    const { sync, state } = await connected(engine, async () => {})
    const pending = createPendingRequests(sync)
    // 打开过 S:重新引导在快照落下之后还要重读它 —— 这一步被拦住,引导就停在「快照已取、还没结束」。
    await sync.session.sync(D, S)
    const release = Promise.withResolvers<void>()
    engine.state.hold = { path: `/api/session/${S}`, release: release.promise, data: sessionInfo(S) }
    const before = engine.calls.length
    engine.drop()
    await waitFor(() => engine.calls.slice(before).some((call) => call.path === `/api/session/${S}`), "re-bootstrap reloading the opened session")
    expect(ids(state.session)).toEqual([S, B])
    // 停靠区这时才绑定 B:那次引导的快照里没有它。
    sync.trackTree(D, B)
    release.resolve()
    await sync.directory(D).ready()
    await waitFor(() => state.session.some((session) => session.id === BC), "B's child read after the bootstrap settles")
    expect(pending.descendants(B)).toEqual([BC])
    expect(engine.calls.filter((call) => call.path === "/api/session" && call.query.get("parentID") === B)).toHaveLength(1)
    sync.dispose()
  })

  test("a session tracked before the bootstrap's snapshot is read once, by the bootstrap", async () => {
    const B = "ses_b"
    const BC = "ses_bc"
    const engine = fakeEngine()
    engine.state.sessions = [sessionInfo(S), sessionInfo(B), sessionInfo(BC, D, B)]
    const { sync, state } = await connected(engine)
    const refreshed = sync.directory(D).refresh()
    sync.trackTree(D, B)
    await refreshed
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(ids(state.session)).toEqual(ids([{ id: S }, { id: B }, { id: BC }]))
    expect(engine.calls.filter((call) => call.path === "/api/session" && call.query.get("parentID") === B)).toHaveLength(1)
    sync.dispose()
  })

  test("forTree gathers the session's and its descendants' requests plus the directory's global bucket; within() bounds the tree", async () => {
    const engine = fakeEngine()
    engine.state.sessions = [sessionInfo(S), sessionInfo(C, D, S), sessionInfo(G, D, C), sessionInfo("ses_other")]
    engine.state.permissions = [permission("per_c", C), permission("per_o", "ses_other")]
    engine.state.forms = [
      { id: "frm_q", sessionID: G, title: "Q", metadata: { kind: "question" }, fields: [{ key: "q0", title: "Pick", type: "string", options: [{ value: "A", label: "A" }] }] },
      { id: "frm_e", sessionID: "global", title: "Token", metadata: { kind: "mcp-elicitation", server: "gh" }, fields: [{ key: "token", type: "string" }] },
      { id: "frm_g", sessionID: C, title: "Plugin", metadata: { kind: "plugin-form" }, fields: [{ key: "a", type: "string" }] },
      { id: "frm_x", sessionID: "ses_other", title: "Other", metadata: { kind: "plugin-form" }, fields: [{ key: "a", type: "string" }] },
    ]
    const { sync } = await connected(engine)
    const pending = createPendingRequests(sync)
    sync.trackTree(D, S)
    await sync.directory(D).refresh()
    expect(pending.descendants(S)).toEqual([C, G])
    expect(pending.descendants(C)).toEqual([G])
    expect([pending.within(S, S), pending.within(S, G), pending.within(S, "ses_other"), pending.within(C, S)]).toEqual([true, true, false, false])
    const refs = pending.forTree(S)
    expect(refs.map((ref) => `${ref.kind}:${ref.requestID}:${ref.sessionID}`).sort()).toEqual(
      ["elicitation:frm_e:global", "form:frm_g:" + C, "permission:per_c:" + C, "question:frm_q:" + G].sort(),
    )
    expect(new Set(refs.map((ref) => ref.directory))).toEqual(new Set([D]))
    expect(refs.map((ref) => ref.createdAt)).toEqual([...refs.map((ref) => ref.createdAt)].sort((a, b) => a - b))
    expect(pending.forTree(C).map((ref) => ref.requestID).sort()).toEqual(["frm_e", "frm_g", "frm_q", "per_c"])
    sync.dispose()
  })

  test("a form neither converter knows becomes form.asked, is rebuilt by the bootstrap, and settles on reply or cancel", async () => {
    const engine = fakeEngine()
    engine.state.sessions = [sessionInfo(S), sessionInfo(C, D, S)]
    engine.state.forms = [{ id: "frm_listed", sessionID: S, title: "Pick", metadata: { kind: "plugin-form" }, fields: [{ key: "a", type: "string" }] }]
    const { sync, state, seen } = await connected(engine)
    expect(state.form[S]?.map((form) => form.id)).toEqual(["frm_listed"])
    engine.push({ type: "form.created", location: { directory: D }, data: { form: { id: "frm_live", sessionID: C, title: "Live", metadata: { kind: "plugin-form" }, fields: [{ key: "b", type: "boolean" }] } } })
    await waitFor(() => !!state.form[C]?.length, "live generic form")
    expect(seen.some(({ event }) => event.type === "form.asked" && event.properties.id === "frm_live" && event.properties.sessionID === C && event.properties.form.title === "Live")).toBe(true)
    // 会话 id 在 data.form.sessionID:投影记下它的目录,之后按会话找目录不必再问引擎。
    expect(await sync.client.directories.of(C)).toBe(D)
    expect(engine.calls.some((call) => call.path === `/api/session/${C}`)).toBe(false)
    engine.push({ type: "form.replied", location: { directory: D }, data: { id: "frm_live", sessionID: C, answer: { b: true } } })
    engine.push({ type: "form.cancelled", location: { directory: D }, data: { id: "frm_listed", sessionID: S } })
    await waitFor(() => !state.form[C]?.length && !state.form[S]?.length, "settled generic forms")
    expect(seen.filter(({ event }) => event.type === "form.settled").map(({ event }) => (event.properties as { requestID: string }).requestID).sort()).toEqual(["frm_listed", "frm_live"])
    sync.dispose()
  })

  test("generic form replies go to the session route; a global form carries the directory header", async () => {
    const { engine, sync } = await connected()
    await replyForm(sync.client.api, { id: "frm_g", sessionID: C }, { a: "x" })
    expect(engine.calls.at(-1)).toMatchObject({ method: "POST", path: `/api/session/${C}/form/frm_g/reply`, body: { answer: { a: "x" } } })
    expect(engine.calls.at(-1)!.headers.get("x-opencode-directory")).toBeNull()
    await cancelForm(sync.client.api, { id: "frm_w", sessionID: "global" }, D)
    expect(engine.calls.at(-1)).toMatchObject({ method: "DELETE", path: "/api/session/global/form/frm_w" })
    expect(engine.calls.at(-1)!.headers.get("x-opencode-directory")).toBe(encodeURIComponent(D))
    sync.dispose()
  })

  test("the approval's agent comes from the loaded messages, then the session record, then one session.get", async () => {
    const engine = fakeEngine()
    // ses_far 不是根会话、也不在登记过的子树里:目录 store 里没有它的记录。
    engine.state.sessions = [sessionInfo(S), sessionInfo(C, D, S, "explore"), sessionInfo("ses_far", D, "ses_elsewhere", "review")]
    const { sync } = await connected(engine)
    sync.trackTree(D, S)
    await sync.directory(D).refresh()
    const request = (sessionID: string) => toPermissionRequest(permission("per_x", sessionID) as never)
    // 子会话的消息没载入:记录上的 agent 就够,不再按未知助手判。
    expect(await resolveRequestAgent(sync, D, request(C))).toBe("explore")
    expect(engine.calls.some((call) => call.path === `/api/session/${C}`)).toBe(false)
    // 不在本目录 store 里的会话:问一次引擎。
    expect(await resolveRequestAgent(sync, D, request("ses_far"))).toBe("review")
    expect(engine.calls.filter((call) => call.path === "/api/session/ses_far")).toHaveLength(1)
    // 已载入消息里有就用消息的(现状)。
    sync.apply(D, { type: "message.updated", properties: { info: { id: "msg_a", sessionID: C, role: "assistant", agent: "build" } } } as never)
    expect(await resolveRequestAgent(sync, D, request(C))).toBe("build")
    engine.state.sessions = [sessionInfo(S)]
    expect(await resolveRequestAgent(sync, D, request("ses_gone"))).toBeUndefined()
    sync.dispose()
  })
})

// DESIGN-v033-core-reliability §4.1(#1918 #1919 #1920):连接状态 = 探活 + 事件流活动。假引擎的 `/api/info` 可以回 503(引擎忙或死),
// 事件流可以只发心跳注释帧或整条断开;时钟可控。断言只看 EngineServer.connection() 的投影与事件流真实被重订了几次。
describe("engine connection liveness: probe plus stream activity (#1918 #1920)", () => {
  function liveServer(engine = fakeEngine(), sleep?: (ms: number, signal: AbortSignal) => Promise<void>) {
    let clock = 1_000_000
    const server = createEngineServer({ defaultServer: "sidecar" as Conn.Key, servers: () => [SIDECAR], client: { fetch: engine.fetch }, now: () => clock, sleep })
    return { engine, server, sync: server.sync()!, advance: (ms: number) => void (clock += ms) }
  }
  async function streaming(live: ReturnType<typeof liveServer>) {
    live.sync.start()
    await waitFor(() => live.sync.global.connected, "event stream")
    await waitFor(() => live.server.connection().everReady, "stream activity marks ready")
  }

  test("before the first ready one failed probe still says starting; two quiet failures say unreachable; a passing probe says ready", async () => {
    const live = liveServer()
    live.engine.state.infoDown = true
    expect(live.server.connection().phase).toBe("cold-booting")
    await live.server.checkHealth()
    expect(live.server.connection()).toMatchObject({ phase: "cold-booting", quietProbeFailures: 1, everReady: false })
    live.advance(10_000)
    await live.server.checkHealth()
    expect(live.server.connection()).toMatchObject({ phase: "unreachable", quietProbeFailures: 2, everReady: false })
    expect(live.server.healthy()).toBe(false)
    live.engine.state.infoDown = false
    live.advance(10_000)
    await live.server.checkHealth()
    expect(live.server.connection()).toMatchObject({ phase: "ready", quietProbeFailures: 0, everReady: true })
    expect(live.server.healthy()).toBe(true)
  })

  test("any stream frame marks ready, even before a probe passed", async () => {
    const live = liveServer()
    live.engine.state.infoDown = true
    await streaming(live)
    expect(live.server.connection()).toMatchObject({ phase: "ready", everReady: true })
    expect(live.server.connection().lastActivityAt).toBeNumber()
  })

  test("a busy engine whose probes time out but whose stream still beats stays ready and is not resubscribed", async () => {
    const live = liveServer()
    await streaming(live)
    live.engine.state.infoDown = true
    for (const _ of [1, 2, 3]) {
      live.advance(10_000)
      const before = live.server.connection().lastActivityAt
      live.engine.heartbeat()
      await waitFor(() => live.server.connection().lastActivityAt !== before, "heartbeat")
      await live.server.checkHealth()
      expect(live.server.connection()).toMatchObject({ phase: "ready", quietProbeFailures: 0 })
    }
    expect(live.engine.subscriptions()).toBe(1)
  })

  test("after ready, two quiet failed probes reconnect the stream (phase reconnecting); the next server.connected is ready again", async () => {
    const live = liveServer()
    await streaming(live)
    live.advance(1_000)
    await live.server.checkHealth()
    live.engine.state.infoDown = true
    live.advance(10_000)
    await live.server.checkHealth()
    expect(live.server.connection()).toMatchObject({ phase: "ready", quietProbeFailures: 1 })
    live.advance(10_000)
    await live.server.checkHealth()
    expect(live.server.connection()).toMatchObject({ phase: "reconnecting", everReady: true })
    expect(live.server.healthy()).toBe(false)
    await waitFor(() => live.engine.subscriptions() === 2, "the stream was resubscribed")
    await waitFor(() => live.server.connection().phase === "ready", "the new stream's server.connected")
    await waitFor(() => live.engine.connections() === 1, "the old stream was released")
  })

  test("a half-open stream (no frame for longer than two heartbeats plus a probe) is resubscribed while the phase stays ready", async () => {
    const live = liveServer()
    await streaming(live)
    live.advance(STREAM_STALL_MS - 1_000)
    await live.server.checkHealth()
    expect(live.engine.subscriptions()).toBe(1)
    live.advance(2_000)
    await live.server.checkHealth()
    expect(live.server.connection().phase).toBe("ready")
    await waitFor(() => live.engine.subscriptions() === 2, "the stalled stream was resubscribed")
  })

  // DESIGN-v033-core-reliability §4.1(#1919 R1):探活发现引擎回来了而事件流还在退避里等 ⇒ 立刻重订,不让它把退避睡完。
  test("a probe that finds the engine ready again wakes an event stream still waiting to retry", async () => {
    const waits: Array<{ ms: number; aborted: boolean; release: () => void }> = []
    const sleep = (ms: number, signal: AbortSignal) =>
      new Promise<void>((resolve) => {
        const entry = { ms, aborted: signal.aborted, release: () => resolve() }
        waits.push(entry)
        if (signal.aborted) return resolve()
        signal.addEventListener("abort", () => ((entry.aborted = true), resolve()), { once: true })
      })
    const live = liveServer(fakeEngine(), sleep)
    live.engine.state.eventDown = true
    live.engine.state.infoDown = true
    live.sync.start()
    await waitFor(() => waits.length === 1, "the refused stream entered retry sleep")
    expect(waits[0]!.ms).toBe(1_000)
    expect(live.sync.global.connected).toBe(false)
    live.engine.state.eventDown = false
    live.engine.state.infoDown = false
    // 绝不释放退避等待:只有探活叫醒了 signal 才能进入第 2 次订阅。
    await live.server.checkHealth()
    expect(live.server.connection().phase).toBe("ready")
    await waitFor(() => live.engine.subscriptions() === 2 && live.sync.global.connected, "the waiting stream was woken")
    expect(waits[0]!.aborted).toBe(true)
    live.sync.dispose()
  })

  test("the stall window is two server heartbeats plus the probe timeout, and the heartbeat is the server's own", async () => {
    const source = await Bun.file(new URL("../../../../server/src/handlers/event.ts", import.meta.url)).text()
    expect(source).toContain(`Stream.tick("${SERVER_HEARTBEAT_MS / 1_000} seconds")`)
    expect(STREAM_STALL_MS).toBe(2 * SERVER_HEARTBEAT_MS + HEALTH_TIMEOUT_MS)
  })
})

describe("engine sync reconnect (#1918)", () => {
  const recovered = () => {
    ;(globalThis as { window?: unknown }).window ??= new EventTarget()
    let count = 0
    const stop = subscribeSseReconnected(() => count++)
    return { count: () => count, stop }
  }

  const controllableSleep = () => {
    const waits: Array<{ ms: number; aborted: boolean; release: () => void }> = []
    const sleep = (ms: number, signal: AbortSignal) =>
      new Promise<void>((resolve) => {
        const entry = { ms, aborted: signal.aborted, release: () => resolve() }
        waits.push(entry)
        if (signal.aborted) return resolve()
        signal.addEventListener("abort", () => ((entry.aborted = true), resolve()), { once: true })
      })
    return { waits, sleep }
  }

  test("reconnect() resubscribes at once without clearing the store and announces the recovered transport", async () => {
    const seen = recovered()
    const timer = controllableSleep()
    try {
      const { engine, sync, state } = await connected(fakeEngine(), timer.sleep)
      await waitFor(() => state.session.length === 1, "bootstrap")
      expect(seen.count()).toBe(0)
      sync.reconnect("stream-stall")
      await waitFor(() => engine.subscriptions() === 2 && sync.global.connected, "resubscribed")
      expect(timer.waits).toHaveLength(0)
      await waitFor(() => seen.count() === 1, "transport recovery announced")
      expect(state.session.map((item) => item.id)).toEqual([S])
      await waitFor(() => engine.connections() === 1, "the old stream was released")
    } finally {
      seen.stop()
    }
  })

  test("after a stream that connected drops, the retry delay starts over at one second", async () => {
    const seen = recovered()
    const delays: number[] = []
    try {
      const { engine, sync } = await connected(fakeEngine(), async (ms) => void delays.push(ms))
      for (const round of [2, 3]) {
        engine.drop()
        await waitFor(() => engine.subscriptions() === round && sync.global.connected, `reconnect ${round}`)
      }
      expect(delays).toEqual([1_000, 1_000])
      await waitFor(() => seen.count() === 2, "each reconnect announced")
      sync.dispose()
    } finally {
      seen.stop()
    }
  })

  // DESIGN-v033-core-reliability §4.1(#1919 R1):投影一帧时的 HTTP 读带着这条流的中止信号;中止后它既不拖住重订,迟到的应答也写不回 store。
  test("a projection stuck on an HTTP read does not hold the stream: reconnect() aborts the read, resubscribes, and the late answer writes nothing back", async () => {
    const timer = controllableSleep()
    const { engine, sync, state, seen, event } = await connected(fakeEngine(), timer.sleep)
    await waitFor(() => state.session.length === 1, "bootstrap")
    const release = Promise.withResolvers<void>()
    engine.state.hold = { path: `/api/session/${S}`, release: release.promise, data: { ...sessionInfo(), title: "stale" } }
    const before = engine.calls.length
    event("session.renamed", {})
    await waitFor(() => engine.calls.slice(before).some((call) => call.path === `/api/session/${S}`), "the projection is reading the session")
    const held = engine.calls.slice(before).find((call) => call.path === `/api/session/${S}`)!
    sync.reconnect("stream-stall")
    // release 尚未兑现:能直接进入第 2 次订阅本身就证明卡住的读没拖住流。
    await waitFor(() => engine.subscriptions() === 2 && sync.global.connected, "resubscribed past the stuck projection")
    expect(timer.waits).toHaveLength(0)
    expect(held.signal?.aborted).toBe(true)
    release.resolve()
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(seen.some(({ event }) => event.type === "session.updated" && (event.properties as { info: { title: string } }).info.title === "stale")).toBe(false)
    expect(state.session.map((item) => item.title)).toEqual(["t"])
    sync.dispose()
  })

  test("reconnect() during the retry delay subscribes at once and leaves no stale fast path behind", async () => {
    const timer = controllableSleep()
    const { engine, sync } = await connected(fakeEngine(), timer.sleep)
    engine.state.eventDown = true
    engine.drop()
    await waitFor(() => timer.waits.length === 1, "first 1s backoff entered")
    expect(timer.waits[0]!.ms).toBe(1_000)
    timer.waits[0]!.release()
    // 第 1 次重订被拒 ⇒ 循环进入 2 秒退避。
    await waitFor(() => timer.waits.length === 2, "second 2s backoff entered")
    expect(timer.waits[1]!.ms).toBe(2_000)
    engine.state.eventDown = false
    // 不释放 2 秒退避:只有 reconnect() 叫醒它才能立刻进入第 3 次订阅。
    sync.reconnect("probe-failures")
    await waitFor(() => engine.subscriptions() === 3 && sync.global.connected, "the sleeping retry was woken")
    expect(timer.waits[1]!.aborted).toBe(true)
    // 唤醒用掉了这次重订请求:接下来的掉线照常进 1 秒退避(不跳过等待直接订阅)。
    engine.state.eventDown = true
    engine.drop()
    await waitFor(() => timer.waits.length === 3, "next drop enters 1s backoff instead of fast path")
    expect(timer.waits[2]!.ms).toBe(1_000)
    expect(engine.subscriptions()).toBe(3)
    timer.waits[2]!.release()
    await waitFor(() => engine.subscriptions() === 4, "the retry after one second")
    sync.dispose()
  })
})

// #2000 F6:切回一个读过、事件流一直连着的会话,不再整页重读消息(事件已让 store 保持现值);断过线之后再打开才重读。
// 红在 08c18a2c30:每次打开都重读并整份替换。
describe("#2000 F6: switching back to a session", () => {
  test("does not read its messages again while the event stream stayed connected; after a reconnect it does", async () => {
    ;(globalThis as { window?: unknown }).window ??= new EventTarget()
    const engine = fakeEngine()
    const T = "ses_2"
    engine.state.sessions = [sessionInfo(S), sessionInfo(T)]
    const { sync } = await connected(engine, async () => {})
    const reads = (id: string) => engine.calls.filter((call) => call.path === `/api/session/${id}/message`).length
    await sync.session.open(S)
    await sync.session.open(T)
    await sync.session.open(S)
    expect(reads(S)).toBe(1)
    expect(sync.session.loaded(S)).toBe(true)

    const before = engine.subscriptions()
    engine.drop()
    await waitFor(() => engine.subscriptions() > before && sync.global.connected, "resubscribed")
    await sync.session.open(S)
    expect(reads(S)).toBe(2)
    sync.dispose()
  })
})

// #2000 F5 / D2:引擎关掉一个目录(空闲回收)时,只有窗口正看着的那个立刻重新引导;别的目录等再看到它才引导(重新引导 = 把它重新起起来)。
// 看着的目录每隔一段续一次租约(打到那个目录的 RPC),引擎的空闲清理就不收走它。
// 红在 08c18a2c30:store 认识的每个目录一被关掉就重新引导,没有租约。
describe("#2000 F5 / D2: a folder the engine shut down", () => {
  const OTHER = "/work/other"
  const at = (call: Call) => call.query.get("location[directory]") ?? (call.headers.get("x-opencode-directory") ? decodeURIComponent(call.headers.get("x-opencode-directory")!) : undefined)
  test("is booted again at once only while it is shown; another is booted when it is shown next, and the shown folder's lease is renewed", async () => {
    ;(globalThis as { window?: unknown }).window ??= new EventTarget()
    const engine = fakeEngine()
    const renewals: Array<() => void> = []
    const client = createEngineClient(SIDECAR, { fetch: engine.fetch })
    const sync = createEngineSync({ client, every: (_ms, run) => (renewals.push(run), () => {}) })
    await sync.directory(D).ready()
    await sync.directory(OTHER).ready()
    sync.start()
    await waitFor(() => sync.global.connected, "event stream")
    const boots = (directory: string) => engine.calls.filter((call) => call.path === "/api/vcs" && at(call) === directory).length
    const leases = () => engine.calls.filter((call) => call.path.startsWith("/api/rpc/codepuppy.location-view/")).map(at)

    sync.view(D)
    await waitFor(() => leases().length === 1, "the shown folder's lease")
    expect(leases()).toEqual([D])
    const before = { shown: boots(D), other: boots(OTHER) }
    engine.push({ type: "location.shutdown", location: { directory: OTHER }, data: {} })
    engine.push({ type: "location.shutdown", location: { directory: D }, data: {} })
    // The two shutdowns reduce in order, so by the time the shown folder's boot is on the wire the other one's would be too.
    await waitFor(() => boots(D) > before.shown, "the shown folder booted again")
    expect(boots(OTHER)).toBe(before.other)

    sync.view(OTHER)
    await waitFor(() => boots(OTHER) > before.other, "the folder booted when shown")
    renewals.at(-1)!()
    await waitFor(() => leases().length === 3, "the renewal")
    expect(leases()).toEqual([D, OTHER, OTHER])
    sync.dispose()
  })
})

describe("MCP failure codes, project filtering, server switching", () => {
  test("#1724: a registered failure code moves into `code` and leaves the text; net layers go to metadata", async () => {
    expect(mcpStatus({ status: "failed", error: withFailureCode("dependency_missing", "uv not found") } as never)).toEqual({ status: "failed", error: "uv not found", code: "dependency_missing" } as never)
    expect(mcpStatus({ status: "failed", error: "plain" } as never)).toEqual({ status: "failed", error: "plain" } as never)
    expect(errorData(withFailureCode("tcp", "refused"))).toEqual({ message: "refused", metadata: { codepuppyNetLayer: "tcp" } })
    // DESIGN-v033-plugins-preview-office §4.3:主机名进 codepuppyNetHost;非网络登记码不再丢弃。
    expect(errorData(withFailureCode("dns", "not found", "api.deepseek.com"))).toEqual({
      message: "not found",
      metadata: { codepuppyNetLayer: "dns", codepuppyNetHost: "api.deepseek.com" },
    })
    expect(errorData(withFailureCode("auth", "denied"))).toEqual({ message: "denied", metadata: { codepuppyFailureCode: "auth" } })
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

  // #2000 20c, Codex review of b96a0c3cd6 (Major): a window sign-in belongs to the sync that filed it. When that server's connection
  // identity changes, the old sync is replaced; its sign-in ends as cancelled and leaves the window's registry instead of keeping the
  // old client and holding the head of the queue. Red on b96a0c3cd6: the request stayed registered and the call never ended.
  test("#2000 a sign-in filed by a sync whose connection was replaced ends as cancelled and leaves the window", async () => {
    let servers: Conn.Any[] = [SIDECAR]
    const engine = fakeEngine()
    const server = createEngineServer({ defaultServer: "sidecar" as Conn.Key, servers: () => servers, client: { fetch: engine.fetch } })
    const first = server.sync()!
    let settled: unknown
    void first.mcp.authenticate(D, "github").then((status) => void (settled = status))
    expect(windowMcpSignIns.registry.list().map((request) => request.name)).toEqual(["github"])
    servers = [{ ...SIDECAR, http: { ...SIDECAR.http, password: "changed" } }]
    expect(server.sync()).not.toBe(first)
    await waitFor(() => settled !== undefined, "the replaced sync's sign-in never ended")
    expect(settled).toMatchObject({ status: "failed", code: "cancelled" })
    expect(windowMcpSignIns.registry.list(), "the replaced sync's sign-in still holds the window").toEqual([])
  })

  // #2000 20c, Codex review round 2 (Major): cancelling a sign-in must stop the attempt already running, not only unregister it.
  // The engine answers the 2.x integration OAuth routes (packages/protocol/src/groups/integration.ts); the rest is the fake engine.
  function oauthEngine(options: { connectGate?: Promise<void>; attemptStatus: string }) {
    const engine = fakeEngine()
    const attempt = { attemptID: "att_1", url: "https://auth.example/authorize", instructions: "Authorize github in your browser.", mode: "auto", paste: true, time: { created: 0, expires: Date.now() + 600_000 } }
    const routes: Array<[string, RegExp, () => Response | Promise<Response>]> = [
      ["GET", /^\/api\/integration$/, () => Response.json({ data: [{ id: "int_github", name: "github", metadata: { source: "mcp" } }] })],
      ["GET", /^\/api\/integration\/int_github$/, () => Response.json({ data: { methods: [{ type: "oauth", id: "oauth" }] } })],
      ["POST", /^\/api\/integration\/int_github\/connect\/oauth$/, async () => (await options.connectGate, Response.json({ data: attempt }))],
      ["GET", /^\/api\/integration\/int_github\/connect\/oauth\/att_1$/, () => Response.json({ data: { status: options.attemptStatus } })],
      ["DELETE", /^\/api\/integration\/int_github\/connect\/oauth\/att_1$/, () => new Response(null, { status: 204 })],
    ]
    const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      // A real request answers on a later turn of the event loop (a reply made of microtasks alone would starve the timers).
      await new Promise((resolve) => setTimeout(resolve, 1))
      const url = new URL(String(input))
      const method = init?.method ?? "GET"
      const route = routes.find(([verb, pattern]) => verb === method && pattern.test(url.pathname))
      if (!route) return engine.fetch(input, init)
      engine.calls.push({ method, path: url.pathname, query: url.searchParams, headers: new Headers(init?.headers), body: undefined })
      return route[2]()
    }) as typeof globalThis.fetch
    return { engine, fetch }
  }
  /** The sync files the sign-in; the window runs its attempt (as McpSignInHost does); then the connection is replaced. */
  function startSignIn(fetch: typeof globalThis.fetch, opened: string[] = []) {
    let servers: Conn.Any[] = [SIDECAR]
    const server = createEngineServer({ defaultServer: "sidecar" as Conn.Key, servers: () => servers, client: { fetch }, openLink: (url) => void opened.push(url) })
    const first = server.sync()!
    void first.mcp.authenticate(D, "github")
    const [request] = windowMcpSignIns.registry.list()
    const shown: string[] = []
    const run = { ended: false }
    void request!.attempt({ signal: new AbortController().signal, onSignIn: (entry) => void shown.push(entry.url) }).catch(() => undefined).finally(() => (run.ended = true))
    const replace = () => {
      servers = [{ ...SIDECAR, http: { ...SIDECAR.http, password: "changed" } }]
      expect(server.sync()).not.toBe(first)
    }
    return { run, shown, replace }
  }

  // Red on 045d7f75d7: the late attempt was handed to the window and the old authorize URL opened in the browser.
  test("#2000 a sign-in cancelled while its attempt is being created never opens the browser and withdraws the attempt", async () => {
    let release!: () => void
    const { engine, fetch } = oauthEngine({ connectGate: new Promise<void>((resolve) => (release = resolve)), attemptStatus: "pending" })
    const opened: string[] = []
    const { run, shown, replace } = startSignIn(fetch, opened)
    await waitFor(() => engine.calls.some((call) => call.method === "POST" && call.path === "/api/integration/int_github/connect/oauth"), "the attempt to be requested")
    replace()
    release()
    await waitFor(() => run.ended, "the cancelled attempt to end")
    expect(opened, "a cancelled sign-in opened the old authorize URL").toEqual([])
    expect(shown).toEqual([])
    expect(engine.calls.filter((call) => call.method === "DELETE").map((call) => call.path)).toEqual(["/api/integration/int_github/connect/oauth/att_1"])
  })

  // Red on 045d7f75d7: after the cancel the reconnect wait kept reading the old engine's MCP status with no delay.
  test("#2000 a sign-in cancelled while the connector reconnects stops reading the old engine", async () => {
    const { engine, fetch } = oauthEngine({ attemptStatus: "complete" })
    engine.state.mcp = [{ name: "github", status: { status: "pending" } }]
    const { run, replace } = startSignIn(fetch)
    const reads = () => engine.calls.filter((call) => call.path === "/api/mcp").length
    for (const deadline = Date.now() + 30_000; reads() === 0; await new Promise((resolve) => setTimeout(resolve, 10)))
      if (Date.now() > deadline) throw new Error("the reconnect wait never started")
    replace()
    const atCancel = reads()
    await new Promise((resolve) => setTimeout(resolve, 100))
    expect(reads() - atCancel, "status reads after the cancel").toBe(0)
    await waitFor(() => run.ended, "the cancelled attempt to end")
  }, 120_000)

  // DESIGN-v033-plugins-preview-office §4.9(`#1951`):「用户在浏览的服务器」与「活动服务器」分开。打开一段自动化会话要把活动服务器
  // 换到后台自动化引擎,但左栏、⌘K「对话」、首页仍列用户自己那台;只有用户明确选服务器(choose)才改它。
  test("#1951 primaryKey starts at the default server; add and setActive leave it, choose moves it with the active server", () => {
    const wsl: Conn.Any = { type: "sidecar", variant: "wsl", distro: "Ubuntu", http: { url: "http://127.0.0.1:5000" } }
    const engine = fakeEngine()
    const server = createEngineServer({ defaultServer: "sidecar" as Conn.Key, servers: () => [SIDECAR, wsl], client: { fetch: engine.fetch } })
    expect(server.primaryKey).toBe("sidecar" as Conn.Key)
    const automation = server.add({ type: "http", http: { url: "http://127.0.0.1:65534" }, displayName: "后台自动化" })
    expect(server.key).toBe(automation)
    expect(server.primaryKey).toBe("sidecar" as Conn.Key)
    server.setActive("wsl:Ubuntu" as Conn.Key)
    expect(server.key).toBe("wsl:Ubuntu" as Conn.Key)
    expect(server.primaryKey).toBe("sidecar" as Conn.Key)
    server.choose("wsl:Ubuntu" as Conn.Key)
    expect([server.key, server.primaryKey]).toEqual(["wsl:Ubuntu" as Conn.Key, "wsl:Ubuntu" as Conn.Key])
    server.choose("sidecar" as Conn.Key)
    expect([server.key, server.primaryKey]).toEqual(["sidecar" as Conn.Key, "sidecar" as Conn.Key])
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

  // DESIGN-desktop-execution-feedback §4.3:按 id 精确读那一条,不靠有限的一页里有没有它。
  test("already delivered when reconciliation looks: the precise read of that message confirms it, even off the newest page", async () => {
    const engine = fakeEngine()
    engine.state.pageLimit = 1
    engine.state.onPrompt = (call) => {
      engine.state.messages.push(user(call.body.id, "hi"), assistant("msg_after", [{ type: "text", text: "already answering" }]))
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
