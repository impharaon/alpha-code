// `#1668` H1(设计 docs/specs/1662-opencode2/design.md「MCP OAuth on OpenCode 2」§4,lane/1667-l5-main 7cba42b10d):
// v1 的「去授权」长调用。2.x 在 attempt `complete` 时先写凭证、MCP 随后异步重连 —— L5 实测 complete 后 253 ms 才从 pending
// 变成 connected。定制中心(use-extensions.ts authenticateMcp)在调用返回后立刻重读 `/mcp`,要 `connected === true` 才报成功;
// 所以适配器必须等这台 MCP 离开 pending 再返回。假引擎的重连比一个轮询间隔长,让「仍是 pending ⇒ 再读」这一支也走到。
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { createEngineFetch, mcpSignIns } from "./index"

const ENGINE = "http://127.0.0.1:47007"
const RECONNECT_MS = 1_200

function engine(terminal: "complete" | "failed" | "expired", disabled = false) {
  let statusPolls = 0
  let mcpReads = 0
  let completedAt: number | undefined
  const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(new Request(input, init).url)
    const path = url.pathname
    if (path === "/api/integration") return Response.json({ data: [{ id: "mcp_1", name: "docs", metadata: { source: "mcp" } }] })
    if (path === "/api/integration/mcp_1") return Response.json({ data: { methods: [{ type: "oauth", id: "oauth" }] } })
    if (path === "/api/integration/mcp_1/connect/oauth")
      return Response.json({ data: { attemptID: "att_1", url: "https://auth.example/authorize", instructions: "", mode: "auto", paste: true, time: { created: 0, expires: 600_000 } } })
    if (path === "/api/integration/mcp_1/connect/oauth/att_1") {
      statusPolls++
      if (statusPolls < 2) return Response.json({ data: { status: "pending" } })
      completedAt ??= Date.now()
      return Response.json({ data: { status: terminal } })
    }
    if (path === "/api/mcp") {
      mcpReads++
      // failed:第一次读到时这台仍在 pending(还在按旧凭证重连),之后才落到 needs_auth —— 适配器若在失败后也等它离开 pending,
      // 就会多读几次、回 needs_auth;不等则只读这一次、原样回 pending。
      const status = disabled ? { status: "disabled" } :
        terminal !== "complete"
          ? mcpReads === 1
            ? { status: "pending" }
            : { status: "needs_auth", error: "Authorization required" }
          : completedAt !== undefined && Date.now() - completedAt >= RECONNECT_MS
            ? { status: "connected" }
            : { status: "pending" }
      return Response.json({ data: [{ name: "docs", status }] })
    }
    return new Response(`unexpected ${path}`, { status: 500 })
  }) as typeof globalThis.fetch
  return {
    engineFetch: createEngineFetch({ isEngineOrigin: (origin) => origin === ENGINE, fetch }),
    reads: () => ({ attemptStatus: statusPolls, mcp: mcpReads }),
  }
}

const opened: string[] = []
beforeEach(() => {
  opened.length = 0
  ;(globalThis as { window?: unknown }).window = { api: { openLink: (url: string) => opened.push(url) } }
})
afterEach(() => {
  delete (globalThis as { window?: unknown }).window
})

describe("#1668 H1 MCP OAuth 完成后等 MCP 离开 pending", () => {
  test.each(["complete", "failed", "expired"] as const)("disabled OAuth %s distinguishes authorization from runtime activation", async (terminal) => {
    const fake = engine(terminal, true)
    const response = await fake.engineFetch(`${ENGINE}/mcp/docs/auth/authenticate`, { method: "POST" })
    expect(await response.json()).toMatchObject({ status: terminal === "complete" ? "disabled" : "failed" })
  }, 10_000)
  test(
    "complete ⇒ 回 connected;紧接着的 /mcp 也是 connected(定制中心判成功)",
    async () => {
      const { engineFetch } = engine("complete")
      const response = await engineFetch(`${ENGINE}/mcp/docs/auth/authenticate`, { method: "POST" })
      expect(response.status).toBe(200)
      expect(await response.json()).toEqual({ status: "connected" })
      expect(opened).toEqual(["https://auth.example/authorize"])
      expect(await (await engineFetch(`${ENGINE}/mcp`)).json()).toEqual({ docs: { status: "connected" } })
    },
    { timeout: 10_000 },
  )

  // `#1705`:按假引擎收到的请求判「不等」,不判墙钟:授权尝试状态读两次(进行中、失败)后只读一次 MCP 状态就回,
  // 读到的是 pending 也原样回 —— 进入「等 MCP 离开 pending」的轮询会多读、回 needs_auth。
  test(
    "failed ⇒ 直接回这台 MCP 的当前状态(读到 pending 也原样回),不等它离开 pending",
    async () => {
      const { engineFetch, reads } = engine("failed")
      const response = await engineFetch(`${ENGINE}/mcp/docs/auth/authenticate`, { method: "POST" })
      expect(await response.json()).toEqual({ status: "pending" })
      expect(reads()).toEqual({ attemptStatus: 2, mcp: 1 })
    },
    { timeout: 10_000 },
  )
})

