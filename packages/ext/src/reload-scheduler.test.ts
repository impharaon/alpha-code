// REQ-234 `#1531` I5 的规则一半(reload-scheduler.ts),`#1665` 起打 OpenCode 2 的进程级路由:
// `GET /api/session/active`(本进程全部前台会话)与 `POST /api/location/reload`(重建全部 Location)。
// 这里只替换 sidecar 发布的进程内 fetch(I1 的桩):断言请求头带 `x-opencode-directory`、不带 `authorization`,
// 并钉调度规则本身:合并、幂等、force 的边界、连败停止、注销身份。真宿主里的接线见 plugin-process-singleton.test.ts。
import { describe, expect, test } from "bun:test"
import type { EngineFetch } from "../host/main/in-process-engine"
import { createReloadScheduler, inProcessEngineRequest, type ReloadReport } from "./reload-scheduler"

type Active = Record<string, { type: "running" }> | "hang" | "throw" | 500

function fakeEngine(initial: Active = {}) {
  const state = { active: initial as Active, reloads: 0, reloadFails: 0, requests: [] as Request[] }
  const fetch: EngineFetch = async (request) => {
    state.requests.push(request)
    const path = new URL(request.url).pathname
    if (request.method === "GET" && path === "/api/session/active") {
      if (state.active === "hang") return new Promise<Response>(() => {})
      if (state.active === "throw") throw new Error("ECONNRESET")
      if (state.active === 500) return new Response("boom", { status: 500 })
      return Response.json({ data: state.active })
    }
    if (request.method === "POST" && path === "/api/location/reload") {
      state.reloads++
      if (state.reloadFails > 0) {
        state.reloadFails--
        return new Response("unavailable", { status: 503, headers: { "retry-after": "1" } })
      }
      return new Response(null, { status: 204 })
    }
    return new Response("not found", { status: 404 })
  }
  return { fetch, state }
}

function scheduler(engine: EngineFetch | undefined) {
  const reports: ReloadReport[] = []
  const errors: string[] = []
  const s = createReloadScheduler({
    engine: () => engine,
    report: (r) => void reports.push(r),
    log: () => {},
    error: (line) => void errors.push(line),
    statusTimeoutMs: 20,
  })
  return { s, reports, errors }
}

const running = { type: "running" as const }

describe("inProcessEngineRequest(I1 消费端)", () => {
  test("目录只走 x-opencode-directory 头(编码后),不带 authorization、不带 ?directory=;非 2xx 记 status,204 给 null", async () => {
    const engine = fakeEngine({ ses_1: running })
    const call = inProcessEngineRequest(engine.fetch, "/Users/me/项目 a")
    expect(await call("GET", "/api/session/active")).toEqual({ data: { data: { ses_1: running } } })
    expect(await call("POST", "/api/location/reload")).toEqual({ data: null })
    expect(await call("GET", "/api/nope")).toEqual({ error: { status: 404 } })
    for (const request of engine.state.requests) {
      expect(request.headers.get("x-opencode-directory")).toBe(encodeURIComponent("/Users/me/项目 a"))
      expect(request.headers.has("authorization")).toBe(false)
      expect(new URL(request.url).searchParams.has("directory")).toBe(false)
    }
  })

  test("即使环境里有 OPENCODE_SERVER_PASSWORD,ext 也不拼口令(L5 发布的 fetch 自己补)", async () => {
    const before = process.env.OPENCODE_SERVER_PASSWORD
    process.env.OPENCODE_SERVER_PASSWORD = "should-not-leak"
    try {
      const engine = fakeEngine()
      await inProcessEngineRequest(engine.fetch, "/w")("GET", "/api/session/active")
      expect(engine.state.requests[0]!.headers.has("authorization")).toBe(false)
    } finally {
      if (before === undefined) delete process.env.OPENCODE_SERVER_PASSWORD
      else process.env.OPENCODE_SERVER_PASSWORD = before
    }
  })
})

