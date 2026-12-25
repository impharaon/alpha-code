import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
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
import { rendererRunRecord, rendererTask, type AutomationTask } from "../shared/automation-types"

const ROOT = fs.mkdtempSync(join(os.tmpdir(), "codepuppy-1353-"))
configureUserDataPath(ROOT)
const PROJECT = fs.mkdtempSync(join(os.tmpdir(), "codepuppy-1353-project-"))

/** 引擎侧被调用过什么。断言的核心是它**空着**。 */
type InboxItem = { id: string; delivery: "queue" | "steer" }
const engine: {
  created: unknown[]
  prompted: Array<{ sessionID: string; id?: string; delivery?: string; resume?: boolean; metadata?: Record<string, unknown> }>
  interrupted: unknown[]
  updates: Array<{ sessionID: string; inboxID: string; delivery: string }>
  cancels: Array<{ sessionID: string; inboxID: string }>
  down: boolean
  onPrompt?: () => void
  /** 给了就由它决定「等这一轮跑完」什么时候回来(停止本次的用例让它一直等到被中断)。 */
  onWait?: (signal: AbortSignal | undefined) => Promise<unknown>
  /** 引擎收件箱里还在等待的输入(按会话);steer 一到即视为送达(真实 runner 立即取走)。 */
  inbox: Map<string, InboxItem[]>
  delivered: Set<string>
  /** 一次性故障:POST 在受理后 / 受理前断开;PATCH、读取断开。 */
  faults: { prompt?: "after-admit" | "before-admit"; update?: "after-apply" | "before-apply"; read?: number; wait?: number; list?: number; jobs?: number }
  /** 原回合在引擎里的结局(缺省:被中断过即 interrupted,否则 succeeded)。 */
  outcome?: string
  /** 回合静止了,但原输入之后读不到空闲结算(人工插话把原回合并进后续执行时,原回合本身没有结算)。 */
  noIdle?: boolean
  /** 会话建好之后(测试在这一刻改磁盘权限等)。 */
  onCreate?: () => void
  /** 之后还有几次 PATCH 在生效之前断开(唤起回执丢失、重试也被吞的那一段)。 */
  updateDrops?: number
  /** 断在生效之前的那次 PATCH,迟到后才落到引擎(原项已不在就回冲突,不重建)。 */
  lateUpdate?: () => void
  /** 断开那一次之后,迟到的原输入什么时候被引擎收下(受理前断开的 POST 迟到)。 */
  lateAdmit?: () => void
} = { created: [], prompted: [], interrupted: [], updates: [], cancels: [], down: false, inbox: new Map(), delivered: new Set(), faults: {} }
const dropped = () => Object.assign(new Error("Transport: socket hang up"), { name: "ClientError" })
const pendingOf = (sessionID: string) => engine.inbox.get(sessionID) ?? []
const deliver = (sessionID: string, id: string) => {
  engine.inbox.set(sessionID, pendingOf(sessionID).filter((item) => item.id !== id))
  engine.delivered.add(`${sessionID}/${id}`)
}
/** 系统通知(标题 + 正文);每个用例自己清空。 */
const notices: Array<{ title: string; body: string }> = []
/** 主进程结构日志(§4.6 RUN 观测的判据读它)。 */
const logs: Array<{ message: string; fields: Record<string, unknown> }> = []
/** 落盘的 run 文件:`status.json` 的内容就是本票在自动化侧的用户可观察面。 */
const runFiles: Array<{ dir: string; runId: string; files: Record<string, string> }> = []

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
    constructor(private readonly options: { title: string; body: string }) {}
    on() {}
    show() {
      notices.push(this.options)
    }
  },
  powerMonitor: { on: () => {} },
}))
mock.module("./logging", () => ({ getLogger: () => ({ log: (message: string, fields?: Record<string, unknown>) => void logs.push({ message, fields: fields ?? {} }), warn: () => {}, error: () => {} }) }))
mock.module("./codepuppy-installs", () => ({ codepuppyGlobalRoot: () => ROOT }))
mock.module("./codepuppy-user-workspace", () => ({ saveVisibleOutputs: () => {} }))
mock.module("./codepuppy-workdir", () => ({
  writeRunFiles: (dir: string, runId: string, files: Record<string, string>) => {
    runFiles.push({ dir, runId, files })
    return { ok: true as const, dir: join(ROOT, "runs", runId) }
  },
  readRunFile: (dir: string, runId: string, name: string) => runFiles.findLast((entry) => entry.dir === dir && entry.runId === runId && entry.files[name])?.files[name],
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
        const id = `sess-${engine.created.length}`
        // 有的用例把 created 清零,会话 ID 会复用:新建的会话里没有上一个用例留下的消息与排队项。
        for (const key of engine.delivered) if (key.startsWith(`${id}/`)) engine.delivered.delete(key)
        engine.inbox.delete(id)
        engine.onCreate?.()
        return { id }
      },
      prompt: async (args: { sessionID: string; id?: string; delivery?: "queue" | "steer"; resume?: boolean }) => {
        engine.prompted.push(args)
        engine.onPrompt?.()
        const id = args.id ?? `msg-${engine.prompted.length}`
        const admit = () => {
          if (args.resume === false || args.delivery === "queue") engine.inbox.set(args.sessionID, [...pendingOf(args.sessionID), { id, delivery: args.delivery ?? "steer" }])
          else deliver(args.sessionID, id)
        }
        const fault = engine.faults.prompt
        engine.faults.prompt = undefined
        if (fault === "before-admit") {
          engine.lateAdmit = admit
          throw dropped()
        }
        admit()
        if (fault === "after-admit") throw dropped()
        return { id }
      },
      interrupt: async (args: unknown) => {
        engine.interrupted.push(args)
        return { interrupted: true }
      },
      remove: async () => undefined,
      inbox: {
        list: async (args: { sessionID: string }) => {
          if (engine.faults.read) { engine.faults.read--; throw dropped() }
          return pendingOf(args.sessionID)
        },
        update: async (args: { sessionID: string; inboxID: string; delivery: "steer" | "queue" }) => {
          engine.updates.push(args)
          const apply = () => {
            const item = pendingOf(args.sessionID).find((entry) => entry.id === args.inboxID)
            if (!item) throw Object.assign(new Error("Pending input cannot change"), { _tag: "ConflictError", name: "ConflictError" })
            item.delivery = args.delivery
            if (args.delivery === "steer") deliver(args.sessionID, args.inboxID)
          }
          if (engine.faults.update === "before-apply") {
            engine.faults.update = undefined
            engine.lateUpdate = () => { try { apply() } catch {} }
            throw dropped()
          }
          if (engine.updateDrops) { engine.updateDrops--; throw dropped() }
          apply()
          if (engine.faults.update === "after-apply") { engine.faults.update = undefined; throw dropped() }
        },
        cancel: async (args: { sessionID: string; inboxID: string }) => {
          engine.cancels.push(args)
          engine.inbox.set(args.sessionID, pendingOf(args.sessionID).filter((entry) => entry.id !== args.inboxID))
        },
      },
      message: {
        get: async (args: { sessionID: string; messageID: string }) => {
          if (engine.faults.read) { engine.faults.read--; throw dropped() }
          if (engine.delivered.has(`${args.sessionID}/${args.messageID}`)) return { id: args.messageID, type: "user" }
          throw Object.assign(new Error("message not found"), { _tag: "MessageNotFoundError", name: "MessageNotFoundError" })
        },
      },
    },
    experimental: {
      job: {
        list: async () => {
          if (engine.faults.jobs) { engine.faults.jobs--; throw dropped() }
          return []
        },
      },
      session: {
        wait: async (_args: unknown, options?: { signal?: AbortSignal }) => {
          if (engine.faults.wait) { engine.faults.wait--; throw dropped() }
          return engine.onWait?.(options?.signal)
        },
      },
    },
    message: {
      list: async (args: { sessionID: string }) => {
        if (engine.faults.list) { engine.faults.list--; throw dropped() }
        // 回合只在原输入送达之后才有:没送达的会话里没有用户输入,也没有空闲结算。
        const original = [...engine.delivered].find((key) => key.startsWith(`${args.sessionID}/`))?.slice(args.sessionID.length + 1)
        if (!original) return { data: [] }
        const interrupted = engine.interrupted.some((entry) => (entry as { sessionID: string }).sessionID === args.sessionID)
        if (engine.noIdle) return { data: [{ type: "assistant", content: [{ type: "text", text: "done" }] }, { id: original, type: "user" }] }
        return {
          data: [
            { type: "idle", outcome: engine.outcome ?? (interrupted ? "interrupted" : "succeeded") },
            { type: "assistant", content: [{ type: "text", text: "done" }] },
            { id: original, type: "user" },
          ],
        }
      },
    },
  }),
}))

