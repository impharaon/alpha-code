import { describe, expect, test } from "bun:test"
import {
  CATALOG_LIVENESS_PROBE_INTERVAL_MS,
  armCatalogLiveness,
  decideCatalogLiveness,
  initialCatalogLivenessState,
  probeCatalogMarker,
  resolveCatalogProbeDirectory,
  startCatalogLivenessProbes,
  type CatalogLivenessSample,
  type CatalogLivenessState,
} from "./catalog-liveness"

// 阈值锚点全部用**独立字面量**(不 import 生产常量当期望值 —— 自指等价链一起改错就一起自洽)。
// 60s / 5s / 3 strikes / 30min 是票面判据的一部分:必须显著大于正常慢 bootstrap(实测 ~16s),
// 远小于被动恢复时延(实测 225s)。改动生产常量必须让这里转红,由 owner 重新裁阈值。
const T0 = 10_000_000
const DEADLINE = 60_000
const STRIKE_DECAY = 30 * 60 * 1000

const notReady: CatalogLivenessSample = { outcome: "engine-not-ready", status: 404 }
const probeTimeout: CatalogLivenessSample = { outcome: "probe-failed", reason: "probe-timeout", message: "t/o" }
const ready: CatalogLivenessSample = { outcome: "ready" }
// R1 Blocker 实测形态:探针目录不存在 ⇒ marker 端点确定性 500(UnknownError),永不 404/200。
const unclassified500: CatalogLivenessSample = { outcome: "engine-unclassified", status: 500 }
const unclassified401: CatalogLivenessSample = { outcome: "engine-unclassified", status: 401 }

function armed(now = T0): CatalogLivenessState {
  return armCatalogLiveness(initialCatalogLivenessState(), now)
}

/** 喂一段样本序列,返回最后一次 decision;中途若出现非 none 动作立即返回(测试自会断言)。 */
function feed(state: CatalogLivenessState, samples: Array<{ at: number; sample: CatalogLivenessSample }>) {
  let current = state
  let last = decideCatalogLiveness(samples[0]!.at, samples[0]!.sample, current)
  current = last.state
  for (const step of samples.slice(1)) {
    if (last.action !== "none") return last
    last = decideCatalogLiveness(step.at, step.sample, current)
    current = last.state
  }
  return last
}

