// 组件用例共用的假引擎(#1911):真原生客户端(makeEngineApi)+ 真自有 stores(页签、布局、引擎服务器与同步),
// 只把引擎换成站在 `fetch` 后面的内存实现。用法:在 cases 文件里注册好 solid 的 mock 与 .tsx 变换插件之后再
// `await import("./fake-engine.fixture")`,这样这里拿到的 solid 与 stores 和被测组件是同一份。
// 路由形状照 `src/renderer/services/engine-sync.test.ts` 的假引擎;没铺的路由回 500 并记进 `unrouted`,用例可以断言它为空。
import { createComponent, type JSX } from "solid-js"
import type { ServerConnection as Conn } from "../src/shared/engine-types"
import { createEngineServer, EngineServerProvider, type EngineServer } from "../src/renderer/stores/engine-server"
import { LayoutProvider } from "../src/renderer/stores/layout"
import { TabsProvider } from "../src/renderer/stores/tabs"
import type { PlatformStorage } from "../src/renderer/services/platform"

export type EngineCall = { method: string; path: string; query: URLSearchParams; headers: Headers; body: any }
export type EngineRoute = [method: string, path: RegExp, handle: (call: EngineCall, match: RegExpMatchArray) => Response | Promise<Response>]
export type FsEntry = { path: string; type: "file" | "directory" }

export const SIDECAR: Conn.Any = { type: "sidecar", variant: "base", http: { url: "http://127.0.0.1:4096", username: "opencode", password: "pw" } }

export function fakeEngine(extra: EngineRoute[] = []) {
  const encoder = new TextEncoder()
  const streams = new Set<ReadableStreamDefaultController<Uint8Array>>()
  const calls: EngineCall[] = []
  const unrouted: string[] = []
  const state = {
    sessions: [] as unknown[],
    messages: {} as Record<string, unknown[]>,
    permissions: [] as unknown[],
    forms: [] as unknown[],
    mcp: [] as unknown[],
    projects: [] as unknown[],
    /** `/api/fs/list`:键是 `目录` 或 `目录\n子路径`。 */
    files: {} as Record<string, FsEntry[]>,
  }
  const push = (event: Record<string, unknown>) => {
    for (const controller of streams) controller.enqueue(encoder.encode(`data: ${JSON.stringify(event)}\n\n`))
  }
  const json = (value: unknown, status = 200) => Response.json(value, { status })
  const directoryOf = (call: EngineCall) => call.query.get("location[directory]") ?? ""
  const routes: EngineRoute[] = [
    ...extra,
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
    ["GET", /^\/api\/location$/, (call) => json({ directory: directoryOf(call), project: { id: "prj_1", canonical: directoryOf(call) } })],
    ["GET", /^\/api\/session$/, () => json({ data: state.sessions, cursor: {} })],
    ["GET", /^\/api\/session\/active$/, () => json({ data: {} })],
    ["GET", /^\/api\/session\/([^/]+)\/message$/, (_, m) => json({ data: [...(state.messages[m[1]!] ?? [])].reverse(), cursor: {} })],
    // 2.x 按 id 读一条消息(`session.message.get`);没有这条回 MessageNotFoundError。
    ["GET", /^\/api\/session\/([^/]+)\/message\/([^/]+)$/, (_, m) => {
      const found = (state.messages[m[1]!] as Array<{ id?: string }> | undefined)?.find((message) => message.id === m[2])
      return found ? json({ data: found }) : json({ _tag: "MessageNotFoundError", messageID: m[2], message: "not found" }, 404)
    }],
    ["GET", /^\/api\/session\/([^/]+)\/inbox$/, () => json({ data: [] })],
    ["GET", /^\/api\/permission\/request$/, () => json({ data: state.permissions })],
    ["GET", /^\/api\/form$/, () => json({ data: state.forms })],
    ["GET", /^\/api\/mcp$/, () => json({ data: state.mcp })],
    ["GET", /^\/api\/vcs$/, () => json({ data: { branch: { current: "main", default: "main" } } })],
    ["GET", /^\/api\/project$/, () => json(state.projects)],
    ["GET", /^\/api\/fs\/list$/, (call) => {
      const sub = call.query.get("path")
      return json({ data: state.files[sub ? `${directoryOf(call)}\n${sub}` : directoryOf(call)] ?? [] })
    }],
  ]
  const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input instanceof Request ? input.url : input))
    const method = init?.method ?? (input instanceof Request ? input.method : "GET")
    const raw = init?.body ? String(init.body) : undefined
    const call: EngineCall = { method, path: url.pathname, query: url.searchParams, headers: new Headers(init?.headers), body: raw ? JSON.parse(raw) : undefined }
    calls.push(call)
    for (const [verb, pattern, handle] of routes) {
      const match = url.pathname.match(pattern)
      if (verb === method && match) return handle(call, match)
    }
    unrouted.push(`${method} ${url.pathname}`)
    return Response.json({ message: `unrouted ${method} ${url.pathname}` }, { status: 500 })
  }) as typeof globalThis.fetch
  return { fetch, push, calls, unrouted, state, connections: () => streams.size }
}

export type FakeEngine = ReturnType<typeof fakeEngine>

export function memoryStorage(seed: Record<string, string> = {}): PlatformStorage & { data: Record<string, string> } {
  const data = { ...seed }
  return {
    data,
    getItem: async (key) => data[key] ?? null,
    setItem: async (key, value) => void (data[key] = value),
    removeItem: async (key) => void delete data[key],
  }
}

/** 一台连着假引擎的本机 sidecar 服务器(真 createEngineServer;同步 store 由 EngineServerProvider 启动与停流)。 */
export function fakeEngineServer(engine: FakeEngine = fakeEngine()): EngineServer {
  return createEngineServer({ defaultServer: "sidecar" as Conn.Key, servers: () => [SIDECAR], client: { fetch: engine.fetch } })
}

/** 生产外壳给对话叶的那几层提供者:页签 → 布局 → 引擎服务器(含同步 store)。 */
export function EngineProviders(props: { server: EngineServer; storage?: PlatformStorage; children: JSX.Element }) {
  const storage = props.storage ?? memoryStorage()
  return createComponent(TabsProvider, {
    storage,
    get children() {
      return createComponent(LayoutProvider, {
        storage,
        get children() {
          return createComponent(EngineServerProvider, {
            server: props.server,
            get children() {
              return props.children
            },
          })
        },
      })
    },
  })
}
