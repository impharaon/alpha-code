// 引擎自己的 HTTP 请求走 engine-server-options 交给 `start()` 的 fetch(keepalive-fetch.ts)。
// 模型流:读到完整的 `[DONE]` 事件之后连接回池,收尾不多等,续读有上限;`[DONE]` 之前放手照旧立刻断。
// 其余调用方(远程 MCP 的两种传输、网页抓取)看到的必须与原生 fetch 一样:只靠中止信号收尾时读取立刻以中止原因失败,
// 共用一条信号的请求读完正文后不留监听器,普通 SSE 里夹着的 `[DONE]` 行不算模型结束。
// 模型请求路径照引擎原样拼:core 的 aiClient 节点(引擎跑一步时用的就是它)+ `httpFetch.replace(fetchLayer(fetch))`(packages/server/src/routes.ts),
// 模型取 deepseek-byok 用的原生包 `@opencode/ai/providers/openai-compatible`;对端是真套接字上的桩,由用例决定何时结束响应体。
// 每个底层响应体外面套一层只记结局的观察层(eof / cancel / error),续读上限由用例手动触发,不用睡眠排先后,不赛 2 s 计时器。
import { afterAll, afterEach, beforeAll, describe, expect, jest, test } from "bun:test"
import * as http from "node:http"
import type { AddressInfo, Socket } from "node:net"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { fetchLayer, httpFetch } from "@opencode/util/effect/app-node-platform"
import { aiClient } from "@opencode/core/effect/app-node-platform"
import { Effect, ManagedRuntime, Stream } from "effect"
import { ai as calls } from "../../../ai/src/effect.ts"
import { Message } from "../../../ai/src/schema/index.ts"
import { model as openAICompatibleModel } from "../../../ai/src/providers/openai-compatible.ts"
import { keepAliveFetch, STREAM_DRAIN_BOUND_MS, type DrainBound, type OutboundFetch } from "../../../ext/host/main/keepalive-fetch"
import { buildEngineServerOptions } from "../../../ext/host/main/engine-server-options"

type Outcome = "eof" | "cancel" | "error"
type Body = { settled: Promise<Outcome>; outcome: () => Outcome | "reading" }

/** 底层 fetch 的观察层:原样转交读取与取消,只记下每个响应体的结局。 */
function observedFetch(base: OutboundFetch = globalThis.fetch) {
  const bodies: Body[] = []
  const fetch: OutboundFetch = async (input, init) => {
    const response = await base(input, init)
    if (!response.body) return response
    let outcome: Outcome | undefined
    let settle!: (value: Outcome) => void
    const settled = new Promise<Outcome>((resolve) => (settle = resolve))
    const end = (value: Outcome) => {
      outcome ??= value
      settle(outcome)
    }
    bodies.push({ settled, outcome: () => outcome ?? "reading" })
    const reader = response.body.getReader()
    const body = new ReadableStream<Uint8Array>(
      {
        async pull(controller) {
          try {
            const chunk = await reader.read()
            if (chunk.done) {
              end("eof")
              controller.close()
            } else controller.enqueue(chunk.value)
          } catch (error) {
            end("error")
            controller.error(error)
          }
        },
        cancel(reason) {
          end("cancel")
          return reader.cancel(reason)
        },
      },
      { highWaterMark: 0 },
    )
    return new Response(body, { status: response.status, statusText: response.statusText, headers: response.headers })
  }
  return { fetch, bodies }
}

/** 用例手动触发的续读上限:记下每次续读开始(armed)与续读自己结束时的撤销(disarmed,第 i 次续读撤销时落定)。 */
function manualBound() {
  const armed: Array<() => void> = []
  const disarmed: Array<Promise<void>> = []
  const bound: DrainBound = (giveUp) => {
    armed.push(giveUp)
    let disarm!: () => void
    disarmed.push(new Promise<void>((resolve) => (disarm = resolve)))
    return () => disarm()
  }
  return { bound, armed, disarmed }
}

/** 一条中止信号上还挂着几个 `abort` 监听器。 */
function countedSignal() {
  const controller = new AbortController()
  const signal = controller.signal
  const active = new Set<unknown>()
  const add = signal.addEventListener.bind(signal)
  const remove = signal.removeEventListener.bind(signal)
  signal.addEventListener = ((type: string, listener: unknown, options?: unknown) => {
    if (type === "abort") active.add(listener)
    add(type, listener as EventListener, options as AddEventListenerOptions)
  }) as typeof signal.addEventListener
  signal.removeEventListener = ((type: string, listener: unknown, options?: unknown) => {
    if (type === "abort") active.delete(listener)
    remove(type, listener as EventListener, options as EventListenerOptions)
  }) as typeof signal.removeEventListener
  return { controller, signal, active }
}