// I-01:登录进行中界面看得到它(contract/mcp-sign-in.ts)—— 取消、粘贴回调地址;调用方中止也把引擎那边的尝试收掉。
describe("I-01 进行中的 MCP 登录:取消、粘贴回调地址", () => {
  function pendingEngine(inFlight = false) {
    const reading = Promise.withResolvers<void>()
    const sent: string[] = []
    let completed: string | undefined
    const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const request = new Request(input, init)
      const path = new URL(request.url).pathname
      if (request.method !== "GET") sent.push(`${request.method} ${path}`)
      if (path === "/api/integration") return Response.json({ data: [{ id: "mcp_1", name: "docs", metadata: { source: "mcp" } }] })
      if (path === "/api/integration/mcp_1") return Response.json({ data: { methods: [{ type: "oauth", id: "oauth" }] } })
      if (path === "/api/integration/mcp_1/connect/oauth")
        return Response.json({ data: { attemptID: "att_1", url: "https://auth.example/authorize", instructions: "", mode: "auto", paste: true, time: { created: 1, expires: 600_001 } } })
      if (path === "/api/integration/mcp_1/connect/oauth/att_1/complete") {
        completed = ((await request.json()) as { code?: string }).code
        return new Response(null, { status: 204 })
      }
      if (path === "/api/integration/mcp_1/connect/oauth/att_1" && request.method === "GET" && inFlight) {
        reading.resolve()
        return new Promise<Response>((_resolve, reject) => {
          request.signal.addEventListener("abort", () => reject(request.signal.reason), { once: true })
        })
      }
      if (path === "/api/integration/mcp_1/connect/oauth/att_1")
        return request.method === "DELETE" ? new Response(null, { status: 204 }) : Response.json({ data: { status: completed ? "complete" : "pending" } })
      if (path === "/api/mcp") return Response.json({ data: [{ name: "docs", status: { status: "connected" } }] })
      return new Response(`unexpected ${path}`, { status: 500 })
    }) as typeof globalThis.fetch
    return { engineFetch: createEngineFetch({ isEngineOrigin: (origin) => origin === ENGINE, fetch }), sent, reading: reading.promise, completed: () => completed }
  }
  const signedIn = async () => {
    for (let i = 0; i < 100 && mcpSignIns.list().length === 0; i++) await new Promise((resolve) => setTimeout(resolve, 10))
    return mcpSignIns.list()
  }

  test("界面取消 ⇒ 引擎收到取消,长调用回 failed / cancelled,登记撤下", async () => {
    const { engineFetch, sent } = pendingEngine()
    const call = engineFetch(`${ENGINE}/mcp/docs/auth/authenticate`, { method: "POST" })
    expect(await signedIn()).toEqual([{ id: "att_1", name: "docs", url: "https://auth.example/authorize", paste: true, expires: 600_001 }])
    mcpSignIns.cancel("att_1")
    expect(await (await call).json()).toEqual({ status: "failed", error: "cancelled" })
    expect(sent).toContain("DELETE /api/integration/mcp_1/connect/oauth/att_1")
    expect(mcpSignIns.list()).toEqual([])
  })

  test("粘贴回调地址 ⇒ 引擎收到 complete(code = 那个地址),登录照常完成", async () => {
    const { engineFetch, completed } = pendingEngine()
    const call = engineFetch(`${ENGINE}/mcp/docs/auth/authenticate`, { method: "POST" })
    const [signIn] = await signedIn()
    await mcpSignIns.complete(signIn!.id, "http://127.0.0.1:50123/callback?code=abc&state=xyz")
    expect(completed()).toBe("http://127.0.0.1:50123/callback?code=abc&state=xyz")
    expect(await (await call).json()).toEqual({ status: "connected" })
    expect(mcpSignIns.list()).toEqual([])
  }, 10_000)

  test("调用方中止请求 ⇒ 引擎那边的尝试同样取消", async () => {
    const { engineFetch, sent } = pendingEngine()
    const controller = new AbortController()
    const call = engineFetch(`${ENGINE}/mcp/docs/auth/authenticate`, { method: "POST", signal: controller.signal })
    await signedIn()
    controller.abort()
    await expect(call).rejects.toThrow()
    for (let i = 0; i < 100 && !sent.includes("DELETE /api/integration/mcp_1/connect/oauth/att_1"); i++) await new Promise((resolve) => setTimeout(resolve, 10))
    expect(sent).toContain("DELETE /api/integration/mcp_1/connect/oauth/att_1")
    expect(mcpSignIns.list()).toEqual([])
  })

  test("aborting while OAuth status is in flight still cancels the engine attempt", async () => {
    const { engineFetch, sent, reading } = pendingEngine(true)
    const controller = new AbortController()
    const call = engineFetch(`${ENGINE}/mcp/docs/auth/authenticate`, { method: "POST", signal: controller.signal })
    await reading
    controller.abort()
    await expect(call).rejects.toThrow()
    expect(sent).toContain("DELETE /api/integration/mcp_1/connect/oauth/att_1")
    expect(mcpSignIns.list()).toEqual([])
  })

})