const { initModerationKeywords, resetModerationKeywordsForTests, MODERATION_BLOCKED_REASON } = await import(
  "./moderation-keywords"
)
const { saveAutomation, getAutomation, readAutomationState, writeAutomationState, recordAutomationRun, automationsRoot } = await import("./codepuppy-automations")
mock.module("./cloud-ipc", () => ({ waitForSessionCloudRuns: async () => {} }))
const { startAutomationScheduler, runAutomationNow, rearmAutomations, automationRunningSince, automationActiveRun, stopAutomationRun, interruptAutomationRun, waitForAutomationIdle, getPlannedFireAt, recheckAutomationRun, setRecheckRetryForTests } = await import("./automation-scheduler")
// 后台补核退避在用例之间默认不触发(它会与别的用例抢同一个假引擎的一次性故障);需要它的用例自己换短序列。
setRecheckRetryForTests([3_600_000])
/** 「停止本次」按此刻在跑的那一次的 runId 停(界面拿到的是同一个)。 */
const stopActive = (id: string) => stopAutomationRun(id, automationActiveRun(id)?.runId ?? "none")
const { initAutomationLlm, llmParseAutomation } = await import("./automation-llm")
const { unattendedRuns } = await import("../../../ext/host/main/codepuppy-unattended")
const { buildUnattendedAck } = await import("../../../ext/host/main/codepuppy-sidecar-messages")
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
  expect(stopActive("stop-1")).toEqual({ ok: false, code: "automation-stop-not-running", reason: "run is not running" })
  engine.interrupted.length = 0
  let waiting!: () => void
  const waitingStarted = new Promise<void>((resolve) => (waiting = resolve))
  // 引擎侧:回合一直跑到被中断才空闲(中断之后再等就立即回来)。
  engine.onWait = (signal) =>
    engine.interrupted.length
      ? Promise.resolve()
      : new Promise((_resolve, reject) => {
          waiting()
          signal?.addEventListener("abort", () => reject(signal.reason))
        })
  try {
    const run = runAutomationNow("stop-1")
    await waitingStarted
    expect(automationRunningSince("stop-1")).not.toBeNull()
    expect(stopActive("stop-1")).toEqual({ ok: true })
    expect(await run).toEqual({ ok: true })
  } finally {
    engine.onWait = undefined
  }
  const record = getAutomation("stop-1")?.lastRun
  expect(record?.status).toBe("stopped")
  expect(record?.summary).toBe("已手动停止")
  expect(engine.interrupted).toEqual([{ sessionID: `sess-${engine.created.length}` }])
  expect(automationRunningSince("stop-1")).toBeNull()
  expect(stopActive("stop-1").ok).toBe(false)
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
    expect(stopActive("stop-2")).toEqual({ ok: true })
    const settled = await Promise.race([run, new Promise((resolve) => setTimeout(() => resolve("still running"), 30_000))])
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
  const settled = await Promise.race([run!, new Promise((resolve) => setTimeout(() => resolve("still running"), 30_000))])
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

