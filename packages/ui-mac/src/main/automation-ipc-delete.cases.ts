import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
// [#963] 自动化 IPC 的云端腿 —— 走**生产 handler** 的用户可观察判据。
//
// 链条:automations-delete / automations-save(automation-ipc.ts 里由 `ipcMain.handle` 真实注册的
// 那两个 handler)→ upsert/deleteCloudSchedule(codepuppy-cloud-schedules.ts,真模块)→ 本地 authed()
// → fetch。codepuppy-automations 也是真模块(codepuppy-installs 钉到临时目录),「本地那条真的没了 / 还在」
// 按磁盘文件判,不走被测模块自己的读取器。
//
// 六条判据(同一判据的不同用例用不同字面量,防「恰好等于可硬编码常量」):
//   ① 云端已无该定时任务(404 无码)⇒ app 删自动化成功,本地那条真的没了;
//   ② 平台给 404 补上分类码 ⇒ 仍然删得掉 —— `#963` 存在的理由:幂等不再寄生在错误字符串上。
//      把 deleteCloudSchedule 改回比字符串(`r.error !== "http-404"`),这一条当场红;
//   ③ 403(带码)⇒ 不删本地(否则离线幽灵触发,automation-ipc.ts 注释点名要防);
//   ④ 503(无码)⇒ 不删本地,呈现保持 http-503 fail-closed(不猜码)。
//   [#969] 新增两条,守的是**从 main 到 renderer 之间那一跳**:
//   ⑤ 云档保存被平台拒绝 ⇒ `automations-save` 的返回对象必须带**结构槽** `code`;
//   ⑥ 云档改本地、云端删除被拒 ⇒ 同一个 `automations-save` 的返回对象也必须带 `code`。
//      这两条落在真 handler 上是**故意的**:renderer 侧的组件闸门在 preload 边界桩掉
//      `window.api.automations.save`,结构上加载不到这个文件;只断 upsert/delete 函数本身
//      又绕开了 handler。漏改 automation-ipc.ts 的透传 ⇒ `r.code` 恒 undefined、面板永远走
//      回落、用户照旧读到裸码,而两端的判据都能全绿 —— 这一跳是那条链上唯一无判据的一环。
//
//   [#994] 新增一条,守开关那一跳:
//   ⑦ 开关时云端状态更新被拒 ⇒ `automations-toggle` 的返回对象带 `code`,本地开关态不变;
//      ③④ 两条同时改断「`automations-delete` 的返回带 code」。
//   [#1001] 新增两条,守保存时**本机**失败的那一跳(过去这两条原样把英文串 / 半英半中拼接交给面板):
//   ⑧ 本地档保存、本机校验不过 ⇒ `automations-save` 返回本地结构码;
//   ⑨ 云端注册成功但本机保存失败 ⇒ 同样返回本地结构码,补偿删除照发。
//
// mock.module 会污染同进程其它测试文件 ⇒ 真断言放这里,由 subprocess-cases.test.ts
// 在隔离子进程里跑(codepuppy-cloud-schedules.cases.ts 同款)。
import { expect, mock, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import { join } from "node:path"
import type { AutomationTask } from "../shared/automation-types"

const BASE = "https://cloud.invalid"
const ROOT = fs.mkdtempSync(join(os.tmpdir(), "codepuppy-963-"))
configureUserDataPath(ROOT)

const handlers = new Map<string, (...args: unknown[]) => unknown>()

mock.module("electron", () => ({
  app: {
    getLoginItemSettings: () => ({ openAtLogin: false }),
    setLoginItemSettings: () => {},
  },
  ipcMain: {
    handle: (channel: string, handler: (...args: unknown[]) => unknown) => {
      handlers.set(channel, handler)
    },
  },
}))
mock.module("./logging", () => ({ getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }) }))
// 真 codepuppy-automations,存储根钉到本测试的临时目录 —— 「本地删没删」是真实文件系统事实。
mock.module("./codepuppy-installs", () => ({ codepuppyGlobalRoot: () => ROOT }))
mock.module("./codepuppy-user-workspace", () => ({ ensureUserWorkspaceDir: () => {}, mirrorRunArtifacts: () => {} }))
mock.module("./automation-scheduler", () => ({
  automationRunningSince: () => null,
  automationActiveRun: () => null,
  stopAutomationRun: () => ({ ok: false, code: "automation-stop-not-running", reason: "unused" }),
  // 补核原样回磁盘上那一条(未投影):IPC 出口自己负责去掉不可交互的目标。
  recheckAutomationRun: async (id: string, runId: string) => {
    const record = auto.getAutomation(id)?.history?.find((entry) => entry.runId === runId)
    return record ? { ok: true, record } : { ok: false, code: "automation-run-unknown", reason: "unused" }
  },
  getPlannedFireAt: () => null,
  isAutomationRunning: () => false,
  rearmAutomations: () => {},
  runAutomationNow: () => ({ ok: false, reason: "unused" }),
}))
mock.module("./automation-llm", () => ({ llmParseAutomation: async () => ({ ok: false, reason: "unused" }) }))
mock.module("./codepuppy-auth", () => ({ getAccessToken: () => "tok.cloud.dispatch" }))
mock.module("./codepuppy-endpoints", () => ({ resolveEndpoints: () => ({ cloud: BASE }) }))
mock.module("./store", () => ({ getStore: () => ({ get: () => 0, set: () => {} }) }))
mock.module("./codepuppy-workdir", () => ({ saveCloudRun: async () => ({ ok: false, reason: "unused" }) }))
mock.module("./artifact-service", () => ({ finalizeArtifactWithQuota: () => ({ ok: true }), registerDownloadedArtifact: () => {}, registeredArtifactNameOwner: () => undefined }))
mock.module("./codepuppy-cloud-jobs", () => ({
  downloadCloudArtifactTo: async () => ({ ok: false, error: "unused" }),
  getCloudJobStatus: async () => ({ error: "unused" }),
  listCloudArtifacts: async () => ({ error: "unused" }),
}))