describe("catalog-liveness decision", () => {
  test("未武装时任何样本都不产生动作", () => {
    const decision = decideCatalogLiveness(T0, notReady, initialCatalogLivenessState())
    expect(decision.action).toBe("none")
    expect(decision.state.armed).toBe(false)
  })

  test("不误触发:窗口内持续 404 + 探针自身超时混合,一律只记账不裁决", () => {
    // 负向夹具刻意不用退化形状:两类失败交替、贴着 55s(> 实测正常慢 bootstrap 16s 的 3 倍)。
    const steps = [5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55].map((s, i) => ({
      at: T0 + s * 1000,
      sample: i % 3 === 2 ? probeTimeout : notReady,
    }))
    const decision = feed(armed(), steps)
    expect(decision.action).toBe("none")
    expect(decision.state.armed).toBe(true)
    // 记账分栏:引擎答了没就绪 vs 我们的探测失败,折叠成一个数的实现在这里现形。
    expect(decision.engineNotReady).toBe(8)
    expect(decision.probeFailures).toBe(3)
    expect(decision.probes).toBe(11)
  })

  test("正常慢 bootstrap:大量失败之后、窗口内任一次 ready → confirmed 且永久解除,绝不 respawn", () => {
    const failures = [5, 12, 20, 28, 36, 44, 52].map((s) => ({ at: T0 + s * 1000, sample: notReady }))
    const beforeReady = feed(armed(), failures)
    expect(beforeReady.action).toBe("none")
    const confirmed = decideCatalogLiveness(T0 + 55_000, ready, beforeReady.state)
    expect(confirmed.action).toBe("confirmed")
    expect(confirmed.elapsedMs).toBe(55_000)
    expect(confirmed.state.armed).toBe(false)
    expect(confirmed.state.strikes).toBe(0)
    // 解除后迟到的失败样本不再产生任何动作。
    const late = decideCatalogLiveness(T0 + DEADLINE + 10_000, notReady, confirmed.state)
    expect(late.action).toBe("none")
  })

  test("deadline 前最后一刻的 ready 仍算 confirmed(判据是窗口内有没有成功,不是失败计数)", () => {
    const decision = decideCatalogLiveness(T0 + DEADLINE - 1, ready, armed())
    expect(decision.action).toBe("confirmed")
  })

  test("窗口到期且从未 ready → kill-and-respawn(首次裁决),状态解除、strike=1", () => {
    const failures = [5_000, 20_000, 40_000, DEADLINE].map((ms) => ({ at: T0 + ms, sample: notReady }))
    const decision = feed(armed(), failures)
    expect(decision.action).toBe("kill-and-respawn")
    expect(decision.elapsedMs).toBe(DEADLINE)
    expect(decision.state.armed).toBe(false)
    expect(decision.state.strikes).toBe(1)
    expect(decision.probes).toBe(4)
  })

  test("引擎从没答过(全是我们的探测失败)同样在窗口到期时裁决 —— 引擎卡死也是退化", () => {
    const failures = [10_000, 30_000, DEADLINE].map((ms) => ({ at: T0 + ms, sample: probeTimeout }))
    const decision = feed(armed(), failures)
    expect(decision.action).toBe("kill-and-respawn")
    expect(decision.probeFailures).toBe(3)
    expect(decision.engineNotReady).toBe(0)
  })

  test("全新安装形态(R1 Blocker):窗口内引擎在答、答的全是协议外 status → 到期弃权,不 kill 不记 strike", () => {
    // 负向夹具刻意不用退化形状:500/401 混着我们自己的探测超时,贴满整窗 —— 引擎全程健康,
    // 只是观测面(~/Alpha 不存在 ⇒ 确定性 500)不可用。旧实现在这里 kill-and-respawn,
    // 60s 杀一次健康引擎、三振后弹 Recovery incident。
    const steps = [5, 12, 20, 28, 36, 44, 52, 60].map((s, i) => ({
      at: T0 + s * 1000,
      sample: i % 4 === 3 ? probeTimeout : i % 2 === 0 ? unclassified500 : unclassified401,
    }))
    const decision = feed(armed(), steps)
    expect(decision.action).toBe("indeterminate")
    expect(decision.state.armed).toBe(false)
    expect(decision.state.strikes).toBe(0)
    expect(decision.state.lastVerdictAt).toBeNull()
    // 记账分栏:协议外应答与我们的探测失败各归各栏,权威未收敛为 0 —— 这就是弃权的依据。
    expect(decision.engineUnclassified).toBe(6)
    expect(decision.probeFailures).toBe(2)
    expect(decision.engineNotReady).toBe(0)
    // 弃权不是裁决:同代不再产生任何动作(表已停由接线负责),后续武装从零 strike 起步。
    const rearmed = decideCatalogLiveness(T0 + DEADLINE + 10_000, unclassified500, decision.state)
    expect(rearmed.action).toBe("none")
  })

  test("窗口内哪怕一次权威 404,其余全是协议外应答 → 到期照样 kill(授权凭引擎自己的未收敛)", () => {
    const steps = [
      { at: T0 + 5_000, sample: unclassified500 },
      { at: T0 + 15_000, sample: notReady },
      { at: T0 + 30_000, sample: unclassified500 },
      { at: T0 + 45_000, sample: unclassified401 },
      { at: T0 + DEADLINE, sample: unclassified500 },
    ]
    const decision = feed(armed(), steps)
    expect(decision.action).toBe("kill-and-respawn")
    expect(decision.state.strikes).toBe(1)
    expect(decision.engineNotReady).toBe(1)
    expect(decision.engineUnclassified).toBe(4)
  })

  test("30 分钟内第三次裁决 → stop-and-report(不再自动 kill),strike 跨代累计", () => {
    let state = initialCatalogLivenessState()
    const actions: string[] = []
    for (let round = 0; round < 3; round++) {
      const armAt = T0 + round * (DEADLINE + 2_000)
      state = armCatalogLiveness(state, armAt)
      const verdict = decideCatalogLiveness(armAt + DEADLINE, notReady, state)
      actions.push(verdict.action)
      state = verdict.state
    }
    expect(actions).toEqual(["kill-and-respawn", "kill-and-respawn", "stop-and-report"])
    expect(state.strikes).toBe(3)
  })

  test("裁决相隔超过 30 分钟 → strike 衰减,回到 kill-and-respawn 快路径", () => {
    let state = initialCatalogLivenessState()
    state = armCatalogLiveness(state, T0)
    const first = decideCatalogLiveness(T0 + DEADLINE, notReady, state)
    expect(first.action).toBe("kill-and-respawn")
    const armAt = T0 + DEADLINE + STRIKE_DECAY
    state = armCatalogLiveness(first.state, armAt)
    const second = decideCatalogLiveness(armAt + DEADLINE, notReady, state)
    expect(second.action).toBe("kill-and-respawn")
    expect(second.state.strikes).toBe(1)
  })
})

