// 自动化调度器(REQ-021 A1.3/A1.4/A1.6,ADR-022)—— Electron 主进程,每任务单 timer:
// 算下次触发 → setTimeout → 执行 → 重排。应用未运行不执行(UI 明示,不装后台常驻);
// powerMonitor resume + 半小时兜底 tick 重算(睡眠错过按 catchUpPolicy:skip 丢弃);
// 全局并发 1,overlap skip 记账;dailyRunCap(默认 24/日,跨重启持久)。
//
// 执行链只走 SDK(ADR-002):session.create(标题「⏱ 自动化 · <name>」)→ session.prompt
// (一律用自动档助手,不读任务里存过的档位,owner 2026-12-09;阻塞到回复完成)→ 最终回复落 report.md + status.json
// 进目标项目 .codepuppy/runs/auto-<id>-<ts>/(codepuppy-workdir 守卫)。超 maxDurationMin 中断(abort)。

import { AUTOMATION_PROFILES } from "@opencode/schema/codepuppy-unattended"
import { readAutomationDenial } from "./automation-run-outcome"
import { watchAutomationElicitations } from "./automation-elicitation"
import { SessionMessage } from "@opencode/schema/session-message"
import { unattendedRuns } from "./codepuppy-unattended"
import { join } from "node:path"
import { BrowserWindow, Notification, powerMonitor } from "electron"
// CLIENT subpath(纯 fetch,main 的 Node 环境同样适用;v2 barrel 的 Node-only 依赖问题是 renderer 限定)
import { engineClient } from "./engine-client"
import { EngineTurnError, promptAndWait } from "./engine-session-turn"
import type { AutomationEvent, AutomationRunBlock, AutomationRunNowErrorCode, AutomationRunRecord, AutomationStopErrorCode, AutomationTask } from "../shared/automation-types"
import { AUTOMATION_DEFAULTS, automationRunBlockCopy } from "../shared/automation-types"
import { rescheduleAfterGap, shouldTripBreaker } from "../shared/automation-schedule"
import { getAutomation, listAutomations, readAutomationState, saveAutomation, writeAutomationState } from "./codepuppy-automations"
import { writeRunFiles } from "./codepuppy-workdir"
import { saveVisibleOutputs } from "./codepuppy-user-workspace"
import { getLogger } from "./logging"
import { moderationBlocks } from "./moderation-keywords"

export interface AutomationServerInfo {
  url: string
  username: string | null
  password: string | null
}

let awaitServer: ((directory: string) => Promise<AutomationServerInfo>) | null = null
const timers = new Map<string, ReturnType<typeof setTimeout>>()
const plannedAt = new Map<string, number>()
let runningTaskId: string | null = null
/** 正在运行的那一次从何时开始(毫秒),左栏与详情据此显示「运行中 · 已用时」。 */
let runningSince: number | null = null
/** 正在运行的那一次的「停止」:中断引擎那一轮并让这次运行记为 stopped。没在跑时为 null。 */
let stopRunning: (() => void) | null = null
const MAX_TIMEOUT_MS = 2 ** 31 - 1 // setTimeout 上限 ~24.8 天 → 超长延迟分段

export function getPlannedFireAt(id: string): number | null {
  return plannedAt.get(id) ?? null
}

export function isAutomationRunning(id: string): boolean {
  return runningTaskId === id
}

export function automationRunningSince(id: string): number | null {
  return runningTaskId === id ? runningSince : null
}

/** 「停止本次」:只停这条任务此刻在本机的那一次运行(云端平台上的运行不经本机,停不到)。 */
export function stopAutomationRun(id: string): { ok: true } | { ok: false; code: AutomationStopErrorCode; reason: string } {
  if (runningTaskId !== id || !stopRunning) return { ok: false, code: "automation-stop-not-running", reason: "task is not running" }
  stopRunning()
  return { ok: true }
}

function broadcast(event: AutomationEvent): void {
  for (const win of BrowserWindow.getAllWindows()) {
    if (!win.isDestroyed()) win.webContents.send("automation-event", event)
  }
}