/** 每次出网的 (method, path);响应从队列取,空队列 = 500 兜底(测试必须显式排响应)。 */
const wire: Array<{ method: string; path: string }> = []
/** 写请求的正文(U01 判平台那条被设成停还是开)。 */
const sent: Array<{ method: string; path: string; body: unknown }> = []
/** `during`:请求到了、回话之前做的事(在等平台的那几秒里记下一次运行,或一直等到测试放行)。 */
const responses: Array<{ status: number; body: string; during?: () => unknown }> = []

globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
  wire.push({ method: init?.method ?? "GET", path: new URL(typeof input === "string" ? input : input.toString()).pathname })
  if (typeof init?.body === "string")
    sent.push({ method: init.method ?? "GET", path: new URL(typeof input === "string" ? input : input.toString()).pathname, body: JSON.parse(init.body) })
  const next = responses.shift() ?? { status: 500, body: JSON.stringify({ error: "unqueued response" }) }
  await next.during?.()
  return new Response(next.body, { status: next.status })
}) as typeof fetch

// electron 的 mock 必须先于任何会牵出它的 import(CLAUDE.md《本机验证陷阱》)。
const ipc = await import("./automation-ipc")
const auto = await import("./codepuppy-automations")
ipc.registerAutomationIpcHandlers()

const invoke = (channel: string, ...args: unknown[]) => {
  const handler = handlers.get(channel)
  if (!handler) throw new Error(`no handler registered for ${channel}`)
  return handler(null as never, ...args)
}

function taskOf(id: string, overrides: Partial<AutomationTask> = {}): AutomationTask {
  return {
    id,
    name: "Daily research",
    nlText: "daily",
    schedule: { kind: "cron", expr: "0 9 * * *" },
    target: { projectDir: ROOT },
    prompt: "Research release notes",
    execution: "cloud",
    budget: { maxDurationMin: 15 },
    overlapPolicy: "skip",
    catchUpPolicy: "skip",
    notify: { system: true },
    enabled: true,
    createdAt: "2026-07-22T00:00:00.000Z",
    ...overrides,
  }
}

function seed(id: string, cloudScheduleId: string): void {
  const w = auto.saveAutomation(taskOf(id, { cloudScheduleId }))
  if (!w.ok) throw new Error(`seed failed: ${w.reason}`)
}

const onDisk = (id: string): boolean => fs.existsSync(join(ROOT, "state", "automations", `${id}.json`))

test("云端已无该定时任务(404 无码)⇒ app 里删自动化成功,本地那条真的没了", async () => {
  wire.length = 0
  seed("auto-del-nocode", "sched_gone_1")
  responses.push({ status: 404, body: JSON.stringify({ error: "schedule not found" }) })

  expect(await invoke("automations-delete", "auto-del-nocode")).toEqual({ ok: true })
  expect(onDisk("auto-del-nocode")).toBe(false)
  expect(wire).toEqual([{ method: "DELETE", path: "/v1/cloud/schedules/sched_gone_1" }])
})

test("平台给 404 补上分类码 ⇒ 仍然删得掉(#963 存在的理由:幂等不再比错误字符串)", async () => {
  wire.length = 0
  seed("auto-del-coded", "sched_gone_2")
  responses.push({ status: 404, body: JSON.stringify({ error: "no such schedule row", code: "schedule_not_found" }) })

  expect(await invoke("automations-delete", "auto-del-coded")).toEqual({ ok: true })
  expect(onDisk("auto-del-coded")).toBe(false)
  expect(wire).toEqual([{ method: "DELETE", path: "/v1/cloud/schedules/sched_gone_2" }])
})

