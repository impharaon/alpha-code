// 运行计数的领域事实(SPEC-desktop-execution-feedback BR-04 / AC-04,DESIGN §4.1 末段):进行中、待确认与已结束各自分开;
// 跳过单列、不进成功分母;停止算已结束的非成功运行;成功平均用时只取有耗时的成功记录。
import { expect, test } from "bun:test"
import type { AutomationRunRecord } from "../../../shared/automation-types"
import { frequencyOptions, planFromSchedule, planHasTime, planReady, runStats, runStatus, scheduleFromPlan } from "./automation-plan"

const at = "2026-12-16T09:00:00.000Z"
const mixed: AutomationRunRecord[] = [
  { at, runId: "run-live", status: "unconfirmed", stage: "wait" },
  { at, runId: "run-pending", status: "unconfirmed", stage: "result" },
  { at, runId: "run-ok-1", status: "ok", durationMs: 1_000 },
  { at, runId: "run-ok-2", status: "ok", durationMs: 3_000 },
  { at, runId: "run-ok-untimed", status: "ok" },
  { at, runId: "run-stopped", status: "stopped", durationMs: 9_000 },
  { at, runId: "run-failed", status: "failed", durationMs: 5_000 },
  { at, runId: "run-skip", status: "skipped-overlap" },
  { at, runId: "run-cap", status: "skipped-cap" },
]

test("AC-04 混合记录:正在运行与已结束分开,待确认单列不算失败,跳过单列不进分母,停止进尝试分母,平均只取有耗时的成功", () => {
  expect(runStats(mixed, "run-live")).toEqual({
    runs: 5,
    ok: 3,
    averageMs: 2_000,
    durations: [1_000, 3_000],
    running: 1,
    unconfirmed: 1,
    skipped: 2,
  })
})

test("AC-04 补核只改原记录:待确认那条结算为成功后,同一组记录重算,条数不变", () => {
  const settled = mixed.map((record) => (record.runId === "run-pending" ? { ...record, status: "ok" as const, durationMs: 2_000 } : record))
  expect(settled).toHaveLength(mixed.length)
  expect(runStats(settled, "run-live")).toMatchObject({ runs: 6, ok: 4, unconfirmed: 0, averageMs: 2_000 })
})

test("待确认的状态点是 pending、写「待确认」,不当成失败", () => {
  expect(runStatus({ status: "unconfirmed" })).toEqual({ status: "pending", label: "待确认" })
  expect(runStatus({ status: "failed" })).toEqual({ status: "error", label: "失败" })
})

// AC-09:多日的自定义计划(「每周一和周四」)在句子里写了越界时刻时,日子照留、「几点」空着等重选,不能凭原周期里的占位时刻保存;
// 选好后保存的是同样的日子 + 选的时刻。分钟或小时不是单值的自定义周期整条原样保留,不给改时刻。
test("AC-09 多日自定义计划:日子照留,「几点」空着不能落成周期;选好时刻后保存同样的日子与新时刻,custom 那一档不带占位时刻", () => {
  const plan = planFromSchedule({ kind: "cron", expr: "0 9 * * 1,4" })
  expect(plan).toMatchObject({ frequency: "custom", time: "09:00" })
  expect(planHasTime(plan)).toBe(true)
  const cleared = { ...plan, time: "" }
  expect(planReady(cleared)).toBe(false)
  expect(frequencyOptions(cleared).at(-1)).toEqual({ value: "custom", label: "每周一/四" })
  expect(scheduleFromPlan({ ...cleared, time: "10:30" })).toEqual({ kind: "cron", expr: "30 10 * * 1,4" })
  const loose = planFromSchedule({ kind: "cron", expr: "*/30 9 * * *" })
  expect(planHasTime(loose)).toBe(false)
  expect(planReady({ ...loose, time: "" })).toBe(true)
  expect(scheduleFromPlan({ ...loose, time: "10:30" })).toEqual({ kind: "cron", expr: "*/30 9 * * *" })
})
