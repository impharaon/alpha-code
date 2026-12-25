import { configureMainEngineStorage } from "../../test-component/codepuppy-bootstrap-fixture"
// REQ-234 `#1529`(基线 §2.6):main 是重载的请求方与记录方 —— generation 记录、sidecar ready 时重发、报告决定「待重载」原因。
import { describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { ReloadRequestMessage } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { watchExplicitSources, writeFactoryConfig, writeUserEngineConfig } from "./engine-explicit-config"
import { normalizeEngineConfigDocument } from "../../test-component/codepuppy-bootstrap-fixture"
import { createReloadCoordinator, ledgerDelta, reloadRequestFromIpc, skillContentReload, type LedgerPackage } from "./reload-coordinator"

function setup() {
  const logs: string[] = []
  let changes = 0
  const coordinator = createReloadCoordinator({ log: (line) => logs.push(line), onChange: () => changes++, now: () => 1_000 })
  const sent: ReloadRequestMessage[] = []
  return { coordinator, sent, logs, changes: () => changes, post: (message: ReloadRequestMessage) => void sent.push(message) }
}

describe("reload-coordinator", () => {
  test("sidecar 连着:请求立刻发出,generation 单调递增,items/reason/force 原样上线", () => {
    const { coordinator, sent, post, changes } = setup()
    coordinator.attach(post)
    expect(coordinator.request({ origin: "skill-content", scope: "global", items: [{ id: "skill:writer", scope: "global" }], reason: "installed skill writer" })).toEqual({
      generation: 1,
    })
    expect(coordinator.request({ origin: "user-reload-now", scope: { directory: "/p" }, items: [], reason: "user: reload now", force: true })).toEqual({ generation: 2 })
    expect(sent).toEqual([
      { type: "codepuppy.reload.request", generation: 1, origin: "skill-content", scope: "global", items: [{ id: "skill:writer", scope: "global" }], reason: "installed skill writer" },
      { type: "codepuppy.reload.request", generation: 2, origin: "user-reload-now", scope: { directory: "/p" }, items: [], reason: "user: reload now", force: true },
    ])
    expect(changes()).toBe(3)
  })

  test("sidecar 不在:只记不发;ready 时按序重发全部在途,已 reloaded 的不再重发", () => {
    const { coordinator, sent, post } = setup()
    coordinator.request({ origin: "ledger-commit", scope: "global", items: [], reason: "a" })
    coordinator.request({ origin: "ledger-commit", scope: { directory: "/p" }, items: [], reason: "b" })
    expect(sent).toEqual([])
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-waiting", detail: "engine not running" })
    coordinator.attach(post)
    expect(sent.map((m) => m.generation)).toEqual([1, 2])
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 2, scope: { directory: "/p" }, outcome: "reloaded", directories: ["/p"] })
    const second: ReloadRequestMessage[] = []
    coordinator.attach((m) => void second.push(m))
    expect(second.map((m) => m.generation)).toEqual([1])
  })

  test("原因:无报告 ⇒ waiting(queued);waiting 报告带细节;failed ⇒ reload-failed;覆盖按目录", () => {
    const { coordinator, post } = setup()
    coordinator.attach(post)
    expect(coordinator.pendingFor("/p")).toBeUndefined()
    coordinator.request({ origin: "ledger-commit", scope: { directory: "/p" }, items: [], reason: "x" })
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-waiting", detail: "queued" })
    expect(coordinator.pendingFor("/q")).toBeUndefined()
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 1, scope: { directory: "/p" }, outcome: "waiting", directories: ["/p"], error: "2 session(s) busy" })
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-waiting", detail: "2 session(s) busy" })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 1, scope: { directory: "/p" }, outcome: "failed", directories: ["/p"], error: "dispose refused" })
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-failed", detail: "dispose refused" })
    coordinator.request({ origin: "ledger-commit", scope: "global", items: [], reason: "y" })
    expect(coordinator.pendingFor("/q")).toEqual({ code: "reload-waiting", detail: "queued" })
  })

  test("一次 global reloaded 让它之前的在途请求(含失败的目录请求)一并退场;之后的不受影响", () => {
    const { coordinator, post } = setup()
    coordinator.attach(post)
    coordinator.request({ origin: "ledger-commit", scope: { directory: "/p" }, items: [], reason: "a" })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 1, scope: { directory: "/p" }, outcome: "failed", directories: ["/p"], error: "boom" })
    coordinator.request({ origin: "ledger-commit", scope: "global", items: [], reason: "b" })
    coordinator.request({ origin: "ledger-commit", scope: { directory: "/q" }, items: [], reason: "c" })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 2, scope: "global", outcome: "reloaded", directories: ["/p", "/q"] })
    expect(coordinator.pendingFor("/p")).toBeUndefined()
    expect(coordinator.pendingFor("/q")).toEqual({ code: "reload-waiting", detail: "queued" })
  })

  test("目录 reloaded 不让同时在途的 global 请求退场", () => {
    const { coordinator, post } = setup()
    coordinator.attach(post)
    coordinator.request({ origin: "ledger-commit", scope: "global", items: [], reason: "a" })
    coordinator.request({ origin: "ledger-commit", scope: { directory: "/p" }, items: [], reason: "b" })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 2, scope: { directory: "/p" }, outcome: "reloaded", directories: ["/p"] })
    expect(coordinator.pendingFor("/q")).toEqual({ code: "reload-waiting", detail: "queued" })
  })

  test("sidecar 退出:已收到的 waiting/failed 作废、原因改说引擎没在跑;晚到的旧连接断开不影响新连接", () => {
    const { coordinator, post } = setup()
    const detachOld = coordinator.attach(post)
    coordinator.request({ origin: "ledger-commit", scope: "global", items: [], reason: "a" })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 1, scope: "global", outcome: "failed", directories: [], error: "x" })
    detachOld("sidecar exited with code 1")
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-waiting", detail: "sidecar exited with code 1" })
    const fresh: ReloadRequestMessage[] = []
    coordinator.attach((m) => void fresh.push(m))
    detachOld("late exit of the previous sidecar")
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-waiting", detail: "queued" })
    expect(fresh.map((m) => m.generation)).toEqual([1])
  })

  test("未知 generation 的报告只记一行,不改任何状态", () => {
    const { coordinator, post, logs } = setup()
    coordinator.attach(post)
    coordinator.request({ origin: "ledger-commit", scope: "global", items: [], reason: "a" })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: 99, scope: "global", outcome: "reloaded", directories: [] })
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-waiting", detail: "queued" })
    expect(logs.some((line) => line.includes("unknown generation 99"))).toBe(true)
  })

  // SPEC-engine-config-fence BR-04:main 刚提交的安装(这里是用户文件里多了一条命令)要在引擎这次重载里生效。显式文件由 main 的监听在
  // 去抖之后重写;重载若先发出,引擎按上一份显式文件重建 Location,之后那次 config.updated 赶上 Location 还在装载就丢了(实测
  // plugin-entrypoints.engine:已装技能 15 s 都不出现)。所以重载请求发出那一刻,显式文件必须已经是盘上输入的合成结果。
  test("发出重载请求时,显式文件已按盘上的输入重写(不等监听的去抖)", () => {
    const dir = mkdtempSync(join(tmpdir(), "reload-explicit-"))
    configureMainEngineStorage(dir, join(dir, "engine-config"))
    const root = join(dir, "env", "dev")
    mkdirSync(root, { recursive: true })
    const userConfig = join(root, "codepuppy.jsonc")
    writeFileSync(userConfig, "{}\n")
    const file = join(dir, "engine-config", "codepuppy-explicit.json")
    const layer = { policies: [], commands: {}, skills: [] }
    const userFile = join(dir, "state", "engine", "user-last-good.jsonc")
    writeFactoryConfig(file, layer, root)
    expect(writeUserEngineConfig(userFile, userConfig, normalizeEngineConfigDocument, root)).toEqual({})
    const stop = watchExplicitSources({ file, userFile, normalize: normalizeEngineConfigDocument, root, userConfig, layer, skills: () => [], log: () => {} })
    try {
      const { coordinator } = setup()
      const atPost: string[] = []
      coordinator.attach(() => void atPost.push(readFileSync(userFile, "utf8")))
      // 同一拍里提交并请求重载:监听的回调还没有机会跑
      writeFileSync(userConfig, JSON.stringify({ commands: { probe: { template: "probe body" } } }))
      coordinator.request({ origin: "ledger-commit", scope: "global", items: [{ id: "command:probe", scope: "global" }], reason: "installed command probe" })
      expect(atPost).toHaveLength(1)
      expect(JSON.parse(atPost[0]!).commands).toEqual({ probe: { template: "probe body" } })
      expect(JSON.parse(readFileSync(file, "utf8")).commands).toBeUndefined()
    } finally {
      stop()
      rmSync(dir, { recursive: true, force: true })
    }
  })
})