// [#969] 注意:`tenant_forbidden` 是**合成夹具码,平台不产出** —— schedule 面的 403 今天是
// `{error:"forbidden"}` 无码(ap routes/cloud-schedules.ts:53)。这条用例守的是「带码的 403
// 也不删本地」这条与码的字面量无关的性质,故 `#963` 的原夹具保留;别拿这一行反推平台契约。
test("云端删除因别的原因失败(403 带码)⇒ 不删本地,不留离线幽灵触发", async () => {
  wire.length = 0
  seed("auto-keep-403", "sched_live_3")
  responses.push({ status: 403, body: JSON.stringify({ error: "tenant mismatch for this schedule", code: "tenant_forbidden" }) })

  // [#994] 返回必须带结构槽 code —— 面板据它给删除失败的提示选人话。
  expect(await invoke("automations-delete", "auto-keep-403")).toEqual({
    ok: false,
    reason: "云端删除失败:tenant_forbidden",
    code: "tenant_forbidden",
  })
  expect(onDisk("auto-keep-403")).toBe(true)
})

test("云端删除 503(无码)⇒ 不删本地,呈现保持 http-503(fail-closed 不猜码)", async () => {
  wire.length = 0
  seed("auto-keep-503", "sched_live_4")
  responses.push({ status: 503, body: JSON.stringify({ error: "upstream unavailable" }) })

  // [#994] 面板的 `remove()` 现在读返回值、据 code 弹出删除失败的提示 ⇒ 这条腿必须带 code。
  expect(await invoke("automations-delete", "auto-keep-503")).toEqual({
    ok: false,
    reason: "云端删除失败:http-503",
    code: "http-503",
  })
  expect(onDisk("auto-keep-503")).toBe(true)
})

// ── [#969] 从 main 到 renderer 之间那一跳(automations-save 的两条云端腿)────────────────

test("[#969] 云档保存被平台按分类码拒绝 ⇒ automations-save 的返回带结构槽 code,本地未落盘", async () => {
  wire.length = 0
  // 平台今天真实的 wire body(ap#329 之后):散文一字未改,顶层多了 code。
  responses.push({
    status: 400,
    body: JSON.stringify({
      error: "schedule limit reached (10 per tenant) — delete one first",
      code: "schedule_limit_reached",
    }),
  })

  expect(await invoke("automations-save", taskOf("auto-save-limit"))).toEqual({
    ok: false,
    reason: "云端注册失败:schedule_limit_reached",
    code: "schedule_limit_reached",
  })
  // 云端没接住 ⇒ 不落盘(automation-ipc.ts 的 loud 语义),且确实走了注册那条 wire。
  expect(onDisk("auto-save-limit")).toBe(false)
  expect(wire).toEqual([{ method: "POST", path: "/v1/cloud/schedules" }])
})

// 夹具形状取自平台**今天真实产出**的那一条:schedule 面的 403 是 `{error:"forbidden"}`,
// **无 code**(ap gateway routes/cloud-schedules.ts:53)⇒ 咽喉铸 `http-403`。透传丢了 `code`
// 这一条照样红(toEqual 精确比对),而夹具不再教下一个人一个平台不产出的码。
test("[#969] 云档改本地、云端删除被拒 ⇒ 同一个 automations-save 的返回也带 code", async () => {
  wire.length = 0
  seed("auto-save-tolocal", "sched_live_5")
  responses.push({ status: 403, body: JSON.stringify({ error: "forbidden" }) })

  expect(await invoke("automations-save", taskOf("auto-save-tolocal", { execution: "local" }))).toEqual({
    ok: false,
    reason: "云端删除失败:http-403",
    code: "http-403",
  })
  // 云侧还在 ⇒ 本地那条保持云档(不能悄悄改成本地,否则云端幽灵触发且本地不可管)。
  expect(auto.getAutomation("auto-save-tolocal")?.cloudScheduleId).toBe("sched_live_5")
  expect(wire).toEqual([{ method: "DELETE", path: "/v1/cloud/schedules/sched_live_5" }])
})

// ── [#994] 开关那一跳(automations-toggle)────────────────────────────────────────────
// 夹具取 PATCH 腿今天真到得了的形状:503 无码(SCHEDULES_DB 未绑定,ap routes/cloud-schedules.ts 的
// schedAuth)⇒ 咽喉铸 `http-503`。
test("[#994] 开关时云端状态更新被拒 ⇒ automations-toggle 的返回带 code,本地开关态不变", async () => {
  wire.length = 0
  seed("auto-toggle-503", "sched_live_7")
  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable: SCHEDULES_DB not bound" }) })

  expect(await invoke("automations-toggle", "auto-toggle-503", false)).toEqual({
    ok: false,
    reason: "云端状态更新失败:http-503",
    code: "http-503",
  })
  // 云端没停掉 ⇒ 本地也不能显示成已停(否则用户以为关掉了,云端照跑照花钱)。按磁盘文件判。
  const onDiskTask = JSON.parse(fs.readFileSync(join(ROOT, "state", "automations", "auto-toggle-503.json"), "utf8")) as AutomationTask
  expect(onDiskTask.enabled).toBe(true)
  expect(wire).toEqual([{ method: "PATCH", path: "/v1/cloud/schedules/sched_live_7" }])
})

