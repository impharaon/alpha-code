// activity —— DESIGN-desktop-ux-standardization §4.6 / spec BR-06、AC-10:顶栏活动胶囊的唯一数据源。
// 汇聚四类来源(云任务交付、产物下载、运行环境下载、MCP 后台任务);每类由各自的宿主在发生变化时 `upsert`,
// 取消只转发给来源已有的取消口(不新设取消资格)。renderer 先取 `snapshot()` 再接带版本号的增量,版本号单调递增。
// 终态条目留存 `retainMs`(「最近完成」)后移除,于是空闲时快照为空、胶囊不占位。
import { BrowserWindow, ipcMain } from "electron"
import type { McpTaskView } from "@opencode/util/codepuppy-mcp-runtime"
import type { ActivityCancelResult, ActivityDelta, ActivityItem, ActivitySnapshot, Status } from "../shared/domain-services"
import type { CloudRunNote, CloudRunState } from "./cloud-run-tracker"

const TERMINAL: ReadonlySet<Status> = new Set(["success", "error", "cancelled"])

export type ActivityCancel = () => Promise<ActivityCancelResult> | ActivityCancelResult

export function createActivityHub(deps: {
  now?: () => number
  /** 终态条目留存时长(毫秒)。 */
  retainMs?: number
  schedule?: (fn: () => void, ms: number) => () => void
}) {
  const now = deps.now ?? Date.now
  const retainMs = deps.retainMs ?? 10 * 60_000
  const schedule = deps.schedule ?? ((fn, ms) => {
    const timer = setTimeout(fn, ms)
    timer.unref?.()
    return () => clearTimeout(timer)
  })
  const items = new Map<string, ActivityItem>()
  const cancels = new Map<string, ActivityCancel>()
  const expiries = new Map<string, () => void>()
  const listeners = new Set<(delta: ActivityDelta) => void>()
  let revision = 0

  const emit = (upserts: ActivityItem[], removed: string[]) => {
    revision += 1
    const delta = { revision, upserts, removed }
    for (const listener of listeners) listener(delta)
  }
  const clearExpiry = (id: string) => {
    expiries.get(id)?.()
    expiries.delete(id)
  }

  function remove(id: string) {
    clearExpiry(id)
    cancels.delete(id)
    if (!items.delete(id)) return
    emit([], [id])
  }

  /** 来源报告一条活动的最新事实。startedAt 取首次报告时刻;终态不可取消,并在留存期满后移除。 */
  function upsert(input: Omit<ActivityItem, "startedAt" | "updatedAt" | "cancellable"> & { startedAt?: number }, cancel?: ActivityCancel) {
    const previous = items.get(input.id)
    const terminal = TERMINAL.has(input.status)
    // 每次报告都带上来源此刻的取消口;不带 = 来源此刻不可取消。
    if (cancel && !terminal) cancels.set(input.id, cancel)
    else cancels.delete(input.id)
    const item: ActivityItem = {
      ...input,
      startedAt: previous?.startedAt ?? input.startedAt ?? now(),
      updatedAt: now(),
      cancellable: !terminal && cancels.has(input.id),
    }
    items.set(input.id, item)
    clearExpiry(input.id)
    if (terminal) expiries.set(input.id, schedule(() => remove(input.id), retainMs))
    emit([item], [])
    return item
  }

  return {
    upsert,
    remove,
    get: (id: string) => items.get(id),
    snapshot(): ActivitySnapshot {
      return { revision, items: [...items.values()] }
    },
    subscribe(listener: (delta: ActivityDelta) => void) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    async cancel(id: string): Promise<ActivityCancelResult> {
      const item = items.get(id)
      if (!item) return { ok: false, code: "not-found" }
      const cancel = cancels.get(id)
      if (!item.cancellable || !cancel) return { ok: false, code: "not-cancellable" }
      try {
        return await cancel()
      } catch (error) {
        return { ok: false, code: "failed", message: error instanceof Error ? error.message : String(error) }
      }
    },
  }
}

export type ActivityHub = ReturnType<typeof createActivityHub>

// ── 来源投影(纯函数,各宿主调用) ───────────────────────────────────────────

/** 云任务的名字:按平台回报的任务种类写人话;还不知道种类时就叫「云端任务」(run id 不给人看)。 */
const CLOUD_KIND_TITLE: Record<string, string> = {
  research: "调研",
  "code-review": "代码审查",
  docs: "写文档",
  "office-report": "生成报告",
  "data-analysis": "数据分析",
  bugfix: "修复问题",
  migration: "代码迁移",
  "video-understanding": "视频理解",
}

/** 任务失败的原因码 → 一句人话(同定制中心云端表单的说法);认不出的码一律「任务没有完成」。原码只进日志。 */
const CLOUD_JOB_ERROR: Record<string, string> = {
  "not-authenticated": "需要重新登录",
  unauthorized: "需要重新登录",
  account_allowance_exhausted: "会员额度已用完",
  account_wallet_insufficient: "钱包余额不够",
  account_suspended: "账户已被停用",
  pipeline_kind_retired: "这项云端功能已停用",
  dispatch_dead: "任务没能开始",
}

function cloudRunError(state: CloudRunState, status: Status): string | undefined {
  // 交付失败:任务在云端做完了,结果没能取回本机;还在自动重试时照实说在重试。
  if (state.delivery.failure) return state.delivery.status === "failed" ? "结果没能取回本机" : "取回结果没成功，正在重试"
  if (status !== "error") return undefined
  return (state.job.code && CLOUD_JOB_ERROR[state.job.code]) || "任务没有完成"
}