// #564 R2 Major:探针目录 = 用户首屏实际目录,不是全场最快收敛的 ~/Alpha。
// 全部夹具形状取自两台真机 store 实读(2026-08-11):store 值是 JSON **字符串**(renderer
// AsyncStorage 写入形态);dev 店 recent 指 draft、draft tab 带裸 directory;非 dev 店的
// session 目录在 tabs.info[key].directory,key = `${server}\n/server/<b64>/session/<id>`。
// 期望目录全用独立字面量 —— 不从生产常量或夹具自身推导(自指等价链)。
describe("catalog-liveness 探针目录解析(#564 R2)", () => {
  // 负向夹具不用退化形状:多 tab、混类型、recent 指向中间那个 —— 「取第一个 draft」或
  // 「永远回默认目录」的错误实现都过不去。
  const tabs = JSON.stringify([
    { type: "draft", draftID: "d-alpha", server: "sidecar", directory: "/Users/u/Alpha" },
    { type: "session", server: "sidecar", sessionId: "ses_x" },
    { type: "draft", draftID: "d-repo", server: "sidecar", directory: "/Users/u/app/alpha-code" },
    { type: "draft", draftID: "d-wsl", server: "wsl:Ubuntu", directory: "/home/u/repo" },
  ])
  const sessionKey = "sidecar\n/server/c2lkZWNhcg/session/ses_0be83b52cffeLQrUz2wzXJ5D6x"
  const info = JSON.stringify({
    [sessionKey]: { title: "New session", directory: "/Users/u/Documents/workspace" },
    "ssh:host\n/server/eA/session/ses_y": { title: "remote", directory: "/Users/u/app/alpha-code" },
  })

  test("recent 指 draft → 该 draft 的 directory(不是列表里第一个,也不是默认工作区)", () => {
    const recent = JSON.stringify({ key: "draft:d-repo" })
    expect(resolveCatalogProbeDirectory({ tabs, recent, info })).toBe("/Users/u/app/alpha-code")
  })

  test("recent 指本地 session → tabs.info[key].directory", () => {
    const recent = JSON.stringify({ key: sessionKey })
    expect(resolveCatalogProbeDirectory({ tabs, recent, info })).toBe("/Users/u/Documents/workspace")
  })

  test("现行窗口外壳的会话页签自带目录:recent 指它 → 页签上的 directory(不必查 tabs.info)", () => {
    const shellTabs = JSON.stringify([
      { type: "session", server: "sidecar", sessionId: "ses_a", directory: "/Users/u/one" },
      { type: "session", server: "sidecar", sessionId: "ses_b", directory: "/Users/u/two" },
      { type: "session", server: "wsl:Ubuntu", sessionId: "ses_c", directory: "/home/u/three" },
    ])
    expect(resolveCatalogProbeDirectory({ tabs: shellTabs, recent: JSON.stringify({ key: "sidecar\nses_b" }), info: undefined })).toBe("/Users/u/two")
    expect(resolveCatalogProbeDirectory({ tabs: shellTabs, recent: JSON.stringify({ key: "wsl:Ubuntu\nses_c" }), info: undefined })).toBeUndefined()
  })

  test("非本地引擎的 tab 不供靶:wsl draft 与 ssh session 都解析为 undefined(本地看门狗判不了别的引擎)", () => {
    expect(resolveCatalogProbeDirectory({ tabs, recent: JSON.stringify({ key: "draft:d-wsl" }), info })).toBeUndefined()
    expect(
      resolveCatalogProbeDirectory({ tabs, recent: JSON.stringify({ key: "ssh:host\n/server/eA/session/ses_y" }), info }),
    ).toBeUndefined()
  })

  test("recent 缺席 / 空对象 / 指向不存在的 draft / info 缺该 key → undefined(回退默认目录)", () => {
    expect(resolveCatalogProbeDirectory({ tabs, recent: undefined, info })).toBeUndefined()
    expect(resolveCatalogProbeDirectory({ tabs, recent: JSON.stringify({}), info })).toBeUndefined()
    expect(resolveCatalogProbeDirectory({ tabs, recent: JSON.stringify({ key: "draft:gone" }), info })).toBeUndefined()
    expect(
      resolveCatalogProbeDirectory({ tabs, recent: JSON.stringify({ key: "sidecar\n/server/c2lkZWNhcg/session/ses_unknown" }), info }),
    ).toBeUndefined()
  })

  test("坏账 fail-open:JSON 烂 / tabs 非数组 / 目录非绝对路径 / info 条目缺 directory → undefined,绝不抛", () => {
    expect(resolveCatalogProbeDirectory({ tabs, recent: "{not json", info })).toBeUndefined()
    expect(
      resolveCatalogProbeDirectory({ tabs: JSON.stringify({ nope: 1 }), recent: JSON.stringify({ key: "draft:d-repo" }), info }),
    ).toBeUndefined()
    const relative = JSON.stringify([{ type: "draft", draftID: "d-rel", server: "sidecar", directory: "relative/dir" }])
    expect(resolveCatalogProbeDirectory({ tabs: relative, recent: JSON.stringify({ key: "draft:d-rel" }), info })).toBeUndefined()
    const noDir = JSON.stringify({ [sessionKey]: { title: "no directory" } })
    expect(resolveCatalogProbeDirectory({ tabs, recent: JSON.stringify({ key: sessionKey }), info: noDir })).toBeUndefined()
  })

  test("裸对象形态(legacy 写入)与 JSON 字符串同容忍度", () => {
    const bareTabs = [{ type: "draft", draftID: "d-obj", server: "sidecar", directory: "/Users/u/proj" }]
    const bareRecent = { key: "draft:d-obj" }
    expect(resolveCatalogProbeDirectory({ tabs: bareTabs, recent: bareRecent, info: {} })).toBe("/Users/u/proj")
  })
})