// ── [#1001] 保存时本机失败的那一跳(本地结构码)──────────────────────────────────────────
// 两条用不同的校验失败(时长越界 / 目录不存在),防「恰好等于可硬编码常量」。

test("[#1001] 本地档保存、本机校验不过 ⇒ automations-save 返回本地结构码,未落盘、未出网", async () => {
  wire.length = 0
  const task = taskOf("auto-1001-local", { execution: "local", budget: { maxDurationMin: 500 } })

  expect(await invoke("automations-save", task)).toEqual({
    ok: false,
    reason: "maxDurationMin must be 1-120",
    code: "automation-duration-invalid",
  })
  expect(onDisk("auto-1001-local")).toBe(false)
  expect(wire).toEqual([])
})

test("[#1001] 云端注册成功但本机保存失败 ⇒ 返回本地结构码,补偿删除照发", async () => {
  wire.length = 0
  const task = taskOf("auto-1001-cloud", { target: { projectDir: join(ROOT, "gone-1001") } })
  responses.push({
    status: 200,
    body: JSON.stringify({
      id: "sched_new_1001",
      name: task.name,
      cron: "0 9 * * *",
      enabled: true,
      next_fire_at: 0,
      last_job_id: null,
      consecutive_failures: 0,
      disabled_reason: null,
    }),
  })
  responses.push({ status: 200, body: JSON.stringify({ deleted: "sched_new_1001" }) })

  const res = await invoke("automations-save", task)
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(res).toEqual({
    ok: false,
    reason: "projectDir not found(云端注册已回滚)",
    code: "automation-project-dir-invalid",
  })
  expect(onDisk("auto-1001-cloud")).toBe(false)
  expect(wire).toEqual([
    { method: "POST", path: "/v1/cloud/schedules" },
    { method: "DELETE", path: "/v1/cloud/schedules/sched_new_1001" },
  ])
})

// ── U01 「全部暂停」也要停住云端定时任务 ─────────────────────────────────────────────────
// 云端任务在平台上按时跑,本机调度器管不到它;过去「全部暂停」只写本机的暂停态 ⇒ 界面显示已暂停,
// 云端照跑照花钱。判据按平台收到的写请求正文 + 磁盘上的暂停态判。

const STATE_FILE = join(ROOT, "state", "automations", "_state.json")
const pausedOnDisk = (): boolean => fs.existsSync(STATE_FILE) && JSON.parse(fs.readFileSync(STATE_FILE, "utf8")).pausedAll === true
const scheduleOf = (id: string, enabled = true) =>
  JSON.stringify({ id, name: "x", cron: "0 9 * * *", enabled, next_fire_at: 0, last_job_id: null, consecutive_failures: 0, disabled_reason: null })
/** 平台上那几条此刻的开 / 停(批量开停先读它)。 */
const platformList = (...schedules: Array<[string, boolean]>) =>
  JSON.stringify({ schedules: schedules.map(([id, enabled]) => JSON.parse(scheduleOf(id, enabled))) })

/** 清掉前面用例留下的任务(它们带着云端 id),让「全部暂停」波及的集合只含本用例种下的。 */
function clearTasks(): void {
  const dir = join(ROOT, "state", "automations")
  for (const name of fs.existsSync(dir) ? fs.readdirSync(dir) : []) fs.rmSync(join(dir, name))
}

test("[U01] 全部暂停 ⇒ 每个开着的云端定时任务都在平台上停住;恢复 ⇒ 重新开起来,停用的那条不动", async () => {
  clearTasks()
  seed("auto-u01-on", "sched_u01_on")
  const off = auto.saveAutomation(taskOf("auto-u01-off", { cloudScheduleId: "sched_u01_off", enabled: false }))
  if (!off.ok) throw new Error(off.reason)
  const local = auto.saveAutomation(taskOf("auto-u01-local", { execution: "local" }))
  if (!local.ok) throw new Error(local.reason)

  wire.length = 0
  sent.length = 0
  responses.push({ status: 200, body: platformList(["sched_u01_on", true], ["sched_u01_off", false]) })
  responses.push({ status: 200, body: scheduleOf("sched_u01_on") })
  expect(await invoke("automations-pause-all", true)).toEqual({ ok: true })
  expect(sent).toEqual([{ method: "PATCH", path: "/v1/cloud/schedules/sched_u01_on", body: { enabled: false } }])
  expect(pausedOnDisk()).toBe(true)

  sent.length = 0
  responses.push({ status: 200, body: platformList(["sched_u01_on", false], ["sched_u01_off", false]) })
  responses.push({ status: 200, body: scheduleOf("sched_u01_on") })
  expect(await invoke("automations-pause-all", false)).toEqual({ ok: true })
  expect(sent).toEqual([{ method: "PATCH", path: "/v1/cloud/schedules/sched_u01_on", body: { enabled: true } }])
  expect(pausedOnDisk()).toBe(false)
})