// Existing ext scheduler is the only busy/idle authority; main only completes the full generation.
// `#1667`(#1665 L3 交回):ext 的调度器在 OpenCode 2 上只问一次**进程级**的 `GET /api/session/active`、只打一次
// `POST /api/location/reload`(重建全部已加载的 Location),经 sidecar 发布的进程内 fetch 进引擎 —— 下面的引擎桩只回这两条路由,
// 别的路由一律 404(调度器若改打别的路由,这里会以「查不到 ⇒ 零重载」红掉,而不是假绿)。
type EngineStub = { busy: boolean; reloads: number; reload?: () => Response }
function engineStub(state: EngineStub) {
  return async (request: Request) => {
    const url = new URL(request.url)
    if (request.method === "GET" && url.pathname === "/api/session/active")
      return Response.json({ data: state.busy ? { ses_1: { type: "running" } } : {} })
    if (request.method === "POST" && url.pathname === "/api/location/reload") {
      state.reloads++
      return state.reload?.() ?? new Response(null, { status: 204 })
    }
    return new Response("not found", { status: 404 })
  }
}

test("#1646 AC1 / #1919 host code waits for all instances to be idle, then keeps pending until the restarted engine is ready", async () => {
  const { createReloadScheduler } = await import("../../../ext/src/reload-scheduler")
  const engine: EngineStub = { busy: true, reloads: 0 }
  let refreshes = 0
  let finish!: (ok: boolean) => void
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {}, restartEngine: () => {
    refreshes++
    return new Promise<boolean>((resolve) => { finish = resolve })
  } })
  const scheduler = createReloadScheduler({
    engine: () => engineStub(engine),
    log: () => {},
    error: () => {},
    report: (report) => coordinator.receiveReport({ type: "codepuppy.reload.report", ...report }),
  })
  for (const dir of ["/current", "/other"]) scheduler.register(dir, {})
  coordinator.attach((request) => scheduler.request(request))
  coordinator.request({ origin: "host-code", scope: "global", items: [{ id: "plugin:notify", scope: "global" }], reason: "host code changed" })
  await scheduler.settled()
  expect([engine.reloads, refreshes]).toEqual([0, 0])
  expect(coordinator.pendingFor("/current")?.code).toBe("reload-waiting")
  engine.busy = false
  scheduler.poke()
  await scheduler.settled()
  expect([engine.reloads, refreshes]).toEqual([1, 1])
  expect(coordinator.pendingFor("/current")?.code).toBe("reload-waiting")
  const replay: unknown[] = []
  coordinator.attach((request) => replay.push(request))
  expect(replay).toEqual([])
  finish(true)
  for (let n = 0; n < 8; n++) await Promise.resolve()
  expect(coordinator.pendingFor("/current")).toBeUndefined()
})

