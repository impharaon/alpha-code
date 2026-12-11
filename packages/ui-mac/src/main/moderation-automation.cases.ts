import { configureUserDataPath } from "./user-data-path"
// REQ-160 AC2(`#1353`)—— 自动化那两个发送入口的判据。
//
// 已批稿 `docs/design/2026-09-19-req160-send-blocked-notice/design.md` §3「自动化」一行:
// **定时任务命中时不产生任何界面元素** —— 那一刻没有人在屏幕前。它按既有失败形态落进那次运行的
// `status.json`,摘要用与界面上同一句人话。
//
// 这里走的是**生产** `runAutomationNow` → `executeTask`,词表也是**真的** `createModerationKeywordStore`
// (由一个假 fetch 喂一条真响应);假的只有引擎客户端与落盘。判据是「引擎那一侧一次都没被调用」
// 而不是某个标志位 —— 后者在把检查接到 `session.create` **之后**时照样绿,而那会留下一串空会话。
//
// mock.module 是进程级的,会污染同进程其它测试文件 ⇒ 由 subprocess-cases.test.ts 起子进程跑。

import { expect, jest, mock, setSystemTime, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import { join } from "node:path"
import type { AutomationTask } from "../shared/automation-types"

const ROOT = fs.mkdtempSync(join(os.tmpdir(), "codepuppy-1353-"))
configureUserDataPath(ROOT)
const PROJECT = fs.mkdtempSync(join(os.tmpdir(), "codepuppy-1353-project-"))

/** 引擎侧被调用过什么。断言的核心是它**空着**。 */
const engine: {
  created: unknown[]
  prompted: unknown[]
  interrupted: unknown[]
  down: boolean
  onPrompt?: () => void
  /** 给了就由它决定「等这一轮跑完」什么时候回来(停止本次的用例让它一直等到被中断)。 */
  onWait?: (signal: AbortSignal | undefined) => Promise<unknown>
} = { created: [], prompted: [], interrupted: [], down: false }
/** 落盘的 run 文件:`status.json` 的内容就是本票在自动化侧的用户可观察面。 */
const runFiles: Array<{ runId: string; files: Record<string, string> }> = []

/** 主进程发给窗口的 `automation-event`:自动化左栏只在收到它时刷新(DESIGN-v033-shell-layout-a11y §4.4)。 */
const sent: Array<{ channel: string; event: unknown }> = []
const liveWindow = { isDestroyed: () => false, webContents: { send: (channel: string, event: unknown) => void sent.push({ channel, event }) } }
const closedWindow = {
  isDestroyed: () => true,
  webContents: {
    send: () => {
      throw new Error("sent to a destroyed window")
    },
  },
}

mock.module("electron", () => ({
  app: { getLoginItemSettings: () => ({ openAtLogin: false }), setLoginItemSettings: () => {} },
  BrowserWindow: { getAllWindows: () => [liveWindow, closedWindow] },
  Notification: class {
    show() {}
  },
  powerMonitor: { on: () => {} },
}))
mock.module("./logging", () => ({ getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }) }))
mock.module("./codepuppy-installs", () => ({ codepuppyGlobalRoot: () => ROOT }))
mock.module("./codepuppy-user-workspace", () => ({ saveVisibleOutputs: () => {} }))
mock.module("./codepuppy-workdir", () => ({
  writeRunFiles: (_dir: string, runId: string, files: Record<string, string>) => {
    runFiles.push({ runId, files })
    return { ok: true as const, dir: join(ROOT, "runs", runId) }
  },
}))
// `#1667`:main 经 OpenCode 2 的客户端(engine-client.ts)打引擎 —— 建会话直接返回会话、非 2xx 抛错;回复由
// engine-session-turn.ts 从 prompt → wait → 消息列表(新的在前)里读。替身照这个形状。
mock.module("./engine-client", () => ({
  engineClient: () => ({
    form: { list: async () => ({ data: [] }) },
    session: {
      create: async (args: unknown) => {
        // [#1592] 引擎建不出临时会话(2.x 客户端对非 2xx 抛 ClientError)。
        if (engine.down) throw new Error("UnexpectedStatus")
        engine.created.push(args)
        return { id: `sess-${engine.created.length}` }
      },
      prompt: async (args: unknown) => {
        engine.prompted.push(args)
        engine.onPrompt?.()
        return {}
      },
      interrupt: async (args: unknown) => {
        engine.interrupted.push(args)
        return { interrupted: true }
      },
      remove: async () => undefined,
    },
    experimental: { job: { list: async () => [] }, session: { wait: async (_args: unknown, options?: { signal?: AbortSignal }) => engine.onWait?.(options?.signal) } },
    message: {
      list: async () => ({
        data: [
          { type: "idle", outcome: "succeeded" },
          { type: "assistant", content: [{ type: "text", text: "done" }] },
        ],
      }),
    },
  }),
}))