/** 下一个宏任务时这个 promise 落定了没有。 */
async function stateAfterTick(promise: Promise<unknown>) {
  let state: "pending" | "fulfilled" | "rejected" = "pending"
  promise.then(
    () => (state = "fulfilled"),
    () => (state = "rejected"),
  )
  await new Promise((resolve) => setTimeout(resolve, 0))
  return state
}

const chunk = (delta: Record<string, unknown>, finish: string | null = null) =>
  `data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: "deepseek-flash", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`

type Reply = (res: http.ServerResponse) => void
const sseHead = (res: http.ServerResponse, status = 200) => res.writeHead(status, { "content-type": "text/event-stream", "cache-control": "no-cache" })
/** 一条完整回答,`[DONE]` 之后不结束响应体;`ends` 里放结束它的函数,由用例决定何时调。 */
const answerHeldAfterDone =
  (ends: Array<() => void>): Reply =>
  (res) => {
    sseHead(res)
    res.write(chunk({ role: "assistant", content: "ok" }))
    res.write(chunk({}, "stop"))
    res.write("data: [DONE]\n\n")
    ends.push(() => res.end())
  }
/** 一直往外写分块、永不写 `[DONE]`;连接断了就停。 */
const streamForever =
  (status = 200): Reply =>
  (res) => {
    sseHead(res, status)
    res.write(chunk({ role: "assistant", content: "partial" }))
    const timer = setInterval(() => res.write(chunk({ content: "." })), 20)
    res.on("close", () => clearInterval(timer))
  }

let server: http.Server
let reply: Reply = () => {}
const connections: Array<{ socket: Socket; closed: Promise<void> }> = []

beforeAll(async () => {
  server = http.createServer((req, res) => {
    req.resume()
    req.on("end", () => reply(res))
  })
  server.on("connection", (socket: Socket) => {
    connections.push({ socket, closed: new Promise((resolve) => socket.once("close", () => resolve())) })
  })
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
})

afterEach(() => {
  for (const { socket } of connections.splice(0)) socket.destroy()
})

afterAll(async () => {
  await new Promise<void>((resolve) => server.close(() => resolve()))
})

const baseURL = () => `http://127.0.0.1:${(server.address() as AddressInfo).port}/v1`
const model = () => openAICompatibleModel("deepseek-flash", { provider: "deepseek-byok", apiKey: "test-key-not-a-secret", baseURL: baseURL() })

/** 引擎的请求路径:core 的 aiClient,fetch 由嵌入方选项给。取消与引擎一样是打断正在跑的那一步。 */
function engineClient(fetch: OutboundFetch) {
  const runtime = ManagedRuntime.make(LayerNode.compile(aiClient, { replacements: [httpFetch.replace(fetchLayer(fetch))] }))
  return {
    text: async (prompt: string) => Message.text((await runtime.runPromise(calls.generate({ model: model(), prompt }))).message),
    stream: (prompt: string, onEvent: (type: string) => void, signal: AbortSignal) =>
      runtime.runPromise(Stream.runForEach(calls.stream({ model: model(), prompt }), (event) => Effect.sync(() => onEvent(event.type))), { signal }),
    dispose: () => runtime.dispose(),
  }
}

/** 直接当 fetch 用(远程 MCP 的传输、网页抓取就是这么用的)。 */
const post = (fetch: OutboundFetch, signal?: AbortSignal) => fetch(`${baseURL()}/endpoint`, { method: "POST", body: "{}", ...(signal ? { signal } : {}) })

/** 读到拿全 `text` 为止(桩一次写出,但套接字可能拆成几块)。 */
async function readUntil(reader: ReadableStreamDefaultReader<Uint8Array>, text: string) {
  let received = 0
  while (received < new TextEncoder().encode(text).length) {
    const next = await reader.read()
    if (next.done) throw new Error("body ended early")
    received += next.value.length
  }
}