// R1 审计 #3:换代本身不是结局的证据 —— 原回合可能在旧代已经跑完。先记待确认并释放 FIFO,补核按原回合事实结算。
test("主引擎重启中断运行:释放 FIFO、先记待确认(不写失败);引擎记下原回合被中断后,补核结算为失败", async () => {
  resetModerationKeywordsForTests()
  freshRun()
  expect(saveAutomation(makeTask("engine-restart", "任务")).ok).toBe(true)
  const entered = Promise.withResolvers<void>()
  engine.onWait = signal => new Promise((_resolve, reject) => {
    entered.resolve()
    signal?.addEventListener("abort", () => reject(signal.reason), { once: true })
  })
  const run = runAutomationNow("engine-restart")
  await entered.promise
  // 换代期间引擎读不到(后台补核也读不到),原回合在引擎里记成被中断。
  engine.faults.read = 1_000
  engine.outcome = "interrupted"
  interruptAutomationRun()
  try { await run }
  finally { engine.onWait = undefined }
  const pending = getAutomation("engine-restart")!.lastRun!
  expect(pending).toMatchObject({ status: "unconfirmed", association: { endRequest: "engine-exit" } })
  expect(automationRunningSince("engine-restart")).toBeNull()
  engine.faults.read = 0
  const settled = await recheckAutomationRun("engine-restart", pending.runId!)
  expect(settled).toMatchObject({ ok: true, record: { status: "failed", summary: "主引擎已重启，本次任务已中断。" } })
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


// ── DESIGN-desktop-execution-feedback §4.1(AC-01 / AC-02):原运行的受理、停止、补核与结局通知 ──────────────
// 生产 runAutomationNow → executeTask;假的只有引擎客户端(按真实收件箱语义:queue 暂存不执行、steer 即送达、
// 已送达 / 已撤回的项 PATCH 回冲突、DELETE 总回 204)。判据看引擎那一侧收到了什么请求与运行记录本身。

function freshRun() {
  resetModerationKeywordsForTests()
  engine.prompted.length = 0
  engine.updates.length = 0
  engine.cancels.length = 0
  engine.interrupted.length = 0
  engine.faults = {}
  engine.lateAdmit = undefined
  engine.lateUpdate = undefined
  engine.updateDrops = undefined
  engine.outcome = undefined
  engine.noIdle = undefined
  engine.onCreate = undefined
  engine.onWait = undefined
  engine.onPrompt = undefined
  notices.length = 0
}

function notifiedTask(id: string): AutomationTask {
  return { ...makeTask(id, "每天把测试跑一遍并写个小结"), notify: { system: true } }
}

const runsOf = (taskId: string, runId: string | undefined) => (getAutomation(taskId)?.history ?? []).filter((entry) => entry.runId === runId)

test("§4.1 原输入只发一次:queue + resume:false + runId 元数据,证实暂存后同一项切 steer;记录、run 目录与元数据同一个 runId,结局通知一次", async () => {
  freshRun()
  runFiles.length = 0
  expect(saveAutomation(notifiedTask("staged-1")).ok).toBe(true)
  expect(await runAutomationNow("staged-1")).toEqual({ ok: true })
  const record = getAutomation("staged-1")!.lastRun!
  expect(record.status).toBe("ok")
  expect(engine.prompted).toHaveLength(1)
  const posted = engine.prompted[0]!
  expect(posted).toMatchObject({ delivery: "queue", resume: false, metadata: { codepuppyAutomationRunId: record.runId } })
  expect(engine.updates).toEqual([{ sessionID: posted.sessionID, inboxID: posted.id!, delivery: "steer" }])
  expect(record.association).toMatchObject({ sessionId: posted.sessionID, promptId: posted.id, activation: "requested" })
  expect(runFiles.at(-1)!.runId).toBe(record.runId!)
  expect(runsOf("staged-1", record.runId)).toHaveLength(1)
  expect(notices).toHaveLength(1)
})

test("AC-01 提交回执丢失(引擎已受理):精确读到暂存的同一项后唤起它,不重发 POST,结局 ok", async () => {
  freshRun()
  engine.faults.prompt = "after-admit"
  expect(saveAutomation(notifiedTask("lost-admitted")).ok).toBe(true)
  expect(await runAutomationNow("lost-admitted")).toEqual({ ok: true })
  expect(engine.prompted).toHaveLength(1)
  expect(engine.updates).toHaveLength(1)
  expect(getAutomation("lost-admitted")!.lastRun!.status).toBe("ok")
  expect(notices).toHaveLength(1)
})

test("AC-01 / AC-02 提交回执丢失(没受理):记待确认、不发失败通知、运行位让出;迟到受理的原输入只被撤回不被唤起,同一条记录结算后通知一次、再读回不重复", async () => {
  freshRun()
  engine.faults.prompt = "before-admit"
  expect(saveAutomation(notifiedTask("lost-1")).ok).toBe(true)
  expect(await runAutomationNow("lost-1")).toEqual({ ok: true })
  const pending = getAutomation("lost-1")!.lastRun!
  expect(pending).toMatchObject({ status: "unconfirmed", stage: "stage", association: { activation: "not-requested" } })
  expect(engine.updates).toEqual([])
  expect(notices).toEqual([])
  expect(automationRunningSince("lost-1")).toBeNull()
  // 运行位已让出:后续任务照常开始。
  expect(saveAutomation(makeTask("lost-next", "下一条")).ok).toBe(true)
  expect(await runAutomationNow("lost-next")).toEqual({ ok: true })
  expect(getAutomation("lost-next")!.lastRun!.status).toBe("ok")
  // 同一代引擎里还读不到 ⇒ 仍待确认(不把「读不到」当成没受理)。
  expect(await recheckAutomationRun("lost-1", pending.runId!)).toMatchObject({ ok: true, record: { status: "unconfirmed" } })
  // 迟到的 POST 被引擎收下(暂存,不执行)。
  const sessionID = pending.association!.sessionId!
  engine.lateAdmit!()
  expect(pendingOf(sessionID)).toHaveLength(1)
  const settled = await recheckAutomationRun("lost-1", pending.runId!)
  expect(settled).toMatchObject({ ok: true, record: { runId: pending.runId, status: "failed" } })
  expect(engine.cancels).toContainEqual({ sessionID, inboxID: pending.association!.promptId! })
  expect(engine.updates.filter((entry) => entry.sessionID === sessionID)).toEqual([])
  expect(engine.prompted.filter((entry) => entry.sessionID === sessionID)).toHaveLength(1)
  expect(pendingOf(sessionID)).toEqual([])
  expect(runsOf("lost-1", pending.runId)).toHaveLength(1)
  expect(notices).toHaveLength(1)
  await recheckAutomationRun("lost-1", pending.runId!)
  expect(notices).toHaveLength(1)
})

test("AC-02 唤起之前停止:不发 PATCH,原输入撤回,记 stopped 且无通知;回执丢失的迟到受理仍受这次停止控制(补核时撤回)", async () => {
  freshRun()
  expect(saveAutomation(notifiedTask("stop-before")).ok).toBe(true)
  engine.onPrompt = () => void stopActive("stop-before")
  expect(await runAutomationNow("stop-before")).toEqual({ ok: true })
  const record = getAutomation("stop-before")!.lastRun!
  expect(record).toMatchObject({ status: "stopped", association: { activation: "not-requested", endRequest: "user-stop" } })
  expect(record.stage).toBeUndefined()
  expect(engine.updates).toEqual([])
  expect(engine.cancels).toEqual([{ sessionID: record.association!.sessionId!, inboxID: record.association!.promptId! }])
  expect(notices).toEqual([])

  freshRun()
  expect(saveAutomation(notifiedTask("stop-late")).ok).toBe(true)
  engine.faults.prompt = "before-admit"
  engine.onPrompt = () => void stopActive("stop-late")
  expect(await runAutomationNow("stop-late")).toEqual({ ok: true })
  const late = getAutomation("stop-late")!.lastRun!
  expect(late).toMatchObject({ status: "stopped", stage: "stage" })
  engine.lateAdmit!()
  const sessionID = late.association!.sessionId!
  expect(await recheckAutomationRun("stop-late", late.runId!)).toMatchObject({ ok: true, record: { status: "stopped" } })
  expect(getAutomation("stop-late")!.lastRun!.stage).toBeUndefined()
  expect(pendingOf(sessionID)).toEqual([])
  expect(engine.updates).toEqual([])
  expect(notices).toEqual([])
})

test("AC-02 唤起之后停止:先撤回同一项、精确读到已送达再中断并等静止;下一任务在原执行结算之后才开始", async () => {
  freshRun()
  expect(saveAutomation(notifiedTask("stop-after")).ok).toBe(true)
  expect(saveAutomation(makeTask("stop-after-next", "下一条")).ok).toBe(true)
  const entered = Promise.withResolvers<void>()
  engine.onWait = (signal) =>
    engine.interrupted.length
      ? Promise.resolve()
      : new Promise((_resolve, reject) => {
          entered.resolve()
          signal?.addEventListener("abort", () => reject(signal.reason), { once: true })
        })
  const run = runAutomationNow("stop-after")
  await entered.promise
  const next = runAutomationNow("stop-after-next")
  const before = engine.created.length
  expect(stopActive("stop-after")).toEqual({ ok: true })
  expect(engine.created.length).toBe(before)
  await Promise.all([run, next])
  const record = getAutomation("stop-after")!.lastRun!
  const sessionID = record.association!.sessionId!
  expect(record).toMatchObject({ status: "stopped", association: { activation: "requested", endRequest: "user-stop" } })
  expect(engine.cancels).toEqual([{ sessionID, inboxID: record.association!.promptId! }])
  expect(engine.interrupted).toEqual([{ sessionID }])
  expect(getAutomation("stop-after-next")!.lastRun!.status).toBe("ok")
  expect(notices).toEqual([])
})

test("AC-02 停止收尾时引擎读不到:运行位继续占着;停止意图先落盘,换代时缺证记待确认、不发失败通知;原回合其实已在旧代完成 ⇒ 补核记成功、可查看真实结局,手动停止仍不通知", async () => {
  freshRun()
  expect(saveAutomation(notifiedTask("stop-dark")).ok).toBe(true)
  const entered = Promise.withResolvers<void>()
  engine.onWait = (signal) => new Promise((_resolve, reject) => {
    entered.resolve()
    signal?.addEventListener("abort", () => reject(signal.reason), { once: true })
  })
  const run = runAutomationNow("stop-dark")
  await entered.promise
  engine.faults.read = 1_000
  expect(stopActive("stop-dark")).toEqual({ ok: true })
  expect(getAutomation("stop-dark")!.lastRun).toMatchObject({ status: "unconfirmed", association: { endRequest: "user-stop" } })
  await Bun.sleep(1_500)
  expect(automationRunningSince("stop-dark"), "读不到原输入时不能放运行位").not.toBeNull()
  expect(automationActiveRun("stop-dark")?.progress.status).toBe("stopping")
  interruptAutomationRun()
  await run
  const pending = getAutomation("stop-dark")!.lastRun!
  expect(pending).toMatchObject({ status: "unconfirmed", stage: "stop", association: { endRequest: "user-stop" } })
  expect(automationRunningSince("stop-dark")).toBeNull()
  expect(notices).toEqual([])
  // 新一代引擎读得到了:原回合在旧代已经跑完(没被中断)⇒ 保留完成结果与停止意图;这次是用户手动停的,不发系统通知(AC-02)。
  engine.faults.read = 0
  expect(await recheckAutomationRun("stop-dark", pending.runId!)).toMatchObject({ ok: true, record: { status: "ok", runId: pending.runId, association: { endRequest: "user-stop" } } })
  expect(getAutomation("stop-dark")!.lastRun).toMatchObject({ status: "ok", runId: pending.runId })
  expect(notices).toEqual([])
  await recheckAutomationRun("stop-dark", pending.runId!)
  expect(notices).toEqual([])
})

test("AC-02 停止后已中断但结局读断、随后换代:记待确认;补核读到原回合被中断 ⇒ 记已停止,手动停止不通知", async () => {
  freshRun()
  expect(saveAutomation(notifiedTask("stop-read-drop")).ok).toBe(true)
  const entered = Promise.withResolvers<void>()
  engine.onWait = (signal) =>
    engine.interrupted.length
      ? Promise.resolve()
      : new Promise((_resolve, reject) => {
          entered.resolve()
          signal?.addEventListener("abort", () => reject(signal.reason), { once: true })
        })
  const run = runAutomationNow("stop-read-drop")
  await entered.promise
  engine.faults.list = 1_000
  expect(stopActive("stop-read-drop")).toEqual({ ok: true })
  await until(() => engine.interrupted.length > 0, "interrupt sent")
  await Bun.sleep(300)
  interruptAutomationRun()
  await run
  const pending = getAutomation("stop-read-drop")!.lastRun!
  expect(pending).toMatchObject({ status: "unconfirmed", association: { endRequest: "user-stop" } })
  engine.faults.list = 0
  expect(await recheckAutomationRun("stop-read-drop", pending.runId!)).toMatchObject({ ok: true, record: { status: "stopped", summary: "已手动停止" } })
  expect(notices).toEqual([])
})

test("AC-02 到达原有时限(唤起之后):同样撤回、中断后记 timeout,结局通知一次", async () => {
  freshRun()
  expect(saveAutomation(notifiedTask("deadline-after")).ok).toBe(true)
  const entered = Promise.withResolvers<void>()
  engine.onWait = (signal) =>
    engine.interrupted.length
      ? Promise.resolve()
      : new Promise((_resolve, reject) => {
          entered.resolve()
          signal?.addEventListener("abort", () => reject(signal.reason), { once: true })
        })
  jest.useFakeTimers()
  let run: Promise<unknown>
  try {
    run = runAutomationNow("deadline-after")
    await entered.promise
    jest.advanceTimersByTime(5 * 60_000)
  } finally {
    jest.useRealTimers()
  }
  await run!
  const record = getAutomation("deadline-after")!.lastRun!
  expect(record).toMatchObject({ status: "timeout", association: { endRequest: "deadline" } })
  expect(engine.interrupted).toHaveLength(1)
  expect(notices).toEqual([{ title: "⏱ 每日巡检", body: "超过 5 分钟,已中断" }])
})

test("AC-01 执行等待断开:运行位不放,恢复后按原输入结算 ok,不重发", async () => {
  freshRun()
  engine.faults.wait = 1
  expect(saveAutomation(notifiedTask("wait-drop")).ok).toBe(true)
  expect(await runAutomationNow("wait-drop")).toEqual({ ok: true })
  expect(getAutomation("wait-drop")!.lastRun!.status).toBe("ok")
  expect(engine.prompted).toHaveLength(1)
  expect(engine.updates).toHaveLength(1)
  expect(notices).toHaveLength(1)
})

test("AC-01 结果暂读不到:记待确认、无失败通知;「重新查看」按原 runId 补核后同一条更新为 ok,只通知一次;待确认盖不回已知结局", async () => {
  freshRun()
  engine.faults.list = 3
  expect(saveAutomation(notifiedTask("read-drop")).ok).toBe(true)
  expect(await runAutomationNow("read-drop")).toEqual({ ok: true })
  const pending = getAutomation("read-drop")!.lastRun!
  expect(pending).toMatchObject({ status: "unconfirmed", stage: "result" })
  expect(notices).toEqual([])
  const settled = await recheckAutomationRun("read-drop", pending.runId!)
  expect(settled).toMatchObject({ ok: true, record: { runId: pending.runId, status: "ok", summary: "done" } })
  expect(engine.prompted).toHaveLength(1)
  expect(runsOf("read-drop", pending.runId)).toHaveLength(1)
  expect(notices).toHaveLength(1)
  await recheckAutomationRun("read-drop", pending.runId!)
  expect(notices).toHaveLength(1)
  recordAutomationRun("read-drop", { ...pending })
  expect(runsOf("read-drop", pending.runId)[0]!.status).toBe("ok")
})

test("§4.6 RUN 观测:同一 runId 关联每次 SDK 调用的路由、起止、应答与归类原因,和阶段、结局对齐;不带提示正文或目录路径", async () => {
  freshRun()
  logs.length = 0
  sent.length = 0
  engine.faults.prompt = "after-admit"
  expect(saveAutomation(notifiedTask("observed-1")).ok).toBe(true)
  expect(await runAutomationNow("observed-1")).toEqual({ ok: true })
  const runId = getAutomation("observed-1")!.lastRun!.runId!
  // 运行中的阶段随 run-progress 推给窗口(同一 runId),窗口据它重读清单。
  const progress = sent.flatMap(({ event }) => {
    const frame = event as { type?: string; runId?: string; progress?: { stage: string } }
    return frame.type === "run-progress" && frame.runId === runId ? [frame.progress!.stage] : []
  })
  expect(progress).toEqual(["stage", "activate", "wait", "background", "wait", "result"])
  const steps = logs.filter((entry) => entry.message === "automation: run step" && entry.fields.runId === runId).map((entry) => entry.fields)
  // 切档之后再精确读一次原项:读到已送达才等回合(回执不作数)。
  expect(steps.map((step) => step.route)).toEqual([
    "session.create",
    "session.prompt",
    "session.inbox.probe",
    "session.inbox.update",
    "session.inbox.probe",
    "session.wait",
    "cloud.runs",
    "session.job.list",
    "session.wait",
    "session.messages",
  ])
  // 回执中断:POST 路由失败、请求边界上没拿到响应头;随后精确读到暂存的同一项,再切档。
  expect(steps[1]).toMatchObject({ route: "session.prompt", outcome: "error", headers: "none" })
  expect(typeof steps[1]!.cause).toBe("string")
  expect(steps[2]).toMatchObject({ outcome: "pending:queue" })
  expect(steps[3]).toMatchObject({ outcome: "activated" })
  expect(steps[4]).toMatchObject({ outcome: "delivered" })
  // 等回合逐请求记:首轮等待、后台作业(云任务与作业列表)、第二轮等待。
  expect(steps.slice(5, 9).map((step) => [step.stage, step.pass, step.headers])).toEqual([["wait", 1, "arrived"], ["background", 1, "arrived"], ["background", 1, "arrived"], ["wait", 2, "arrived"]])
  expect(steps[9]).toMatchObject({ outcome: "settled:succeeded" })
  for (const step of steps) expect(typeof step.startedAt === "number" && typeof step.ms === "number").toBe(true)
  const stages = logs.filter((entry) => entry.message === "automation: run stage" && entry.fields.runId === runId).map((entry) => entry.fields.stage)
  expect(stages).toEqual(["stage", "activate", "wait", "background", "wait", "result"])
  expect(logs.find((entry) => entry.message === "automation: run settled" && entry.fields.runId === runId)?.fields).toMatchObject({ status: "ok", transitioned: true })
  const written = JSON.stringify(logs)
  expect(written.includes("每天把测试跑一遍")).toBe(false)
  expect(written.includes(PROJECT)).toBe(false)
  expect(written.includes("每日巡检")).toBe(false)
})

test("R1 #9 首轮等待已返回、断在作业列表或第二轮等待:日志按实际请求各记路由、阶段与第几轮;R1 #7 运行记录保存最近一次故障的阶段与时间,结算后仍在", async () => {
  freshRun()
  logs.length = 0
  engine.faults.jobs = 1
  let waits = 0
  let pendingDuringRun: unknown
  engine.onWait = async () => {
    waits++
    if (waits === 2) pendingDuringRun = getAutomation("observed-9")!.lastRun
    if (waits === 3) throw dropped()
  }
  expect(saveAutomation(notifiedTask("observed-9")).ok).toBe(true)
  expect(await runAutomationNow("observed-9")).toEqual({ ok: true })
  const runId = getAutomation("observed-9")!.lastRun!.runId!
  const waitRoutes = new Set(["session.wait", "cloud.runs", "session.job.list"])
  const steps = logs.filter((entry) => entry.message === "automation: run step" && entry.fields.runId === runId && waitRoutes.has(String(entry.fields.route))).map((entry) => entry.fields)
  expect(steps.map((step) => [step.route, step.stage, step.pass, step.outcome])).toEqual([
    ["session.wait", "wait", 1, "ok"],
    ["cloud.runs", "background", 1, "ok"],
    ["session.job.list", "background", 1, "error"],
    ["session.wait", "wait", 1, "ok"],
    ["cloud.runs", "background", 1, "ok"],
    ["session.job.list", "background", 1, "ok"],
    ["session.wait", "wait", 2, "error"],
    ["session.wait", "wait", 1, "ok"],
    ["cloud.runs", "background", 1, "ok"],
    ["session.job.list", "background", 1, "ok"],
    ["session.wait", "wait", 2, "ok"],
  ])
  // 运行中:作业列表断开那一刻的阶段与时间已经落盘(此时引擎恢复前重开也读得到)。
  expect(pendingDuringRun).toMatchObject({ runId, status: "unconfirmed", observed: { stage: "background" } })
  const settled = getAutomation("observed-9")!.lastRun!
  expect(settled).toMatchObject({ runId, status: "ok", observed: { stage: "wait" } })
  expect(Number.isNaN(Date.parse(settled.observed!.at))).toBe(false)
  expect(notices).toHaveLength(1)
})

test("R1 #9 响应头事实取自请求边界:读正文时断开记 headers arrived,连接被拒记 none(两者都是 Transport)", async () => {
  const { OpenCode } = await import("@opencode/client")
  const { observedFetch, runStep } = await import("./automation-run-observe")
  const http = await import("node:http")
  const server = http.createServer((_request, response) => {
    response.writeHead(200, { "content-type": "application/json" })
    response.write('[{"id":')
    setTimeout(() => response.socket?.destroy(), 20)
  })
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()))
  const baseUrl = `http://127.0.0.1:${(server.address() as { port: number }).port}`
  logs.length = 0
  try {
    const client = OpenCode.make({ baseUrl, fetch: observedFetch })
    await expect(runStep("r1-9-headers", "session.job.list", () => client.experimental.job.list({ sessionID: "ses_probe" }))).rejects.toMatchObject({ name: "ClientError", reason: "Transport" })
  } finally {
    await new Promise((resolve) => server.close(() => resolve(undefined)))
  }
  const refused = OpenCode.make({ baseUrl, fetch: observedFetch })
  await expect(runStep("r1-9-headers", "session.wait", () => refused.experimental.session.wait({ sessionID: "ses_probe" }))).rejects.toMatchObject({ name: "ClientError", reason: "Transport" })
  const steps = logs.filter((entry) => entry.message === "automation: run step" && entry.fields.runId === "r1-9-headers").map((entry) => entry.fields)
  expect(steps).toMatchObject([
    { route: "session.job.list", outcome: "error", headers: "arrived", cause: "ClientError.Transport" },
    { route: "session.wait", outcome: "error", headers: "none", cause: "ClientError.Transport" },
  ])
})

