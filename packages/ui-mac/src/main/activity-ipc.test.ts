import { expect, test } from "bun:test"
import type { McpTaskView } from "@opencode/util/codepuppy-mcp-runtime"
import { mockElectron } from "../../test-component/electron-mock"

const handlers = new Map<string, (event: { sender: { id: number } }, ...args: unknown[]) => unknown>()
const sent: Array<{ channel: string; payload: unknown }> = []
mockElectron(() => ({
  ipcMain: { handle: (channel: string, fn: (event: { sender: { id: number } }, ...args: unknown[]) => unknown) => handlers.set(channel, fn) },
  BrowserWindow: { getAllWindows: () => [{ webContents: { id: 1, isDestroyed: () => false, send: (channel: string, payload: unknown) => sent.push({ channel, payload }) } }] },
}))
const { cloudRunActivity, connectMcpTaskActivity, createActivityHub, registerActivityIpc } = await import("./activity-ipc")

function fakeTimers() {
  const pending = new Set<() => void>()
  return {
    schedule: (fn: () => void) => {
      pending.add(fn)
      return () => pending.delete(fn)
    },
    flush: () => {
      for (const fn of [...pending]) {
        pending.delete(fn)
        fn()
      }
    },
  }
}

const task = (status: McpTaskView["status"], extra: Partial<McpTaskView> = {}): McpTaskView => ({
  owner: { serverKey: "srv", taskId: "t1", sessionID: "ses_1", messageID: "m", toolCallID: "c" },
  status,
  transport: "connected",
  cancelRequested: false,
  revision: 1,
  presentation: { title: "同步议题", serverName: "github", progress: { completed: 128, total: 300 } },
  ...extra,
})

test("snapshot then deltas: revisions increase, terminal items leave after retention so an idle hub is empty", async () => {
  const timers = fakeTimers()
  const hub = createActivityHub({ schedule: timers.schedule, retainMs: 1 })
  const deltas: number[] = []
  hub.subscribe((delta) => deltas.push(delta.revision))
  hub.upsert({ id: "a", kind: "runtime-download", title: "x", status: "running" }, () => ({ ok: true }))
  const first = hub.snapshot()
  expect(first.items.map((item) => [item.id, item.cancellable])).toEqual([["a", true]])
  hub.upsert({ id: "a", kind: "runtime-download", title: "x", status: "success" })
  expect(hub.snapshot().items[0]!.cancellable).toBe(false)
  expect(hub.snapshot().items[0]!.startedAt).toBe(first.items[0]!.startedAt)
  timers.flush()
  expect(hub.snapshot()).toEqual({ revision: 3, items: [] })
  expect(deltas).toEqual([1, 2, 3])
})

test("cancel forwards to the source's own cancel and refuses what the source cannot cancel", async () => {
  const hub = createActivityHub({ schedule: fakeTimers().schedule })
  let cancelled = 0
  hub.upsert({ id: "dl", kind: "artifact-download", title: "a.docx", status: "running" }, () => {
    cancelled += 1
    return { ok: true }
  })
  hub.upsert({ id: "plain", kind: "cloud-run", title: "run", status: "running" })
  expect(await hub.cancel("dl")).toEqual({ ok: true })
  expect(cancelled).toBe(1)
  expect(await hub.cancel("plain")).toEqual({ ok: false, code: "not-cancellable" })
  expect(await hub.cancel("missing")).toEqual({ ok: false, code: "not-found" })
  hub.upsert({ id: "boom", kind: "artifact-download", title: "b", status: "running" }, () => {
    throw new Error("disk gone")
  })
  expect(await hub.cancel("boom")).toEqual({ ok: false, code: "failed", message: "disk gone" })
})

test("cloud run projection: the seven job states and delivery fold into the display status", () => {
  const base = { directory: "/p", runId: "run_1", sessionID: "ses_9" }
  const status = (job: string, delivery: "pending" | "downloading" | "saved" | "failed" = "pending") =>
    cloudRunActivity({ ...base, job: { status: job as never }, delivery: { status: delivery } }).status
  expect(status("queued")).toBe("pending")
  expect(status("running")).toBe("running")
  expect(status("blocked")).toBe("warning")
  expect(status("cancelling")).toBe("pending")
  expect(status("completed", "downloading")).toBe("running")
  expect(status("completed", "saved")).toBe("success")
  expect(status("completed", "failed")).toBe("error")
  expect(status("failed")).toBe("error")
  expect(status("cancelled")).toBe("cancelled")
  expect(cloudRunActivity({ ...base, job: { status: "running" }, delivery: { status: "pending" } }).origin).toEqual({ directory: "/p", sessionID: "ses_9" })
})