describe("reload-scheduler(I5 规则,OpenCode 2 进程级路由)", () => {
  test("有会话在跑 ⇒ 零重载、报 waiting(同一原因不重报);全部空闲 ⇒ 恰好一次 location/reload,逐个 generation 报 reloaded", async () => {
    const engine = fakeEngine({ ses_1: running })
    const { s, reports } = scheduler(engine.fetch)
    s.register("/a", {})
    s.register("/b", {})
    s.request({ generation: 1, scope: "global", reason: "installed skill writer" })
    s.request({ generation: 2, scope: "global", reason: "installed agent reviewer" })
    await s.settled()
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports).toEqual([
      { generation: 1, scope: "global", outcome: "waiting", directories: ["/a", "/b"], error: "1 session(s) busy" },
      { generation: 2, scope: "global", outcome: "waiting", directories: ["/a", "/b"], error: "1 session(s) busy" },
    ])
    engine.state.active = {}
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports.slice(2)).toEqual([
      { generation: 1, scope: "global", outcome: "reloaded", directories: ["/a", "/b"] },
      { generation: 2, scope: "global", outcome: "reloaded", directories: ["/a", "/b"] },
    ])
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(1)
  })

  test("卡在审批上的会话也算在跑(2.x 实测:它在 /api/session/active 里)⇒ 不重载,否则审批卡会被取消", async () => {
    const engine = fakeEngine({ ses_waiting_on_approval: running })
    const { s, reports } = scheduler(engine.fetch)
    s.register("/a", {})
    s.request({ generation: 12, scope: { directory: "/a" }, reason: "project mcp" })
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports).toEqual([{ generation: 12, scope: { directory: "/a" }, outcome: "waiting", directories: ["/a"], error: "1 session(s) busy" }])
  })

  test("查不到(超时 / 抛错 / 非 2xx / 没有进程内引擎)⇒ 零重载,force 也不例外;查询恢复后照常执行", async () => {
    for (const broken of ["hang", "throw", 500] as const) {
      const engine = fakeEngine(broken)
      const { s, reports, errors } = scheduler(engine.fetch)
      s.register("/ok", {})
      s.request({ generation: 7, scope: "global", reason: "user: reload now", force: true })
      await s.settled()
      expect(engine.state.reloads).toBe(0)
      expect(reports).toEqual([
        { generation: 7, scope: "global", outcome: "waiting", directories: ["/ok"], error: "engine status unavailable — restart the app if this persists" },
      ])
      expect(errors.some((line) => line.includes("zero reload"))).toBe(true)
      engine.state.active = {}
      s.poke()
      await s.settled()
      expect(engine.state.reloads).toBe(1)
    }
    const { s, reports } = scheduler(undefined)
    s.register("/ok", {})
    s.request({ generation: 8, scope: "global", reason: "x", force: true })
    await s.settled()
    expect(reports).toEqual([
      { generation: 8, scope: "global", outcome: "waiting", directories: ["/ok"], error: "engine status unavailable — restart the app if this persists" },
    ])
  })

  test("force 只跳过「等空闲」:有会话在跑也重载", async () => {
    const engine = fakeEngine({ ses_1: running, ses_2: running })
    const { s, reports } = scheduler(engine.fetch)
    s.register("/a", {})
    s.request({ generation: 3, scope: { directory: "/a" }, reason: "user: reload now", force: true })
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports).toEqual([{ generation: 3, scope: { directory: "/a" }, outcome: "reloaded", directories: ["/a"] }])
  })

  test("两次查空闲之间有会话变忙 ⇒ 第二次查到,零重载", async () => {
    const engine = fakeEngine({})
    let calls = 0
    const wrapped: EngineFetch = async (request) => {
      if (new URL(request.url).pathname === "/api/session/active" && ++calls === 2) engine.state.active = { ses_9: running }
      return engine.fetch(request)
    }
    const { s, reports } = scheduler(wrapped)
    s.register("/a", {})
    s.request({ generation: 4, scope: "global", reason: "x" })
    await s.settled()
    expect(calls).toBe(2)
    expect(engine.state.reloads).toBe(0)
    expect(reports).toEqual([{ generation: 4, scope: "global", outcome: "waiting", directories: ["/a"], error: "1 session(s) busy" }])
  })

  // I-46 / AC-14 / AC-19 (replaces #1804 adapter auto-retry): once POST /api/location/reload is sent and returns an
  // error whose effect is unknown (e.g. 503 after LocationServiceMap.settle), the adapter never automatically retries
  // a second POST; it reports failed once and leaves recovery to a new explicit generation or engine replacement.
  test("重载返回错误且效果未明 ⇒ 不自动重发第二次 POST,报一次 failed;绝不报 reloaded", async () => {
    const engine = fakeEngine()
    engine.state.reloadFails = 5
    const { s, reports } = scheduler(engine.fetch)
    s.register("/a", {})
    s.request({ generation: 5, scope: "global", reason: "x" })
    for (let i = 0; i < 4; i++) {
      await s.settled()
      s.poke()
    }
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports.map((r) => r.outcome)).toEqual(["failed"])
    expect(reports.at(-1)?.error).toBe("reload failed — use reload now or restart the app")
  })

  test("重载失败后空闲时不自动二次 POST;新的明确重载请求照常执行", async () => {
    const engine = fakeEngine()
    engine.state.reloadFails = 1
    const reports: ReloadReport[] = []
    const s = createReloadScheduler({
      engine: () => engine.fetch,
      report: (r) => void reports.push(r),
      log: () => {},
      error: () => {},
      statusTimeoutMs: 20,
      retryDelayMs: 10,
    })
    s.register("/a", {})
    s.request({ generation: 7, scope: "global", reason: "x" })
    await s.settled()
    expect(reports.map((r) => r.outcome)).toEqual(["failed"])
    await Bun.sleep(40)
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    s.request({ generation: 8, scope: "global", reason: "user: reload now", force: true })
    await s.settled()
    expect(engine.state.reloads).toBe(2)
    expect(reports.map((r) => r.outcome)).toEqual(["failed", "reloaded"])
  })

  test("同一 generation 重发只排一次(sidecar ready 时 main 重发全部在途代际)", async () => {
    const engine = fakeEngine({ ses_1: running })
    const { s, reports } = scheduler(engine.fetch)
    s.register("/a", {})
    s.request({ generation: 6, scope: "global", reason: "x" })
    s.request({ generation: 6, scope: "global", reason: "x" })
    await s.settled()
    engine.state.active = {}
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports.filter((r) => r.outcome === "reloaded")).toHaveLength(1)
  })

  test("目录作用域:目录没加载着 ⇒ 不重载直接 reloaded;一次重载结束队列里的全部请求(2.x 重建全部 Location);进程内请求不报", async () => {
    const engine = fakeEngine()
    const { s, reports } = scheduler(engine.fetch)
    s.register("/a", {})
    s.request({ generation: 8, scope: { directory: "/not-loaded" }, reason: "project mcp" })
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports).toEqual([{ generation: 8, scope: { directory: "/not-loaded" }, outcome: "reloaded", directories: [] }])
    engine.state.active = { ses_1: running }
    s.request({ scope: { directory: "/a" }, reason: "codepuppy_reload" })
    s.request({ generation: 9, scope: "global", reason: "installed" })
    await s.settled()
    engine.state.active = {}
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports.slice(1).filter((r) => r.outcome === "reloaded")).toEqual([{ generation: 9, scope: "global", outcome: "reloaded", directories: ["/a"] }])
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(1)
  })

  // DESIGN-v033-core-reliability §4.6 F2a:冷启动首个 Location 在登记之前就用空表装完了;凭据恢复不能当「下次装载读新状态」直接报完成。
  test("凭据恢复:还没有就绪的 Location ⇒ 记待办、不报完成;第一个 ready 到来 ⇒ 恰好一次非强制重载;别的来源仍是「无实例即完成」", async () => {
    const engine = fakeEngine()
    const { s, reports } = scheduler(engine.fetch)
    s.request({ generation: 20, origin: "credential-recovery", scope: "global", reason: "credential recovery (pull-timeout)" })
    s.request({ generation: 21, origin: "model-catalog", scope: "global", reason: "model catalog updated" })
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports).toEqual([{ generation: 21, scope: "global", outcome: "reloaded", directories: [] }])
    const token = {}
    s.register("/a", token)
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports).toHaveLength(1)
    engine.state.active = { ses_1: running }
    s.ready("/a", token)
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports.at(-1)).toEqual({ generation: 20, scope: "global", outcome: "waiting", directories: ["/a"], error: "1 session(s) busy" })
    engine.state.active = {}
    s.poke()
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports.at(-1)).toEqual({ generation: 20, scope: "global", outcome: "reloaded", directories: ["/a"] })
  })

  test("凭据恢复:已登记但还没就绪 ⇒ 仍记待办;另一个 token 的 ready 不算", async () => {
    const engine = fakeEngine()
    const { s, reports } = scheduler(engine.fetch)
    const token = {}
    s.register("/a", token)
    s.ready("/a", {})
    s.request({ generation: 22, origin: "credential-recovery", scope: "global", reason: "credential recovery (table-unreadable)" })
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports).toEqual([])
    s.ready("/a", token)
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports).toEqual([{ generation: 22, scope: "global", outcome: "reloaded", directories: ["/a"] }])
  })

  // DESIGN-v033-core-reliability §4.6 F2c:活动查询未知时没有任何事件会再叫醒它 —— 自己有界重试,连续 3 次未知 ⇒ 报 failed 具名原因;会话忙仍只等、不重载。
  test("活动查询未知 ⇒ 不等事件、自己有界重试;恢复了就照常重载", async () => {
    const engine = fakeEngine("throw")
    const reports: ReloadReport[] = []
    const s = createReloadScheduler({ engine: () => engine.fetch, report: (r) => void reports.push(r), log: () => {}, error: () => {}, statusTimeoutMs: 20, retryDelayMs: 10 })
    s.register("/a", {})
    s.request({ generation: 23, origin: "ledger-commit", scope: "global", reason: "x" })
    await s.settled()
    expect(reports.map((r) => r.outcome)).toEqual(["waiting"])
    engine.state.active = {}
    for (const deadline = Date.now() + 30_000; engine.state.reloads === 0 && Date.now() < deadline; ) await Bun.sleep(5)
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports.map((r) => r.outcome)).toEqual(["waiting", "reloaded"])
  })

  test("活动查询连续 3 次未知 ⇒ 报 failed 具名原因、不重载、不再自己重试;会话忙只报 waiting 不重试", async () => {
    const engine = fakeEngine(500)
    const reports: ReloadReport[] = []
    const s = createReloadScheduler({ engine: () => engine.fetch, report: (r) => void reports.push(r), log: () => {}, error: () => {}, statusTimeoutMs: 20, retryDelayMs: 10 })
    s.register("/a", {})
    s.request({ generation: 24, origin: "ledger-commit", scope: "global", reason: "x" })
    for (const deadline = Date.now() + 30_000; !reports.some((r) => r.outcome === "failed") && Date.now() < deadline; ) await Bun.sleep(5)
    await s.settled()
    expect(engine.state.reloads).toBe(0)
    expect(reports.map((r) => r.outcome)).toEqual(["waiting", "failed"])
    expect(reports.at(-1)?.error).toBe("engine status unavailable 3 times — use reload now or restart the app")
    const statusChecks = () => engine.state.requests.filter((request) => new URL(request.url).pathname === "/api/session/active").length
    const checksAfterFailure = statusChecks()
    await Bun.sleep(60)
    expect(statusChecks()).toBe(checksAfterFailure)
    engine.state.active = { ses_1: running }
    s.request({ generation: 25, origin: "ledger-commit", scope: "global", reason: "y" })
    await s.settled()
    const busyChecks = statusChecks()
    await Bun.sleep(60)
    expect(statusChecks()).toBe(busyChecks)
    expect(engine.state.reloads).toBe(0)
    expect(reports.at(-1)).toEqual({ generation: 25, scope: "global", outcome: "waiting", directories: ["/a"], error: "1 session(s) busy" })
  })

  test("只因同一个 token 注销:同目录重建后,旧 Cleanup 迟到的注销不注销新的那一份", async () => {
    const engine = fakeEngine()
    const { s, reports } = scheduler(engine.fetch)
    const old = {}
    const fresh = {}
    s.register("/a", old)
    s.register("/a", fresh)
    s.unregister("/a", old)
    s.request({ generation: 10, scope: { directory: "/a" }, reason: "x" })
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    s.unregister("/a", fresh)
    s.request({ generation: 11, scope: { directory: "/a" }, reason: "y" })
    await s.settled()
    expect(engine.state.reloads).toBe(1)
    expect(reports.at(-1)).toEqual({ generation: 11, scope: { directory: "/a" }, outcome: "reloaded", directories: [] })
  })

  // I-46 / AC-14 / AC-19: a reload that took effect whose HTTP answer was lost is NOT executed a second time.
  test("重载已生效但应答丢失 ⇒ 核实已重建后报 reloaded,绝不第二次 POST location/reload", async () => {
    let reloads = 0
    const reports: ReloadReport[] = []
    const oldToken = {}
    const newToken = {}
    const fetch: EngineFetch = async (request) => {
      const path = new URL(request.url).pathname
      if (request.method === "GET" && path === "/api/session/active") return Response.json({ data: {} })
      if (request.method === "POST" && path === "/api/location/reload") {
        reloads += 1
        // Engine already rebuilt /a with a fresh Location registration, then the HTTP response was lost.
        s.unregister("/a", oldToken)
        s.register("/a", newToken)
        s.ready("/a", newToken)
        throw new Error("ECONNRESET")
      }
      return new Response("not found", { status: 404 })
    }
    const s = createReloadScheduler({
      engine: () => fetch,
      report: (r) => void reports.push(r),
      log: () => {},
      error: () => {},
      statusTimeoutMs: 20,
      retryDelayMs: 10,
    })
    s.register("/a", oldToken)
    s.ready("/a", oldToken)
    s.request({ generation: 31, origin: "ledger-commit", scope: "global", reason: "installed skill" })
    await s.settled()
    await Bun.sleep(40)
    s.poke()
    await s.settled()
    expect(reloads).toBe(1)
    expect(reports).toEqual([{ generation: 31, scope: "global", outcome: "reloaded", directories: ["/a"] }])
  })

  // I-46 / AC-14 / AC-19: a reload whose answer was lost and whose effect is still unknown is never automatically sent a second time.
  test("重载应答丢失且效果未明 ⇒ 不自动重发第二次 POST,报一次 failed;后续延迟重建完成后报 reloaded", async () => {
    let reloads = 0
    const reports: ReloadReport[] = []
    const oldToken = {}
    const newToken = {}
    const fetch: EngineFetch = async (request) => {
      const path = new URL(request.url).pathname
      if (request.method === "GET" && path === "/api/session/active") return Response.json({ data: {} })
      if (request.method === "POST" && path === "/api/location/reload") {
        reloads += 1
        throw new Error("ETIMEDOUT")
      }
      return new Response("not found", { status: 404 })
    }
    const s = createReloadScheduler({
      engine: () => fetch,
      report: (r) => void reports.push(r),
      log: () => {},
      error: () => {},
      statusTimeoutMs: 20,
      retryDelayMs: 10,
    })
    s.register("/a", oldToken)
    s.ready("/a", oldToken)
    s.request({ generation: 32, origin: "ledger-commit", scope: "global", reason: "installed skill" })
    await s.settled()
    await Bun.sleep(50)
    s.poke()
    await s.settled()
    // Replaying the same generation also never triggers a second POST.
    s.request({ generation: 32, origin: "ledger-commit", scope: "global", reason: "installed skill" })
    await s.settled()
    expect(reloads).toBe(1)
    expect(reports.map((r) => r.outcome)).toEqual(["failed"])
    // Late rebuild observation settles generation 32 as reloaded without sending any second POST.
    s.unregister("/a", oldToken)
    s.register("/a", newToken)
    s.ready("/a", newToken)
    await s.settled()
    expect(reloads).toBe(1)
    expect(reports.at(-1)).toEqual({ generation: 32, scope: "global", outcome: "reloaded", directories: ["/a"] })
  })

  // Review #3 (AC-14): an explicit HTTP error (e.g. 503 after LocationServiceMap.settle) is always failed for
  // the directories that did not come back, never reloaded; and an unregistered directory with no new ready
  // instance is NOT rebuilt even when the connection broke off.
  test("引擎明确返回 503 且部分目录未重建 ⇒ 报 failed 给未重建目录,绝不报 reloaded;断连且目录已注销未重建也不算 reloaded", async () => {
    let reloads = 0
    const reports: ReloadReport[] = []
    const oldA = {}
    const oldB = {}
    const newA = {}
    const fetch: EngineFetch = async (request) => {
      const path = new URL(request.url).pathname
      if (request.method === "GET" && path === "/api/session/active") return Response.json({ data: {} })
      if (request.method === "POST" && path === "/api/location/reload") {
        reloads += 1
        // Mirror LocationServiceMap.reload: evict all first, rebuild /a ready, /b fails to build -> 503.
        s.unregister("/a", oldA)
        s.unregister("/b", oldB)
        s.register("/a", newA)
        s.ready("/a", newA)
        return new Response("location build failed", { status: 503 })
      }
      return new Response("not found", { status: 404 })
    }
    const s = createReloadScheduler({
      engine: () => fetch,
      report: (r) => void reports.push(r),
      log: () => {},
      error: () => {},
      statusTimeoutMs: 20,
      retryDelayMs: 10,
    })
    s.register("/a", oldA)
    s.ready("/a", oldA)
    s.register("/b", oldB)
    s.ready("/b", oldB)
    s.request({ generation: 33, origin: "ledger-commit", scope: "global", reason: "installed skill" })
    await s.settled()
    expect(reloads).toBe(1)
    expect(reports).toHaveLength(1)
    expect(reports[0]).toMatchObject({ generation: 33, scope: "global", outcome: "failed", directories: ["/b"] })

    // Connection breaks off right after eviction with no new ready instance: NOT rebuilt -> failed, not reloaded.
    let dropReloads = 0
    const dropReports: ReloadReport[] = []
    const oldC = {}
    const dropFetch: EngineFetch = async (request) => {
      const path = new URL(request.url).pathname
      if (request.method === "GET" && path === "/api/session/active") return Response.json({ data: {} })
      if (request.method === "POST" && path === "/api/location/reload") {
        dropReloads += 1
        s2.unregister("/c", oldC)
        throw new Error("ECONNRESET")
      }
      return new Response("not found", { status: 404 })
    }
    const s2 = createReloadScheduler({
      engine: () => dropFetch,
      report: (r) => void dropReports.push(r),
      log: () => {},
      error: () => {},
      statusTimeoutMs: 20,
      retryDelayMs: 10,
    })
    s2.register("/c", oldC)
    s2.ready("/c", oldC)
    s2.request({ generation: 34, origin: "ledger-commit", scope: "global", reason: "installed skill" })
    await s2.settled()
    expect(dropReloads).toBe(1)
    expect(dropReports).toHaveLength(1)
    expect(dropReports[0]).toMatchObject({ generation: 34, scope: "global", outcome: "failed", directories: ["/c"] })
  })

  // Review #5: when a reload answer was lost while rebuilding and the new Location fails setup and unregisters,
  // unregister settles the in-flight reload as failed rather than leaving it silent.
  test("重载应答丢失且重建中,新 Location setup 失败并 unregister ⇒ 立即结算为 failed,绝不静默卡住", async () => {
    let reloads = 0
    const reports: ReloadReport[] = []
    const oldToken = {}
    const newToken = {}
    const fetch: EngineFetch = async (request) => {
      const path = new URL(request.url).pathname
      if (request.method === "GET" && path === "/api/session/active") return Response.json({ data: {} })
      if (request.method === "POST" && path === "/api/location/reload") {
        reloads += 1
        s.unregister("/a", oldToken)
        s.register("/a", newToken)
        throw new Error("ECONNRESET")
      }
      return new Response("not found", { status: 404 })
    }
    const s = createReloadScheduler({
      engine: () => fetch,
      report: (r) => void reports.push(r),
      log: () => {},
      error: () => {},
      statusTimeoutMs: 20,
      retryDelayMs: 10,
    })
    s.register("/a", oldToken)
    s.ready("/a", oldToken)
    s.request({ generation: 35, origin: "ledger-commit", scope: "global", reason: "installed skill" })
    await s.settled()
    expect(reloads).toBe(1)
    expect(reports).toEqual([])
    // Setup of newToken fails and cleans itself up -> unregister settles the applying reload as failed.
    s.unregister("/a", newToken)
    await s.settled()
    expect(reloads).toBe(1)
    expect(reports).toHaveLength(1)
    expect(reports[0]).toMatchObject({ generation: 35, scope: "global", outcome: "failed", directories: ["/a"] })
  })
})