describe("引擎的模型请求:读到 [DONE] 之后连接回池", () => {
  test("两步连续请求共用一条连接;第一步的收尾不等响应体结束", async () => {
    const ends: Array<() => void> = []
    reply = answerHeldAfterDone(ends)
    const observed = observedFetch()
    const drain = manualBound()
    const ai = engineClient(keepAliveFetch({ fetch: observed.fetch, drainBound: drain.bound }))
    try {
      expect(await ai.text("step 1")).toBe("ok")
      // 收尾已落到消费方,响应体还开着:后台在续读,没有取消
      expect(observed.bodies[0]!.outcome()).toBe("reading")
      expect(drain.armed).toHaveLength(1)
      ends.shift()!() // 服务端单独写分块终止符
      expect(await observed.bodies[0]!.settled).toBe("eof")
      await drain.disarmed[0] // 续读读到结尾自己撤销了计时
      expect(await ai.text("step 2")).toBe("ok")
      ends.shift()!()
      expect(await observed.bodies[1]!.settled).toBe("eof")
    } finally {
      await ai.dispose()
    }
    expect(connections).toHaveLength(1)
  })

  test("对照:同一场景直接用进程的 fetch,[DONE] 一到就取消响应体,第二步只能新开连接", async () => {
    const ends: Array<() => void> = []
    reply = answerHeldAfterDone(ends)
    const observed = observedFetch()
    const ai = engineClient(observed.fetch)
    try {
      await ai.text("step 1")
      expect(await stateAfterTick(observed.bodies[0]!.settled)).toBe("fulfilled")
      expect(observed.bodies[0]!.outcome()).toBe("cancel")
      ends.shift()!()
      await ai.text("step 2")
    } finally {
      await ai.dispose()
    }
    expect(connections).toHaveLength(2)
  })

  test("[DONE] 之后服务端迟迟不结束:收尾照常立刻到,续读到上限就放弃并断开", async () => {
    reply = answerHeldAfterDone([]) // 永不结束
    const observed = observedFetch()
    const drain = manualBound()
    const ai = engineClient(keepAliveFetch({ fetch: observed.fetch, drainBound: drain.bound }))
    try {
      expect(await ai.text("hi")).toBe("ok")
      expect(observed.bodies[0]!.outcome()).toBe("reading")
      expect(drain.armed).toHaveLength(1)
      drain.armed[0]!() // 上限到点
      expect(await observed.bodies[0]!.settled).toBe("cancel")
      await connections[0]!.closed
    } finally {
      await ai.dispose()
    }
  })

  test("[DONE] 之前放手(用户取消)照旧立刻断开,不续读", async () => {
    reply = streamForever()
    const observed = observedFetch()
    const drain = manualBound()
    const ai = engineClient(keepAliveFetch({ fetch: observed.fetch, drainBound: drain.bound }))
    const abort = new AbortController()
    try {
      const events: string[] = []
      const consumed = ai.stream("hi", (type) => {
        events.push(type)
        if (type === "text-delta") abort.abort()
      }, abort.signal)
      await expect(consumed).rejects.toThrow()
      expect(events).toContain("text-delta")
      expect(await observed.bodies[0]!.settled).toBe("cancel")
      expect(drain.armed).toHaveLength(0)
      await connections[0]!.closed
    } finally {
      await ai.dispose()
    }
  })
})