export function startAutomationScheduler(deps: { awaitServer: (directory: string) => Promise<AutomationServerInfo> }): void {
  awaitServer = deps.awaitServer
  rearmAutomations()
  powerMonitor.on("resume", () => rearmAutomations())
  // 兜底 tick:长睡眠/时钟漂移下 setTimeout 可能滞后或被吞,半小时全量重排一次(幂等)。
  const tick = setInterval(() => rearmAutomations(), 30 * 60 * 1000)
  tick.unref()
}

/**
 * 全量重排(启动/resume/任务增删改/暂停切换后调用,幂等)。保存、删除、启停、全部暂停都经这里,
 * 左栏只在收到 `automation-event` 时刷新 ⇒ 每条路径末尾都发一次 `tasks-changed`(§4.4,`#1908` F04)。
 */
export function rearmAutomations(): void {
  for (const t of timers.values()) clearTimeout(t)
  timers.clear()
  const state = readAutomationState()
  if (state.pausedAll) {
    plannedAt.clear()
    broadcast({ type: "tasks-changed" })
    return
  }
  const now = new Date()
  const alive = new Set<string>()
  for (const task of listAutomations()) {
    if (!task.enabled) continue
    if (task.execution === "cloud") continue // A3:云档由 B 侧 cron 执行,本地不排
    alive.add(task.id)
    armTask(task, now)
  }
  for (const id of [...plannedAt.keys()]) if (!alive.has(id)) plannedAt.delete(id)
  broadcast({ type: "tasks-changed" })
}

function armTask(task: AutomationTask, now: Date): void {
  const prev = plannedAt.get(task.id)
  const anchor = new Date(task.createdAt)
  // 错过(planned 已过而没跑成,如睡眠/未运行期间)→ skip 不补,按现在重算(验收③⑤语义)。
  const { next, missed } = rescheduleAfterGap(task.schedule, prev ? new Date(prev) : null, now, anchor)
  if (missed) getLogger().log("automation: missed fire skipped (catchUpPolicy)", { id: task.id })
  if (!next) {
    plannedAt.delete(task.id)
    return
  }
  plannedAt.set(task.id, next.getTime())
  scheduleTimeout(task.id, next.getTime() - now.getTime())
}

function scheduleTimeout(id: string, delayMs: number): void {
  const existing = timers.get(id)
  if (existing) clearTimeout(existing)
  const delay = Math.max(0, delayMs)
  const timer = setTimeout(
    () => {
      const target = plannedAt.get(id)
      if (target === undefined) return
      const remaining = target - Date.now()
      if (remaining > 1000) return scheduleTimeout(id, remaining) // 分段续排(超长延迟)
      void fire(id)
    },
    Math.min(delay, MAX_TIMEOUT_MS),
  )
  timer.unref()
  timers.set(id, timer)
}

