// 嵌入式引擎自己发的 HTTP 请求(模型、网页抓取、远程 MCP)用的 fetch,经上游给嵌入方的 `ServerOptions.fetch`
// 交给引擎(engine-server-options.ts)。它只改一件事:模型流读到 SSE 结束标记 `data: [DONE]` 之后,让这条连接回到连接池。
//
// 缺陷:OpenAI Chat 一族的路由读到 `[DONE]` 就停止消费(packages/ai/src/route/client.ts 的 takeUntil),这时响应体通常还差
// 最后一个分块终止符没到;Effect 的 HTTP 客户端随即取消读取并中止请求(effect/http HttpClient InterruptibleResponse.stream
// 的 ensuring、Channel.fromReadableStream 的 reader.cancel()),undici 与 bun 只能销毁这条套接字。于是一次运行的每一步都新开
// 一条 TLS 连接(owner 网络上每条约 1.4 s 才见到首字节)。
//
// 做法:消费方在 `[DONE]` 之后放手(取消读取或中止信号),本层立刻放行(收尾事件不多等一毫秒),在后台把剩下的响应体读到
// 自然结束,套接字就回池;最多读 STREAM_DRAIN_BOUND_MS,到点照旧中止。`[DONE]` 之前放手(用户取消、解码失败)照旧立刻中止。
// 后台读的错误一律吞掉,不影响这一步的结果。非 SSE 响应原样返回,中止信号原样转发。

export type OutboundFetch = (input: Request | string | URL, init?: RequestInit) => Promise<Response>

/**
 * 读到 `[DONE]` 之后后台续读的上限。正常的服务端在 `[DONE]` 之后紧接着(同一次刷写或下一个 TLS 记录)发分块终止符,
 * 几毫秒内到;这个上限只兜不守规矩的服务端。续读不挡这一步,上限只决定这条连接最多再占多久。
 */
export const STREAM_DRAIN_BOUND_MS = 2_000

/** 只认一行完整的 `data: [DONE]`(前面是行首,后面是行尾);JSON 字符串里不会有裸换行,所以不会误认模型输出。 */
const SSE_DONE_LINE = /[\r\n]data: ?\[DONE\](?:\r\n|\r|\n)/
/** 跨分块拼接时保留的上一块尾巴,够装下一整行 `\r\ndata: [DONE]\r\n`。 */
const TAIL_CHARS = 16
/** 这些状态码的 Response 不能带体。 */
const NULL_BODY_STATUS = new Set([101, 103, 204, 205, 304])

const ignore = () => {}

function isEventStream(response: Response): response is Response & { body: ReadableStream<Uint8Array> } {
  if (response.body === null || NULL_BODY_STATUS.has(response.status)) return false
  return (response.headers.get("content-type") ?? "").toLowerCase().includes("text/event-stream")
}

export function keepAliveFetch(options: { fetch?: OutboundFetch; drainBoundMs?: number } = {}): OutboundFetch {
  const drainBoundMs = options.drainBoundMs ?? STREAM_DRAIN_BOUND_MS
  return async (input, init) => {
    const caller = init?.signal ?? (input instanceof Request ? input.signal : undefined)
    // 发给底层的是自己的信号:放手时由本层决定立刻中止还是续读。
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
    if (!isEventStream(response)) return response

    const source = response.body.getReader()
    const decoder = new TextDecoder()
    let tail = "\n" // 响应体开头算行首
    let finished = false // 消费方已经拿到含 `[DONE]` 那一行的分块
    let released = false // 读到结尾,或消费方已放手、后续由本层处理

    const release = () => {
      released = true
      detach()
    }
    const abortNow = (reason: unknown) => {
      if (released) return
      release()
      request.abort(reason)
      void source.cancel(reason).catch(ignore)
    }
    const drain = () => {
      if (released) return
      release()
      const timer = setTimeout(() => {
        request.abort()
        void source.cancel().catch(ignore)
      }, drainBoundMs)
      void (async () => {
        try {
          while (!(await source.read()).done) {}
        } catch {
          // 续读失败不影响这一步的结果
        } finally {
          clearTimeout(timer)
        }
      })()
    }
    onCallerAbort = () => (finished ? drain() : abortNow(caller?.reason))

    const body = new ReadableStream<Uint8Array>(
      {
        async pull(controller) {
          const chunk = await source.read().catch((error: unknown) => {
            if (released) return undefined
            release()
            controller.error(error)
            return undefined
          })
          // 等这一块时消费方已放手(取消或中止):这一块归续读或作废,不再碰已关闭的 controller。
          if (chunk === undefined || released) return
          if (chunk.done) {
            release()
            controller.close()
            return
          }
          if (!finished) {
            const text = tail + decoder.decode(chunk.value, { stream: true })
            finished = SSE_DONE_LINE.test(text)
            tail = text.slice(-TAIL_CHARS)
          }
          controller.enqueue(chunk.value)
        },
        // 立刻返回:消费方的收尾(Effect 等这个 cancel 落定)不能被续读拖住。
        cancel(reason) {
          if (finished) drain()
          else abortNow(reason)
        },
      },
      // 消费方读一次才向底层读一次:`finished` 恰好对应「消费方已拿到的字节」。
      { highWaterMark: 0 },
    )
    const wrapped = new Response(body, { status: response.status, statusText: response.statusText, headers: response.headers })
    Object.defineProperties(wrapped, {
      url: { value: response.url },
      redirected: { value: response.redirected },
    })
    return wrapped
  }
}