test("#1646 AC2 / #1919 reload-now forces a queued host-code change and a failed restart remains retryable", async () => {
  const { createReloadScheduler } = await import("../../../ext/src/reload-scheduler")
  const engine: EngineStub = { busy: true, reloads: 0 }
  let refreshes = 0
  let succeeds = false
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {}, restartEngine: async () => { refreshes++; return succeeds } })
  const scheduler = createReloadScheduler({
    engine: () => engineStub(engine),
    log: () => {},
    error: () => {},
    report: (report) => coordinator.receiveReport({ type: "codepuppy.reload.report", ...report }),
  })
  scheduler.register("/current", {})
  coordinator.attach((request) => scheduler.request(request))
  coordinator.request({ origin: "host-code", scope: "global", items: [], reason: "enable notify plugin" })
  await scheduler.settled()
  expect([engine.reloads, refreshes]).toEqual([0, 0])
  coordinator.request({ origin: "user-reload-now", scope: "global", items: [], reason: "user: reload now", force: true })
  await scheduler.settled()
  for (let n = 0; n < 8; n++) await Promise.resolve()
  expect([engine.reloads, refreshes]).toEqual([1, 1])
  expect(coordinator.pendingFor("/current")?.code).toBe("reload-failed")
  succeeds = true
  coordinator.request({ origin: "user-reload-now", scope: "global", items: [], reason: "user: reload now", force: true })
  await scheduler.settled()
  for (let n = 0; n < 8; n++) await Promise.resolve()
  expect([engine.reloads, refreshes]).toEqual([2, 2])
  expect(coordinator.pendingFor("/current")).toBeUndefined()
})

