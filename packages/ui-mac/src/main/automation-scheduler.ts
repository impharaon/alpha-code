import { waitForSessionCloudRuns } from "./cloud-ipc"
// 自动化调度器(REQ-021 A1.3/A1.4/A1.6,ADR-022)—— Electron 主进程,每任务单 timer:
// 算下次触发 → setTimeout → 执行 → 重排。应用未运行不执行(UI 明示,不装后台常驻);
// powerMonitor resume + 半小时兜底 tick 重算,持续启用的任务补当前周期;
// 本机任务 FIFO 串行,宿主重载在当前运行结束后优先完成。
//
// 执行链只走 SDK(ADR-002),每次运行按取槽时分配的 runId 贯穿运行记录、项目 run 目录与引擎原输入
// (DESIGN-desktop-execution-feedback §4.1):session.create(标题「⏱ 自动化 · <name>」,一律自动档,owner 2026-12-09)
// → 暂存原输入(queue + resume:false,只发一次)→ 证实暂存后把同一项切成 steer 唤起 → 等回合与后台作业 → 精确读结局,
// 落 report.md + status.json 进 .codepuppy/runs/<runId>/。回执或读取中断记「待确认」,之后按原 runId 只读补核;
// 停止 / 超时 / 主引擎换代各按原因收尾,迟到的原输入受同一次停止控制。

import { readAutomationDenial } from "./automation-run-outcome"
import { watchAutomationElicitations } from "./automation-elicitation"
import { SessionMessage } from "@opencode/schema/session-message"
import { unattendedRuns } from "./codepuppy-unattended"
import { join } from "node:path"
import { BrowserWindow, Notification, powerMonitor } from "electron"
// CLIENT subpath(纯 fetch,main 的 Node 环境同样适用;v2 barrel 的 Node-only 依赖问题是 renderer 限定)
import { randomBytes } from "node:crypto"
import { scheduler } from "node:timers/promises"
import { engineClient, type EngineClient } from "./engine-client"
import {
  activateStagedInput,
  cancelStagedInput,
  probeStagedInput,
  readAutomationTurnResult,
  stageAutomationInput,
  waitAutomationTurn,
  type AutomationTurnResult,
  type StagedInputRef,
} from "./engine-session-turn"
import type {
  AutomationEvent,
  AutomationObservationStage,
  AutomationRecheckResult,
  AutomationRunBlock,
  AutomationRunNowErrorCode,
  AutomationRunRecord,
  AutomationStopErrorCode,
  AutomationTask,
  LocalAutomationRunProgress,
  LocalRunAssociation,
} from "../shared/automation-types"
import { automationRunBlockCopy } from "../shared/automation-types"
import { nextFire, rescheduleAfterGap } from "../shared/automation-schedule"
import { getAutomation, listAutomations, readAutomationState, recordAutomationRun } from "./codepuppy-automations"
import { writeRunFiles } from "./codepuppy-workdir"
import { saveVisibleOutputs } from "./codepuppy-user-workspace"
import { getLogger } from "./logging"
import { moderationBlocks } from "./moderation-keywords"

export interface AutomationServerInfo {
  url: string
  username: string | null
  password: string | null
}

type EndRequest = NonNullable<LocalRunAssociation["endRequest"]>

/** 此刻占着本机运行位的那一次运行(串行,最多一个)。 */
type ActiveRun = {
  taskId: string
  runId: string
  directory: string
  since: number
  progress: LocalAutomationRunProgress
  /** 结束等待:用户停止 / 到达单次时限 / 主引擎换代。 */
  end: (request: EndRequest, reason?: string) => void
}

let awaitServer: ((directory: string) => Promise<AutomationServerInfo>) | null = null
const timers = new Map<string, ReturnType<typeof setTimeout>>()
const plannedAt = new Map<string, number>()
let active: ActiveRun | null = null
let syncDirectories: ((directories: readonly string[]) => void) | undefined
let enabledTasks: Set<string> | undefined
let pausedAll = false
let restarts = 0
const pending = new Map<string, Promise<{ ok: true } | { ok: false; code: AutomationRunNowErrorCode; reason: string }>>()
const idleWaiters = new Set<() => void>()
let draining = false

export async function waitForAutomationIdle<T>(restart: () => Promise<T>): Promise<T> {
  restarts++
  try {
    if (draining) await new Promise<void>(resolve => idleWaiters.add(resolve))
    return await restart()
  } finally {
    restarts--
    void drain()
  }
}

/**
 * 回执中断、还读不到的原输入(runId):它的 POST 可能还在这一代引擎里迟到受理,所以「读不到」还不能当作「没受理」。
 * 引擎换代后迟到不再可能 —— 那时读不到才是确定的(应用重启后这份名单本来就是空的)。
 */
const unreceipted = new Set<string>()

/** 主引擎退出 / 重启:这一代引擎上的运行责任随之结束。 */
export function interruptAutomationRun(): void {
  unreceipted.clear()
  active?.end("engine-exit", "主引擎已重启，本次任务已中断。")
}
const MAX_TIMEOUT_MS = 2 ** 31 - 1 // setTimeout 上限 ~24.8 天 → 超长延迟分段

export function getPlannedFireAt(id: string): number | null {
  return plannedAt.get(id) ?? null
}

