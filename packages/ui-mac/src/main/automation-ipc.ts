// 自动化 IPC(REQ-021 A1)。薄 handler:CRUD 落 codepuppy-automations、变更后 rearm、
// 「登录时启动」走 app.set/getLoginItemSettings(A1.3 配套设置项)。校验在存储层(loud)。

import { app, ipcMain, type IpcMainInvokeEvent } from "electron"
import { getLogger } from "./logging"
import { ensureUserWorkspaceDir } from "./codepuppy-user-workspace"
import { applyAutomationEdit, rendererRunRecord, rendererTask, type AutomationEdit, type AutomationGlobalState, type AutomationTask } from "../shared/automation-types"
import {
  deleteAutomation,
  getAutomation,
  listAutomations,
  readAutomationState,
  saveAutomation,
  writeAutomationState,
} from "./codepuppy-automations"
import { automationActiveRun, automationRunningSince, getPlannedFireAt, isAutomationRunning, rearmAutomations, recheckAutomationRun, runAutomationNow, stopAutomationRun } from "./automation-scheduler"
import { llmParseAutomation } from "./automation-llm"
import {
  deleteCloudSchedule,
  listCloudSchedules,
  pullCloudScheduleRuns,
  setCloudScheduleEnabled,
  setCloudSchedulesEnabled,
  upsertCloudSchedule,
} from "./codepuppy-cloud-schedules"

/** U01:平台上那条云端定时任务该不该按时跑 —— 任务自己开着,且没有「全部暂停」。新建、开关、全部暂停都按这一条推。 */
const cloudShouldRun = (task: AutomationTask) => task.enabled && !readAutomationState().pausedAll

/**
 * 自动化的改动(保存、删除、开关、全部暂停 / 恢复)一个接一个做:每个都要等云端,前一个没做完就开始下一个,
 * 后者读到的是前者改之前的状态(全部暂停途中新建的云端任务读到「没暂停」就在平台上开着)。
 * 调度器与云端拉回写运行记录是同步的「读 → 叠加 → 写」,中间不等任何东西,不会插进这里某一步的中间;
 * 这里每一步等完云端、写盘之前再重读一次磁盘上的那条(storedFields),不拿等之前读的旧副本写回。
 */
let mutations: Promise<unknown> = Promise.resolve()
function withoutUncompensated(state: AutomationGlobalState): AutomationGlobalState {
  const { uncompensated: _settled, ...rest } = state
  return rest
}

function oneAtATime<T>(step: () => Promise<T>): Promise<T> {
  const run = mutations.then(step, step)
  mutations = run.catch(() => {})
  return run
}

/**
 * U02:编辑器只改它展示的那些字段。运行记录、启停与熔断态、创建时间以**写盘这一刻**磁盘上的为准 —— 编辑器开着时
 * 调度器可能又跑了一次(或熔断停用了),等云端的那几秒里也可能刚记下一次运行。
 */
function storedFields(task: AutomationTask): AutomationTask {
  const stored = getAutomation(task?.id)
  if (!stored) return task
  return { ...task, enabled: stored.enabled, disabledReason: stored.disabledReason, createdAt: stored.createdAt, lastRun: stored.lastRun, history: stored.history }
}