test("runtime package reapplication follows only a successful non-restart reload", async () => {
  const applied: unknown[] = []
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {}, applyPackageMcp: async items => { applied.push(items) } })
  const items = [{ id: "package:supabase", scope: "global" as const }]
  const { generation } = coordinator.request({ origin: "user-reload-now", scope: "global", items, reason: "package state", force: true })
  coordinator.receiveReport({ generation, scope: "global", outcome: "waiting", directories: ["/project"] })
  expect(applied).toEqual([])
  coordinator.receiveReport({ generation, scope: "global", outcome: "reloaded", directories: ["/project"] })
  expect(applied).toEqual([{ phase: "reload", items }])
  coordinator.receiveReport({ generation, scope: "global", outcome: "reloaded", directories: ["/project"] })
  expect(applied).toHaveLength(1)
})


test("each ready engine rebinds installed package MCP even without a pending reload", () => {
  const applied: unknown[] = []
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {}, applyPackageMcp: async items => { applied.push(items) } })
  const first = coordinator.attach(() => {})
  expect(applied).toEqual([{ phase: "engine-ready" }])
  first("engine stopped")
  coordinator.attach(() => {})
  expect(applied).toEqual([{ phase: "engine-ready" }, { phase: "engine-ready" }])
})

// #2000 F3:一个目录就绪只把连接器绑到这个目录(红在 08c18a2c30:收敛不带目录 ⇒ 全部活着的目录各收敛一遍)。
test("a folder that becomes ready binds package connectors at that folder only", () => {
  const applied: unknown[] = []
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {}, applyPackageMcp: async convergence => { applied.push(convergence) } })
  coordinator.locationReady("/project")
  expect(applied).toEqual([{ phase: "engine-ready", directory: "/project" }])
})

// #1994 §2.2-C:没有条目的重载(模型目录、原生来源、凭据恢复)不是「所有包都变了」,不重连任何包的连接器。
test("a reload without items reapplies no package connectors", () => {
  const applied: unknown[] = []
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {}, applyPackageMcp: async convergence => { applied.push(convergence) } })
  const { generation } = coordinator.request({ origin: "model-catalog", scope: "global", items: [], reason: "model catalog updated" })
  coordinator.receiveReport({ generation, scope: "global", outcome: "reloaded", directories: ["/project"] })
  expect(applied).toEqual([])
})

