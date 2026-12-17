// 本机自动化一次运行的快照与记录构造(DESIGN-desktop-execution-feedback §4.1):调度器结算与补核共用这一份,
// 每一次写入都落在取槽时的原项目原 run 目录,用当时的输入。

import { join } from "node:path"
import type { AutomationObservationStage, AutomationRunRecord, AutomationTask, LocalRunAssociation } from "../shared/automation-types"
import { readRunFile, writeRunFiles } from "./codepuppy-workdir"
import { saveVisibleOutputs } from "./codepuppy-user-workspace"
import { getLogger } from "./logging"

export type EndRequest = NonNullable<LocalRunAssociation["endRequest"]>

/**
 * 取槽时的本次快照(DESIGN §4.1「触发时刻、项目与输入是本次快照」):这次运行之后的每一次写入(结算、补核)都写进原项目的
 * 原 run 目录、用当时的输入,任务后来改了项目或指令也不跟着变。
 */
export type RunSnapshot = { taskId: string; directory: string; name?: string; schedule?: AutomationTask["schedule"]; prompt?: string; maxDurationMin?: number }

export const snapshotOf = (task: AutomationTask): RunSnapshot => ({
  taskId: task.id,
  directory: task.target.projectDir,
  name: task.name,
  schedule: task.schedule,
  prompt: task.prompt,
  maxDurationMin: task.budget.maxDurationMin,
})

const snapshotFields = (snap: RunSnapshot) => ({ taskId: snap.taskId, name: snap.name, schedule: snap.schedule, prompt: snap.prompt, maxDurationMin: snap.maxDurationMin })

/** 补核用的快照:原 run 目录里暂存时写下的 status.json;读不到只用原目录与任务 ID,不拿改过的任务补。 */
export function recordedSnapshot(taskId: string, directory: string, runId: string): RunSnapshot {
  let saved: Partial<RunSnapshot> = {}
  try { saved = JSON.parse(readRunFile(directory, runId, "status.json") ?? "{}") as Partial<RunSnapshot> } catch {}
  return {
    taskId,
    directory,
    ...(typeof saved.name === "string" ? { name: saved.name } : {}),
    ...(saved.schedule && typeof saved.schedule === "object" ? { schedule: saved.schedule } : {}),
    ...(typeof saved.prompt === "string" ? { prompt: saved.prompt } : {}),
    ...(typeof saved.maxDurationMin === "number" ? { maxDurationMin: saved.maxDurationMin } : {}),
  }
}

/** 暂存之前先在原 run 目录留下本次快照(运行留痕从这里开始,补核读它)。 */
export function writeStagedRun(snap: RunSnapshot, runId: string, at: string) {
  const saved = writeRunFiles(snap.directory, runId, { "status.json": JSON.stringify({ ...snapshotFields(snap), runId, at, status: "unconfirmed" }, null, 2) })
  if (!saved.ok) getLogger().warn("automation: run dir write failed", saved.reason)
}

function writeOkRun(snap: RunSnapshot, runId: string, at: string, sessionID: string, reply: string) {
  const directory = snap.directory
  const saved = writeRunFiles(directory, runId, {
    "report.md": reply || "(空回复)",
    "status.json": JSON.stringify({ ...snapshotFields(snap), runId, sessionID, at, finishedAt: new Date().toISOString(), status: "ok" }, null, 2),
  })
  if (!saved.ok) getLogger().warn("automation: run dir write failed", saved.reason)
  // REQ-071/ADR-025:目标 = ~/Alpha 的任务,把 report.md 镜像到可见区 Outputs(best-effort)。
  if (saved.ok) saveVisibleOutputs(directory, runId, [{ name: "report.md", from: join(saved.dir, "report.md") }])
  return saved.ok ? saved.dir : undefined
}

export function writeFailedRun(snap: RunSnapshot, runId: string, at: string, sessionID: string | undefined, status: string, error: string) {
  // 失败也留痕(best-effort):status.json 进原 run 目录,方便详情页回溯。
  const saved = writeRunFiles(snap.directory, runId, {
    "status.json": JSON.stringify({ ...snapshotFields(snap), runId, sessionID, at, finishedAt: new Date().toISOString(), status, error }, null, 2),
  })
  return saved.ok ? saved.dir : undefined
}

export const sessionTarget = (sessionID: string | undefined) =>
  sessionID ? { target: { kind: "local-session" as const, engine: "interactive" as const, sessionID } } : {}

export function okRecord(snap: RunSnapshot, base: { at: string; runId: string; association: LocalRunAssociation; durationMs?: number }, reply: string): AutomationRunRecord {
  const sessionID = base.association.sessionId!
  const firstLine = reply.split("\n").find((l) => l.trim()) ?? ""
  return {
    at: base.at,
    runId: base.runId,
    status: "ok",
    ...(base.durationMs === undefined ? {} : { durationMs: base.durationMs }),
    association: base.association,
    ...sessionTarget(sessionID),
    runDir: writeOkRun(snap, base.runId, base.at, sessionID, reply),
    summary: firstLine.slice(0, 120),
  }
}

/** 停止 / 时限 / 换代收尾后的终态:原因各自保留(BR-02)。 */
export function endedRecord(
  snap: RunSnapshot,
  base: { at: string; runId: string; association: LocalRunAssociation; durationMs?: number; stage?: AutomationObservationStage },
  request: EndRequest,
  interrupted: string | undefined,
): AutomationRunRecord {
  const status = request === "user-stop" ? "stopped" : request === "deadline" ? "timeout" : "failed"
  const summary = request === "user-stop" ? "已手动停止" : request === "deadline" ? (snap.maxDurationMin === undefined ? "超过单次最长运行时间,已中断" : `超过 ${snap.maxDurationMin} 分钟,已中断`) : (interrupted ?? "主引擎已重启，本次任务已中断。")
  const sessionID = base.association.sessionId
  return {
    at: base.at,
    runId: base.runId,
    status,
    ...(base.durationMs === undefined ? {} : { durationMs: base.durationMs }),
    association: base.association,
    ...(base.stage ? { stage: base.stage } : {}),
    ...sessionTarget(sessionID),
    runDir: writeFailedRun(snap, base.runId, base.at, sessionID, status, summary),
    summary,
  }
}
