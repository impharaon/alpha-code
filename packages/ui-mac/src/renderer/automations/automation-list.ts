// 自动化任务清单的唯一读者:左栏与主区共用这一份。读 main 的清单,随 automation-event 刷新;
// 云端任务换成平台上的真实启停与下次运行(U06)—— 本机调度器不排云端任务,main 清单里它们的
// 「下次运行」恒为空、开关只是本机记下的意图。
import { createSignal } from "solid-js"
import type { AutomationTask } from "../../shared/automation-types"

export type ListedTask = AutomationTask & {
  nextFireAt: number | null
  running: boolean
  /** 正在运行的这一次从何时开始(毫秒);没在跑时缺席。 */
  runningSince?: number | null
  /** 平台停用这条云端任务的原因(如连续失败);没停用或不是云端任务时缺席。 */
  cloudDisabledReason?: string | null
  /** 平台上这条云端定时任务此刻开着没有(回读到才有)。 */
  cloudEnabled?: boolean
}

/** 平台回读的一条云端定时任务(main 的 CloudScheduleView 里面板读的字段;next_fire_at 为毫秒)。 */
export type CloudScheduleState = { id: string; enabled: boolean; next_fire_at: number; disabled_reason: string | null }

/**
 * 云端任务显示平台上的真实状态:开关 = 平台是否开着,下次运行 = 平台排的那一次。
 * 「全部暂停」时平台那条是被暂停停住的,开关仍显示任务自己的启停(恢复后按它开回去)。
 * 平台上开着就照实写下次运行 —— 哪怕本机记着「全部暂停」(恢复做了一半没能改回去的那条,它真的在按时跑)。
 */
export function withCloudState(task: ListedTask, schedule: CloudScheduleState | undefined, pausedAll: boolean): ListedTask {
  if (task.execution !== "cloud" || !schedule) return task
  const enabled = pausedAll ? task.enabled : schedule.enabled
  return { ...task, enabled, cloudEnabled: schedule.enabled, nextFireAt: schedule.enabled ? schedule.next_fire_at : null, cloudDisabledReason: schedule.disabled_reason }
}

/** 这条任务此刻停着没有:云端任务以平台回读为准,其余按本机开关与「全部暂停」。 */
export function taskPaused(task: ListedTask, pausedAll: boolean): boolean {
  if (task.execution === "cloud" && task.cloudEnabled !== undefined) return !task.cloudEnabled
  return !task.enabled || pausedAll
}

const [tasks, setTasks] = createSignal<readonly ListedTask[]>([])
const [pausedAll, setPausedAll] = createSignal(false)
const [loginItem, setLoginItem] = createSignal(false)
const [status, setStatus] = createSignal<"loading" | "ready" | "error">("loading")
/**
 * 「全部暂停 / 全部恢复」做了一半、没能改回原状态的云端定时任务(平台定时任务 id → 平台上此刻开着没有):它们停在这次操作
 * 要的状态。平台回读成功之前按这个显示,不拿本机记着的「全部暂停」断言它已暂停;回读成功后以平台为准、清掉。
 */
const [unsettled, setUnsettled] = createSignal<ReadonlyMap<string, boolean>>(new Map())

/** 清单的只读视图。 */
export const automationList = { tasks, pausedAll, loginItem, status }

/** 记下一次「全部暂停 / 全部恢复」的结果:做成了 = 平台上都按这次的要求,之前记着的作废;没做成 = 记下没改回去的那几条。 */
export function notePauseAllResult(pause: boolean, result: { ok: boolean; uncompensated?: readonly string[] }): void {
  if (result.ok) return void setUnsettled(new Map())
  const ids = result.uncompensated ?? []
  if (ids.length > 0) setUnsettled((current) => new Map([...current, ...ids.map((id) => [id, !pause] as const)]))
}

/** 没改回去的那几条按它们在平台上被改成的样子显示(下次运行等回读)。 */
function withUnsettled(tasks: readonly ListedTask[]): readonly ListedTask[] {
  const marks = unsettled()
  if (marks.size === 0) return tasks
  return tasks.map((task) => {
    const enabled = task.execution === "cloud" && task.cloudScheduleId ? marks.get(task.cloudScheduleId) : undefined
    return enabled === undefined ? task : { ...task, cloudEnabled: enabled, nextFireAt: null }
  })
}

let generation = 0

/** 重读一次清单(有云端任务时连带回读平台状态、拉回错过的运行)。并发时以最后一次为准。 */
export async function refreshAutomations(): Promise<void> {
  const api = window.api.automations
  const mine = ++generation
  try {
    const listed = await api.list()
    if (mine !== generation) return
    setPausedAll(Boolean(listed.state.pausedAll))
    setLoginItem(listed.loginItem)
    setTasks(withUnsettled(listed.tasks))
    setStatus("ready")
    if (!listed.tasks.some((task) => task.execution === "cloud")) return
    const sync = await api.cloudSync()
    if (mine !== generation || !sync.schedules) return
    setUnsettled(new Map())
    const byId = new Map(sync.schedules.map((schedule) => [schedule.id, schedule]))
    const latest = "pulled" in sync.pulled && sync.pulled.pulled > 0 ? (await api.list()).tasks : listed.tasks
    if (mine !== generation) return
    setTasks(latest.map((task) => withCloudState(task, task.cloudScheduleId ? byId.get(task.cloudScheduleId) : undefined, Boolean(listed.state.pausedAll))))
  } catch {
    if (mine === generation) setStatus("error")
  }
}

let watchers = 0
let stopEvents: (() => void) | undefined

/** 开始跟随清单(挂载时调用,返回的函数在卸载时调用)。多处同时跟随只订阅一次。 */
export function watchAutomations(): () => void {
  if (watchers++ === 0) stopEvents = window.api.automations.onEvent(() => void refreshAutomations())
  void refreshAutomations()
  return () => {
    if (--watchers > 0) return
    stopEvents?.()
    stopEvents = undefined
  }
}