test("[U01] 有一条云端任务停不住 ⇒ 不显示成已暂停,已停住的那条退回去,返回带 code", async () => {
  clearTasks()
  seed("auto-u01-a", "sched_u01_a")
  seed("auto-u01-b", "sched_u01_b")

  sent.length = 0
  responses.push({ status: 200, body: platformList(["sched_u01_a", true], ["sched_u01_b", true]) })
  responses.push({ status: 200, body: scheduleOf("sched_u01_a") })
  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable" }) })
  responses.push({ status: 200, body: scheduleOf("sched_u01_a") })
  expect(await invoke("automations-pause-all", true)).toEqual({ ok: false, reason: "云端状态更新失败:http-503", code: "http-503", uncompensated: [] })
  expect(pausedOnDisk()).toBe(false)
  // 两条都要求停 → 第二条失败 → 已停住的第一条按原样开回去(不留一条在平台上悄悄停着)。顺序随列表,不钉死哪条先。
  const calls = sent.map((x) => [x.path.split("/").pop(), (x.body as { enabled: boolean }).enabled] as const)
  expect(calls.slice(0, 2).map(([id]) => id).sort()).toEqual(["sched_u01_a", "sched_u01_b"])
  expect(calls.map(([, enabled]) => enabled)).toEqual([false, false, true])
  expect(calls[2][0]).toBe(calls[0][0])
})

test("[U01] 全部暂停期间打开一条云端任务、或保存一条云端任务 ⇒ 平台那条仍是停的,本机记下开着", async () => {
  clearTasks()
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: true })
  const off = auto.saveAutomation(taskOf("auto-u01-toggle", { cloudScheduleId: "sched_u01_toggle", enabled: false }))
  if (!off.ok) throw new Error(off.reason)

  sent.length = 0
  responses.push({ status: 200, body: scheduleOf("sched_u01_toggle") })
  expect(await invoke("automations-toggle", "auto-u01-toggle", true)).toEqual({ ok: true })
  expect(sent).toEqual([{ method: "PATCH", path: "/v1/cloud/schedules/sched_u01_toggle", body: { enabled: false } }])
  expect(auto.getAutomation("auto-u01-toggle")?.enabled).toBe(true)

  sent.length = 0
  responses.push({ status: 200, body: scheduleOf("sched_u01_new") })
  expect(await invoke("automations-save", taskOf("auto-u01-new"))).toEqual({ ok: true })
  expect(sent.map((x) => [x.method, (x.body as { enabled: boolean }).enabled])).toEqual([["POST", false]])
  expect(auto.getAutomation("auto-u01-new")?.enabled).toBe(true)
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: false })
})

// ── U02 编辑器保存不回写打开时的旧运行记录 ───────────────────────────────────────────────
// 编辑器拿的是打开那一刻的任务快照;打开期间又跑了一次(或熔断停用了),保存时把快照里的旧
// lastRun / history / 启停态写回去 ⇒ 新的运行记录被抹掉。判据按磁盘文件判。

test("[U02] 编辑期间又跑了一次 ⇒ 保存只改编辑过的字段,新运行记录与熔断停用都留着", async () => {
  clearTasks()
  const older = { at: "2026-12-01T09:00:00.000Z", status: "ok" as const, summary: "old run" }
  const opened = taskOf("auto-u02", { execution: "local", lastRun: older, history: [older] })
  const seeded = auto.saveAutomation(opened)
  if (!seeded.ok) throw new Error(seeded.reason)
  // 编辑器开着时,调度器又跑完一次且连败熔断(scheduler 的落账路径:重读 → 叠加 → 写回)。
  const newer = { at: "2026-12-02T09:00:00.000Z", status: "failed" as const, summary: "new run" }
  const ran = auto.saveAutomation({ ...opened, lastRun: newer, history: [newer, older], enabled: false, disabledReason: "consecutive_failures" })
  if (!ran.ok) throw new Error(ran.reason)

  // 编辑器拿打开时的快照改了名字和指令后保存(快照里还是旧 lastRun / history / enabled)。
  expect(await invoke("automations-save", { ...opened, name: "Renamed", prompt: "New prompt" })).toEqual({ ok: true })

  const onDiskTask = JSON.parse(fs.readFileSync(join(ROOT, "state", "automations", "auto-u02.json"), "utf8")) as AutomationTask
  expect(onDiskTask.name).toBe("Renamed")
  expect(onDiskTask.prompt).toBe("New prompt")
  expect(onDiskTask.lastRun?.summary).toBe("new run")
  expect(onDiskTask.history?.map((h) => h.summary)).toEqual(["new run", "old run"])
  expect(onDiskTask.enabled).toBe(false)
  expect(onDiskTask.disabledReason).toBe("consecutive_failures")
})