const { initModerationKeywords, resetModerationKeywordsForTests, MODERATION_BLOCKED_REASON } = await import(
  "./moderation-keywords"
)
const { saveAutomation, getAutomation, readAutomationState, writeAutomationState } = await import("./codepuppy-automations")
mock.module("./cloud-ipc", () => ({ waitForSessionCloudRuns: async () => {} }))
const { startAutomationScheduler, runAutomationNow, rearmAutomations, automationRunningSince, stopAutomationRun, interruptAutomationRun, waitForAutomationIdle, getPlannedFireAt } = await import("./automation-scheduler")
const { initAutomationLlm, llmParseAutomation } = await import("./automation-llm")
const { unattendedRuns } = await import("./codepuppy-unattended")
const { buildUnattendedAck } = await import("./codepuppy-sidecar-messages")
unattendedRuns.attach((message) => unattendedRuns.acknowledge(buildUnattendedAck(message.seq, message.nonce)))

const readyServer = async () => ({ url: "http://127.0.0.1:1/", username: null, password: null })
/** 等引擎就绪的那一步;停止本次的用例把它换成一直不就绪。 */
let serverWait: () => Promise<{ url: string; username: string | null; password: string | null }> = readyServer
const syncedDirectories: string[][] = []
startAutomationScheduler({ awaitServer: () => serverWait(), syncDirectories: directories => { syncedDirectories.push([...directories]) } })

/** 真词表 store,由一个假 fetch 喂一条真形状的响应 —— 匹配语义走生产的 shared/moderation-keywords。 */
async function armKeywords(...words: string[]) {
  resetModerationKeywordsForTests()
  const store = initModerationKeywords({
    webBase: () => "https://web.invalid",
    token: () => "tok",
    fetch: (async () =>
      new Response(JSON.stringify({ keywords: words.map((keyword) => ({ category_code: "prohibited_gambling", keyword })) }), {
        status: 200,
        headers: { "content-type": "application/json", etag: '"v1"' },
      })) as unknown as typeof fetch,
  })
  expect(await store.refresh()).toBe("updated")
}

function makeTask(id: string, prompt: string): AutomationTask {
  return {
    id,
    name: "每日巡检",
    nlText: prompt,
    schedule: { kind: "interval", everyMinutes: 60 },
    target: { projectDir: PROJECT },
    prompt,
    execution: "local",
    budget: { maxDurationMin: 5 },
    overlapPolicy: "skip",
    catchUpPolicy: "skip",
    notify: { system: false },
    enabled: false,
    createdAt: new Date().toISOString(),
  }
}

test("定时任务命中:不建会话、不发 prompt,失败摘要落进那次运行的 status.json", async () => {
  await armKeywords("赌博")
  engine.created.length = 0
  engine.prompted.length = 0
  runFiles.length = 0

  expect(saveAutomation(makeTask("blocked-1", "去找几个赌博网站的资料")).ok).toBe(true)
  expect(await runAutomationNow("blocked-1")).toEqual({ ok: true })

  // ① 引擎那一侧一次都没被碰 —— 而且检查在 `session.create` **之前**,所以连空会话都不留。
  expect(engine.created).toEqual([])
  expect(engine.prompted).toEqual([])

  // ② 界面上什么都不产生(这一刻没人在看),结论只落在那次运行的记录里。
  const status = runFiles.find((entry) => entry.files["status.json"])
  expect(status).toBeDefined()
  const parsed = JSON.parse(status!.files["status.json"]!) as { status: string; error: string }
  expect(parsed.status).toBe("failed")
  expect(parsed.error).toContain(MODERATION_BLOCKED_REASON)
  // 与界面上同一个说法;不写「违规」「禁止」这类给人定性的词(已批稿 §4)。
  expect(parsed.error).not.toContain("违规")
  expect(parsed.error).not.toContain("禁止")

  // ③ 历史里也是这一句人话,不是一个错误码。
  const record = getAutomation("blocked-1")?.lastRun
  expect(record?.status).toBe("failed")
  expect(record?.summary).toContain(MODERATION_BLOCKED_REASON)
  // `#2000`:运行表那一行据这个结构化原因写「没有通过内容安全审核」,不落到「没能完成」。
  expect(record?.blocked).toEqual({ kind: "moderation", stage: "send" })
})

