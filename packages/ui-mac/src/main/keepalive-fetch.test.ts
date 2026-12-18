// 引擎自己的模型请求走 engine-server-options 交给 `start()` 的 fetch;读到 `[DONE]` 之后连接要回池,收尾不多等,`[DONE]` 之前放手照旧立刻断。
// 请求路径照引擎原样拼:core 的 requestExecutor 节点 + `httpFetch.replace(fetchLayer(options.fetch))`(packages/server/src/routes.ts),
// 模型取 deepseek-byok 用的原生包 `@opencode/ai/providers/openai-compatible`。对端是真套接字上的 OpenAI 兼容 SSE 桩:先写 `[DONE]`,
// 再由用例决定何时单独写分块终止符(真服务端也是分开写的)。
// 每个响应体外面套一层只记结局的观察层(eof / cancel / error),用它而不是睡眠来排先后。
import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test"
import * as http from "node:http"
import type { AddressInfo, Socket } from "node:net"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { fetchLayer, httpFetch } from "@opencode/util/effect/app-node-platform"
import { requestExecutor } from "@opencode/core/effect/app-node-platform"
import { AI } from "../../../ai/src/index.ts"
import { model as openAICompatibleModel } from "../../../ai/src/providers/openai-compatible.ts"
import { keepAliveFetch, type OutboundFetch } from "./keepalive-fetch"
import { buildEngineServerOptions } from "./engine-server-options"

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

const chunk = (delta: Record<string, unknown>, finish: string | null = null) =>
  `data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: "deepseek-flash", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`

type Reply = (res: http.ServerResponse) => void
/** 一条完整回答,`[DONE]` 之后不结束响应体;`ends` 里放结束它的函数,由用例决定何时调。 */
const answerHeldAfterDone = (ends: Array<() => void>): Reply => (res) => {
  res.write(chunk({ role: "assistant", content: "ok" }))
  res.write(chunk({}, "stop"))
  res.write("data: [DONE]\n\n")
  ends.push(() => res.end())
}

let server: http.Server
let reply: Reply = () => {}
const connections: Array<{ socket: Socket; closed: Promise<void> }> = []

beforeAll(async () => {
  server = http.createServer((req, res) => {
    req.resume()
    req.on("end", () => {
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" })
      reply(res)
    })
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

const model = () =>
  openAICompatibleModel("deepseek-flash", {
    provider: "deepseek-byok",
    apiKey: "test-key-not-a-secret",
    baseURL: `http://127.0.0.1:${(server.address() as AddressInfo).port}/v1`,
  })

/** 引擎的请求路径:core 的 requestExecutor,fetch 由嵌入方选项给(缺省 = 进程的 fetch)。 */
const engineClient = (fetch: OutboundFetch | undefined) =>
  AI.make({ layer: LayerNode.compile(requestExecutor, { replacements: [httpFetch.replace(fetchLayer(fetch))] }) })

const engineOptions = () =>
  buildEngineServerOptions({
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
  })

/** 下一个宏任务时响应体的状态:收尾事件落到消费方那一刻,观察层是否已被取消。 */
const outcomeAfterTick = async (body: Body) => {
  await new Promise((resolve) => setTimeout(resolve, 0))
  return body.outcome()
}

/** 引擎的 fetch 每次现取 globalThis.fetch(sidecar 在 import 引擎前才接上代理),所以观察层装在那里。 */
async function withObservedGlobalFetch<T>(run: (bodies: Body[]) => Promise<T>) {
  const original = globalThis.fetch
  const observed = observedFetch(original)
  globalThis.fetch = observed.fetch as typeof globalThis.fetch
  try {
    return await run(observed.bodies)
  } finally {
    globalThis.fetch = original
  }
}

describe("引擎的模型请求:读到 [DONE] 之后连接回池", () => {
  test("两步连续请求共用一条连接;第一步的收尾不等响应体结束", async () => {
    const ends: Array<() => void> = []
    reply = answerHeldAfterDone(ends)
    await withObservedGlobalFetch(async (bodies) => {
      const ai = engineClient(engineOptions().fetch)
      try {
        expect((await ai.generate({ model: model(), prompt: "step 1" })).text).toBe("ok")
        // 收尾已落到消费方,响应体还开着:引擎的 fetch 仍在读它,没有取消
        expect(await outcomeAfterTick(bodies[0]!)).toBe("reading")
        ends.shift()!() // 服务端单独写分块终止符
        expect(await bodies[0]!.settled).toBe("eof")
        expect((await ai.generate({ model: model(), prompt: "step 2" })).text).toBe("ok")
        ends.shift()!()
        expect(await bodies[1]!.settled).toBe("eof")
      } finally {
        await ai.dispose()
      }
    })
    expect(connections).toHaveLength(1)
  })

  test("对照:同一场景直接用进程的 fetch,[DONE] 一到就取消响应体,第二步只能新开连接", async () => {
    const ends: Array<() => void> = []
    reply = answerHeldAfterDone(ends)
    const observed = observedFetch()
    const ai = engineClient(observed.fetch)
    try {
      await ai.generate({ model: model(), prompt: "step 1" })
      expect(await outcomeAfterTick(observed.bodies[0]!)).toBe("cancel")
      ends.shift()!()
      await ai.generate({ model: model(), prompt: "step 2" })
    } finally {
      await ai.dispose()
    }
    expect(connections).toHaveLength(2)
  })

  test("[DONE] 之后服务端迟迟不结束:收尾照常立刻到,后台续读到上限就放弃并断开", async () => {
    reply = answerHeldAfterDone([]) // 永不结束
    await withObservedGlobalFetch(async (bodies) => {
      const ai = engineClient(engineOptions().fetch)
      try {
        expect((await ai.generate({ model: model(), prompt: "hi" })).text).toBe("ok")
        expect(await outcomeAfterTick(bodies[0]!)).toBe("reading")
        // 生产上限(STREAM_DRAIN_BOUND_MS)到点:取消底层响应体,连接被关掉;没有上限 ⇒ 这里永远等不到,用例超时
        expect(await bodies[0]!.settled).toBe("cancel")
        await connections[0]!.closed
      } finally {
        await ai.dispose()
      }
    })
  })

  test("[DONE] 之前放手(用户取消)照旧立刻断开,不续读", async () => {
    const writer: { timer?: ReturnType<typeof setInterval> } = {}
    reply = (res) => {
      res.write(chunk({ role: "assistant", content: "partial" }))
      writer.timer = setInterval(() => res.write(chunk({ content: "." })), 20)
      res.on("close", () => clearInterval(writer.timer))
    }
    const observed = observedFetch()
    // 续读上限放到用例超时之外:误把这次放手当成「已结束」去续读 ⇒ 连接到用例超时都不断
    const ai = engineClient(keepAliveFetch({ fetch: observed.fetch, drainBoundMs: 600_000 }))
    const abort = new AbortController()
    try {
      const events: string[] = []
      const consume = async () => {
        for await (const event of ai.stream({ model: model(), prompt: "hi" }, { signal: abort.signal })) {
          events.push(event.type)
          if (event.type === "text-delta") abort.abort()
        }
      }
      await expect(consume()).rejects.toThrow()
      expect(events).toContain("text-delta")
      expect(await observed.bodies[0]!.settled).toBe("cancel")
      await connections[0]!.closed
    } finally {
      clearInterval(writer.timer)
      await ai.dispose()
    }
  })
})