// ── 复审:自动化的改动在 main 里一个接一个做,等完云端后重读磁盘再写 ───────────────────────────
// 每个改动都要等平台回话;两件改动交错时,后一件读到的是前一件改之前的状态,等之前读的旧副本写回去会抹掉
// 等待期间记下的运行。判据按平台收到的请求正文与磁盘文件判。

const tick = async () => {
  for (let i = 0; i < 5; i++) await new Promise((resolve) => setTimeout(resolve, 0))
}

test("[复审 1] 保存云端任务时,等平台回话的那几秒里刚记下一次运行 ⇒ 那次运行留着", async () => {
  clearTasks()
  seed("auto-r1", "sched_r1")
  const ran = { at: "2026-12-03T09:00:00.000Z", status: "ok" as const, summary: "ran while saving", target: { kind: "cloud-job" as const, jobId: "job_r1" } }
  responses.push({
    status: 200,
    body: scheduleOf("sched_r1"),
    // 云端拉回 / 调度器在这时记下一次运行(它们的落账路径:重读 → 叠加 → 写回)。
    during: () => {
      const fresh = auto.getAutomation("auto-r1")!
      const w = auto.saveAutomation({ ...fresh, lastRun: ran, history: [ran] })
      if (!w.ok) throw new Error(w.reason)
    },
  })
  expect(await invoke("automations-save", { ...taskOf("auto-r1", { cloudScheduleId: "sched_r1" }), name: "Renamed" })).toEqual({ ok: true })
  const onDiskTask = JSON.parse(fs.readFileSync(join(ROOT, "state", "automations", "auto-r1.json"), "utf8")) as AutomationTask
  expect(onDiskTask.name).toBe("Renamed")
  expect(onDiskTask.lastRun?.summary).toBe("ran while saving")
  expect(onDiskTask.history?.map((h) => h.summary)).toEqual(["ran while saving"])
})

test("[复审 2] 全部暂停途中保存一条新的云端任务 ⇒ 等暂停做完再保存,平台上那条是停的", async () => {
  clearTasks()
  seed("auto-r2-a", "sched_r2_a")
  let release!: () => void
  const held = new Promise<void>((resolve) => (release = resolve))
  sent.length = 0
  responses.push({ status: 200, body: platformList(["sched_r2_a", true]), during: () => held })
  responses.push({ status: 200, body: scheduleOf("sched_r2_a") })
  responses.push({ status: 200, body: scheduleOf("sched_r2_new") })
  const pausing = invoke("automations-pause-all", true)
  await tick()
  const saving = invoke("automations-save", taskOf("auto-r2-new"))
  await tick()
  release()
  expect(await pausing).toEqual({ ok: true })
  expect(await saving).toEqual({ ok: true })
  expect(sent.map((x) => [x.method, x.path.split("/").pop(), (x.body as { enabled?: boolean }).enabled])).toEqual([
    ["PATCH", "sched_r2_a", false],
    ["POST", "schedules", false],
  ])
  expect(pausedOnDisk()).toBe(true)
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: false })
})

test("[复审 3] 全部暂停:平台上本来就停着的那条不动;另一条停不住时也不会把它「退回」成开着", async () => {
  clearTasks()
  seed("auto-r3-a", "sched_r3_a")
  seed("auto-r3-b", "sched_r3_b")
  sent.length = 0
  responses.push({ status: 200, body: platformList(["sched_r3_a", false], ["sched_r3_b", true]) })
  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable" }) })
  expect(await invoke("automations-pause-all", true)).toEqual({ ok: false, reason: "云端状态更新失败:http-503", code: "http-503", uncompensated: [] })
  expect(sent).toEqual([{ method: "PATCH", path: "/v1/cloud/schedules/sched_r3_b", body: { enabled: false } }])
  expect(pausedOnDisk()).toBe(false)
})