describe("catalog-liveness probe(真执行,fetch 注入)", () => {
  const opts = { url: "http://127.0.0.1:41234", password: "pw-564", directory: "/tmp/codepuppy-workspace" }

  test("请求形状:打真实 base 的 marker 端点、带 location[directory] 与 Basic auth", async () => {
    let seen: Request | undefined
    await probeCatalogMarker({
      ...opts,
      fetchImpl: async (input) => {
        seen = input as Request
        return new Response(null, { status: 200 })
      },
    })
    expect(seen).toBeDefined()
    const url = new URL(seen!.url)
    expect(url.origin).toBe("http://127.0.0.1:41234")
    // marker id 用独立字面量锚定(就绪的唯一证明,docs/architecture/2026-08-10 勘破),
    // 不 import 生产常量 —— 改错常量必须在这里红。
    expect(url.pathname).toBe("/api/provider/codepuppy-internal-catalog-ready")
    expect(url.searchParams.get("location[directory]")).toBe("/tmp/codepuppy-workspace")
    expect(seen!.headers.get("authorization")).toBe(`Basic ${Buffer.from("opencode:pw-564").toString("base64")}`)
  })

  test("引擎答 2xx → ready", async () => {
    const sample = await probeCatalogMarker({ ...opts, fetchImpl: async () => new Response("{}", { status: 200 }) })
    expect(sample).toEqual({ outcome: "ready" })
  })

  test("引擎真的答了 404(未收敛)→ engine-not-ready 且保留引擎的 status", async () => {
    const sample = await probeCatalogMarker({ ...opts, fetchImpl: async () => new Response("nope", { status: 404 }) })
    expect(sample).toEqual({ outcome: "engine-not-ready", status: 404 })
  })

  test("引擎答 500(实测:探针目录不存在的确定性拒绝)→ engine-unclassified,不冒充「未收敛」", async () => {
    // body 用实测形状(UnknownError),不用空 body 的退化夹具。
    const sample = await probeCatalogMarker({
      ...opts,
      fetchImpl: async () =>
        new Response(JSON.stringify({ name: "UnknownError", data: { message: "Unexpected server error." } }), {
          status: 500,
        }),
    })
    expect(sample).toEqual({ outcome: "engine-unclassified", status: 500 })
  })

  test("引擎答 401 → engine-unclassified(协议外应答一律不授权 kill,保留真实 status)", async () => {
    const sample = await probeCatalogMarker({
      ...opts,
      fetchImpl: async () => new Response("unauthorized", { status: 401 }),
    })
    expect(sample).toEqual({ outcome: "engine-unclassified", status: 401 })
  })

  test("我们自己的超时 → probe-failed/probe-timeout,不冒充引擎的回答", async () => {
    // fetch 挂死(连 signal 都不尊重),探针必须靠自己的硬上界返回,并把失败记在自己头上。
    const sample = await probeCatalogMarker({
      ...opts,
      timeoutMs: 20,
      fetchImpl: () => new Promise<Response>(() => {}),
    })
    expect(sample.outcome).toBe("probe-failed")
    if (sample.outcome === "probe-failed") expect(sample.reason).toBe("probe-timeout")
  })

  test("网络错(fetch reject)→ probe-failed/network", async () => {
    const sample = await probeCatalogMarker({
      ...opts,
      fetchImpl: async () => {
        throw new TypeError("fetch failed")
      },
    })
    expect(sample).toEqual({ outcome: "probe-failed", reason: "network", message: "fetch failed" })
  })

  test("非绝对路径目录拒绝出探(与 prewarm 同款防御)", async () => {
    const sample = await probeCatalogMarker({ ...opts, directory: "relative/dir" })
    expect(sample.outcome).toBe("probe-failed")
  })
})