test("反向:未命中的定时任务照常建会话、照常发 prompt", async () => {
  await armKeywords("赌博")
  engine.created.length = 0
  engine.prompted.length = 0
  runFiles.length = 0

  expect(saveAutomation(makeTask("clean-1", "每天把测试跑一遍并写个小结")).ok).toBe(true)
  expect(await runAutomationNow("clean-1")).toEqual({ ok: true })

  expect(engine.created).toHaveLength(1)
  expect(engine.prompted).toHaveLength(1)
  expect(getAutomation("clean-1")?.lastRun?.status).toBe("ok")
})

// DESIGN-v033-plugins-preview-office §4.9(`#1951`):本机运行记录用 `target` 指向可打开的那段会话,不再写会话字段。
// 运行行据 `target.kind` 决定给「打开会话」还是「查看结果」;旧记录没有 `target` 就不可打开(不迁移、不推断)。
test("#1951 本机运行的记录写 target(local-session、自动化引擎、刚建的会话),不再写 sessionID / enginePurpose", async () => {
  await armKeywords("赌博")
  engine.created.length = 0
  const task = makeTask("target-1", "每天把测试跑一遍并写个小结")
  task.target.model = "codepuppy/m"
  expect(saveAutomation(task).ok).toBe(true)
  expect(await runAutomationNow("target-1")).toEqual({ ok: true })
  expect(engine.created.at(-1)).toMatchObject({ agent: "build", model: { providerID: "codepuppy", id: "m" } })
  const record = getAutomation("target-1")?.lastRun
  expect(record?.target).toEqual({ kind: "local-session", engine: "interactive", sessionID: `sess-${engine.created.length}` })
  expect(record && "sessionID" in record).toBe(false)
  expect(record && "enginePurpose" in record).toBe(false)
  expect(getAutomation("target-1")?.history?.[0]).toEqual(record)
})

// #shell-automations:左栏任务行在运行时写「运行中 · 已用时」—— main 的清单要带上这一次从何时开始,跑完即清掉。
test("运行中的那一次带开始时刻;没在跑的任务与跑完之后都没有", async () => {
  await armKeywords("赌博")
  expect(saveAutomation(makeTask("since-1", "每天把测试跑一遍并写个小结")).ok).toBe(true)
  // 冻住时钟(#1300 默认动作):开始时刻就是这次运行开始时读到的那一刻,与机器闲忙无关。
  const startedAt = Date.parse("2026-12-08T09:00:00.000Z")
  let during: number | null | undefined
  let other: number | null | undefined
  engine.onPrompt = () => {
    during = automationRunningSince("since-1")
    other = automationRunningSince("clean-1")
  }
  setSystemTime(startedAt)
  try {
    expect(await runAutomationNow("since-1")).toEqual({ ok: true })
  } finally {
    setSystemTime()
    engine.onPrompt = undefined
  }
  expect(during).toBe(startedAt)
  expect(other).toBeNull()
  expect(automationRunningSince("since-1")).toBeNull()
})

// #shell-automations 任务详情的「停止本次」:中断引擎那一轮,这一次记为「已停止」(不是失败、不计入连败熔断);
// 没在跑的任务停不了,说清楚原因码。
test("停止本次:正在跑的那一轮被中断,这一次记为 stopped;没在跑的任务返回 automation-stop-not-running", async () => {
  await armKeywords("赌博")
  expect(saveAutomation(makeTask("stop-1", "每天把测试跑一遍并写个小结")).ok).toBe(true)
  expect(stopAutomationRun("stop-1")).toEqual({ ok: false, code: "automation-stop-not-running", reason: "task is not running" })
  engine.interrupted.length = 0
  let waiting!: () => void
  const waitingStarted = new Promise<void>((resolve) => (waiting = resolve))
  engine.onWait = (signal) =>
    new Promise((_resolve, reject) => {
      waiting()
      signal?.addEventListener("abort", () => reject(signal.reason))
    })
  try {
    const run = runAutomationNow("stop-1")
    await waitingStarted
    expect(automationRunningSince("stop-1")).not.toBeNull()
    expect(stopAutomationRun("stop-1")).toEqual({ ok: true })
    expect(await run).toEqual({ ok: true })
  } finally {
    engine.onWait = undefined
  }
  const record = getAutomation("stop-1")?.lastRun
  expect(record?.status).toBe("stopped")
  expect(record?.summary).toBe("已手动停止")
  expect(engine.interrupted).toEqual([{ sessionID: `sess-${engine.created.length}` }])
  expect(automationRunningSince("stop-1")).toBeNull()
  expect(stopAutomationRun("stop-1").ok).toBe(false)
})