test("R1 #7 一次性任务读结局与首轮后台补核都失败、同代引擎恢复:后台退避补核按原 ID 自己结清,只通知一次,原记录保留故障阶段与时间", async () => {
  freshRun()
  logs.length = 0
  setRecheckRetryForTests([50])
  try {
    // 运行内读结局 3 次 + 首轮后台补核 1 次都断开;之后通道恢复。
    engine.faults.list = 4
    const task = { ...notifiedTask("recover-1"), schedule: { kind: "once" as const, at: new Date(Date.now() + 3_600_000).toISOString() } }
    expect(saveAutomation(task).ok).toBe(true)
    expect(await runAutomationNow("recover-1")).toEqual({ ok: true })
    const runId = getAutomation("recover-1")!.lastRun!.runId!
    await until(() => getAutomation("recover-1")!.lastRun!.status === "ok", "background recheck settles after recovery", 10_000)
    const record = getAutomation("recover-1")!.lastRun!
    expect(record).toMatchObject({ runId, status: "ok", observed: { stage: "result" } })
    expect(record.stage).toBeUndefined()
    expect(notices).toHaveLength(1)
    // 结清来自两轮后台补核(第一轮还读不到),不是手动「重新查看」。
    expect(logs.filter((entry) => entry.message === "automation: run step" && entry.fields.runId === runId && entry.fields.route === "session.messages").length).toBe(5)
  } finally {
    setRecheckRetryForTests([3_600_000])
  }
})