/** 云任务七态 + 交付态 → 显示状态。交付失败压过任务成功;任务进行中时显示进行中。 */
export function cloudRunActivity(state: CloudRunState, note: CloudRunNote = {}): Omit<ActivityItem, "startedAt" | "updatedAt" | "cancellable"> {
  const job = state.job.status
  const delivery = state.delivery.status
  const status: Status =
    job === "failed"
      ? "error"
      : job === "cancelled"
        ? "cancelled"
        : job === "completed"
          ? delivery === "saved" ? "success" : delivery === "failed" ? "error" : "running"
          : job === "blocked"
            ? "warning"
            : job === "queued" || job === "unknown" || job === "cancelling" ? "pending" : "running"
  const error = cloudRunError(state, status)
  return {
    id: `cloud-run:${state.directory}:${state.runId}`,
    kind: "cloud-run",
    title: (note.kind && CLOUD_KIND_TITLE[note.kind]) || "云端任务",
    status,
    origin: { directory: state.directory, ...(state.sessionID ? { sessionID: state.sessionID } : {}) },
    ...(error ? { error } : {}),
  }
}

/** 云任务在服务端还可以取消的状态(取消口 = 既有 cloud cancel)。 */
export function cloudRunCancellable(state: CloudRunState) {
  return state.job.status === "queued" || state.job.status === "running" || state.job.status === "blocked" || state.job.status === "unknown"
}

const MCP_STATUS: Record<McpTaskView["status"], Status> = {
  working: "running",
  input_required: "warning",
  completed: "success",
  failed: "error",
  cancelled: "cancelled",
}

export function mcpTaskActivityId(task: Pick<McpTaskView, "owner">) {
  return `mcp-task:${task.owner.serverKey}:${task.owner.taskId}`
}

/** MCP 后台任务(ADR-054)→ 活动条目。需要用户输入时用 warning 让胶囊提醒。 */
export function mcpTaskActivity(directory: string, task: McpTaskView): Omit<ActivityItem, "startedAt" | "updatedAt" | "cancellable"> {
  const progress = task.presentation.progress
  return {
    id: mcpTaskActivityId(task),
    kind: "mcp-task",
    title: task.presentation.title || task.presentation.serverName,
    source: task.presentation.serverName,
    status: task.cancelRequested && task.status === "working" ? "pending" : MCP_STATUS[task.status],
    ...(progress ? { progress: { done: progress.completed, total: progress.total, unit: "steps" as const } } : {}),
    origin: { directory, sessionID: task.owner.sessionID },
    ...(task.status === "failed" && task.statusMessage ? { error: task.statusMessage } : {}),
    // #2000 item 29:进行中(含等用户输入)时带上任务自己报的当前状态。
    ...((task.status === "working" || task.status === "input_required") && task.statusMessage ? { detail: task.statusMessage } : {}),
  }
}

/** 引擎一个 Location 关掉了:它的 MCP 任务不会再有消息,活动里不再显示。 */
export function removeLocationMcpTasks(hub: ActivityHub, directory: string) {
  for (const item of hub.snapshot().items) if (item.kind === "mcp-task" && item.origin?.directory === directory) hub.remove(item.id)
}

/** 进程内唯一的活动汇聚点(四类宿主写、IPC 读)。 */
export const activityHub = createActivityHub({})

export function registerActivityIpc(input: { hub?: ActivityHub; isAppRenderer: (id: number) => boolean }) {
  const hub = input.hub ?? activityHub
  hub.subscribe((delta) => {
    for (const win of BrowserWindow.getAllWindows())
      if (!win.webContents.isDestroyed() && input.isAppRenderer(win.webContents.id)) win.webContents.send("activity-update", delta)
  })
  ipcMain.handle("activity-snapshot", (event) => (input.isAppRenderer(event.sender.id) ? hub.snapshot() : { revision: 0, items: [] }))
  ipcMain.handle("activity-cancel", (event, id: unknown) =>
    input.isAppRenderer(event.sender.id) && typeof id === "string" && id ? hub.cancel(id) : ({ ok: false, code: "not-found" } as const),
  )
}

/**
 * MCP 后台任务进活动(design §10 ②):main 从 sidecar 起就收全部 `mcp.task.changed`,于是在途快照就在 hub 里,
 * 不需要再向引擎要一份跨会话清单。取消走既有 `tasks.cancel`(受理不等于结束,终态仍由后续事件给出)。
 */
export function connectMcpTaskActivity(input: {
  hub?: ActivityHub
  runtime: () => { request<T = unknown>(request: { op: "tasks.cancel"; owner: McpTaskView["owner"] }): Promise<T> } | undefined
  onTaskChange: (listener: (event: { type: string; directory?: string; task?: McpTaskView }) => void) => () => void
}) {
  const hub = input.hub ?? activityHub
  return input.onTaskChange((event) => {
    if (event.type === "mcp.task.changed" && event.task && event.directory) {
      const owner = event.task.owner
      hub.upsert(mcpTaskActivity(event.directory, event.task), event.task.cancelRequested ? undefined : async () => {
        const live = input.runtime()
        if (!live) return { ok: false, code: "failed", message: "The engine is not running." }
        return live.request({ op: "tasks.cancel", owner }).then(() => ({ ok: true as const }), (error: unknown) => ({ ok: false as const, code: "failed" as const, message: error instanceof Error ? error.message : String(error) }))
      })
    } else if (event.type === "mcp.location.closed" && event.directory) removeLocationMcpTasks(hub, event.directory)
    else if (event.type === "mcp.engine.stopped") for (const item of hub.snapshot().items) if (item.kind === "mcp-task") hub.remove(item.id)
  })
}
