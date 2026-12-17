// 自动化「计划」的表单模型与运行记录的读法(#shell-automations):周期 ⇄ 「时间」一行的几个下拉、接下来几次运行、
// 运行记录的状态与用时。纯函数,新建表单与任务详情的「设置」页共用。
import type { AutomationRunRecord, AutomationSchedule } from "../../../shared/automation-types"
import { describeSchedule, nextFire, parseCron } from "../../../shared/automation-schedule"
import type { SelectOption, Status } from "../../design-system"

/** 「时间」一行的第一个下拉。custom = 上面几档表达不了的周期(一句话里解析出的「每周一三五」等),原样保留。 */
export type Frequency = "daily" | "workdays" | "weekly" | "monthly" | "interval" | "custom"

export type Plan = {
  frequency: Frequency
  /** HH:mm(按天的几档)。 */
  time: string
  /** 每周几(0 = 周日)。 */
  dow: number
  /** 每月几号。 */
  dom: number
  everyMinutes: number
  /** frequency 为 custom 时的原周期。 */
  custom?: AutomationSchedule
}

export const DEFAULT_PLAN: Plan = { frequency: "daily", time: "09:00", dow: 1, dom: 1, everyMinutes: 60 }

const pad = (n: number) => String(n).padStart(2, "0")
const DOW_ZH = ["日", "一", "二", "三", "四", "五", "六"]

/**
 * custom 周期里分钟、小时各只有一个值(「每周一和周四 9 点」之类):日子照原周期保留,「几点」单独可改。
 * 返回原周期去掉分钟、小时后的日子部分;不是这种形状 ⇒ undefined(整条原样保留,不给改时刻)。
 */
function customDays(schedule: AutomationSchedule | undefined): string | undefined {
  if (schedule?.kind !== "cron") return undefined
  const fields = schedule.expr.trim().split(/\s+/)
  if (fields.length !== 5 || !/^\d{1,2}$/.test(fields[0]!) || !/^\d{1,2}$/.test(fields[1]!)) return undefined
  return fields.slice(2).join(" ")
}

/** 「时间」一行有没有「几点」:按天的几档,以及日子照留、时刻可改的 custom。 */
export function planHasTime(plan: Plan): boolean {
  return BY_DAY_FREQUENCIES.has(plan.frequency) || (plan.frequency === "custom" && customDays(plan.custom) !== undefined)
}

/** 周期 → 表单。认不出的形状落到 custom,不丢信息。 */
export function planFromSchedule(schedule: AutomationSchedule): Plan {
  if (schedule.kind === "interval") return { ...DEFAULT_PLAN, frequency: "interval", everyMinutes: schedule.everyMinutes }
  if (schedule.kind === "cron") {
    try {
      const spec = parseCron(schedule.expr)
      if (spec.minute.size === 1 && spec.hour.size === 1 && spec.month.size === 12) {
        const time = `${pad([...spec.hour][0]!)}:${pad([...spec.minute][0]!)}`
        if (spec.dom === null && spec.dow === null) return { ...DEFAULT_PLAN, frequency: "daily", time }
        if (spec.dom === null && spec.dow?.size === 5 && [1, 2, 3, 4, 5].every((day) => spec.dow!.has(day))) return { ...DEFAULT_PLAN, frequency: "workdays", time }
        if (spec.dom === null && spec.dow?.size === 1) return { ...DEFAULT_PLAN, frequency: "weekly", time, dow: [...spec.dow][0]! }
        if (spec.dow === null && spec.dom?.size === 1) return { ...DEFAULT_PLAN, frequency: "monthly", time, dom: [...spec.dom][0]! }
      }
    } catch {
      /* 落到 custom */
    }
  }
  const days = customDays(schedule)
  if (schedule.kind === "cron" && days !== undefined) {
    const [minute, hour] = schedule.expr.trim().split(/\s+/)
    return { ...DEFAULT_PLAN, frequency: "custom", custom: schedule, time: `${pad(Number(hour))}:${pad(Number(minute))}` }
  }
  return { ...DEFAULT_PLAN, frequency: "custom", custom: schedule }
}

const BY_DAY_FREQUENCIES: ReadonlySet<Frequency> = new Set(["daily", "workdays", "weekly", "monthly"])