async function saveTask(task: AutomationTask) {
  // REQ-071/ADR-025 lazy 供给:目标是默认工作目录 ~/Alpha 时先建它,存储层「必须是目录」校验
  // 才能在全新机器上通过;其他路径 no-op(不代建任意目录,校验照旧 loud)。
  ensureUserWorkspaceDir(task?.target?.projectDir)
  // A3(REQ-025):云档 = 先注册/更新 B schedule(失败不落盘,loud);本地档若此前是云档,先删 B 侧。
  const prev = getAutomation(task?.id)
  const wasCloud = !!prev?.cloudScheduleId
  if (task?.execution === "cloud") {
    // 新注册的那条按「该不该跑」开或停;已在平台上的那条,编辑不动它的开 / 停(upsertCloudSchedule)。
    const up = await upsertCloudSchedule({ ...storedFields(task), cloudScheduleId: prev?.cloudScheduleId, enabled: cloudShouldRun(storedFields(task)) })
    // [#969] `code` 是承重接线:renderer 唯一有 i18n 的那一层据它选文案。丢掉这个槽 ⇒
    // 面板永远走回落 ⇒ 用户照旧读到「云端注册失败:schedule_limit_reached」。
    if (!up.ok) return { ok: false as const, reason: up.reason, code: up.code, netLayer: up.netLayer }
    const res = saveAutomation({ ...storedFields(task), cloudScheduleId: up.scheduleId })
    if (!res.ok && !wasCloud) {
      // codex H2:B 注册成功但本地落盘失败 → 补偿删除,不留孤儿 schedule(否则离线持续触发且本地不可管)。
      void deleteCloudSchedule(up.scheduleId).then((d) => {
        if (!d.ok) getLogger().error(`automations: ORPHAN cloud schedule ${up.scheduleId} — local save failed AND compensating delete failed (${d.reason})`)
      })
      // [#1001] 面板读 `code`(本机失败的本地结构码)出人话;reason 只进日志,不再拼给用户看。
      return { ok: false as const, reason: `${res.reason}(云端注册已回滚)`, code: res.code }
    }
    if (res.ok) rearmAutomations()
    return res
  }
  let next = task
  if (prev?.cloudScheduleId) {
    const del = await deleteCloudSchedule(prev.cloudScheduleId)
    // [#969] 「云档改本地」这一跳的失败也走 automations-save 的返回值 → 面板同一行错误。它与上面的注册失败
    // 是同一个用户可观察面,所以同样带 code。
    if (!del.ok) return { ok: false as const, reason: del.reason, code: del.code, netLayer: del.netLayer }
    next = { ...task, cloudScheduleId: undefined }
  }
  const res = saveAutomation(storedFields(next))
  if (res.ok) rearmAutomations()
  return res
}