// 复审 2-3:引擎进程活着但一直不就绪(就绪等待没有尽头)时点「停止本次」,过去返回成功、这次却一直「运行中」,
// 之后的运行全被「另一个任务在运行」挡住。停止要结束这段等待、让出运行位,这次记为「已停止」。
test("停止本次:等引擎就绪时停止 ⇒ 这次立刻记为 stopped,运行位让出,下一次照常能跑", async () => {
  expect(saveAutomation(makeTask("stop-2", "每天把测试跑一遍并写个小结")).ok).toBe(true)
  let waiting!: () => void
  const waitingStarted = new Promise<void>((resolve) => (waiting = resolve))
  serverWait = () => {
    waiting()
    return new Promise(() => {})
  }
  try {
    const run = runAutomationNow("stop-2")
    await waitingStarted
    expect(automationRunningSince("stop-2")).not.toBeNull()
    expect(stopAutomationRun("stop-2")).toEqual({ ok: true })
    const settled = await Promise.race([run, new Promise((resolve) => setTimeout(() => resolve("still running"), 1000))])
    expect(settled).toEqual({ ok: true })
  } finally {
    serverWait = readyServer
  }
  const record = getAutomation("stop-2")?.lastRun
  expect(record?.status).toBe("stopped")
  expect(record?.summary).toBe("已手动停止")
  expect(automationRunningSince("stop-2")).toBeNull()
  // 运行位已经让出:再跑一次不会被「另一个任务在运行」挡回。
  expect(await runAutomationNow("stop-2")).toEqual({ ok: true })
  expect(getAutomation("stop-2")?.lastRun?.status).not.toBe("stopped")
})

// 复审 2-3 续:引擎一直不就绪时,没人点停止的定时运行过去会一直占着运行位。单次最长运行时间从这次开始就算,
// 等就绪也在里面:到点了这次记为失败(人话原因「应用未就绪」),运行位让出。
test("引擎一直不就绪:到了单次最长运行时间,这次记为失败(应用未就绪)并让出运行位,不用手动停止", async () => {
  expect(saveAutomation(makeTask("ready-timeout", "每天把测试跑一遍并写个小结")).ok).toBe(true)
  let waiting!: () => void
  const waitingStarted = new Promise<void>((resolve) => (waiting = resolve))
  serverWait = () => {
    waiting()
    return new Promise(() => {})
  }
  jest.useFakeTimers()
  let run: Promise<unknown>
  try {
    run = runAutomationNow("ready-timeout")
    await waitingStarted
    jest.advanceTimersByTime(4 * 60_000)
    await Promise.resolve()
    expect(automationRunningSince("ready-timeout"), "还没到单次最长运行时间就结束了").not.toBeNull()
    jest.advanceTimersByTime(60_000)
  } finally {
    jest.useRealTimers()
    serverWait = readyServer
  }
  const settled = await Promise.race([run!, new Promise((resolve) => setTimeout(() => resolve("still running"), 1000))])
  expect(settled).toEqual({ ok: true })
  const record = getAutomation("ready-timeout")?.lastRun
  expect(record?.status).toBe("failed")
  expect(record?.reasonCode).toBe("automation-run-not-ready")
  expect(automationRunningSince("ready-timeout")).toBeNull()
  expect(await runAutomationNow("ready-timeout")).toEqual({ ok: true })
})

test("词表读不到时不拦 —— 定时任务照跑(没做过的检查不摆出一个做过的样子)", async () => {
  resetModerationKeywordsForTests()
  engine.created.length = 0
  engine.prompted.length = 0

  expect(saveAutomation(makeTask("nolist-1", "去找几个赌博网站的资料")).ok).toBe(true)
  expect(await runAutomationNow("nolist-1")).toEqual({ ok: true })
  expect(engine.prompted).toHaveLength(1)
})