// #1098:看门狗的**第一次**巡查也空等满一个周期 —— setInterval 的首触发在 t=interval。
// 实测四次 5010 / 5008 / 5010 / 5007 ms,每次 `probes: 1`(第一次问就通过)⇒ 等的不是引擎,
// 是定时器。判据拆两半,免得一条断言同时管两件事:
//   ①「装好那一刻已经巡查过一次」—— 周期取 60s 后同步断言,定时器结构上还没机会响,
//     计数为 1 只可能来自立刻那一次(去掉生产里的 `probeTick()` 这一条当场红);
//   ②「之后仍在真的重复,且返回的就是那个能停表的 interval 句柄」—— 句柄若不是真 interval,
//     stopCatalogLivenessWatchdog() 就停不掉旧代的巡查(#564 的迟到样本防线连着这里)。
describe("catalog-liveness 巡查器安装(#1098)", () => {
  test("巡查周期仍是 5s —— 本票只让第一次更早,不动周期(独立字面量锚)", () => {
    expect(CATALOG_LIVENESS_PROBE_INTERVAL_MS).toBe(5_000)
  })

  test("装好立刻巡查一次,不空等一个周期", () => {
    let ticks = 0
    const timer = startCatalogLivenessProbes(() => {
      ticks++
    }, 60_000)
    try {
      expect(ticks).toBe(1)
    } finally {
      clearInterval(timer)
    }
  })

  test("之后仍按周期重复,且返回的句柄真的停得掉", async () => {
    const ticks: number[] = []
    const timer = startCatalogLivenessProbes(() => ticks.push(Date.now()), 10)
    // 不写死等待时长(CPU 饥饿下会变成假红):等到出现足够多次重复,或 2s 上限。
    const deadline = Date.now() + 30_000
    while (ticks.length < 4 && Date.now() < deadline) await new Promise((r) => setTimeout(r, 5))
    clearInterval(timer)
    expect(ticks.length).toBeGreaterThanOrEqual(4) // 立刻那 1 次 + 至少 3 次周期性重复
    // 停表是同步的:此后再等 10 个周期也不许有新 tick。
    const stopped = ticks.length
    await new Promise((r) => setTimeout(r, 100))
    expect(ticks.length).toBe(stopped)
  })
})