test("原输入已送达、回合静止却读不到原回合结算:连读几轮后记待确认并让出运行位,下一项照常开始;之后读到结算由后台补核结清", async () => {
  freshRun()
  logs.length = 0
  engine.noIdle = true
  expect(saveAutomation(notifiedTask("unsettled-a")).ok).toBe(true)
  expect(saveAutomation(notifiedTask("unsettled-b")).ok).toBe(true)
  const first = runAutomationNow("unsettled-a")
  const second = runAutomationNow("unsettled-b")
  expect(await first).toEqual({ ok: true })
  const pending = getAutomation("unsettled-a")!.lastRun!
  expect(pending).toMatchObject({ status: "unconfirmed", stage: "result" })
  // 让出运行位靠的是有限的几轮读取(3 轮结局读取),不是单次时限(这里是 5 分钟):时限收尾会先中断原会话。
  const routes = logs.filter((entry) => entry.message === "automation: run step" && entry.fields.runId === pending.runId).map((entry) => entry.fields.route)
  expect(routes.filter((route) => route === "session.messages")).toHaveLength(3)
  expect(routes).not.toContain("session.interrupt")
  expect(notices).toEqual([])
  engine.noIdle = undefined
  expect(await second).toEqual({ ok: true })
  expect(getAutomation("unsettled-b")!.lastRun!.status).toBe("ok")
  // 下一项收尾时的后台补核按原 ID 读到了结算:原运行结清,只通知一次(另一次是下一项自己的)。
  await until(() => getAutomation("unsettled-a")!.lastRun!.status === "ok", "background recheck settles the released run", 10_000)
  expect(runsOf("unsettled-a", pending.runId)).toHaveLength(1)
  expect(notices).toHaveLength(2)
})

