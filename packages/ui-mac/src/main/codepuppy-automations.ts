import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
// 自动化任务存储(REQ-021 A1)——<current-environment-root>/automations/<id>.json + _state.json。
// 形制对齐 codepuppy-installs.ts(codepuppyGlobalRoot 同根、校验后原子写、坏文件跳过不清库)。
// 纯存储层:不含调度逻辑(automation-scheduler.ts)、不触达引擎。

import * as fs from "node:fs"
import * as path from "node:path"
import { randomUUID } from "node:crypto"
import type { AutomationGlobalState, AutomationRunRecord, AutomationStoreErrorCode, AutomationTask } from "../shared/automation-types"
import { AUTOMATION_DEFAULTS } from "../shared/automation-types"
import { isValidCron } from "../shared/automation-schedule"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"
import { getLogger } from "./logging"

const SAFE_ID = /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/

export function automationsRoot(): string {
  return layoutPaths(desktopUserDataPath()).automations
}

export function newAutomationId(): string {
  return `auto-${randomUUID().slice(0, 8)}`
}

/** 存储层拒绝:`code` 是结构槽(renderer 据它出当前语言的人话),`reason` 是只进日志的英文细节。 */
export type AutomationStoreRefusal = { code: AutomationStoreErrorCode; reason: string }

const refuse = (code: AutomationStoreErrorCode, reason: string): AutomationStoreRefusal => ({ code, reason })

/** 校验一个任务形状;返回 null = 合法,否则拒绝(loud;[#1001] 码进 UI,reason 进日志)。 */
export function validateAutomation(task: AutomationTask): AutomationStoreRefusal | null {
  if (!task || typeof task !== "object") return refuse("automation-invalid", "task must be an object")
  if (typeof task.id !== "string" || !SAFE_ID.test(task.id)) return refuse("automation-invalid", "invalid id")
  if (typeof task.name !== "string" || !task.name.trim() || task.name.length > 80) return refuse("automation-name-invalid", "invalid name")
  if (typeof task.prompt !== "string" || !task.prompt.trim() || task.prompt.length > 8000)
    return refuse("automation-prompt-invalid", "invalid prompt")
  if (!task.target || typeof task.target.projectDir !== "string" || !path.isAbsolute(task.target.projectDir))
    return refuse("automation-project-dir-invalid", "projectDir must be absolute")
  try {
    if (!fs.statSync(task.target.projectDir).isDirectory()) return refuse("automation-project-dir-invalid", "projectDir not a directory")
  } catch {
    return refuse("automation-project-dir-invalid", "projectDir not found")
  }
  // 本机运行一律用自动档助手(owner 2026-12-09),任务里没有档位一项。
  if (task.execution !== "local" && task.execution !== "cloud") return refuse("automation-invalid", "execution must be local | cloud")
  const s = task.schedule
  if (!s || typeof s !== "object") return refuse("automation-schedule-invalid", "invalid schedule")
  if (s.kind === "cron") {
    if (typeof s.expr !== "string" || !isValidCron(s.expr)) return refuse("automation-schedule-invalid", "invalid cron expression")
  } else if (s.kind === "interval") {
    if (typeof s.everyMinutes !== "number" || !Number.isFinite(s.everyMinutes)) return refuse("automation-schedule-invalid", "invalid interval")
    if (s.everyMinutes < 1)
      return refuse("automation-schedule-invalid", "interval must be positive minutes")
  } else if (s.kind === "once") {
    if (typeof s.at !== "string" || Number.isNaN(Date.parse(s.at))) return refuse("automation-schedule-invalid", "invalid once timestamp")
  } else {
    return refuse("automation-schedule-invalid", "invalid schedule kind")
  }
  const maxMin = task.budget?.maxDurationMin
  if (typeof maxMin !== "number" || maxMin < 1 || maxMin > 120) return refuse("automation-duration-invalid", "maxDurationMin must be 1-120")
  return null
}

function writeFileAtomic(file: string, data: string): void {
  writeLayerFile(file, data)
}

export function listAutomations(): AutomationTask[] {
  const root = automationsRoot()
  let entries: string[]
  try {
    entries = fs.readdirSync(root).filter((f) => f.endsWith(".json") && !f.startsWith("_"))
  } catch {
    return []
  }
  const out: AutomationTask[] = []
  for (const file of entries) {
    try {
      const parsed = JSON.parse(fs.readFileSync(path.join(root, file), "utf8")) as AutomationTask
      if (validateAutomation(parsed) === null) out.push(parsed)
      else getLogger().warn("codepuppy-automations: dropping invalid task file", file)
    } catch {
      getLogger().warn("codepuppy-automations: unreadable task file", file)
    }
  }
  return out.sort((a, b) => a.createdAt.localeCompare(b.createdAt))
}