function localDateStr(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`
}

/** A2(REQ-024):手动「立即运行」—— 不动 timers/plannedAt(不改 next-fire);占用全局并发位;
 *  计入每日 cap(诚实记账,手动跑也是跑)。 */
export async function runAutomationNow(
  id: string,
): Promise<{ ok: true } | { ok: false; code: AutomationRunNowErrorCode; reason: string }> {
  // [#1592] 上屏的是结构码(renderer 按词典出文案);`reason` 只是日志串。
  const task = getAutomation(id)
  if (!task) return { ok: false, code: "automation-run-not-found", reason: "task not found" }
  if (runningTaskId) return { ok: false, code: "automation-run-busy", reason: "another task is running" }
  const state = readAutomationState()
  const today = localDateStr(new Date())
  const usedToday = state.runCount.date === today ? state.runCount.count : 0
  if (usedToday >= AUTOMATION_DEFAULTS.dailyRunCap)
    return { ok: false, code: "automation-run-daily-cap", reason: `daily run cap reached (${AUTOMATION_DEFAULTS.dailyRunCap}/day)` }
  writeAutomationState({ ...state, runCount: { date: today, count: usedToday + 1 } })
  runningTaskId = id
  runningSince = Date.now()
  const at = new Date().toISOString()
  broadcast({ type: "run-started", taskId: id, at })
  let record: AutomationRunRecord
  try {
    record = await executeTask(task)
  } catch (error) {
    record = { at, status: "failed", summary: error instanceof Error ? error.message : String(error) }
  } finally {
    runningTaskId = null
    runningSince = null
    stopRunning = null
  }
  const fresh = getAutomation(id)
  if (fresh) {
    fresh.lastRun = record
    fresh.history = [record, ...(fresh.history ?? [])].slice(0, AUTOMATION_DEFAULTS.historyKeep)
    const saved = saveAutomation(fresh)
    if (!saved.ok) getLogger().warn("automation: history write failed", saved.reason)
  }
  broadcast({ type: "run-finished", taskId: id, record })
  return { ok: true }
}

async function fire(id: string): Promise<void> {
  timers.delete(id)
  plannedAt.delete(id)
  const task = getAutomation(id)
  if (!task || !task.enabled) return
  const state = readAutomationState()
  if (state.pausedAll) return

  const at = new Date().toISOString()
  let record: AutomationRunRecord
  const today = localDateStr(new Date())
  const usedToday = state.runCount.date === today ? state.runCount.count : 0

  if (runningTaskId) {
    // 全局并发 1 + overlapPolicy:skip —— 被跳过要记账可见,不静默(REQ A1.3)。
    record = { at, status: "skipped-overlap", summary: `另一任务正在运行,按策略跳过` }
  } else if (usedToday >= AUTOMATION_DEFAULTS.dailyRunCap) {
    record = { at, status: "skipped-cap", summary: `已达每日运行上限(${AUTOMATION_DEFAULTS.dailyRunCap} 次/日)` }
  } else {
    writeAutomationState({ ...state, runCount: { date: today, count: usedToday + 1 } })
    runningTaskId = id
    runningSince = Date.now()
    broadcast({ type: "run-started", taskId: id, at })
    try {
      record = await executeTask(task)
    } catch (error) {
      record = { at, status: "failed", summary: error instanceof Error ? error.message : String(error) }
    } finally {
      runningTaskId = null
      runningSince = null
      stopRunning = null
    }
  }

  // lastRun + 历史(capped)落任务文件;重读避免覆盖执行期间的用户编辑。
  let breakerTripped = false
  const fresh = getAutomation(id)
  if (fresh) {
    fresh.lastRun = record
    fresh.history = [record, ...(fresh.history ?? [])].slice(0, AUTOMATION_DEFAULTS.historyKeep)
    // A2(REQ-024):连败熔断 —— 判定纯函数在 shared(单测),原因落任务文件(UI 呈现;
    // 重新启用清除,见 automation-ipc toggle)。
    if (fresh.enabled && shouldTripBreaker(fresh.history, AUTOMATION_DEFAULTS.failureBreaker)) {
      fresh.enabled = false
      fresh.disabledReason = "consecutive_failures"
      breakerTripped = true
    }
    const saved = saveAutomation(fresh)
    if (!saved.ok) getLogger().warn("automation: history write failed", saved.reason)
  }
  if (breakerTripped) {
    getLogger().log("automation: breaker tripped (3 consecutive failures)", { id })
    new Notification({ title: `⏱ ${task.name}`, body: `连续失败 ${AUTOMATION_DEFAULTS.failureBreaker} 次,已自动停用;修复后可在自动化面板重新启用` }).show()
    broadcast({ type: "tasks-changed" })
  }

  if (task.notify.system && record.status !== "skipped-overlap" && record.status !== "skipped-cap" && record.status !== "stopped") {
    const body =
      record.status === "ok"
        ? (record.summary ?? "已完成")
        : record.status === "timeout"
          ? `超时中断(>${task.budget.maxDurationMin} 分钟)`
          : `失败:${record.summary ?? record.status}`
    const n = new Notification({ title: `⏱ ${task.name}`, body })
    n.on("click", () => {
      const win = BrowserWindow.getAllWindows()[0]
      if (win) {
        win.show()
        win.focus()
      }
    })
    n.show()
  }
  broadcast({ type: "run-finished", taskId: id, record })

  const after = getAutomation(id)
  if (after?.enabled) armTask(after, new Date())
}

function parseModel(model: string | undefined): { providerID: string; modelID: string } | undefined {
  if (!model) return undefined
  const idx = model.indexOf("/")
  if (idx <= 0) return undefined
  return { providerID: model.slice(0, idx), modelID: model.slice(idx + 1) }
}

function runTimestamp(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0")
  return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`
}