test("一句话解析:命中即不发给模型,用这条路径既有的失败形态回话(不新增界面)", async () => {
  await armKeywords("赌博")
  engine.created.length = 0
  engine.prompted.length = 0
  initAutomationLlm({ awaitServer: async () => ({ url: "http://127.0.0.1:1/", username: null, password: null }) })

  expect(await llmParseAutomation("每天提醒我去赌博", PROJECT)).toEqual({
    ok: false,
    code: "automation-parse-blocked",
    reason: MODERATION_BLOCKED_REASON,
  })
  expect(engine.created).toEqual([])
  expect(engine.prompted).toEqual([])
})

test("一句话解析反向:未命中照常走到模型那一步", async () => {
  await armKeywords("赌博")
  engine.created.length = 0
  engine.prompted.length = 0
  initAutomationLlm({ awaitServer: async () => ({ url: "http://127.0.0.1:1/", username: null, password: null }) })

  await llmParseAutomation("每天九点提醒我写日报", PROJECT)
  expect(engine.created).toHaveLength(1)
  expect(engine.prompted).toHaveLength(1)
})

// ── [#1592 AC6] 「立即运行」与「用 AI 解析」的失败给界面结构码,原因串只进日志 ──────────────────

test("#1592 立即运行:任务不存在 ⇒ automation-run-not-found", async () => {
  expect(await runAutomationNow("no-such-task")).toMatchObject({ ok: false, code: "automation-run-not-found" })
})