export function registerAutomationIpcHandlers() {
  ipcMain.handle("automations-list", () => ({
    tasks: listAutomations().map((t) => ({
      ...rendererTask(t),
      nextFireAt: getPlannedFireAt(t.id),
      running: isAutomationRunning(t.id),
      runningSince: automationRunningSince(t.id),
      activeRun: automationActiveRun(t.id),
    })),
    state: readAutomationState(),
    loginItem: app.getLoginItemSettings().openAtLogin,
  }))

  ipcMain.handle("automations-save", (_e: IpcMainInvokeEvent, task: AutomationTask) => oneAtATime(() => saveTask(task)))

  // 任务详情逐行保存:轮到这一件时才读磁盘上的那条、叠上这一行的改动(前一件改动已经写盘)。
  ipcMain.handle("automations-edit", (_e: IpcMainInvokeEvent, id: string, edit: AutomationEdit) =>
    oneAtATime(async () => {
      const stored = getAutomation(id)
      if (!stored) return { ok: false as const, reason: "not found" }
      return saveTask(applyAutomationEdit(stored, edit))
    }),
  )

  ipcMain.handle("automations-delete", (_e: IpcMainInvokeEvent, id: string) =>
    oneAtATime(async () => {
      const prev = getAutomation(id)
      if (prev?.cloudScheduleId) {
        const del = await deleteCloudSchedule(prev.cloudScheduleId)
        // 云侧删不掉不静默(否则离线幽灵触发)。[#994] `code` 是承重接线:面板据它给删除失败的提示选人话。
        if (!del.ok) return { ok: false as const, reason: del.reason, code: del.code, netLayer: del.netLayer }
      }
      const res = deleteAutomation(id)
      if (res.ok) rearmAutomations()
      return res
    }),
  )

  ipcMain.handle("automations-toggle", (_e: IpcMainInvokeEvent, id: string, enabled: boolean) =>
    oneAtATime(async () => {
      const task = getAutomation(id)
      if (!task) return { ok: false as const, reason: "not found" }
      const on = enabled === true
      if (task.cloudScheduleId) {
        const r = await setCloudScheduleEnabled(task.cloudScheduleId, on && !readAutomationState().pausedAll)
        // [#994] 云端没停掉/没开起来 ⇒ 不落盘(本地开关态保持),`code` 交面板给提示选人话。
        if (!r.ok) return { ok: false as const, reason: r.reason, code: r.code, netLayer: r.netLayer }
      }
      // 等云端时可能刚记下一次运行:重读再改开关。
      const fresh = getAutomation(id)
      if (!fresh) return { ok: false as const, reason: "not found" }
      fresh.enabled = on
      if (on) delete fresh.disabledReason // A2:手动重新启用 = 清熔断态
      const res = saveAutomation(fresh)
      if (res.ok) rearmAutomations()
      return res
    }),
  )

  ipcMain.handle("automations-pause-all", (_e: IpcMainInvokeEvent, paused: boolean) =>
    oneAtATime(async () => {
      const pause = paused === true
      // U01:云端定时任务在平台上按时跑,本机调度器管不到 ⇒ 暂停 / 恢复也要推到平台。云端没改成 ⇒
      // 不落本机暂停态(开关回到原位),`code` 交面板说原因;没能改回原状态的那几条(uncompensated)
      // 一并交回 —— 它们在平台上的真实开 / 停由清单回读照实显示。
      const cloud = await setCloudSchedulesEnabled(
        listAutomations().flatMap((t) => (t.enabled && t.cloudScheduleId ? [t.cloudScheduleId] : [])),
        !pause,
      )
      // 没改回去的那几条记进本机状态(重启后仍在):平台回读成功之前,界面按它们在平台上的真实开 / 停显示。
      if (!cloud.ok) {
        if (cloud.uncompensated.length > 0) {
          const state = readAutomationState()
          const marks = Object.fromEntries(cloud.uncompensated.map((id) => [id, !pause] as const))
          writeAutomationState({ ...state, uncompensated: { ...state.uncompensated, ...marks } })
        }
        return { ok: false as const, reason: cloud.reason, code: cloud.code, netLayer: cloud.netLayer, uncompensated: cloud.uncompensated }
      }
      writeAutomationState(withoutUncompensated({ ...readAutomationState(), pausedAll: pause }))
      rearmAutomations()
      return { ok: true as const }
    }),
  )

  // A3(REQ-025):云侧状态回读(熔断/停用原因)+ 错过 run 拉回;离线返回 null/error,UI 保持本地态。
  // 回读与全部暂停 / 恢复排在同一条队列里:回读成功 ⇒ 平台上的真实开 / 停已照实可见,清掉没改回去的记账;
  // 排队保证较早发起的一次回读不会清掉之后那次全部暂停 / 恢复才记下的条目。
  ipcMain.handle("automations-cloud-sync", async () => {
    const schedules = await oneAtATime(async () => {
      const listed = await listCloudSchedules()
      if (listed) {
        const state = readAutomationState()
        if (state.uncompensated) writeAutomationState(withoutUncompensated(state))
      }
      return listed
    })
    const pulled = await pullCloudScheduleRuns()
    return { schedules, pulled }
  })

  // A2(REQ-024):手动立即运行(不改 next-fire;占并发位;计日 cap)。
  ipcMain.handle("automations-run-now", (_e: IpcMainInvokeEvent, id: string) => runAutomationNow(String(id)))

  // 「停止本次」:只停这条任务此刻在本机、runId 对得上的那一次运行;结果随 run-finished 事件回到界面。
  ipcMain.handle("automations-stop", (_e: IpcMainInvokeEvent, id: string, runId: string) => stopAutomationRun(String(id), String(runId)))

  // 「重新查看」:按原 runId 只读补核这次运行(不发新的提交);「重新运行」仍走 automations-run-now。
  ipcMain.handle("automations-recheck", async (_e: IpcMainInvokeEvent, id: string, runId: string) => {
    const result = await recheckAutomationRun(String(id), String(runId))
    return result.ok ? { ok: true as const, record: rendererRunRecord(result.record) } : result
  })

  // A2(REQ-024):LLM 辅助解析(规则解析失败时的兜底;临时会话一次抽取后删除)。
  ipcMain.handle("automations-nl-llm", (_e: IpcMainInvokeEvent, text: string, projectDir: string) =>
    llmParseAutomation(String(text ?? ""), String(projectDir ?? "")),
  )

  // 「登录时启动」:应用未运行不执行(诚实边界)→ 给用户把 app 挂开机自启的开关。
  ipcMain.handle("automations-login-item", (_e: IpcMainInvokeEvent, open?: boolean) => {
    if (typeof open === "boolean") app.setLoginItemSettings({ openAtLogin: open })
    return { openAtLogin: app.getLoginItemSettings().openAtLogin }
  })
}
