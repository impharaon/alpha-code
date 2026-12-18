// 嵌入式引擎自己发的 HTTP 请求(模型、网页抓取、远程 MCP)用的 fetch,经上游给嵌入方的 `ServerOptions.fetch`
// 交给引擎(engine-server-options.ts)。它只改一件事:模型流读到 SSE 结束事件 `data: [DONE]` 之后,让这条连接回到连接池。
//
// 缺陷:OpenAI Chat 一族的路由读到 `[DONE]` 就停止消费(packages/ai/src/route/client.ts 的 takeUntil),这时响应体通常还差
// 最后一个分块终止符没到;Effect 的 HTTP 客户端随即取消读取并中止请求(effect/http HttpClient InterruptibleResponse.stream
// 的 ensuring、Channel.fromReadableStream 的 reader.cancel()),undici 与 bun 只能销毁这条套接字。于是一次运行的每一步都新开
// 一条 TLS 连接(owner 网络上每条约 1.4 s 才见到首字节)。
//
// 做法:底层请求用本层自己的中止信号,调用方看到的响应体是本层转交的一条流。两件事分开处理:
//   · 调用方这一侧照原生 fetch 的语义落定:取消读取 ⇒ 流关闭;中止信号 ⇒ 流立刻以中止原因失败(等着的读取当场 reject);
//     读到结尾 / 出错 ⇒ 照样转交。落定之后不再挂着调用方信号上的监听器(多个请求共用一条信号时不累积)。
//   · 底层请求这一侧:调用方放手时,只有已经交出一个完整的、数据恰好是 `[DONE]` 的 SSE 事件(与路由用同一个解析器判),
//     才在后台把剩下的响应体读到自然结束、让套接字回池,最多读 STREAM_DRAIN_BOUND_MS,到点照旧中止;其余一律立刻中止。
//     后台续读的错误一律吞掉,不影响这一步的结果。
// 普通 SSE(MCP、网页)里夹在多行事件中的 `data: [DONE]` 行不算结束事件,放手照旧立刻断。

import { makeParser } from "effect/encoding/Sse"

export type OutboundFetch = (input: Request | string | URL, init?: RequestInit) => Promise<Response>

/** 续读开始时调用:到点调 `giveUp`;返回的函数在续读自己结束时调用,撤销这次计时。 */
export type DrainBound = (giveUp: () => void) => () => void

/**
 * 读到 `[DONE]` 之后后台续读的上限。正常的服务端在 `[DONE]` 之后紧接着(同一次刷写或下一个 TLS 记录)发分块终止符,
 * 几毫秒内到;这个上限只兜不守规矩的服务端。续读不挡这一步,上限只决定这条连接最多再占多久。
 */
export const STREAM_DRAIN_BOUND_MS = 2_000

const drainBoundAfter =
  (ms: number): DrainBound =>
  (giveUp) => {
    const timer = setTimeout(giveUp, ms)
    return () => clearTimeout(timer)
  }

/** 这些状态码的 Response 不能带体;`new Response` 也只接受 200–599。 */
const NULL_BODY_STATUS = new Set([204, 205, 304])
const ignore = () => {}

function wrappable(response: Response): response is Response & { body: ReadableStream<Uint8Array> } {
  return response.body !== null && response.status >= 200 && response.status <= 599 && !NULL_BODY_STATUS.has(response.status)
}

const isEventStream = (response: Response) => (response.headers.get("content-type") ?? "").toLowerCase().includes("text/event-stream")

export function keepAliveFetch(options: { fetch?: OutboundFetch; drainBound?: DrainBound } = {}): OutboundFetch {
  const drainBound = options.drainBound ?? drainBoundAfter(STREAM_DRAIN_BOUND_MS)
  return async (input, init) => {
    const caller = init?.signal ?? (input instanceof Request ? input.signal : undefined)
    // 发给底层的是自己的信号:调用方放手时由本层决定立刻中止还是续读。
    const request = new AbortController()
    let onCallerAbort = () => request.abort(caller?.reason)
    const listener = () => onCallerAbort()
    if (caller?.aborted) request.abort(caller.reason)
    else caller?.addEventListener("abort", listener, { once: true })
    const detach = () => caller?.removeEventListener("abort", listener)

    // 每次现取:sidecar 在 import 引擎之前才接上出网代理(sidecar.ts useEnvProxy)。
    const send = options.fetch ?? globalThis.fetch
    let response: Response
    try {
      response = await send(input, { ...init, signal: request.signal })
    } catch (error) {
      detach()
      throw error
    }
    if (!wrappable(response)) {
      detach()
      return response
    }

    const sse = isEventStream(response)
    const source = response.body.getReader()
    let outer!: ReadableStreamDefaultController<Uint8Array>
    let outerSettled = false // 调用方那条流已关闭 / 失败 / 被取消
    let sourceSettled = false // 底层响应体已读完、出错,或已交给续读 / 已中止
    let finished = false // 已交出一个完整的 `[DONE]` 事件
    let detectable = sse
    const decoder = new TextDecoder()
    const parser = makeParser((event) => {
      if (event._tag === "Event" && event.data === "[DONE]") finished = true
    })

    const settleOuter = (settle: () => void) => {
      if (outerSettled) return
      outerSettled = true
      settle()
    }
    const drain = () => {
      const disarm = drainBound(() => {
        request.abort()
        void source.cancel().catch(ignore)
      })
      void (async () => {
        try {
          while (!(await source.read()).done) {}
        } catch {
          // 续读失败不影响这一步的结果
        } finally {
          disarm()
        }
      })()
    }
    /** 调用方在读到结尾之前放手了:完整的 `[DONE]` 之后续读,否则立刻中止。 */
    const releaseSource = (reason: unknown) => {
      if (sourceSettled) return
      sourceSettled = true
      detach()
      if (finished) return drain()
      request.abort(reason)
      void source.cancel(reason).catch(ignore)
    }
    onCallerAbort = () => {
      settleOuter(() => outer.error(caller?.reason))
      releaseSource(caller?.reason)
    }

    const body = new ReadableStream<Uint8Array>(
      {
        start(controller) {
          outer = controller
        },
        async pull(controller) {
          const chunk = await source.read().catch((error: unknown) => {
            if (sourceSettled) return undefined
            sourceSettled = true
            detach()
            settleOuter(() => controller.error(error))
            return undefined
          })
          // 等这一块时调用方已放手:这一块归续读或作废,调用方那条流已经落定。
          if (chunk === undefined || sourceSettled) return
          if (chunk.done) {
            sourceSettled = true
            detach()
            settleOuter(() => controller.close())
            return
          }
          if (detectable && !finished && parser.feed(decoder.decode(chunk.value, { stream: true })) !== undefined) detectable = false
          controller.enqueue(chunk.value)
        },
        // 立刻返回:消费方的收尾(Effect 等这个 cancel 落定)不能被续读拖住。
        cancel(reason) {
          outerSettled = true
          releaseSource(reason)
        },
      },
      // SSE:消费方读一次才向底层读一次,`finished` 恰好对应「已交出的字节」。其余:先备一块,空正文不等读取就落定、放掉监听器。
      { highWaterMark: sse ? 0 : 1 },
    )
    const wrapped = new Response(body, { status: response.status, statusText: response.statusText, headers: response.headers })
    Object.defineProperties(wrapped, {
      url: { value: response.url },
      redirected: { value: response.redirected },
    })
    return wrapped
  }
}