/** 等到条件成立(有上限,超时即失败)。 */
async function until(check: () => boolean, label: string, ms = 30_000) {
  for (const deadline = Date.now() + ms; Date.now() < deadline; ) {
    if (check()) return
    await new Promise((resolve) => setTimeout(resolve, 10))
  }
  throw new Error(`timed out waiting for ${label}`)
}

test("AC-02 唤起回执丢在切档生效之前:原项仍排在 queue,重试被吞、wait 立刻回空闲都不让出;迟到的 PATCH 生效、原回合结算之后下一项才开始", async () => {
  freshRun()
  engine.faults.update = "before-apply"
  engine.updateDrops = 1_000
  expect(saveAutomation(notifiedTask("patch-late-a")).ok).toBe(true)
  expect(saveAutomation(notifiedTask("patch-late-b")).ok).toBe(true)
  const createdBefore = engine.created.length
  const first = runAutomationNow("patch-late-a")
  await until(() => engine.updates.length >= 3, "the original PATCH and two swallowed retries")
  let firstStatusWhenSecondPosted: string | undefined
  engine.onPrompt = () => { firstStatusWhenSecondPosted ??= engine.prompted.length === 2 ? getAutomation("patch-late-a")!.lastRun!.status : undefined }
  const second = runAutomationNow("patch-late-b")
  // 引擎上 wait 一直立刻回空闲(原项没开始),而运行位仍归原运行:下一项没有建会话、没有发 POST。
  await new Promise((resolve) => setTimeout(resolve, 800))
  expect(engine.prompted).toHaveLength(1)
  expect(engine.created.length - createdBefore).toBe(1)
  expect(automationActiveRun("patch-late-a")).not.toBeNull()
  expect(engine.delivered.size === 0 || ![...engine.delivered].some((key) => key.endsWith(`/${engine.prompted[0]!.id}`))).toBe(true)
  // 迟到的那次 PATCH 落到引擎:原项送达,原回合结算后才轮到下一项。
  engine.updateDrops = 0
  engine.lateUpdate!()
  expect(await first).toEqual({ ok: true })
  expect(await second).toEqual({ ok: true })
  expect(getAutomation("patch-late-a")!.lastRun!.status).toBe("ok")
  expect(firstStatusWhenSecondPosted).toBe("ok")
  expect(engine.prompted).toHaveLength(2)
})