/**
 * 表单能不能落成周期:有「几点」的要选好时刻(AC-09:一句话里写了越界时刻时「几点」留空,等用户在原控件里重选;
 * 多日的 custom 同样)。不能时不调 {@link scheduleFromPlan}。
 */
export function planReady(plan: Plan): boolean {
  return !planHasTime(plan) || /^\d{2}:\d{2}$/.test(plan.time)
}

/** 表单 → 周期。几个下拉给出的值都合法,不会产出无效周期;「几点」还空着时先看 {@link planReady}。 */
export function scheduleFromPlan(plan: Plan): AutomationSchedule {
  const [hour, minute] = plan.time.split(":").map((part) => parseInt(part, 10))
  switch (plan.frequency) {
    case "daily":
      return { kind: "cron", expr: `${minute} ${hour} * * *` }
    case "workdays":
      return { kind: "cron", expr: `${minute} ${hour} * * 1-5` }
    case "weekly":
      return { kind: "cron", expr: `${minute} ${hour} * * ${plan.dow}` }
    case "monthly":
      return { kind: "cron", expr: `${minute} ${hour} ${plan.dom} * *` }
    case "interval":
      return { kind: "interval", everyMinutes: Math.max(1, Math.round(plan.everyMinutes)) }
    case "custom": {
      // 日子照原周期,时刻取「几点」那一格(画面上选的就是要保存的)。
      const days = customDays(plan.custom)
      if (days !== undefined && /^\d{2}:\d{2}$/.test(plan.time)) return { kind: "cron", expr: `${minute} ${hour} ${days}` }
      return plan.custom ?? scheduleFromPlan({ ...plan, frequency: "daily" })
    }
  }
}

/** custom 那一档的名字:时刻可单独改时只写日子(时刻在「几点」里,不带原句里的占位时刻)。 */
const customLabel = (plan: Plan) => {
  if (!plan.custom) return "自定义时间"
  const text = scheduleText(plan.custom)
  return customDays(plan.custom) !== undefined ? text.replace(/\s*\d{2}:\d{2}$/, "") : text
}

export function frequencyOptions(plan: Plan): SelectOption<Frequency>[] {
  const options: SelectOption<Frequency>[] = [
    { value: "daily", label: "每天" },
    { value: "workdays", label: "每个工作日" },
    { value: "weekly", label: "每周" },
    { value: "monthly", label: "每月" },
    { value: "interval", label: "每隔一段时间" },
  ]
  return plan.frequency === "custom" ? [...options, { value: "custom", label: customLabel(plan) }] : options
}

/** 半小时一档;当前值不在档上时也列出来(一句话里写的 9:15)。空着(待重选)不列。 */
export function timeOptions(current: string): SelectOption<string>[] {
  const values = Array.from({ length: 48 }, (_, index) => `${pad(Math.floor(index / 2))}:${index % 2 ? "30" : "00"}`)
  if (current && !values.includes(current)) values.push(current)
  return values.sort().map((value) => ({ value, label: value }))
}

export const DOW_OPTIONS: SelectOption<string>[] = [1, 2, 3, 4, 5, 6, 0].map((day) => ({ value: String(day), label: `周${DOW_ZH[day]}` }))

export const DOM_OPTIONS: SelectOption<string>[] = Array.from({ length: 31 }, (_, index) => ({ value: String(index + 1), label: `${index + 1} 日` }))

/** 「每隔」的档位;当前值不在档上时也列出来。 */
export function intervalOptions(current: number): SelectOption<string>[] {
  const values = [15, 30, 60, 120, 180, 360, 720]
  if (!values.includes(current)) values.push(current)
  return values.sort((a, b) => a - b).map((minutes) => ({ value: String(minutes), label: minutes % 60 === 0 ? `${minutes / 60} 小时` : `${minutes} 分钟` }))
}

/** 单次最长运行的档位(分钟);当前值不在档上时也列出来。 */
export function durationOptions(current: number): SelectOption<string>[] {
  const values = [5, 10, 15, 30, 60, 120]
  if (!values.includes(current)) values.push(current)
  return values.sort((a, b) => a - b).map((minutes) => ({ value: String(minutes), label: minutes % 60 === 0 ? `${minutes / 60} 小时` : `${minutes} 分钟` }))
}