export function isAutomationRunning(id: string): boolean {
  return active?.taskId === id
}

export function automationRunningSince(id: string): number | null {
  return active?.taskId === id ? active.since : null
}

/** 正在本机运行的那一次的 runId 与过程状态(没在跑时 null)。 */
export function automationActiveRun(id: string): { runId: string; progress: LocalAutomationRunProgress } | null {
  return active?.taskId === id ? { runId: active.runId, progress: active.progress } : null
}

/**
 * 「停止本次」:只停这条任务此刻在本机、且 runId 对得上的那一次运行(旧按钮不会停下一条;云端运行不经本机)。
 * 停止意图在命令送达引擎之前登记,之后迟到的原输入受同一次停止控制。
 */
export function stopAutomationRun(taskId: string, runId: string): { ok: true } | { ok: false; code: AutomationStopErrorCode; reason: string } {
  if (!active || active.taskId !== taskId || active.runId !== runId) return { ok: false, code: "automation-stop-not-running", reason: "run is not running" }
  active.end("user-stop")
  return { ok: true }
}

function broadcast(event: AutomationEvent): void {
  for (const win of BrowserWindow.getAllWindows()) {
    if (!win.isDestroyed()) win.webContents.send("automation-event", event)
  }
}

export function startAutomationScheduler(deps: { awaitServer: (directory: string) => Promise<AutomationServerInfo>; syncDirectories: (directories: readonly string[]) => void }): void {
  awaitServer = deps.awaitServer
  syncDirectories = deps.syncDirectories
  rearmAutomations()
  void recheckUnsettledRuns()
  powerMonitor.on("resume", () => {
    rearmAutomations()
    void recheckUnsettledRuns()
  })
  // 兜底 tick:长睡眠/时钟漂移下 setTimeout 可能滞后或被吞,半小时全量重排一次(幂等)。
  const tick = setInterval(() => rearmAutomations(), 30 * 60 * 1000)
  tick.unref()
}

function syncTaskDirectories(tasks = listAutomations()): void {
  syncDirectories?.([...new Set([
    ...tasks.filter(task => task.enabled && task.execution === "local").map(task => task.target.projectDir),
    ...(active ? [active.directory] : []),
  ])])
}

/**
 * 全量重排(启动/resume/任务增删改/暂停切换后调用,幂等)。保存、删除、启停、全部暂停都经这里,
 * 左栏只在收到 `automation-event` 时刷新 ⇒ 每条路径末尾都发一次 `tasks-changed`(§4.4,`#1908` F04)。
 */
export function rearmAutomations(): void {
  for (const t of timers.values()) clearTimeout(t)
  timers.clear()
  const state = readAutomationState()
  const tasks = listAutomations()
  const resumed = pausedAll && !state.pausedAll
  const previouslyEnabled = enabledTasks
  enabledTasks = new Set(tasks.filter(task => task.enabled).map(task => task.id))
  pausedAll = state.pausedAll
  syncTaskDirectories(tasks)
  if (state.pausedAll) {
    plannedAt.clear()
    broadcast({ type: "tasks-changed" })
    return
  }
  const now = new Date()
  const alive = new Set<string>()
  for (const task of tasks) {
    if (!task.enabled) continue
    if (task.execution === "cloud") continue // A3:云档由 B 侧 cron 执行,本地不排
    alive.add(task.id)
    const previous = resumed || (previouslyEnabled && !previouslyEnabled.has(task.id)) ? undefined
      : plannedAt.get(task.id) ?? nextFire(task.schedule, new Date(task.lastRun?.at ?? task.createdAt), new Date(task.createdAt))?.getTime()
    armTask(task, now, previous)
  }
  for (const id of [...plannedAt.keys()]) if (!alive.has(id)) plannedAt.delete(id)
  broadcast({ type: "tasks-changed" })
}