test("[复审 4] 改一条已在平台上的云端任务(改名)⇒ 不动平台上的开 / 停", async () => {
  clearTasks()
  seed("auto-r4", "sched_r4")
  sent.length = 0
  responses.push({ status: 200, body: scheduleOf("sched_r4", false) })
  expect(await invoke("automations-save", { ...taskOf("auto-r4", { cloudScheduleId: "sched_r4" }), name: "Renamed" })).toEqual({ ok: true })
  expect(sent).toHaveLength(1)
  expect(sent[0]!.method).toBe("PATCH")
  expect((sent[0]!.body as { name: string }).name).toBe("Renamed")
  expect("enabled" in (sent[0]!.body as object)).toBe(false)
})

test("[复审 5] 恢复时一条开不起来、已开的那条又改不回去 ⇒ 返回没改回的那条,本机仍记着暂停", async () => {
  clearTasks()
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: true })
  seed("auto-r5-a", "sched_r5_a")
  seed("auto-r5-b", "sched_r5_b")
  sent.length = 0
  responses.push({ status: 200, body: platformList(["sched_r5_a", false], ["sched_r5_b", false]) })
  responses.push({ status: 200, body: scheduleOf("sched_r5_a") })
  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable" }) })
  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable" }) })
  const result = (await invoke("automations-pause-all", false)) as { ok: boolean; code?: string; uncompensated?: string[] }
  const first = sent[0]!.path.split("/").pop()
  expect(sent.map((x) => [x.path.split("/").pop(), (x.body as { enabled: boolean }).enabled])).toEqual([
    [first, true],
    [sent[1]!.path.split("/").pop(), true],
    [first, false],
  ])
  expect(result).toMatchObject({ ok: false, code: "http-503", uncompensated: [first] })
  expect(pausedOnDisk()).toBe(true)
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: false })
})

// ── 复审 2-1:任务详情逐行自动保存,每行只送自己的改动 ─────────────────────────────────────────────
// 过去每行把 renderer 手里的整条任务写回:改名还在等平台时又改了时间,第二次带着旧名字,两次都显示成功,
// 名字却退回去了。现在 main 在改动队列里把这一行的改动叠到写盘这一刻的那条任务上。

test("[复审 2-1] 改名还在等平台时又改了时间 ⇒ 两次都成功,名字与时间都是新的", async () => {
  clearTasks()
  seed("auto-e1", "sched_e1")
  let release!: () => void
  const held = new Promise<void>((resolve) => (release = resolve))
  sent.length = 0
  responses.push({ status: 200, body: scheduleOf("sched_e1"), during: () => held })
  responses.push({ status: 200, body: scheduleOf("sched_e1") })
  const renaming = invoke("automations-edit", "auto-e1", { name: "Renamed" })
  await tick()
  const retiming = invoke("automations-edit", "auto-e1", { schedule: { kind: "cron", expr: "0 10 * * *" } })
  await tick()
  release()
  expect(await renaming).toEqual({ ok: true })
  expect(await retiming).toEqual({ ok: true })
  const onDiskTask = JSON.parse(fs.readFileSync(join(ROOT, "state", "automations", "auto-e1.json"), "utf8")) as AutomationTask
  expect(onDiskTask.name).toBe("Renamed")
  expect(onDiskTask.schedule).toEqual({ kind: "cron", expr: "0 10 * * *" })
  expect(sent.map((x) => (x.body as { name: string }).name)).toEqual(["Renamed", "Renamed"])
})

test("[复审 2-1] 一行的改动只动那一行:通知开关只改通知;任务已删除 ⇒ 不落盘", async () => {
  clearTasks()
  expect(auto.saveAutomation(taskOf("auto-e2", { execution: "local" })).ok).toBe(true)
  expect(await invoke("automations-edit", "auto-e2", { notify: false })).toEqual({ ok: true })
  expect(auto.getAutomation("auto-e2")).toEqual({ ...taskOf("auto-e2", { execution: "local" }), notify: { system: false } })
  expect(((await invoke("automations-edit", "auto-gone", { name: "x" })) as { ok: boolean }).ok).toBe(false)
  expect(onDisk("auto-gone")).toBe(false)
})

// ── 复审 2-4 续:没改回去的那几条记在本机状态里(重启后仍在),回读成功或全部暂停 / 恢复完全做成后清掉 ─────────
// 过去只记在窗口内存里:重启后平台回读仍失败,本机的「全部暂停」又把在平台上开着的那条写成已暂停。