/** 接下来 count 次运行的时刻(毫秒)。间隔类从此刻起算。 */
export function upcomingRuns(schedule: AutomationSchedule, now: Date, count = 3): number[] {
  const runs: number[] = []
  let after = now
  for (let index = 0; index < count; index++) {
    const next = nextFire(schedule, after, schedule.kind === "interval" ? now : undefined)
    if (!next) break
    runs.push(next.getTime())
    after = next
  }
  return runs
}

/** 「12 月 5 日 周五 09:00」。 */
export function upcomingLabel(ts: number): string {
  const date = new Date(ts)
  return `${date.getMonth() + 1} 月 ${date.getDate()} 日 周${DOW_ZH[date.getDay()]} ${pad(date.getHours())}:${pad(date.getMinutes())}`
}

/** 运行表里的用时:「02:14」,满一小时「1:02:14」。 */
export function clockText(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000))
  const hours = Math.floor(total / 3600)
  const rest = `${pad(Math.floor((total % 3600) / 60))}:${pad(total % 60)}`
  return hours > 0 ? `${hours}:${rest}` : rest
}

/** 平均用时:「2 分 41 秒」「41 秒」「1 小时 2 分」。 */
export function durationText(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000))
  if (total < 60) return `${total} 秒`
  const minutes = Math.floor(total / 60)
  if (minutes < 60) return `${minutes} 分 ${total % 60} 秒`
  return `${Math.floor(minutes / 60)} 小时 ${minutes % 60} 分`
}

/** 运行表的开始时间:今天 / 昨天写字,更早写「12-01」,后面跟 HH:mm。 */
export function startedText(at: string, now: number): string {
  const date = new Date(at)
  const day = (value: Date) => new Date(value.getFullYear(), value.getMonth(), value.getDate()).getTime()
  const diff = Math.round((day(new Date(now)) - day(date)) / 86_400_000)
  const hm = `${pad(date.getHours())}:${pad(date.getMinutes())}`
  if (diff === 0) return `今天 ${hm}`
  if (diff === 1) return `昨天 ${hm}`
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${hm}`
}

/** 一次运行的状态点与字。 */
export function runStatus(record: Pick<AutomationRunRecord, "status">): { status: Status; label: string } {
  switch (record.status) {
    case "ok":
      return { status: "success", label: "已完成" }
    case "timeout":
      return { status: "error", label: "超时" }
    case "stopped":
      return { status: "cancelled", label: "已停止" }
    case "skipped-overlap":
    case "skipped-cap":
      return { status: "warning", label: "已跳过" }
    case "unconfirmed":
      return { status: "pending", label: "待确认" }
    default:
      return { status: "error", label: "失败" }
  }
}

/**
 * 运行计数(BR-04):正在运行、待确认与已结束各自分开;跳过单独计、不进成功分母;停止算一次已结束的非成功运行;
 * 成功平均用时只取有耗时的成功记录。`runningRunId` 是此刻在跑的那一次(它的记录在结算前不计入已结束)。
 */
export function runStats(
  history: readonly AutomationRunRecord[] | undefined,
  runningRunId?: string,
): { runs: number; ok: number; averageMs: number | null; durations: number[]; running: number; unconfirmed: number; skipped: number } {
  const records = (history ?? []).filter((record) => !runningRunId || record.runId !== runningRunId)
  const skipped = records.filter((record) => record.status === "skipped-overlap" || record.status === "skipped-cap").length
  const unconfirmed = records.filter((record) => record.status === "unconfirmed").length
  const ended = records.filter((record) => record.status === "ok" || record.status === "failed" || record.status === "timeout" || record.status === "stopped")
  const durations = ended.filter((record) => record.status === "ok" && typeof record.durationMs === "number").map((record) => record.durationMs!)
  return {
    runs: ended.length,
    ok: ended.filter((record) => record.status === "ok").length,
    averageMs: durations.length ? durations.reduce((sum, value) => sum + value, 0) / durations.length : null,
    durations,
    running: runningRunId ? 1 : 0,
    unconfirmed,
    skipped,
  }
}

/** 周期的人话(认不出的写「自定义时间」,不把 cron 原文给用户看)。 */
export function scheduleText(schedule: AutomationSchedule): string {
  const text = describeSchedule(schedule)
  return text.startsWith("cron") ? "自定义时间" : text
}