function armTask(task: AutomationTask, now: Date, previous: number | undefined): void {
  if (task.schedule.kind === "once" && (active?.taskId === task.id || pending.has(task.id) || (task.lastRun && Date.parse(task.lastRun.at) >= Date.parse(task.schedule.at)))) {
    plannedAt.delete(task.id)
    return
  }
  const anchor = new Date(task.createdAt)
  // 睡眠错过多个周期只补当前周期一次。
  const { next, missed } = rescheduleAfterGap(task.schedule, previous === undefined ? null : new Date(previous), now, anchor)
  if (missed) getLogger().log("automation: catching up current period", { id: task.id })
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

/** 本机触发按 FIFO 执行;同一任务排队期间的重复触发共用一次运行。「重新运行」也走这里,开始的是新的一次。 */
export function runAutomationNow(id: string): Promise<{ ok: true } | { ok: false; code: AutomationRunNowErrorCode; reason: string }> {
  const queued = pending.get(id)
  if (queued) return queued
  if (!getAutomation(id)) return Promise.resolve({ ok: false, code: "automation-run-not-found", reason: "task not found" })
  const result = Promise.withResolvers<{ ok: true } | { ok: false; code: AutomationRunNowErrorCode; reason: string }>()
  pending.set(id, result.promise)
  queue.push({ id, finish: result.resolve })
  void drain()
  return result.promise
}

const queue: Array<{ id: string; finish: (result: { ok: true } | { ok: false; code: AutomationRunNowErrorCode; reason: string }) => void }> = []

function runTimestamp(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0")
  return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`
}

/** 取槽时分配的运行 ID:同时是项目 run 目录名,满足 isSafeRunId;同一秒的两次运行靠随机尾分开。 */
function newRunId(taskId: string, at: Date): string {
  return `auto-${taskId}-${runTimestamp(at)}-${randomBytes(2).toString("hex")}`
}

/**
 * 落盘一条运行记录并按结局发系统通知:只有「这次写入把它从待确认(或尚无记录)变成已知终态」才通知一次,
 * 再读回已有终态不再发;待确认不发失败通知,手动停止不通知(BR-01)。
 */
function settleRecord(task: AutomationTask, record: AutomationRunRecord): AutomationRunRecord {
  const merged = recordAutomationRun(task.id, record)
  const stored = merged?.stored ?? record
  const transitioned = (!merged?.previous || merged.previous.status === "unconfirmed") && merged?.stored === record
  getLogger().log("automation: run settled", { runId: stored.runId, status: stored.status, stage: stored.stage, reasonCode: stored.reasonCode, transitioned })
  if (transitioned && stored.status !== "unconfirmed" && stored.status !== "stopped" && task.notify.system) {
    const notification = new Notification({ title: `⏱ ${task.name}`, body: stored.summary ?? (stored.status === "ok" ? "已完成" : "运行失败") })
    notification.on("click", () => { const win = BrowserWindow.getAllWindows()[0]; win?.show(); win?.focus() })
    notification.show()
  }
  if (merged) broadcast({ type: "run-finished", taskId: task.id, record: stored })
  return stored
}

async function drain(): Promise<void> {
  if (draining || restarts) return
  draining = true
  try {
    while (queue.length && !restarts) {
      const entry = queue.shift()!
      pending.delete(entry.id)
      const task = getAutomation(entry.id)
      if (!task) { entry.finish({ ok: false, code: "automation-run-not-found", reason: "task not found" }); continue }
      const started = new Date()
      const runId = newRunId(task.id, started)
      const at = started.toISOString()
      const run: ActiveRun = {
        taskId: task.id,
        runId,
        directory: task.target.projectDir,
        since: started.getTime(),
        progress: { status: "running", stage: "create" },
        end: () => {},
      }
      active = run
      syncTaskDirectories()
      // 关联在第一个可能生效的请求之前落盘:应用中途退出时,下次启动按这个 runId 补核。
      recordAutomationRun(task.id, { at, runId, status: "unconfirmed", stage: "create", association: { directory: run.directory, activation: "not-requested" } })
      broadcast({ type: "run-started", taskId: task.id, runId, at })
      let record: AutomationRunRecord
      try { record = await executeTask(task, run, at) }
      catch (error) { record = { at, runId, status: "failed", summary: error instanceof Error ? error.message : String(error) } }
      finally { active = null; syncTaskDirectories() }
      settleRecord(getAutomation(task.id) ?? task, record)
      entry.finish({ ok: true })
    }
  } finally {
    draining = false
    for (const finish of idleWaiters) finish()
    idleWaiters.clear()
  }
  void recheckUnsettledRuns()
}

async function fire(id: string): Promise<void> {
  timers.delete(id)
  plannedAt.delete(id)
  const task = getAutomation(id)
  if (!task?.enabled || readAutomationState().pausedAll) return
  const next = nextFire(task.schedule, new Date(), new Date(task.createdAt))
  if (next) {
    plannedAt.set(id, next.getTime())
    scheduleTimeout(id, next.getTime() - Date.now())
  }
  await runAutomationNow(id)
}

function parseModel(model: string | undefined): { providerID: string; modelID: string } | undefined {
  if (!model) return undefined
  const idx = model.indexOf("/")
  if (idx <= 0) return undefined
  return { providerID: model.slice(0, idx), modelID: model.slice(idx + 1) }
}

/** 本次读取失联后的退避等待;结束等待(停止 / 时限 / 换代)时立即返回。 */
async function pause(ms: number, signal: AbortSignal): Promise<void> {
  await scheduler.wait(ms, { signal }).catch(() => {})
}

function untilAborted(signal: AbortSignal): Promise<undefined> {
  return new Promise((resolve) => (signal.aborted ? resolve(undefined) : signal.addEventListener("abort", () => resolve(undefined), { once: true })))
}

const RESULT_READ_ATTEMPTS = 3
const STAGE_PROBE_ATTEMPTS = 3

function writeOkRun(task: AutomationTask, runId: string, at: string, sessionID: string, reply: string) {
  const directory = task.target.projectDir
  const saved = writeRunFiles(directory, runId, {
    "report.md": reply || "(空回复)",
    "status.json": JSON.stringify(
      { taskId: task.id, name: task.name, runId, sessionID, at, finishedAt: new Date().toISOString(), status: "ok", schedule: task.schedule, prompt: task.prompt },
      null,
      2,
    ),
  })
  if (!saved.ok) getLogger().warn("automation: run dir write failed", saved.reason)
  // REQ-071/ADR-025:目标 = ~/Alpha 的任务,把 report.md 镜像到可见区 Outputs(best-effort)。
  if (saved.ok) saveVisibleOutputs(directory, runId, [{ name: "report.md", from: join(saved.dir, "report.md") }])
  return saved.ok ? saved.dir : undefined
}

function writeFailedRun(task: AutomationTask, runId: string, at: string, sessionID: string | undefined, status: string, error: string) {
  // 失败也留痕(best-effort):status.json 进 run 目录,方便详情页回溯。
  const saved = writeRunFiles(task.target.projectDir, runId, {
    "status.json": JSON.stringify(
      { taskId: task.id, name: task.name, runId, sessionID, at, finishedAt: new Date().toISOString(), status, error, prompt: task.prompt },
      null,
      2,
    ),
  })
  return saved.ok ? saved.dir : undefined
}

const sessionTarget = (sessionID: string | undefined) =>
  sessionID ? { target: { kind: "local-session" as const, engine: "interactive" as const, sessionID } } : {}

function okRecord(task: AutomationTask, base: { at: string; runId: string; association: LocalRunAssociation; durationMs?: number }, reply: string): AutomationRunRecord {
  const sessionID = base.association.sessionId!
  const firstLine = reply.split("\n").find((l) => l.trim()) ?? ""
  return {
    at: base.at,
    runId: base.runId,
    status: "ok",
    ...(base.durationMs === undefined ? {} : { durationMs: base.durationMs }),
    association: base.association,
    ...sessionTarget(sessionID),
    runDir: writeOkRun(task, base.runId, base.at, sessionID, reply),
    summary: firstLine.slice(0, 120),
  }
}

/** 停止 / 时限 / 换代收尾后的终态:原因各自保留(BR-02)。 */
function endedRecord(
  task: AutomationTask,
  base: { at: string; runId: string; association: LocalRunAssociation; durationMs?: number; stage?: AutomationObservationStage },
  request: EndRequest,
  interrupted: string | undefined,
): AutomationRunRecord {
  const status = request === "user-stop" ? "stopped" : request === "deadline" ? "timeout" : "failed"
  const summary = request === "user-stop" ? "已手动停止" : request === "deadline" ? `超过 ${task.budget.maxDurationMin} 分钟,已中断` : (interrupted ?? "主引擎已重启，本次任务已中断。")
  const sessionID = base.association.sessionId
  return {
    at: base.at,
    runId: base.runId,
    status,
    ...(base.durationMs === undefined ? {} : { durationMs: base.durationMs }),
    association: base.association,
    ...(base.stage ? { stage: base.stage } : {}),
    ...sessionTarget(sessionID),
    runDir: writeFailedRun(task, base.runId, base.at, sessionID, status, summary),
    summary,
  }
}

/**
 * 一次本机运行的生命周期(DESIGN-desktop-execution-feedback §4.1)。返回已结算或待确认的记录;待确认时运行位照样让出
 * (原输入此时不会自己开始),之后按原 runId 补核。
 */
// ── DESIGN-desktop-execution-feedback §4.6 RUN 观测:同 run 关联每次 SDK 调用 ─────────────────────────────────────
// 只记 runId、路由、起止、应答是否已到、归类原因与枚举结论;不记提示正文、路径、响应体或错误消息。

type RunRoute =
  | "session.create"
  | "session.prompt"
  | "session.inbox.update"
  | "session.inbox.cancel"
  | "session.inbox.probe"
  | "session.wait"
  | "session.messages"
  | "session.interrupt"

/** 应答到没到、归类原因:引擎声明过的错误体 = 应答已到,原因取错误类名;客户端错误按原因(Transport = 应答没到);中止单独记。 */
export function runStepCause(error: unknown): { responded: boolean; cause: string } {
  if (error && typeof error === "object") {
    const { _tag, name, reason } = error as { _tag?: unknown; name?: unknown; reason?: unknown }
    if (typeof _tag === "string") return { responded: true, cause: _tag }
    if (name === "ClientError" && typeof reason === "string") return { responded: reason !== "Transport", cause: `ClientError.${reason}` }
    if (name === "AbortError" || name === "TimeoutError") return { responded: false, cause: name }
  }
  return { responded: false, cause: "unknown" }
}

async function runStep<T>(runId: string, route: RunRoute, call: () => Promise<T>, outcome?: (value: T) => string): Promise<T> {
  const startedAt = Date.now()
  try {
    const value = await call()
    getLogger().log("automation: run step", { runId, route, startedAt, ms: Date.now() - startedAt, responded: true, outcome: outcome?.(value) ?? "ok" })
    return value
  } catch (error) {
    getLogger().log("automation: run step", { runId, route, startedAt, ms: Date.now() - startedAt, ...runStepCause(error), outcome: "error" })
    throw error
  }
}

const probeOutcome = (state: Awaited<ReturnType<typeof probeStagedInput>>) => (state.kind === "pending" ? `pending:${state.delivery}` : state.kind)
const resultOutcome = (result: AutomationTurnResult) => (result.settled ? `settled:${result.outcome}` : "unsettled")

async function executeTask(task: AutomationTask, run: ActiveRun, at: string): Promise<AutomationRunRecord> {
  const started = run.since
  const runId = run.runId
  const directory = task.target.projectDir
  let association: LocalRunAssociation = { directory, activation: "not-requested" }
  let stage: AutomationObservationStage = "create"
  const controller = new AbortController()
  let endRequest: EndRequest | undefined
  let interrupted: string | undefined
  let engineExited = false
  const engineGone = new AbortController()
  const publish = () => broadcast({ type: "run-progress", taskId: task.id, runId, progress: run.progress })
  const setStage = (next: AutomationObservationStage) => {
    if (next !== stage) getLogger().log("automation: run stage", { runId, stage: next, at: Date.now() })
    stage = next
    run.progress = { status: endRequest ? "stopping" : "running", stage }
  }
  const persistPending = () => recordAutomationRun(task.id, { at, runId, status: "unconfirmed", stage, association })
  // 结束等待:停止意图先登记再送达;换代优先于先前的停止(引擎已经不在,原运行责任随这一代结束)。
  run.end = (request, reason) => {
    if (request === "engine-exit") {
      engineExited = true
      interrupted = reason
      engineGone.abort()
    }
    if (endRequest && request !== "engine-exit") return
    endRequest = request === "engine-exit" && endRequest ? endRequest : request
    association = { ...association, endRequest: endRequest }
    run.progress = { status: "stopping", stage }
    publish()
    controller.abort()
  }
  const deadline = setTimeout(() => run.end("deadline"), Math.max(0, started + task.budget.maxDurationMin * 60_000 - Date.now()))
  deadline.unref?.()
  const duration = () => Date.now() - started

  if (!awaitServer) {
    clearTimeout(deadline)
    return { at, runId, status: "failed", summary: "scheduler not started", reasonCode: "automation-run-not-ready" }
  }
  // 等引擎就绪可能没有尽头:停止与单次时限从取槽起就有效,到点还没就绪记为没能运行(应用未就绪)。
  const server = await Promise.race([awaitServer(directory).catch(() => undefined), untilAborted(controller.signal)])
  if (endRequest || !server) {
    clearTimeout(deadline)
    if (endRequest === "user-stop") return { at, runId, status: "stopped", durationMs: duration(), association, summary: "已手动停止" }
    if (endRequest === "engine-exit") return { at, runId, status: "failed", durationMs: duration(), association, summary: interrupted ?? "主引擎已重启，本次任务已中断。" }
    if (endRequest === "deadline")
      return { at, runId, status: "failed", durationMs: duration(), association, summary: "engine not ready within the run time limit", reasonCode: "automation-run-not-ready" }
    return { at, runId, status: "failed", association, summary: "runtime-unavailable", reasonCode: "automation-run-not-ready" }
  }
  // `#1667`(清点表 S6 / S9):OpenCode 2 的客户端;口令由 engineClient 补成 Basic 头(I8:只在 main 里)。
  const engine = engineClient(server)
  // owner 2026-12-09「定时任务全部按照 自动 档。」:每次运行都用自动档助手,任务文件里存过的档位不读。
  const agent = "build"
  let moderated = false
  let elicitation: ReturnType<typeof watchAutomationElicitations> | undefined
  let ref: StagedInputRef | undefined

  try {
    // REQ-160 AC2(`#1353`):定时任务的指令同样是用户写的,同样要在发给引擎之前查一遍;拦下的这次不留空会话。
    if (moderationBlocks(task.prompt)) {
      moderated = true
      throw new Error(automationRunBlockCopy({ kind: "moderation", stage: "send" }))
    }
    // 2.x 的 agent / 模型挂在会话上(prompt 的载荷里没有这两格),建会话时一并给。
    const model = parseModel(task.target.model)
    const created = await runStep(runId, "session.create", () =>
      engine.session.create(
        {
          location: { directory },
          title: `⏱ 自动化 · ${task.name}`,
          agent,
          ...(model ? { model: { providerID: model.providerID, id: model.modelID } } : {}),
        },
        { signal: controller.signal },
      ),
    )
    ref = { sessionID: created.id, promptID: SessionMessage.ID.create() }
    association = { ...association, sessionId: ref.sessionID, promptId: ref.promptID }
    if (!await unattendedRuns.register(ref.sessionID, { agent, promptID: ref.promptID }, controller.signal)) {
      if (endRequest) return endedRecord(task, { at, runId, association, durationMs: duration() }, endRequest, interrupted)
      await engine.session.remove({ sessionID: ref.sessionID }).catch(() => {})
      return { at, runId, status: "failed", summary: "automation run not ready", reasonCode: "automation-run-not-ready" }
    }
    elicitation = watchAutomationElicitations(engine, directory, ref.sessionID)

    // ── 暂存原输入:关联先落盘,只发一次业务 POST,不唤起执行。
    setStage("stage")
    persistPending()
    let staged: "yes" | "unknown" = "unknown"
    try {
      const input = { ...ref, runId, text: `这是无人值守的定时任务，当前没有人在屏幕前回答问题。\n请直接完成任务并报告结果；需要确认的操作按已保存权限处理。\n\n${task.prompt}` }
      await runStep(runId, "session.prompt", () => stageAutomationInput(engine, input, controller.signal))
      staged = "yes"
    } catch (error) {
      // 引擎明确拒收(声明过的错误体)= 没受理;断连 / 中止 = 回执中断,受理与否未知。
      if (!endRequest && error && typeof (error as { _tag?: unknown })._tag === "string") throw error
    }
    // 引擎已换代时迟到不再可能,不进名单。
    if (staged === "unknown" && !engineExited) unreceipted.add(runId)
    if (endRequest) return await endBeforeActivation(engine, ref)
    if (staged === "unknown") {
      const placed = await locateStaged(engine, ref, controller.signal)
      if (endRequest) return await endBeforeActivation(engine, ref)
      if (placed === "absent" || placed === "unreachable")
        return { at, runId, status: "unconfirmed", stage: "stage", durationMs: duration(), association, ...sessionTarget(ref.sessionID) }
      unreceipted.delete(runId)
      if (placed === "delivered") return await waitAndSettle(engine, ref)
    }

    // ── 唤起:启动意图与 PATCH 在同一个同步段里发出,停止若已先登记就不再发。
    if (endRequest) return await endBeforeActivation(engine, ref)
    association = { ...association, activation: "requested" }
    setStage("activate")
    persistPending()
    let activation: "activated" | "not-pending" | "unknown"
    try { activation = await runStep(runId, "session.inbox.update", () => activateStagedInput(engine, ref!, controller.signal), String) }
    catch { activation = "unknown" }
    if (endRequest) return await endAfterActivation(engine, ref)
    if (activation !== "activated") {
      const placed = await locateStaged(engine, ref, controller.signal)
      if (endRequest) return await endAfterActivation(engine, ref)
      if (placed === "unreachable") return await holdUntilReachable(engine, ref)
      if (placed === "absent")
        return { at, runId, status: "failed", durationMs: duration(), association, ...sessionTarget(ref.sessionID), summary: "原输入已不在引擎里,这次运行没有开始" }
      if (placed === "queued") {
        // PATCH 没生效(断连在送达之前):同一项再切一次档,仍只此一条输入。
        try { await runStep(runId, "session.inbox.update", () => activateStagedInput(engine, ref!, controller.signal), String) } catch {}
        if (endRequest) return await endAfterActivation(engine, ref)
      }
    }
    return await waitAndSettle(engine, ref)
  } catch (error) {
    if (endRequest) return ref ? await endAfterActivation(engine, ref) : endedRecord(task, { at, runId, association, durationMs: duration() }, endRequest, interrupted)
    return await failedRecord(engine, error)
  } finally {
    await elicitation?.stop()
    if (ref) unattendedRuns.unregister(ref.sessionID)
    clearTimeout(deadline)
  }

  /** 原输入在不在、在哪:精确读几次;读不到 = unreachable。 */
  async function locateStaged(engine: EngineClient, ref: StagedInputRef, signal: AbortSignal): Promise<"queued" | "steered" | "delivered" | "absent" | "unreachable"> {
    for (let attempt = 0; attempt < STAGE_PROBE_ATTEMPTS; attempt++) {
      try {
        const state = await runStep(runId, "session.inbox.probe", () => probeStagedInput(engine, ref, signal), probeOutcome)
        if (state.kind === "delivered") return "delivered"
        if (state.kind === "pending") return state.delivery === "queue" ? "queued" : "steered"
        if (attempt === STAGE_PROBE_ATTEMPTS - 1) return "absent"
      } catch {
        if (signal.aborted) return "unreachable"
        if (attempt === STAGE_PROBE_ATTEMPTS - 1) return "unreachable"
      }
      await pause(500, signal)
    }
    return "unreachable"
  }

  /** 唤起之前结束:原输入只会暂存、不会自己开始,运行位立刻让出;能撤回就撤回,撤不到(或回执还没拿到)留给补核。 */
  async function endBeforeActivation(engine: EngineClient, ref: StagedInputRef): Promise<AutomationRunRecord> {
    const cleaned = (await withdrawOnce(engine, ref)) && !unreceipted.has(runId)
    return endedRecord(task, { at, runId, association, durationMs: duration(), ...(cleaned ? {} : { stage: "stage" as const }) }, endRequest!, interrupted)
  }

  /** 撤回原输入并读一次确认:已不在 / 已送达都算撤回结论已知。限时,不阻塞让出运行位。 */
  async function withdrawOnce(engine: EngineClient, ref: StagedInputRef): Promise<boolean> {
    const signal = AbortSignal.any([AbortSignal.timeout(5_000), engineGone.signal])
    try {
      await runStep(runId, "session.inbox.cancel", () => cancelStagedInput(engine, ref, signal))
      return (await runStep(runId, "session.inbox.probe", () => probeStagedInput(engine, ref, signal), probeOutcome)).kind !== "pending"
    } catch {
      return false
    }
  }

  /**
   * 唤起之后结束(停止 / 时限):先撤回同一项,再精确读。已送达则按原会话中断并等引擎静止;仍在等待就再撤;读不到就等通道恢复。
   * 不凭 204 或时限宣称已停下;引擎换代时这一代的运行责任随之结束。实际完成先发生则保留完成结果。
   */
  async function endAfterActivation(engine: EngineClient, ref: StagedInputRef): Promise<AutomationRunRecord> {
    setStage("stop")
    publish()
    if (!engineExited && association.activation === "requested") {
      while (!engineExited) {
        try {
          await runStep(runId, "session.inbox.cancel", () => cancelStagedInput(engine, ref, engineGone.signal))
          const state = await runStep(runId, "session.inbox.probe", () => probeStagedInput(engine, ref, engineGone.signal), probeOutcome)
          if (state.kind === "pending") { await pause(200, engineGone.signal); continue }
          if (state.kind === "delivered") {
            await runStep(runId, "session.interrupt", () => engine.session.interrupt({ sessionID: ref.sessionID }, { signal: engineGone.signal }))
            await runStep(runId, "session.wait", () => engine.experimental.session.wait({ sessionID: ref.sessionID }, { signal: engineGone.signal }))
            const result = await runStep(runId, "session.messages", () => readAutomationTurnResult(engine, ref, engineGone.signal), resultOutcome).catch(() => undefined)
            if (result?.settled && result.outcome === "succeeded") return okRecord(task, { at, runId, association, durationMs: duration() }, result.reply)
          }
          return endedRecord(task, { at, runId, association, durationMs: duration() }, endRequest!, interrupted)
        } catch {
          await pause(1_000, engineGone.signal)
        }
      }
    }
    if (!engineExited) return await endBeforeActivation(engine, ref)
    return endedRecord(task, { at, runId, association, durationMs: duration(), stage }, "engine-exit", interrupted)
  }

  /** 唤起之后通道断开:运行位继续占着(引擎上可能还在跑),等恢复、停止或时限。 */
  async function holdUntilReachable(engine: EngineClient, ref: StagedInputRef): Promise<AutomationRunRecord> {
    while (!endRequest) {
      await pause(1_000, controller.signal)
      if (endRequest) break
      const placed = await locateStaged(engine, ref, controller.signal)
      if (placed === "absent") return { at, runId, status: "failed", durationMs: duration(), association, ...sessionTarget(ref.sessionID), summary: "原输入已不在引擎里,这次运行没有开始" }
      if (placed !== "unreachable") return await waitAndSettle(engine, ref)
    }
    return await endAfterActivation(engine, ref)
  }

  /** 等回合跑完并精确读结局;等待断开就重试(运行位不放),读结果读不到就记待确认并让出运行位。 */
  async function waitAndSettle(engine: EngineClient, ref: StagedInputRef): Promise<AutomationRunRecord> {
    while (true) {
      try {
        await runStep(runId, "session.wait", () => waitAutomationTurn(engine, ref.sessionID, controller.signal, (id, signal) => waitCloudRuns(engine, id, signal), (next) => setStage(next)))
        break
      } catch {
        if (endRequest) return await endAfterActivation(engine, ref)
        await pause(1_000, controller.signal)
        if (endRequest) return await endAfterActivation(engine, ref)
      }
    }
    await elicitation?.stop()
    setStage("result")
    let result: AutomationTurnResult | undefined
    for (let attempt = 0; attempt < RESULT_READ_ATTEMPTS && !result; attempt++) {
      try { result = await runStep(runId, "session.messages", () => readAutomationTurnResult(engine, ref, controller.signal), resultOutcome) }
      catch { if (endRequest) return await endAfterActivation(engine, ref); await pause(500, controller.signal) }
    }
    if (!result || !result.settled) return { at, runId, status: "unconfirmed", stage: "result", durationMs: duration(), association, ...sessionTarget(ref.sessionID) }
    if (result.outcome === "succeeded") return okRecord(task, { at, runId, association, durationMs: duration() }, result.reply)
    if (endRequest) return endedRecord(task, { at, runId, association, durationMs: duration() }, endRequest, interrupted)
    return await failedRecord(engine, undefined, result)
  }

  /** 已核实的失败结局:停在哪一步(拒绝 / 补充信息 / 内容审核)优先,否则用引擎记下的原因。 */
  async function failedRecord(engine: EngineClient, error: unknown, result?: Extract<AutomationTurnResult, { settled: true }>): Promise<AutomationRunRecord> {
    await elicitation?.stop()
    const sessionID = ref?.sessionID
    const denial = sessionID ? await readAutomationDenial(engine, sessionID, controller.signal) : undefined
    // 供应商在运行中途的内容安全审核:引擎把这一轮记成 `provider.content-filter`。
    const filtered = result?.errorType === "provider.content-filter"
    const blocked: AutomationRunBlock | undefined = moderated
      ? { kind: "moderation", stage: "send" }
      : denial
        ? { kind: "denied", reason: denial.reason, tool: denial.tool }
        : filtered
          ? { kind: "moderation", stage: "run" }
          : elicitation?.connector
            ? { kind: "elicitation", connector: elicitation.connector }
            : undefined
    const engineReason = result ? `engine turn ${result.outcome}${result.reason ? `: ${result.reason}` : ""}` : undefined
    const summary = blocked
      ? automationRunBlockCopy(blocked)
      : engineReason ?? (error instanceof Error ? error.message.slice(0, 300) : String(error).slice(0, 300))
    return {
      at,
      runId,
      status: "failed",
      durationMs: duration(),
      ...(association.sessionId ? { association } : {}),
      ...sessionTarget(sessionID),
      runDir: writeFailedRun(task, runId, at, sessionID, "failed", summary),
      summary,
      ...(blocked ? { blocked } : {}),
    }
  }
}

function waitCloudRuns(engine: EngineClient, sessionID: string, signal?: AbortSignal): Promise<boolean> {
  return waitForSessionCloudRuns(engine, sessionID, signal)
}

// ── 补核:按原 runId 只读核实待确认记录,撤回被放弃的原输入 ────────────────────────────────

const rechecks = new Map<string, Promise<AutomationRunRecord>>()

/** 「重新查看」:只核实原运行,不发新的提交;正在跑的那一次原样返回(过程状态由调度器发布)。 */
export async function recheckAutomationRun(taskId: string, runId: string): Promise<AutomationRecheckResult> {
  const task = getAutomation(taskId)
  const record = task?.history?.find((entry) => entry.runId === runId)
  if (!task || !record) return { ok: false, code: "automation-run-unknown", reason: "run not found" }
  return { ok: true, record: await recheckRecord(task, record, RECHECK_READY_MS) }
}

/** 启动、唤醒与每次运行结束后:把所有待确认 / 还要撤回原输入的记录各补核一次。 */
export async function recheckUnsettledRuns(): Promise<void> {
  for (const task of listAutomations()) {
    for (const record of task.history ?? []) {
      if (record.runId && (record.status === "unconfirmed" || record.stage)) await recheckRecord(task, record, undefined).catch(() => record)
    }
  }
}

/** `readyWithinMs`:「重新查看」不无限等引擎就绪(没就绪就原样返回);后台补核等到就绪为止。 */
function recheckRecord(task: AutomationTask, record: AutomationRunRecord, readyWithinMs: number | undefined): Promise<AutomationRunRecord> {
  const runId = record.runId!
  if (active?.runId === runId) return Promise.resolve(record)
  const running = rechecks.get(runId)
  if (running) return running
  const job = recheck(task, record, readyWithinMs).finally(() => rechecks.delete(runId))
  rechecks.set(runId, job)
  return job
}

const RECHECK_READY_MS = 10_000

async function recheck(task: AutomationTask, record: AutomationRunRecord, readyWithinMs: number | undefined): Promise<AutomationRunRecord> {
  if (record.status !== "unconfirmed" && !record.stage) return record
  const association = record.association
  const runId = record.runId!
  const base = { at: record.at, runId, ...(record.durationMs === undefined ? {} : { durationMs: record.durationMs }) }
  // 原输入从没发出去(没有会话或输入 ID):什么都不会执行,这次运行没有开始。
  if (!association?.sessionId || !association.promptId) {
    if (record.status !== "unconfirmed") return settleRecord(task, { ...record, stage: undefined })
    return settleRecord(task, { ...base, status: "failed", ...(association ? { association } : {}), reasonCode: "automation-run-not-ready" })
  }
  if (!awaitServer) return record
  const ready = awaitServer(association.directory).catch(() => undefined)
  const server = await (readyWithinMs === undefined ? ready : Promise.race([ready, scheduler.wait(readyWithinMs).then(() => undefined)]))
  if (!server) return record
  const engine = engineClient(server)
  const ref = { sessionID: association.sessionId, promptID: association.promptId }
  const signal = AbortSignal.timeout(RECHECK_READY_MS)
  const probe = () => runStep(runId, "session.inbox.probe", () => probeStagedInput(engine, ref, signal), probeOutcome).catch(() => undefined)
  let state = await probe()
  if (!state) return record
  if (state.kind === "pending") {
    // 被放弃的原输入:只读与撤回,不调任何会唤起执行的操作。撤回之后它不会再来(只发过一次 POST)。
    await runStep(runId, "session.inbox.cancel", () => cancelStagedInput(engine, ref, signal)).catch(() => {})
    state = await probe()
    if (!state || state.kind === "pending") return record
    unreceipted.delete(runId)
  }
  // 读不到、而它的 POST 还可能在这一代引擎里迟到:仍待确认(不占运行位,迟到也只会暂存)。
  if (state.kind === "absent" && unreceipted.has(runId)) return record
  unreceipted.delete(runId)
  if (record.status !== "unconfirmed") return settleRecord(task, { ...record, stage: undefined })
  if (state.kind === "absent") {
    const request = association.endRequest
    if (request) return settleRecord(task, endedRecord(task, { ...base, association }, request, undefined))
    return settleRecord(task, { ...base, status: "failed", association, ...sessionTarget(ref.sessionID), summary: "原输入没有送达引擎,这次运行没有开始" })
  }
  const result = await runStep(runId, "session.messages", () => readAutomationTurnResult(engine, ref, signal), resultOutcome).catch(() => undefined)
  if (!result?.settled) return record
  if (result.outcome === "succeeded") return settleRecord(task, okRecord(task, { ...base, association }, result.reply))
  if (association.endRequest) return settleRecord(task, endedRecord(task, { ...base, association }, association.endRequest, undefined))
  const summary = `engine turn ${result.outcome}${result.reason ? `: ${result.reason}` : ""}`
  return settleRecord(task, { ...base, status: "failed", association, ...sessionTarget(ref.sessionID), runDir: writeFailedRun(task, runId, record.at, ref.sessionID, "failed", summary), summary })
}