test("[复审 2-4] 全部恢复做了一半:没改回去的那条写进本机状态(重启后清单仍带着);回读失败不清,回读成功才清", async () => {
  clearTasks()
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: true })
  seed("auto-u-a", "sched_u_a")
  seed("auto-u-b", "sched_u_b")
  sent.length = 0
  responses.push({ status: 200, body: platformList(["sched_u_a", false], ["sched_u_b", false]) })
  responses.push({ status: 200, body: scheduleOf("sched_u_a") })
  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable" }) })
  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable" }) })
  const result = (await invoke("automations-pause-all", false)) as { ok: boolean; uncompensated?: string[] }
  const first = sent[0]!.path.split("/").pop()!
  expect(result).toMatchObject({ ok: false, uncompensated: [first] })
  // 落在磁盘上的状态文件里:重启后读到的还是它。
  expect(JSON.parse(fs.readFileSync(STATE_FILE, "utf8")).uncompensated).toEqual({ [first]: true })
  expect(((await invoke("automations-list")) as { state: { uncompensated?: Record<string, boolean> } }).state.uncompensated).toEqual({ [first]: true })

  responses.push({ status: 503, body: JSON.stringify({ error: "schedules unavailable" }) })
  expect(((await invoke("automations-cloud-sync")) as { schedules: unknown }).schedules).toBeNull()
  expect(auto.readAutomationState().uncompensated, "回读失败就清掉了").toEqual({ [first]: true })

  responses.push({ status: 200, body: platformList(["sched_u_a", true], ["sched_u_b", false]) })
  expect(((await invoke("automations-cloud-sync")) as { schedules: unknown }).schedules).not.toBeNull()
  expect(auto.readAutomationState().uncompensated ?? {}).toEqual({})
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: false })
})

test("[复审 2-4] 全部暂停 / 恢复完全做成 ⇒ 之前记着的没改回去的那几条清掉", async () => {
  clearTasks()
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: false, uncompensated: { sched_old: false } })
  seed("auto-u-c", "sched_u_c")
  responses.push({ status: 200, body: platformList(["sched_u_c", true]) })
  responses.push({ status: 200, body: scheduleOf("sched_u_c", false) })
  expect(await invoke("automations-pause-all", true)).toEqual({ ok: true })
  expect(auto.readAutomationState().uncompensated ?? {}).toEqual({})
  expect(pausedOnDisk()).toBe(true)
  auto.writeAutomationState({ ...auto.readAutomationState(), pausedAll: false })
})

// DESIGN-desktop-execution-feedback §4.1 暂存会话的边界(R1 审计 #1):待确认、或原暂存输入还没撤清的运行,内部会话 ID 与原输入 ID
// 只留在主进程 —— 应用重启后读到磁盘上的这两种记录同样如此。清单与补核回执都经同一个出口投影;已结算且已撤清的照常可打开。
test("R1 #1 清单与补核回执不交出待确认 / 未撤清那一次的原会话与原输入 ID;已结算的照常交出", async () => {
  const association = (n: number) => ({ directory: ROOT, sessionId: `ses_hidden_${n}`, promptId: `msg_hidden_${n}`, activation: "requested" as const })
  const target = (n: number) => ({ kind: "local-session" as const, engine: "interactive" as const, sessionID: `ses_hidden_${n}` })
  const unconfirmed = { at: "2026-12-16T01:00:00.000Z", runId: "auto-r1-a", status: "unconfirmed" as const, stage: "stage" as const, association: association(1), target: target(1) }
  const notCleaned = { at: "2026-12-16T00:30:00.000Z", runId: "auto-r1-b", status: "stopped" as const, stage: "stage" as const, association: { ...association(2), endRequest: "user-stop" as const }, target: target(2) }
  const settled = { at: "2026-12-16T00:00:00.000Z", runId: "auto-r1-c", status: "ok" as const, association: association(3), target: target(3) }
  expect(auto.saveAutomation(taskOf("r1-hidden", { execution: "local", history: [unconfirmed, notCleaned, settled], lastRun: unconfirmed })).ok).toBe(true)
  const listed = (await invoke("automations-list")) as { tasks: AutomationTask[] }
  const task = listed.tasks.find((entry) => entry.id === "r1-hidden")!
  const wire = JSON.stringify(task)
  for (const hidden of ["ses_hidden_1", "msg_hidden_1", "ses_hidden_2", "msg_hidden_2"]) expect(wire.includes(hidden)).toBe(false)
  expect(task.history!.map((record) => record.runId)).toEqual(["auto-r1-a", "auto-r1-b", "auto-r1-c"])
  expect(task.history![0]).toMatchObject({ status: "unconfirmed", stage: "stage" })
  expect(task.history![2]).toMatchObject({ target: { sessionID: "ses_hidden_3" }, association: { promptId: "msg_hidden_3" } })
  const rechecked = (await invoke("automations-recheck", "r1-hidden", "auto-r1-b")) as { ok: true; record: Record<string, unknown> }
  expect(rechecked.ok).toBe(true)
  expect(JSON.stringify(rechecked.record).includes("ses_hidden_2")).toBe(false)
  expect(rechecked.record).toMatchObject({ status: "stopped", stage: "stage" })
  // 磁盘上的原记录不受投影影响(主进程补核仍用它)。
  expect(auto.getAutomation("r1-hidden")!.history![0]!.association!.promptId).toBe("msg_hidden_1")
})