// #2000:过去标题是 run id、失败写平台原因码(dispatch_dead / sha256_mismatch …)。
test("cloud run projection: the title names the task in plain words, never the run id; errors are plain sentences", () => {
  const base = { directory: "/p", runId: "run_01JABCDEF", sessionID: null }
  const item = (patch: Partial<Parameters<typeof cloudRunActivity>[0]>, kind?: string) =>
    cloudRunActivity({ ...base, job: { status: "running" }, delivery: { status: "pending" }, ...patch }, kind ? { kind } : {})
  expect(item({}).title).toBe("云端任务")
  expect(item({}, "research").title).toBe("调研")
  expect(item({}, "office-report").title).toBe("生成报告")
  expect(item({}, "some-new-kind").title).toBe("云端任务")
  expect(item({ job: { status: "failed", code: "dispatch_dead" } }).error).toBe("任务没能开始")
  expect(item({ job: { status: "failed", code: "account_wallet_insufficient" } }).error).toBe("钱包余额不够")
  expect(item({ job: { status: "failed", code: "worker_crashed_xyz" } }).error).toBe("任务没有完成")
  expect(item({ job: { status: "failed" } }).error).toBe("任务没有完成")
  expect(item({ job: { status: "completed" }, delivery: { status: "failed", failure: { scope: "verify", code: "sha256_mismatch" } } }).error).toBe("结果没能取回本机")
  expect(item({ job: { status: "completed" }, delivery: { status: "pending", failure: { scope: "download", code: "http_503" } } }).error).toBe("取回结果没成功，正在重试")
  expect(item({ job: { status: "running" } }).error).toBeUndefined()
})

test("MCP background tasks: in-flight snapshot, progress, origin, real cancel, and cleanup when the location closes", async () => {
  const hub = createActivityHub({ schedule: fakeTimers().schedule })
  let emit: (event: { type: string; directory?: string; task?: McpTaskView }) => void = () => {}
  const requests: unknown[] = []
  connectMcpTaskActivity({
    hub,
    runtime: () => ({ request: async <T,>(request: unknown) => (requests.push(request), undefined as T) }),
    onTaskChange: (listener) => ((emit = listener), () => {}),
  })
  emit({ type: "mcp.task.changed", directory: "/p", task: task("working") })
  const [item] = hub.snapshot().items
  // #2000:来源写连接器名(活动行据它用连接器的品牌标记)。
  expect(item).toMatchObject({ kind: "mcp-task", title: "同步议题", source: "github", status: "running", progress: { done: 128, total: 300, unit: "steps" }, origin: { directory: "/p", sessionID: "ses_1" }, cancellable: true })
  expect(await hub.cancel(item!.id)).toEqual({ ok: true })
  expect(requests).toEqual([{ op: "tasks.cancel", owner: task("working").owner }])
  emit({ type: "mcp.task.changed", directory: "/p", task: task("working", { cancelRequested: true }) })
  expect(hub.snapshot().items[0]).toMatchObject({ status: "pending", cancellable: false })
  emit({ type: "mcp.location.closed", directory: "/p" })
  expect(hub.snapshot().items).toEqual([])
})

// #2000 item 29 (owner 2026-12-09:「显示任务自己报的当前状态（推荐）」): while a task runs, its activity carries what the task itself
// says it is doing now, beside its done / total; a failure keeps its message as the error; a finished task says nothing more.
// Red on 6a7c948ce5: the task's own status message reached the activity only when it failed.
test("MCP background tasks: a running task's own status message rides with its progress; failures keep it as the error", () => {
  const hub = createActivityHub({ schedule: fakeTimers().schedule })
  let emit: (event: { type: string; directory?: string; task?: McpTaskView }) => void = () => {}
  connectMcpTaskActivity({ hub, runtime: () => undefined, onTaskChange: (listener) => ((emit = listener), () => {}) })
  emit({ type: "mcp.task.changed", directory: "/p", task: task("working", { statusMessage: "正在拉取第 3 页" }) })
  expect(hub.snapshot().items[0], "the running task's own status message did not reach the activity").toMatchObject({ status: "running", detail: "正在拉取第 3 页", progress: { done: 128, total: 300 } })
  expect(hub.snapshot().items[0]?.error).toBeUndefined()
  emit({ type: "mcp.task.changed", directory: "/p", task: task("input_required", { statusMessage: "等你选一个仓库", revision: 2 }) })
  expect(hub.snapshot().items[0]).toMatchObject({ status: "warning", detail: "等你选一个仓库" })
  emit({ type: "mcp.task.changed", directory: "/p", task: task("failed", { statusMessage: "仓库不存在", revision: 3 }) })
  expect(hub.snapshot().items[0]).toMatchObject({ status: "error", error: "仓库不存在" })
  expect(hub.snapshot().items[0]?.detail).toBeUndefined()
  emit({ type: "mcp.task.changed", directory: "/p", task: task("completed", { statusMessage: "完成", revision: 4 }) })
  expect(hub.snapshot().items[0]?.detail).toBeUndefined()
})

test("IPC: snapshot and cancel reach the hub; deltas are pushed to app windows only", async () => {
  const hub = createActivityHub({ schedule: fakeTimers().schedule })
  registerActivityIpc({ hub, isAppRenderer: (id) => id === 1 })
  hub.upsert({ id: "x", kind: "cloud-run", title: "run", status: "running" }, () => ({ ok: true }))
  expect(sent.at(-1)).toMatchObject({ channel: "activity-update", payload: { revision: 1, removed: [] } })
  expect((handlers.get("activity-snapshot")!({ sender: { id: 1 } }) as { items: unknown[] }).items).toHaveLength(1)
  expect(handlers.get("activity-snapshot")!({ sender: { id: 7 } })).toEqual({ revision: 0, items: [] })
  expect(await handlers.get("activity-cancel")!({ sender: { id: 1 } }, "x")).toEqual({ ok: true })
})