test("AC-02 切档一直没生效时停止:同一项撤回、读到已不在才让出;之后迟到的 PATCH 回冲突、原输入永不开始,下一项照常运行", async () => {
  freshRun()
  engine.faults.update = "before-apply"
  engine.updateDrops = 1_000
  expect(saveAutomation(notifiedTask("patch-never-a")).ok).toBe(true)
  expect(saveAutomation(notifiedTask("patch-never-b")).ok).toBe(true)
  const first = runAutomationNow("patch-never-a")
  await until(() => engine.updates.length >= 2, "swallowed activation")
  const second = runAutomationNow("patch-never-b")
  const original = engine.prompted[0]!
  expect(stopActive("patch-never-a")).toEqual({ ok: true })
  expect(await first).toEqual({ ok: true })
  expect(getAutomation("patch-never-a")!.lastRun).toMatchObject({ status: "stopped" })
  expect(engine.cancels).toContainEqual({ sessionID: original.sessionID, inboxID: original.id! })
  engine.updateDrops = 0
  engine.lateUpdate!()
  expect([...engine.delivered].some((key) => key === `${original.sessionID}/${original.id}`)).toBe(false)
  expect(await second).toEqual({ ok: true })
  expect(getAutomation("patch-never-b")!.lastRun!.status).toBe("ok")
  // 手动停止不通知;下一项的完成通知一次。
  expect(notices).toHaveLength(1)
})

test("AC-02 回执丢失后原输入迟到受理:撤清之前原会话、原输入 ID 不进清单 / 运行事件 / 补核回执(打不开原行);撤清之后才可打开", async () => {
  freshRun()
  sent.length = 0
  engine.faults.prompt = "before-admit"
  expect(saveAutomation(notifiedTask("late-open")).ok).toBe(true)
  expect(await runAutomationNow("late-open")).toEqual({ ok: true })
  const stored = getAutomation("late-open")!.lastRun!
  expect(stored).toMatchObject({ status: "unconfirmed", stage: "stage" })
  const { sessionId, promptId } = stored.association!
  // 迟到的 POST 落到引擎:原输入此刻还排着,打开原会话再发一句就会唤起它。
  engine.lateAdmit!()
  const visible = () => JSON.stringify([rendererTask(getAutomation("late-open")!), sent.map(({ event }) => event)])
  expect(visible().includes(sessionId!)).toBe(false)
  expect(visible().includes(promptId!)).toBe(false)
  expect(rendererRunRecord(stored).target).toBeUndefined()
  const checked = await recheckAutomationRun("late-open", stored.runId!)
  expect(checked.ok).toBe(true)
  if (!checked.ok) return
  expect(engine.cancels).toContainEqual({ sessionID: sessionId!, inboxID: promptId! })
  expect(checked.record.stage).toBeUndefined()
  // 撤清之后可以安全交互:清单与补核回执交出原会话。
  expect(rendererRunRecord(checked.record).target).toMatchObject({ kind: "local-session", sessionID: sessionId })
  expect(rendererTask(getAutomation("late-open")!).lastRun!.target).toMatchObject({ sessionID: sessionId })
  expect(engine.updates.filter((update) => update.inboxID === promptId)).toHaveLength(0)
})

