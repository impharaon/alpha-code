// Slice 2c(#1910,ADR-056 决定 2「terminal PTY host」):直接对引擎 PTY 端点(`/api/pty`)说话的客户端(services 层)。
//
// REST:`/api/pty`(列出/新建)、`/api/pty/:id`(查/改标题与尺寸/删)、`/api/pty/:id/connect-token`(单次票据,
// 带 `x-opencode-ticket` 防跨站取票);位置都走 `location[directory]`,响应体是 `{ location, data }`。
// 数据通道:`/api/pty/:id/connect?cursor=N&ticket=T` 的 WebSocket。文本帧是终端输出;首字节为 0 的二进制帧是控制帧,
// 其后 JSON 的 `cursor` 是服务端缓冲游标。断线(非 1000)按 250ms×2^n、最多 4s 退避重连,重连从最后游标续读,
// 不重放已收到的输出;PTY 已退出或已不存在则不再重连,交 `onFail`。协议承接冻结终端组件,不经适配层。

export type PtyInfo = {
  id: string
  title: string
  command: string
  args: string[]
  cwd: string
  status: "running" | "exited"
  pid: number
  exitCode?: number
}

export type PtyCreateInput = { command?: string; args?: string[]; cwd?: string; title?: string; env?: Record<string, string> }
export type PtyUpdateInput = { title?: string; size?: { rows: number; cols: number } }

export type PtyEndpoint = {
  /** 引擎源(如 `http://127.0.0.1:4096`)。 */
  url: string
  directory: string
  fetch: typeof fetch
}

export class PtyRequestError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message)
  }
}

function endpointURL(endpoint: PtyEndpoint, path: string) {
  const url = new URL(`${endpoint.url}${path}`)
  url.searchParams.set("location[directory]", endpoint.directory)
  return url
}

async function call<T>(endpoint: PtyEndpoint, method: string, path: string, body?: unknown, headers?: Record<string, string>) {
  const response = await endpoint.fetch(endpointURL(endpoint, path), {
    method,
    headers: { ...(body === undefined ? {} : { "content-type": "application/json" }), ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  if (!response.ok) throw new PtyRequestError(response.status, `${method} ${path} → ${response.status}`)
  if (response.status === 204) return undefined as T
  return ((await response.json()) as { data: T }).data
}

const at = (id: string) => `/api/pty/${encodeURIComponent(id)}`

export function createPtyClient(endpoint: PtyEndpoint) {
  return {
    list: () => call<PtyInfo[]>(endpoint, "GET", "/api/pty"),
    create: (input: PtyCreateInput = {}) => call<PtyInfo>(endpoint, "POST", "/api/pty", input),
    get: (id: string) => call<PtyInfo>(endpoint, "GET", at(id)),
    update: (id: string, input: PtyUpdateInput) => call<PtyInfo>(endpoint, "PUT", at(id), input),
    remove: (id: string) => call<void>(endpoint, "DELETE", at(id)),
    connectToken: async (id: string) =>
      (await call<{ ticket: string }>(endpoint, "POST", `${at(id)}/connect-token`, undefined, { "x-opencode-ticket": "1" })).ticket,
  }
}

export type PtyClient = ReturnType<typeof createPtyClient>

/** WebSocket 地址:http→ws、https→wss。 */
export function ptyConnectURL(endpoint: Pick<PtyEndpoint, "url" | "directory">, id: string, cursor: number, ticket?: string) {
  const url = new URL(`${endpoint.url}${at(id)}/connect`)
  url.searchParams.set("location[directory]", endpoint.directory)
  url.searchParams.set("cursor", String(cursor))
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:"
  if (ticket) url.searchParams.set("ticket", ticket)
  return url
}

/** 第 n 次重连前的等待(毫秒)。 */
export function ptyRetryDelay(tries: number) {
  return Math.min(250 * 2 ** Math.min(tries, 4), 4_000)
}

type SocketLike = Pick<WebSocket, "readyState" | "send" | "close" | "addEventListener" | "removeEventListener"> & {
  binaryType: BinaryType
}

export type PtyStreamOptions = {
  /** 从哪个游标开始读(保活重挂时传上次的游标,缺省 0)。 */
  cursor?: number
  onData(text: string): void
  onConnect?(): void
  /** 不再重连(PTY 已退出/已删除,或取票失败)。 */
  onFail?(error: unknown): void
  /** 测试替身;生产用全局 WebSocket。 */
  socket?: (url: URL) => SocketLike
  schedule?: (fn: () => void, ms: number) => unknown
  cancel?: (handle: unknown) => void
}

export type PtyStream = {
  send(data: string): void
  /** 当前游标(已收到的输出字符数或服务端控制帧告知的值)。 */
  cursor(): number
  close(): void
}

/** 打开一条 PTY 输出流,断线自动续读。 */
export function openPtyStream(endpoint: PtyEndpoint, id: string, options: PtyStreamOptions): PtyStream {
  const client = createPtyClient(endpoint)
  const makeSocket = options.socket ?? ((url: URL) => new WebSocket(url) as SocketLike)
  const schedule = options.schedule ?? ((fn, ms) => setTimeout(fn, ms))
  const cancel = options.cancel ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>))
  const decoder = new TextDecoder()
  let cursor = options.cursor ?? 0
  let tries = 0
  let disposed = false
  let ws: SocketLike | undefined
  let timer: unknown

  const fail = (error: unknown) => {
    if (disposed) return
    disposed = true
    options.onFail?.(error)
  }

  const gone = () =>
    client.get(id).then(
      (info) => info.status === "exited",
      (error) => error instanceof PtyRequestError && error.status === 404,
    )

  const retry = (error: unknown) => {
    if (disposed || timer !== undefined) return
    timer = schedule(async () => {
      timer = undefined
      if (disposed) return
      if (await gone()) return fail(error)
      tries += 1
      void open()
    }, ptyRetryDelay(tries))
  }

  const open = async () => {
    if (disposed) return
    let ticket: string
    try {
      ticket = await client.connectToken(id)
    } catch (error) {
      return fail(error)
    }
    if (disposed) return
    const socket = makeSocket(ptyConnectURL(endpoint, id, cursor, ticket))
    socket.binaryType = "arraybuffer"
    ws = socket
    socket.addEventListener("open", () => {
      if (disposed) return
      tries = 0
      options.onConnect?.()
    })
    socket.addEventListener("message", (event: MessageEvent) => {
      if (disposed) return
      if (event.data instanceof ArrayBuffer) {
        const bytes = new Uint8Array(event.data)
        if (bytes[0] !== 0) return
        try {
          const next = (JSON.parse(decoder.decode(bytes.subarray(1))) as { cursor?: unknown }).cursor
          if (typeof next === "number" && Number.isSafeInteger(next) && next >= 0) cursor = next
        } catch {
          // 坏控制帧不影响输出流。
        }
        return
      }
      const data = typeof event.data === "string" ? event.data : ""
      if (!data) return
      cursor += data.length
      options.onData(data)
    })
    socket.addEventListener("close", (event: CloseEvent) => {
      if (ws === socket) ws = undefined
      if (disposed || event.code === 1000) return
      retry(new Error(`PTY connection closed (${event.code})`))
    })
  }

  void open()
  return {
    send(data) {
      if (ws && ws.readyState === 1) ws.send(data)
    },
    cursor: () => cursor,
    close() {
      disposed = true
      if (timer !== undefined) cancel(timer)
      timer = undefined
      if (ws && ws.readyState < 2) ws.close(1000)
      ws = undefined
    },
  }
}
