// #1895 R1 审计 Major 2:插件目录(trust / snapshot / advisories / channel / payload)的**生产默认**传输经 main 进程
// 唯一的云端发送咽喉 MainCloudHttpClient,`none` 域 —— 每个请求带 `x-request-id`,结构上不带任何 authorization
// (即使此刻登录着、平台令牌与存档令牌都在)。
//
// 生产接线:index.ts 在模块求值时调 `setCatalogChannelDefaultFetch(catalogChannelFetch)`;本文件装的是同一个
// catalogChannelFetch(catalog-channels 自己不引入 main-cloud-http,所以它在 Node 构建入口与发布脚本里不拖进 electron)。
// 子进程运行(subprocess-cases.test.ts spawn):main-cloud-http 接 codepuppy-auth / logging / 契约健康面(都引入
// electron),这里只 mock 到能 import 为止。目录文档取随包签名快照(真生产者产物),不手写替身。
// 用例按文件顺序跑:第一条在装传输之前。
import { afterEach, beforeEach, expect, mock, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"

mock.module("electron", () => ({
  app: { getPath: () => tmpdir(), getVersion: () => "9.9.9", getName: () => "codepuppy", isPackaged: false, on: () => {} },
  BrowserWindow: class {},
  ipcMain: { handle: () => {}, on: () => {} },
  safeStorage: { isEncryptionAvailable: () => false },
  shell: { openExternal: async () => {} },
}))
const logger = { log: () => {}, info: () => {}, warn: () => {}, error: () => {} }
mock.module("./logging", () => ({ getLogger: () => logger, initLogging: () => logger, write: () => {}, rotateServerLogs: () => {} }))
// 登录态:平台令牌与存档令牌都在。`none` 域若漏带任何一个,下面的断言当场红。
mock.module("./codepuppy-auth", () => ({
  getAccessToken: () => "tok.platform.must-not-leak",
  getArchiveAccessToken: () => "tok.archive.must-not-leak",
  getAuthIdentityEpoch: () => 1,
  getAuthIdentityTag: () => "acct",
  refreshTokens: async () => ({ outcome: "transient-failure", generation: 0 }),
}))

const signedSnapshot = (await import("../../../ext/resources/catalog-v2/snapshot.json")).default
const { channelBaseUrl, setCatalogChannelDefaultFetch } = await import("./catalog-channels")
const { catalogChannelFetch } = await import("./main-cloud-http")
type Snapshot = import("./catalog-channels").SignedCatalogSnapshot
type ChannelDoc = import("./catalog-channels").ChannelDoc
const { refreshRemoteCatalog } = await import("./remote-catalog")
const { packageStoreFixture } = await import("../../test-component/package-store-fixture")

const NOW = Date.parse("2026-12-02T12:00:00.000Z")
let directory: string
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => {
  directory = mkdtempSync(join(tmpdir(), "remote-transport-"))
  ledger = packageStoreFixture(directory)
})
afterEach(async () => {
  await ledger.close()
  rmSync(directory, { recursive: true, force: true })
})

/** 真生产者的签名文档,按 URL 应答;记下每个目录请求带的请求头。 */
function producerRoutes() {
  const snapshot = signedSnapshot as Snapshot
  const stable = snapshot.channels!.stable!
  const channel = JSON.parse(stable.doc.body) as ChannelDoc
  const routes = new Map<string, string>()
  for (const [name, doc] of [["trust", snapshot.trust!], ["snapshot", stable.snapshot!], ["stable", stable.doc], ["advisories", snapshot.advisories!]] as const) {
    routes.set(`${channelBaseUrl()}/channels/${name}.json`, doc.body)
    routes.set(`${channelBaseUrl()}/channels/${name}.json.sig`, doc.sig)
  }
  routes.set(channel.target.url, stable.payload.body)
  routes.set(channel.target.sigUrl, stable.payload.sig)
  const seen: Array<{ url: string; headers: Headers }> = []
  const serve = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = input instanceof Request ? input.url : String(input)
    if (routes.has(url)) seen.push({ url, headers: new Headers(init?.headers) })
    return routes.has(url) ? new Response(routes.get(url)) : new Response("missing", { status: 404 })
  }) as typeof fetch
  // 四份通道文档与各自的 .sig 每次刷新都取(payload 可能被已验缓存命中,不计入)。
  const channelDocs = [...routes.keys()].filter((url) => url.includes("/channels/"))
  return { routes, seen, serve, channelDocs }
}

const realFetch = globalThis.fetch
afterEach(() => {
  globalThis.fetch = realFetch
})

test("#1895 R1:没装默认传输就刷新 ⇒ 具名失败、一个目录请求都不发,落回已验的随包快照(不悄悄退回裸 fetch)", async () => {
  const producer = producerRoutes()
  globalThis.fetch = producer.serve
  const loud: string[] = []
  const realError = console.error
  console.error = (...args: unknown[]) => loud.push(args.map(String).join(" "))
  try {
    const result = await refreshRemoteCatalog(directory, "stable", { store: ledger.store, now: () => NOW })
    expect(result.source).not.toBe("remote")
  } finally {
    console.error = realError
  }
  expect(producer.seen).toEqual([])
  expect(loud.some((line) => line.includes("catalog channel transport not installed"))).toBe(true)
})

test("#1895 R1:装上生产传输后,不注入 fetchImpl 的目录经 MainCloudHttpClient 的 none 域 —— 每个请求带 x-request-id,一个 authorization 都不带", async () => {
  setCatalogChannelDefaultFetch(catalogChannelFetch)
  const producer = producerRoutes()
  globalThis.fetch = producer.serve
  const result = await refreshRemoteCatalog(directory, "stable", { store: ledger.store, now: () => NOW })
  expect(result.source).toBe("remote")
  expect(producer.channelDocs).toHaveLength(8)
  expect(producer.seen.map((request) => request.url)).toEqual(expect.arrayContaining(producer.channelDocs))
  for (const request of producer.seen) {
    expect(request.headers.get("x-request-id")).toMatch(/^[0-9a-f-]{36}$/)
    expect(request.headers.get("authorization")).toBeNull()
  }
  expect(new Set(producer.seen.map((request) => request.headers.get("x-request-id"))).size).toBe(producer.seen.length)
})

test("#1895 R1:注入的 fetchImpl 照旧优先 —— 目录请求只到它那里,不经全局 fetch", async () => {
  const producer = producerRoutes()
  const global: string[] = []
  globalThis.fetch = (async (input: string | URL | Request) => {
    global.push(String(input))
    return new Response("missing", { status: 404 })
  }) as typeof fetch
  const result = await refreshRemoteCatalog(directory, "stable", { store: ledger.store, now: () => NOW, fetchImpl: producer.serve })
  expect(result.source).toBe("remote")
  expect(producer.seen.map((request) => request.url)).toEqual(expect.arrayContaining(producer.channelDocs))
  expect(global.filter((url) => producer.routes.has(url))).toEqual([])
  // 注入的传输自己不加请求头:x-request-id 只出自 MainCloudHttpClient。
  for (const request of producer.seen) expect(request.headers.get("x-request-id")).toBeNull()
})