async function executeTask(task: AutomationTask): Promise<AutomationRunRecord> {
  if (!awaitServer)
    return { at: new Date().toISOString(), status: "failed", summary: "scheduler not started", reasonCode: "automation-run-not-ready" }
  const at = new Date().toISOString()
  const started = Date.now()
  // 「停止本次」从这一刻起就有效:等引擎就绪那几秒里点了停止,这次运行不再开始。
  let sessionID: string | undefined
  let stopped = false
  let client: ReturnType<typeof engineClient> | undefined
  const controller = new AbortController()
  stopRunning = () => {
    stopped = true
    controller.abort()
    if (client && sessionID) void client.session.interrupt({ sessionID }).catch(() => {})
  }
  // 等引擎就绪可能没有尽头(进程活着、健康检查一直不过):停止本次要结束这段等待、让出运行位,不能等它回来;
  // 单次最长运行时间从这次开始就算、等就绪也在里面 —— 到点还没就绪,这次记为没能运行(应用未就绪),运行位让出。
  const budgetMs = task.budget.maxDurationMin * 60_000
  const stoppedWhileWaiting = new Promise<undefined>((resolve) => controller.signal.addEventListener("abort", () => resolve(undefined), { once: true }))
  let readinessTimer: ReturnType<typeof setTimeout> | undefined
  const outOfTime = new Promise<"out-of-time">((resolve) => {
    readinessTimer = setTimeout(() => resolve("out-of-time"), budgetMs)
    readinessTimer.unref?.()
  })
  const server = await Promise.race([awaitServer(task.target.projectDir).catch(() => undefined), stoppedWhileWaiting, outOfTime])
  clearTimeout(readinessTimer)
  if (stopped) return { at, status: "stopped", durationMs: Date.now() - started, summary: "已手动停止" }
  if (server === "out-of-time")
    return { at, status: "failed", durationMs: Date.now() - started, summary: "engine not ready within the run time limit", reasonCode: "automation-run-not-ready" }
  if (!server) return { at, status: "failed", summary: "runtime-unavailable", reasonCode: "automation-run-not-ready" }
  // `#1667`(清点表 S6 / S9):OpenCode 2 的客户端;口令由 engineClient 补成 Basic 头(I8:只在 main 里)。
  const engine = (client = engineClient(server))
  const directory = task.target.projectDir
  // owner 2026-12-09「定时任务全部按照 自动 档。」:每次运行都用自动档助手,任务文件里存过的档位不读。
  const agent = AUTOMATION_DEFAULTS.agentStandard
  const profile = AUTOMATION_PROFILES[agent]
  let moderated = false

  let timedOut = false
  let elicitation: ReturnType<typeof watchAutomationElicitations> | undefined
  const killer = setTimeout(
    () => {
      timedOut = true
      controller.abort()
      if (sessionID) void engine.session.interrupt({ sessionID }).catch(() => {})
    },
    Math.max(0, started + budgetMs - Date.now()),
  )
  killer.unref()

  try {
    // REQ-160 AC2(`#1353`):定时任务的指令同样是用户写的,同样要在发给引擎之前查一遍。
    // 已批稿 §3「自动化」一行:**不产生任何界面元素** —— 这一刻没有人在屏幕前。它落进那次
    // 运行的 `status.json`,与超时、引擎报错走同一条既有失败路径(下面的 catch),摘要用
    // 与界面上同一句人话。查在 `session.create` 之前:拦下的这次不该留下一个空会话。
    if (moderationBlocks(task.prompt)) {
      moderated = true
      throw new Error(automationRunBlockCopy({ kind: "moderation", stage: "send" }))
    }
    // 2.x 的 agent / 模型挂在会话上(prompt 的载荷里没有这两格),建会话时一并给。
    const model = parseModel(task.target.model)
    const created = await engine.session.create(
      {
        location: { directory },
        title: `⏱ 自动化 · ${task.name}`,
        agent,
        ...(model ? { model: { providerID: model.providerID, id: model.modelID } } : {}),
      },
      { signal: controller.signal },
    )
    sessionID = created.id

    const promptID = SessionMessage.ID.create()
    if (!await unattendedRuns.register(sessionID, { agent, promptID }, controller.signal)) {
      await engine.session.remove({ sessionID }).catch(() => {})
      return { at, status: "failed", summary: "automation run not ready", reasonCode: "automation-run-not-ready" }
    }
    elicitation = watchAutomationElicitations(engine, directory)
    const reply = await promptAndWait(engine, { sessionID, text: task.prompt, id: promptID }, controller.signal)

    await elicitation.stop()
    const denial = await readAutomationDenial(engine, sessionID, profile, controller.signal)
    controller.signal.throwIfAborted()
    const blocked: AutomationRunBlock | undefined = denial && { kind: "denied", reason: denial.reason, tool: denial.tool }
    const status = blocked ? "failed" as const : "ok" as const
    const finishedAt = new Date().toISOString()
    const runId = `auto-${task.id}-${runTimestamp(new Date(started))}`
    const saved = writeRunFiles(directory, runId, {
      "report.md": reply || "(空回复)",
      "status.json": JSON.stringify(
        { taskId: task.id, name: task.name, sessionID, at, finishedAt, status, ...(blocked ? { error: automationRunBlockCopy(blocked) } : {}), schedule: task.schedule, prompt: task.prompt },
        null,
        2,
      ),
    })
    if (!saved.ok) getLogger().warn("automation: run dir write failed", saved.reason)
    // REQ-071/ADR-025:目标 = ~/Alpha 的任务,把 report.md 镜像到可见区 Outputs(best-effort)。
    if (saved.ok) saveVisibleOutputs(directory, runId, [{ name: "report.md", from: join(saved.dir, "report.md") }])
    const firstLine = reply.split("\n").find((l) => l.trim()) ?? ""
    return {
      at,
      status,
      durationMs: Date.now() - started,
      ...(sessionID ? { target: { kind: "local-session" as const, engine: "automation" as const, sessionID } } : {}),
      runDir: saved.ok ? saved.dir : undefined,
      summary: blocked ? automationRunBlockCopy(blocked) : firstLine.slice(0, 120),
      ...(blocked ? { blocked } : {}),
    }
  } catch (error) {
    await elicitation?.stop()
    const denial = !timedOut && !stopped && sessionID ? await readAutomationDenial(engine, sessionID, profile, controller.signal) : undefined
    const status = timedOut ? "timeout" : stopped ? "stopped" : "failed"
    // 供应商在运行中途的内容安全审核:引擎把这一轮记成 `provider.content-filter`(经 EngineTurnError 带出来)。
    const filtered = !timedOut && !stopped && error instanceof EngineTurnError && error.errorType === "provider.content-filter"
    const blocked: AutomationRunBlock | undefined = moderated
      ? { kind: "moderation", stage: "send" }
      : denial
        ? { kind: "denied", reason: denial.reason, tool: denial.tool }
        : filtered
          ? { kind: "moderation", stage: "run" }
          : !timedOut && !stopped && elicitation?.connector
            ? { kind: "elicitation", connector: elicitation.connector }
            : undefined
    const summary = timedOut
      ? `超过 ${task.budget.maxDurationMin} 分钟,已中断`
      : stopped
        ? "已手动停止"
        : blocked
          ? automationRunBlockCopy(blocked)
          : error instanceof Error ? error.message.slice(0, 300) : String(error).slice(0, 300)
    // 失败也留痕(best-effort):status.json 进 run 目录,方便详情页回溯。
    const runId = `auto-${task.id}-${runTimestamp(new Date(started))}`
    const saved = writeRunFiles(directory, runId, {
      "status.json": JSON.stringify(
        { taskId: task.id, name: task.name, sessionID, at, finishedAt: new Date().toISOString(), status, error: summary, prompt: task.prompt },
        null,
        2,
      ),
    })
    return {
      at,
      status,
      durationMs: Date.now() - started,
      ...(sessionID ? { target: { kind: "local-session" as const, engine: "automation" as const, sessionID } } : {}),
      runDir: saved.ok ? saved.dir : undefined,
      summary,
      ...(blocked ? { blocked } : {}),
    }
  } finally {
    await elicitation?.stop()
    if (sessionID) unattendedRuns.unregister(sessionID)
    clearTimeout(killer)
  }
}
