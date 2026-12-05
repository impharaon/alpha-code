// `#1668` seams I8:renderer 怎么连引擎 —— 只拿引擎源地址,不带任何认证头(`Authorization` 由 main 的
// onBeforeSendHeaders 对引擎源补上,L5)。这里钉 renderer 一侧:壳交给原生客户端的连接只有 `{ url }`、WSL 连接
// 不带口令,renderer 原生客户端(services/engine-client)发出的请求里都没有 authorization 头。
import { describe, expect, test } from "bun:test"
import { createEngineClient } from "./services/engine-client"
import { readyWslConnections } from "./wsl/connections"

const ENGINE = "http://127.0.0.1:47004"

async function exercise(server: { url: string; password?: string }) {
  const headers: Array<{ path: string; authorization: string | null }> = []
  const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = new Request(input, init)
    headers.push({ path: new URL(request.url).pathname, authorization: request.headers.get("authorization") })
    if (new URL(request.url).pathname === "/api/info") return Response.json({ version: "local", pid: 1 })
    return Response.json({ data: [], cursor: {} })
  }) as typeof globalThis.fetch
  // 侧栏 / 定制中心 / 云运行的建法与探活
  const client = createEngineClient({ type: "http", http: server }, { fetch })
  await client.session.list({})
  await client.project.list().catch(() => undefined)
  await client.health()
  return headers
}

describe("#1668 I8 renderer 连引擎不带口令", () => {
  test("只有 { url } 的连接 ⇒ 原生客户端到引擎的每个请求都没有 authorization 头", async () => {
    const headers = await exercise({ url: ENGINE })
    expect(headers.length).toBeGreaterThanOrEqual(3)
    expect(headers.filter((item) => item.authorization !== null)).toEqual([])
  })

  test("反向臂:连接里带了口令(I8 之前壳的写法)⇒ 请求带上 Basic 头 —— 上面那条测得出这种回退", async () => {
    const headers = await exercise({ url: ENGINE, password: "secret" })
    expect(headers.some((item) => item.authorization?.startsWith("Basic "))).toBe(true)
  })

  test("WSL 连接:main 给了口令也不进 renderer 的连接对象", () => {
    const [connection] = readyWslConnections({
      servers: [
        { config: { id: "wsl:Ubuntu", distro: "Ubuntu" }, runtime: { kind: "ready", url: "http://127.0.0.1:47005", username: "opencode", password: "secret" } },
      ],
    } as never)
    expect(connection!.http).toEqual({ url: "http://127.0.0.1:47005" })
  })
})