describe("当普通 fetch 用:与原生 fetch 的收尾语义一致", () => {
  test.each([
    [
      "200 SSE,逐块读取中",
      200,
      async (response: Response) => {
        const reader = response.body!.getReader()
        await reader.read()
        return { pending: reader.read() as Promise<unknown> }
      },
    ],
    ["503 SSE,读全文中", 503, async (response: Response) => ({ pending: response.text() as Promise<unknown> })],
  ] as const)("只靠中止信号收尾(%s):等着的读取立刻以中止原因失败,连接立刻断开", async (_name, status, startReading) => {
    reply = streamForever(status)
    const observed = observedFetch()
    const drain = manualBound()
    const abort = new AbortController()
    const response = await post(keepAliveFetch({ fetch: observed.fetch, drainBound: drain.bound }), abort.signal)
    expect(response.status).toBe(status)
    const { pending } = await startReading(response)
    pending.catch(() => {})
    abort.abort()
    await connections[0]!.closed
    expect(await stateAfterTick(pending)).toBe("rejected")
    expect(await pending.then(() => "fulfilled", (error: Error) => error.name)).toBe("AbortError")
    expect(observed.bodies[0]!.outcome()).toBe("cancel")
    expect(drain.armed).toHaveLength(0)
  })

  test("只靠中止信号收尾、但已读到完整的 [DONE] 事件:读取立刻失败,连接在后台续读后才放", async () => {
    reply = answerHeldAfterDone([])
    const observed = observedFetch()
    const drain = manualBound()
    const abort = new AbortController()
    const response = await post(keepAliveFetch({ fetch: observed.fetch, drainBound: drain.bound }), abort.signal)
    const reader = response.body!.getReader()
    await readUntil(reader, chunk({ role: "assistant", content: "ok" }) + chunk({}, "stop") + "data: [DONE]\n\n")
    const pending = reader.read()
    pending.catch(() => {})
    abort.abort()
    expect(await stateAfterTick(pending)).toBe("rejected")
    expect(observed.bodies[0]!.outcome()).toBe("reading")
    expect(drain.armed).toHaveLength(1)
    drain.armed[0]!()
    expect(await observed.bodies[0]!.settled).toBe("cancel")
    await connections[0]!.closed
  })

  test("多个请求共用一条中止信号(MCP SSE 传输的 POST):读完正文后信号上不留监听器;读正文途中中止照样立刻失败", async () => {
    let held: http.ServerResponse | undefined
    let replies = 0
    reply = (res) => {
      if (held === undefined && replies === 25) {
        held = res
        res.writeHead(200, { "content-type": "application/json" })
        res.write('{"partial":')
        return
      }
      replies++
      if (replies % 5 === 0) res.writeHead(204).end()
      else res.writeHead(202, { "content-type": "application/json" }).end("{}")
    }
    const shared = countedSignal()
    const fetch = keepAliveFetch({ fetch: observedFetch().fetch, drainBound: manualBound().bound })
    for (let i = 0; i < 25; i++) await (await post(fetch, shared.signal)).text()
    expect(shared.active.size).toBe(0)

    const response = await post(fetch, shared.signal)
    const text = response.text()
    text.catch(() => {})
    shared.controller.abort()
    expect(await text.then(() => "fulfilled", (error: Error) => error.name)).toBe("AbortError")
    await connections.at(-1)!.closed
  })

  test.each([
    ["单独一条 data: [DONE] 事件", "data: [DONE]\n\n", "drain"],
    ["CRLF 结尾、冒号后无空格", "data:[DONE]\r\n\r\n", "drain"],
    ["多行事件里夹着一行 data: [DONE](数据是 started\\n[DONE])", "event: log\ndata: started\ndata: [DONE]\n\n", "abort"],
    ["[DONE] 那一行之后还没有空行(事件未完)", "data: [DONE]\n", "abort"],
    ["模型文本里写着 data: [DONE]", `data: ${JSON.stringify({ content: "data: [DONE]" })}\n\n`, "abort"],
  ] as const)("只有完整的、数据恰好是 [DONE] 的事件才续读(%s)", async (_name, text, expected) => {
    reply = (res) => {
      sseHead(res)
      res.write(text)
    }
    const observed = observedFetch()
    const drain = manualBound()
    const response = await post(keepAliveFetch({ fetch: observed.fetch, drainBound: drain.bound }))
    const reader = response.body!.getReader()
    await readUntil(reader, text)
    await reader.cancel()
    expect({ body: observed.bodies[0]!.outcome(), drains: drain.armed.length }).toEqual(
      expected === "drain" ? { body: "reading", drains: 1 } : { body: "cancel", drains: 0 },
    )
    if (expected === "abort") await connections[0]!.closed
  })
})

describe("引擎实际用的 fetch(buildEngineServerOptions 的 fetch)", () => {
  test("续读恰好在 STREAM_DRAIN_BOUND_MS 放弃(假时钟)", async () => {
    const original = globalThis.fetch
    let sent: AbortSignal | undefined
    let source!: ReadableStreamDefaultController<Uint8Array>
    globalThis.fetch = (async (_input: unknown, init?: RequestInit) => {
      sent = init?.signal ?? undefined
      const body = new ReadableStream<Uint8Array>({ start: (controller) => void (source = controller) })
      return new Response(body, { headers: { "content-type": "text/event-stream" } })
    }) as typeof globalThis.fetch
    jest.useFakeTimers()
    try {
      const fetch = buildEngineServerOptions({
        hostname: "127.0.0.1",
        port: 0,
        password: "pw",
        engineVersion: "test",
        databasePath: ":memory:",
        configDirectory: "/tmp/unused",
        config: { content: "{}" },
        models: { fetch: false },
        filewatcher: false,
        platform: process.platform,
      }).fetch
      const reader = (await fetch("https://api.example.invalid/v1/chat/completions", { method: "POST", body: "{}" })).body!.getReader()
      const read = reader.read()
      source.enqueue(new TextEncoder().encode("data: [DONE]\n\n"))
      await read
      await reader.cancel()
      jest.advanceTimersByTime(STREAM_DRAIN_BOUND_MS - 1)
      expect(sent?.aborted).toBe(false)
      jest.advanceTimersByTime(1)
      expect(sent?.aborted).toBe(true)
    } finally {
      jest.useRealTimers()
      globalThis.fetch = original
    }
  })
})