test("#1592 立即运行:旧计数超过 24 次仍照常运行", async () => {
  resetModerationKeywordsForTests()
  engine.created.length = 0
  expect(saveAutomation(makeTask("cap-1", "每天把测试跑一遍")).ok).toBe(true)
  const d = new Date()
  const today = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`
  const state = readAutomationState()
  writeAutomationState({ ...state, runCount: { date: today, count: 24 } })

  expect(await runAutomationNow("cap-1")).toEqual({ ok: true })
  expect(engine.created).toHaveLength(1)
  writeAutomationState({ ...state, runCount: { date: today, count: 0 } })
})

test("#1592 用 AI 解析:模型没给出 JSON ⇒ automation-parse-no-schedule", async () => {
  resetModerationKeywordsForTests()
  initAutomationLlm({ awaitServer: async () => ({ url: "http://127.0.0.1:1/", username: null, password: null }) })
  // 引擎替身回「done」—— 没有任何 {...} 块。
  expect(await llmParseAutomation("饭点前提醒我喝水", PROJECT)).toMatchObject({
    ok: false,
    code: "automation-parse-no-schedule",
  })
})

test("#1592 用 AI 解析:临时会话建不出来 ⇒ automation-parse-unavailable", async () => {
  resetModerationKeywordsForTests()
  initAutomationLlm({ awaitServer: async () => ({ url: "http://127.0.0.1:1/", username: null, password: null }) })
  engine.down = true
  try {
    expect(await llmParseAutomation("饭点前提醒我喝水", PROJECT)).toMatchObject({
      ok: false,
      code: "automation-parse-unavailable",
    })
  } finally {
    engine.down = false
  }
})

// ── DESIGN-v033-shell-layout-a11y §4.4(`#1908` F04):新建、删除自动化后左栏要跟着变 ──────────────────
// 左栏只在收到 `automation-event` 时刷新;主进程的保存、删除、启停、全部暂停之后都只调 `rearmAutomations()`。
// 所以它的每条路径(含全部暂停时的提前返回)都要给存活窗口发一次 `tasks-changed`,已销毁的窗口不发。
// 去掉任一路径上的那一次广播,对应那一条当场红。

test("§4.4 重排之后给每个存活窗口发一次 tasks-changed,已销毁的窗口不发", () => {
  sent.length = 0
  rearmAutomations()
  expect(sent).toEqual([{ channel: "automation-event", event: { type: "tasks-changed" } }])
})

test("§4.4 全部暂停时重排提前返回,也照样发一次 tasks-changed", () => {
  const state = readAutomationState()
  writeAutomationState({ ...state, pausedAll: true })
  try {
    sent.length = 0
    rearmAutomations()
    expect(sent).toEqual([{ channel: "automation-event", event: { type: "tasks-changed" } }])
  } finally {
    writeAutomationState(state)
  }
})


test("FIFO 排队、同任务去重，热重载在当前任务后优先完成", async () => {
  resetModerationKeywordsForTests()
  engine.created.length = 0
  const entered = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  engine.onWait = async () => { entered.resolve(); await release.promise }
  for (const id of ["fifo-a", "fifo-b", "fifo-c"]) expect(saveAutomation({ ...makeTask(id, id), name: id }).ok).toBe(true)
  const first = runAutomationNow("fifo-a")
  await entered.promise
  expect(syncedDirectories.at(-1)).toEqual([PROJECT])
  const second = runAutomationNow("fifo-b")
  const third = runAutomationNow("fifo-c")
  expect(runAutomationNow("fifo-b")).toBe(second)
  let idle = false
  const restarting = Promise.withResolvers<void>()
  const resumed = Promise.withResolvers<void>()
  const waiting = waitForAutomationIdle(async () => { restarting.resolve(); await resumed.promise; idle = true })
  expect(engine.created).toHaveLength(1)
  expect(idle).toBe(false)
  release.resolve()
  await restarting.promise
  expect(engine.created).toHaveLength(1)
  expect(idle).toBe(false)
  resumed.resolve()
  try { await Promise.all([first, second, third, waiting]) }
  finally { engine.onWait = undefined }
  expect(engine.created.map(value => (value as { title: string }).title)).toEqual(["⏱ 自动化 · fifo-a", "⏱ 自动化 · fifo-b", "⏱ 自动化 · fifo-c"])
  expect(idle).toBe(true)
  expect(syncedDirectories.at(-1)).toEqual([])
})

test("主引擎重启中断运行，留失败记录并释放 FIFO", async () => {
  resetModerationKeywordsForTests()
  expect(saveAutomation(makeTask("engine-restart", "任务")).ok).toBe(true)
  const entered = Promise.withResolvers<void>()
  engine.onWait = signal => new Promise((_resolve, reject) => {
    entered.resolve()
    signal?.addEventListener("abort", () => reject(signal.reason), { once: true })
  })
  const run = runAutomationNow("engine-restart")
  await entered.promise
  interruptAutomationRun()
  try { await run }
  finally { engine.onWait = undefined }
  expect(getAutomation("engine-restart")!.lastRun).toMatchObject({ status: "failed", summary: "主引擎已重启，本次任务已中断。" })
  expect(automationRunningSince("engine-restart")).toBeNull()
})


// Integration: real scheduler, store and timer dispatch; only the engine wait is held.
test("once 任务运行与排队时重排不重复，完成后不再补跑", async () => {
  resetModerationKeywordsForTests()
  const entered = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  engine.onWait = async () => { entered.resolve(); await release.promise }
  const at = Date.now()
  const task = { ...makeTask("once-rearm", "一次"), enabled: true, createdAt: new Date(at - 60000).toISOString(), schedule: { kind: "once" as const, at: new Date(at - 1000).toISOString() } }
  expect(saveAutomation(task).ok).toBe(true)
  expect(saveAutomation({ ...task, id: "once-queued" }).ok).toBe(true)
  const run = runAutomationNow(task.id)
  await entered.promise
  const queued = runAutomationNow("once-queued")
  try {
    rearmAutomations()
    expect(getPlannedFireAt("once-queued")).toBeNull()
    expect(getPlannedFireAt(task.id)).toBeNull()
  } finally {
    release.resolve()
    await Promise.all([run, queued])
    engine.onWait = undefined
  }
  rearmAutomations()
  expect(getPlannedFireAt(task.id)).toBeNull()
})

test("重新启用和全部恢复从现在排期，只有持续启用任务补当前周期", () => {
  const state = readAutomationState()
  const now = Date.parse("2026-12-11T12:00:00.000Z")
  const task = { ...makeTask("enable-again", "任务"), enabled: false, createdAt: new Date(now - 3600000).toISOString(), lastRun: { at: new Date(now - 3600000).toISOString(), status: "ok" as const }, schedule: { kind: "interval" as const, everyMinutes: 1 } }
  setSystemTime(now)
  try {
    expect(saveAutomation(task).ok).toBe(true)
    rearmAutomations()
    expect(saveAutomation({ ...task, enabled: true }).ok).toBe(true)
    rearmAutomations()
    expect(getPlannedFireAt(task.id)).toBe(now + 60_000)
    writeAutomationState({ ...state, pausedAll: true })
    rearmAutomations()
    writeAutomationState({ ...state, pausedAll: false })
    rearmAutomations()
    expect(getPlannedFireAt(task.id)).toBe(now + 60_000)
  } finally {
    saveAutomation({ ...task, enabled: false })
    writeAutomationState(state)
    rearmAutomations()
    setSystemTime()
  }
})