test("R1 #5 结果读断后任务改了项目与指令:补核仍写回原项目的原 run 目录,status.json 记取槽时的指令", async () => {
  freshRun()
  runFiles.length = 0
  // 运行里读三次 + 运行结束后的那次后台补核都读不到。
  engine.faults.list = 4
  expect(saveAutomation(notifiedTask("snap-1")).ok).toBe(true)
  expect(await runAutomationNow("snap-1")).toEqual({ ok: true })
  const pending = getAutomation("snap-1")!.lastRun!
  expect(pending).toMatchObject({ status: "unconfirmed", stage: "result" })
  await until(() => engine.faults.list === 0, "background recheck read")
  await Bun.sleep(50)
  const otherProject = fs.mkdtempSync(join(os.tmpdir(), "codepuppy-r1-moved-"))
  expect(saveAutomation({ ...getAutomation("snap-1")!, target: { projectDir: otherProject }, prompt: "改过的指令" }).ok).toBe(true)
  expect(await recheckAutomationRun("snap-1", pending.runId!)).toMatchObject({ ok: true, record: { status: "ok" } })
  const writes = runFiles.filter((entry) => entry.runId === pending.runId)
  expect(writes.length).toBeGreaterThan(1)
  expect(writes.every((entry) => entry.dir === PROJECT)).toBe(true)
  const final = JSON.parse(writes.at(-1)!.files["status.json"]!) as { status: string; prompt: string }
  expect(final).toMatchObject({ status: "ok", prompt: "每天把测试跑一遍并写个小结" })
  expect(runFiles.some((entry) => entry.dir === otherProject)).toBe(false)
})

/** 主进程对这次运行的结算写入尝试(日志里的那一行)。 */
const settleAttempts = (runId: string | undefined) => logs.filter((entry) => entry.message === "automation: run settled" && entry.fields.runId === runId && entry.fields.written === false).length

test("R1 #6 暂存前关联写不进磁盘:不发 POST、删掉空会话、不通知;磁盘恢复后补核按没开始结算,只通知一次", async () => {
  freshRun()
  logs.length = 0
  expect(saveAutomation(notifiedTask("disk-assoc")).ok).toBe(true)
  const store = automationsRoot()
  let runId: string | undefined
  engine.onCreate = () => {
    runId = getAutomation("disk-assoc")!.lastRun!.runId
    fs.chmodSync(store, 0o555)
  }
  try {
    expect(await runAutomationNow("disk-assoc")).toEqual({ ok: true })
    // 运行收尾与随后的后台补核都试过写终态、都没写进去。
    await until(() => settleAttempts(runId) >= 2, "settle attempts while the store is read-only", 10_000)
  } finally {
    fs.chmodSync(store, 0o755)
  }
  expect(engine.prompted).toHaveLength(0)
  expect(notices).toEqual([])
  expect(getAutomation("disk-assoc")!.lastRun).toMatchObject({ runId, status: "unconfirmed", stage: "create" })
  expect(await recheckAutomationRun("disk-assoc", runId!)).toMatchObject({ ok: true, record: { status: "failed", reasonCode: "automation-run-not-ready" } })
  expect(notices).toHaveLength(1)
})

test("R1 #6 存储从一开始就不可写:不发 POST、不通知、不广播磁盘上没有的终态", async () => {
  freshRun()
  logs.length = 0
  sent.length = 0
  expect(saveAutomation(notifiedTask("disk-none")).ok).toBe(true)
  const store = automationsRoot()
  fs.chmodSync(store, 0o555)
  try {
    expect(await runAutomationNow("disk-none")).toEqual({ ok: true })
    await until(() => logs.some((entry) => entry.message === "automation: run settled" && entry.fields.written === false), "settle while the store is read-only", 10_000)
  } finally {
    fs.chmodSync(store, 0o755)
  }
  expect(engine.prompted).toHaveLength(0)
  expect(notices).toEqual([])
  expect(sent.filter((entry) => (entry.event as { type?: string }).type === "run-finished")).toEqual([])
  expect(getAutomation("disk-none")!.history ?? []).toEqual([])
})

test("R1 #6 终态写不进磁盘:不通知、磁盘上仍是待确认;恢复后补核按原回合结算,只通知一次", async () => {
  freshRun()
  logs.length = 0
  expect(saveAutomation(notifiedTask("disk-final")).ok).toBe(true)
  const store = automationsRoot()
  engine.onWait = async () => { fs.chmodSync(store, 0o555) }
  let runId: string | undefined
  try {
    expect(await runAutomationNow("disk-final")).toEqual({ ok: true })
    runId = getAutomation("disk-final")!.lastRun!.runId
    await until(() => settleAttempts(runId) >= 2, "settle attempts while the store is read-only", 10_000)
  } finally {
    fs.chmodSync(store, 0o755)
    engine.onWait = undefined
  }
  expect(notices).toEqual([])
  expect(getAutomation("disk-final")!.lastRun).toMatchObject({ runId, status: "unconfirmed", stage: "activate" })
  expect(await recheckAutomationRun("disk-final", runId!)).toMatchObject({ ok: true, record: { status: "ok" } })
  expect(notices).toHaveLength(1)
  await recheckAutomationRun("disk-final", runId!)
  expect(notices).toHaveLength(1)
})

test("§4.1 停止只认 runId:旧按钮带着别的 runId 停不到这一次", async () => {
  freshRun()
  expect(saveAutomation(makeTask("stop-stale", "任务")).ok).toBe(true)
  const entered = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  engine.onWait = async () => { entered.resolve(); await release.promise }
  const run = runAutomationNow("stop-stale")
  await entered.promise
  expect(stopAutomationRun("stop-stale", "auto-stop-stale-previous")).toMatchObject({ ok: false, code: "automation-stop-not-running" })
  release.resolve()
  await run
  expect(getAutomation("stop-stale")!.lastRun!.status).toBe("ok")
})

test("AC-01 唤起之前主引擎换代:记失败并通知一次;撤回确认读不到时留收尾标记,补核清掉它也不再发第二条通知", async () => {
  freshRun()
  expect(saveAutomation(notifiedTask("exit-before")).ok).toBe(true)
  // 换代那一刻撤回后的确认读不到 ⇒ 记录带收尾标记,留给补核。
  engine.onPrompt = () => {
    engine.faults.read = 1
    interruptAutomationRun()
  }
  expect(await runAutomationNow("exit-before")).toEqual({ ok: true })
  const record = getAutomation("exit-before")!.lastRun!
  expect(record).toMatchObject({ status: "failed", stage: "stage", summary: "主引擎已重启，本次任务已中断。" })
  expect(engine.updates).toEqual([])
  expect(notices).toHaveLength(1)
  expect(await recheckAutomationRun("exit-before", record.runId!)).toMatchObject({ ok: true, record: { status: "failed" } })
  expect(getAutomation("exit-before")!.lastRun!.stage).toBeUndefined()
  expect(notices).toHaveLength(1)
})
