// 设计系统的横切契约(ADR-057 决定 2,DESIGN-desktop-ux-standardization §4.1):显示状态闭集、四态异步、禁用原因。
// 纯逻辑,零 UI 依赖 —— 组件(status.tsx / async-boundary.tsx / disabled-reason.tsx)与各域的状态映射共用这一份。

/** 显示状态闭集。各域(云任务七态、引擎、自动化…)用 `mapStatus` 显式穷尽映射到这里,不拿任意字符串上色。 */
export type Status = "idle" | "pending" | "running" | "success" | "warning" | "error" | "cancelled"
export const STATUSES: readonly Status[] = ["idle", "pending", "running", "success", "warning", "error", "cancelled"]

export const STATUS_LABEL: Record<Status, string> = {
  idle: "空闲",
  pending: "等待中",
  running: "进行中",
  success: "已完成",
  warning: "需注意",
  error: "失败",
  cancelled: "已取消",
}

export function isStatus(value: unknown): value is Status {
  return typeof value === "string" && (STATUSES as readonly string[]).includes(value)
}

/**
 * IPC / schema 边界上的未知输入:不是闭集成员就判为 error(显示为失败并带原值),不静默当成功或空闲。
 * 返回的 `unknown` 保留原值,供调用方写进可读错误。
 */
export function readStatus(value: unknown): { status: Status; unknown?: string } {
  return isStatus(value) ? { status: value } : { status: "error", unknown: String(value) }
}

/** 域状态 → 显示状态的显式穷尽映射。`Record<D, Status>` 让新增的域状态在编译期就必须给出映射。 */
export function mapStatus<D extends string>(value: D, table: Record<D, Status>): Status {
  return table[value]
}

/** 四态异步(ADR-057 决定 2)。loading 不携带旧数据;error 携带可显示的原因与可选重试。 */
export type AsyncState<T> =
  | { phase: "loading" }
  | { phase: "empty" }
  | { phase: "error"; message: string; retry?: () => void }
  | { phase: "ready"; value: T }

/** 短等待先静默:loading 持续这么久仍未结束才显示骨架。 */
export const QUIET_LOADING_MS = 300

/** 把一次读取的结果收成四态:空集合/空值是 empty,不是 ready。 */
export function settle<T>(value: T | null | undefined, isEmpty: (value: T) => boolean = defaultEmpty): AsyncState<T> {
  if (value === null || value === undefined) return { phase: "empty" }
  return isEmpty(value) ? { phase: "empty" } : { phase: "ready", value }
}

function defaultEmpty(value: unknown): boolean {
  if (Array.isArray(value)) return value.length === 0
  if (typeof value === "string") return value.length === 0
  return false
}

/** 禁用原因:只在业务已有禁用条件时传;未禁用时为 undefined。 */
export type DisabledReason = { message: string }

export function disabledReason(message: string | false | null | undefined): DisabledReason | undefined {
  return message ? { message } : undefined
}