export function getAutomation(id: string): AutomationTask | null {
  if (!SAFE_ID.test(id)) return null
  try {
    const parsed = JSON.parse(fs.readFileSync(path.join(automationsRoot(), `${id}.json`), "utf8")) as AutomationTask
    return validateAutomation(parsed) === null ? parsed : null
  } catch {
    return null
  }
}

export function saveAutomation(task: AutomationTask): { ok: true } | ({ ok: false } & AutomationStoreRefusal) {
  const invalid = validateAutomation(task)
  if (invalid) return { ok: false, ...invalid }
  try {
    fs.mkdirSync(automationsRoot(), { recursive: true, mode: 0o700 })
    writeFileAtomic(path.join(automationsRoot(), `${task.id}.json`), JSON.stringify(task, null, 2))
    return { ok: true }
  } catch (error) {
    return { ok: false, ...refuse("automation-storage-failed", error instanceof Error ? error.message : String(error)) }
  }
}

/**
 * 按 runId 原位合并一次运行记录(DESIGN-desktop-execution-feedback §4.1):同一次运行只有一条记录,开始、转待确认、
 * 结算与补核都更新这一条;已知终态不被待确认盖回去。读、改、写之间不等任何东西(与改动队列的约定相同,见 automation-ipc)。
 * 没有 runId 的记录(旧形状)照旧插在最前。返回合并前那一条、磁盘上此刻那一条与这次是否真的写进去;任务已删除返回 null。
 */
export function recordAutomationRun(
  taskId: string,
  record: AutomationRunRecord,
): { previous?: AutomationRunRecord; stored: AutomationRunRecord; written: boolean } | null {
  const task = getAutomation(taskId)
  if (!task) return null
  const history = [...(task.history ?? [])]
  const index = record.runId ? history.findIndex((entry) => entry.runId === record.runId) : -1
  const previous = index >= 0 ? history[index] : undefined
  if (previous && previous.status !== "unconfirmed" && record.status === "unconfirmed") return { previous, stored: previous, written: false }
  // 已观察到的故障随同一次运行保留:结算记录不带它时沿用磁盘上那一条的。
  if (index >= 0) history[index] = previous?.observed && !record.observed ? { ...record, observed: previous.observed } : record
  else history.unshift(record)
  task.history = history.slice(0, AUTOMATION_DEFAULTS.historyKeep)
  task.lastRun = task.history[0]
  const saved = saveAutomation(task)
  // 没写进去:磁盘上仍是合并前那一条(或没有),调用方据 written 决定发不发请求、发不发通知。
  if (!saved.ok) {
    getLogger().warn("automation: history write failed", saved.reason)
    return { ...(previous ? { previous } : {}), stored: previous ?? record, written: false }
  }
  return { ...(previous ? { previous } : {}), stored: record, written: true }
}

export function deleteAutomation(id: string): { ok: true } | { ok: false; reason: string } {
  if (!SAFE_ID.test(id)) return { ok: false, reason: "invalid id" }
  try {
    fs.rmSync(path.join(automationsRoot(), `${id}.json`), { force: true })
    return { ok: true }
  } catch (error) {
    return { ok: false, reason: error instanceof Error ? error.message : String(error) }
  }
}

// ── 全局态(暂停全部 + dailyRunCap 记账)────────────────────────────────────────────────────

const DEFAULT_STATE: AutomationGlobalState = { pausedAll: false, runCount: { date: "", count: 0 } }

function uncompensatedOf(value: unknown): Pick<AutomationGlobalState, "uncompensated"> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {}
  const marks = Object.entries(value).filter((entry): entry is [string, boolean] => typeof entry[1] === "boolean")
  return marks.length > 0 ? { uncompensated: Object.fromEntries(marks) } : {}
}

export function readAutomationState(): AutomationGlobalState {
  try {
    const parsed = JSON.parse(fs.readFileSync(path.join(automationsRoot(), "_state.json"), "utf8"))
    return {
      pausedAll: parsed.pausedAll === true,
      runCount:
        parsed.runCount && typeof parsed.runCount.date === "string" && typeof parsed.runCount.count === "number"
          ? parsed.runCount
          : { ...DEFAULT_STATE.runCount },
      ...uncompensatedOf(parsed.uncompensated),
    }
  } catch {
    return { ...DEFAULT_STATE, runCount: { ...DEFAULT_STATE.runCount } }
  }
}

export function writeAutomationState(state: AutomationGlobalState): void {
  try {
    fs.mkdirSync(automationsRoot(), { recursive: true, mode: 0o700 })
    writeFileAtomic(path.join(automationsRoot(), "_state.json"), JSON.stringify(state, null, 2))
  } catch (error) {
    getLogger().warn("codepuppy-automations: state write failed", error)
  }
}