// DESIGN-v033-core-reliability §4.4(#1919):每个请求带来源;强制只属于用户「立即重载」;只发差集;只有宿主代码重启引擎。
describe("reload origin, delta and restart (#1919)", () => {
  test("条目级「待重载」只认在途代差集里的条目,无关插件不跟着转圈", () => {
    const { coordinator, post } = setup()
    coordinator.attach(post)
    coordinator.request({ origin: "ledger-commit", scope: "global", items: [{ id: "package:a", scope: "global" }, { id: "skill:a", scope: "global" }], reason: "package a changed" })
    expect(coordinator.pendingFor("/p", "package:a")).toEqual({ code: "reload-waiting", detail: "queued" })
    expect(coordinator.pendingFor("/p", "skill:a")).toEqual({ code: "reload-waiting", detail: "queued" })
    expect(coordinator.pendingFor("/p", "package:b")).toBeUndefined()
    expect(coordinator.pendingFor("/p")).toEqual({ code: "reload-waiting", detail: "queued" })
  })

  test("只有宿主代码在重载完成后重启引擎;其他来源 reloaded 即退场", async () => {
    let restarts = 0
    const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {}, restartEngine: async () => { restarts++; return true } })
    coordinator.attach(() => {})
    for (const origin of ["ledger-commit", "native-source", "skill-content", "model-catalog", "connector-workspace", "credential-recovery"] as const) {
      const { generation } = coordinator.request({ origin, scope: "global", items: [], reason: origin })
      coordinator.receiveReport({ type: "codepuppy.reload.report", generation, scope: "global", outcome: "reloaded", directories: ["/p"] })
      expect(coordinator.pendingFor("/p")).toBeUndefined()
    }
    const forced = coordinator.request({ origin: "user-reload-now", scope: "global", items: [], reason: "user: reload now", force: true })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: forced.generation, scope: "global", outcome: "reloaded", directories: ["/p"] })
    expect(restarts).toBe(0)
    const host = coordinator.request({ origin: "host-code", scope: "global", items: [], reason: "host code changed" })
    coordinator.receiveReport({ type: "codepuppy.reload.report", generation: host.generation, scope: "global", outcome: "reloaded", directories: ["/p"] })
    for (let n = 0; n < 8; n++) await Promise.resolve()
    expect(restarts).toBe(1)
    expect(coordinator.pendingFor("/p")).toBeUndefined()
  })

  test("IPC 重载请求:强制只属于「立即重载」;缺来源、来源不认识、形状不对一律拒绝", () => {
    expect(reloadRequestFromIpc({ origin: "user-reload-now", scope: "global", items: [], reason: "user: reload now", force: true })).toEqual({
      ok: true,
      request: { origin: "user-reload-now", scope: "global", items: [], reason: "user: reload now", force: true },
    })
    expect(reloadRequestFromIpc({ origin: "ledger-commit", scope: { directory: "/p" }, items: [{ id: "skill:a", scope: "project" }], reason: "x" })).toEqual({
      ok: true,
      request: { origin: "ledger-commit", scope: { directory: "/p" }, items: [{ id: "skill:a", scope: "project" }], reason: "x" },
    })
    for (const bad of [
      { origin: "ledger-commit", scope: "global", items: [], reason: "x", force: true },
      { origin: "native-source", scope: "global", items: [], reason: "x", force: true },
      { origin: "host-code", scope: "global", items: [], reason: "x", force: true },
      { origin: "user-reload-now", scope: "global", items: [], reason: "x" },
      { scope: "global", items: [], reason: "x" },
      { origin: "whatever", scope: "global", items: [], reason: "x" },
      { origin: "ledger-commit", scope: "everywhere", items: [], reason: "x" },
      { origin: "ledger-commit", scope: "global", items: [{ id: "x", scope: "everywhere" }], reason: "x" },
      null,
    ])
      expect(reloadRequestFromIpc(bad)).toEqual({ ok: false, reason: "Invalid reload request" })
  })

  const pkg = (packageId: string, components: LedgerPackage["components"]): LedgerPackage => ({ packageId, components })
  const part = (id: string, kind: string, digest = "sha256:1", enabled = true) => ({ id, kind, digest, enabled })

  test("账本差集:没变就是空;只带新增、移除、摘要或启停变了的包与组件", () => {
    const a = pkg("package:a", [part("package:a", "bundle"), part("skill:a", "skill"), part("agent:a", "agent")])
    const b = pkg("package:b", [part("package:b", "bundle"), part("mcp:b", "mcp")])
    expect(ledgerDelta([a, b], [a, b])).toEqual({ items: [], rebuild: false })
    const bOff = pkg("package:b", [part("package:b", "bundle"), part("mcp:b", "mcp", "sha256:1", false)])
    expect(ledgerDelta([a, b], [a, bOff])).toEqual({ items: ["package:b", "mcp:b"], rebuild: false })
    const c = pkg("package:c", [part("package:c", "bundle"), part("command:c", "command")])
    expect(ledgerDelta([a, b], [a, b, c])).toEqual({ items: ["package:c", "command:c"], rebuild: false })
    expect(ledgerDelta([a, b], [b])).toEqual({ items: ["package:a", "skill:a", "agent:a"], rebuild: false })
  })

  test("账本差集:已装技能的内容变了或云条目变了才重建 Location;技能新增停用与 agent/command/MCP 都热收敛", () => {
    const v1 = pkg("package:a", [part("package:a", "bundle", "sha256:1"), part("skill:a", "skill", "sha256:1"), part("agent:a", "agent", "sha256:1")])
    const v2 = pkg("package:a", [part("package:a", "bundle", "sha256:2"), part("skill:a", "skill", "sha256:2"), part("agent:a", "agent", "sha256:2")])
    expect(ledgerDelta([v1], [v2])).toEqual({ items: ["package:a", "skill:a", "agent:a"], rebuild: true })
    expect(ledgerDelta([pkg("package:x", [part("agent:x", "agent", "sha256:1")])], [pkg("package:x", [part("agent:x", "agent", "sha256:2")])]).rebuild).toBe(false)
    const skill = pkg("package:s", [part("package:s", "bundle"), part("skill:s", "skill")])
    expect(ledgerDelta([], [skill]).rebuild).toBe(false)
    expect(ledgerDelta([skill], [pkg("package:s", [part("package:s", "bundle"), part("skill:s", "skill", "sha256:1", false)])]).rebuild).toBe(false)
    const cloud = pkg("package:k", [part("cloud:k", "cloud")])
    expect(ledgerDelta([], [cloud])).toEqual({ items: ["package:k", "cloud:k"], rebuild: true })
    expect(ledgerDelta([cloud], [])).toEqual({ items: ["package:k", "cloud:k"], rebuild: true })
  })

  test("技能内容重载(#1919 R1):按包自己的作用域重建,条目只取该作用域里这个包图的组件", () => {
    const graphs = [
      { packageId: "local:dev", componentIds: ["bundle:dev", "skill:dev-global"] },
      { packageId: "local:dev", projectPath: "/p", componentIds: ["bundle:dev", "skill:dev-project"] },
      { packageId: "local:other", componentIds: ["skill:other"] },
    ]
    expect(skillContentReload("local:dev", "global", graphs)).toEqual({
      origin: "skill-content", scope: "global", reason: "relinked package content local:dev",
      items: [{ id: "local:dev", scope: "global" }, { id: "bundle:dev", scope: "global" }, { id: "skill:dev-global", scope: "global" }],
    })
    expect(skillContentReload("local:dev", { project: "/p" }, graphs)).toEqual({
      origin: "skill-content", scope: { directory: "/p" }, reason: "relinked package content local:dev",
      items: [{ id: "local:dev", scope: "project" }, { id: "bundle:dev", scope: "project" }, { id: "skill:dev-project", scope: "project" }],
    })
    // 账本里读不到这个包图时仍按作用域重建,条目只剩包 ID —— 绝不退回全局。
    expect(skillContentReload("local:dev", { project: "/q" }, graphs)).toMatchObject({ scope: { directory: "/q" }, items: [{ id: "local:dev", scope: "project" }] })
    expect(skillContentReload("local:dev", "global", graphs)).not.toHaveProperty("force")
  })
})
