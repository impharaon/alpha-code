// #2000「调用记录」的读法(纯数据,无界面):这个连接器在各段对话里的工具调用,最新的在上。
// 唯一数据源是引擎存着的工具调用(会话消息里的 tool part);哪个调用属于这个连接器,只认策略层写在调用上的身份快照
// (`state.metadata.codepuppyDisplay.identity`,来源 mcp + 服务名),不按工具名前缀猜。
import type { EngineApi } from "../../shared/engine-types"
import { t } from "../i18n"

export type ConnectorCall = { id: string; origin: string; at: number; tool: string; result: "success" | "error" | "running"; ms: number | undefined }

const PAGE = 200
/** 每次多读这么多条;表尾「显示更多」再往前读一批。 */
export const CONNECTOR_CALL_BATCH = 50
const DISPLAY_KEY = "codepuppyDisplay"

const record = (value: unknown): Record<string, unknown> | undefined =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined
const number = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? value : undefined)

/** 一个 tool part ⇒ 这个连接器的一次调用;不是它的(别的连接器、内置工具、没有身份快照的)⇒ undefined。 */
export function connectorCallOf(part: unknown, origins: ReadonlySet<string>): ConnectorCall | undefined {
  const tool = record(part)
  const state = record(tool?.state)
  const time = record(tool?.time)
  if (tool?.type !== "tool" || !state || !time) return
  const identity = record(record(record(state.metadata)?.[DISPLAY_KEY])?.identity)
  if (identity?.source !== "mcp" || typeof identity.origin !== "string" || !origins.has(identity.origin) || typeof identity.name !== "string") return
  const created = number(time.created)
  if (created === undefined) return
  const at = number(time.ran) ?? created
  const completed = number(time.completed)
  const result = state.status === "completed" ? "success" : state.status === "error" ? "error" : "running"
  return { id: String(tool.id), origin: identity.origin, at, tool: identity.name, result, ms: result !== "running" && completed !== undefined ? Math.max(0, completed - at) : undefined }
}

type SessionCursor = NonNullable<Awaited<ReturnType<EngineApi["session"]["list"]>>["cursor"]["next"]>

/** 读调用的范围:这个连接器的服务名,外加装在哪个目录 —— 同名连接器在别的项目里可能指向别的服务,只读这个目录里的对话;
 *  没有目录(在首页打开定制中心)⇒ 所有对话。 */
export type ConnectorCallScope = { directory?: string; origins: ReadonlySet<string> }

/**
 * 一个连接器的调用读取器,新的在前。按需往前读、记住读到哪儿:「显示更多」接着读,不从头再来;够数就停。
 * 对话按最后更新时间从新到旧一页页列,一段对话的消息从新到旧一页页读。只交出「定论」的调用 —— 比所有还没读到的都新,
 * 后读到的不会排到它们前面。`signal` 中止 ⇒ 立刻停(离开页签、关掉详情);停下时读到的仍记着,下次接着读。
 */
export function connectorCallReader(api: EngineApi, scope: ConnectorCallScope) {
  const found: ConnectorCall[] = []
  const queue: { id: string; updated: number }[] = []
  const listing: { cursor?: SessionCursor; done: boolean; last: number } = { done: false, last: Number.POSITIVE_INFINITY }
  let open: { id: string; cursor?: string; oldest: number } | undefined
  let tail: Promise<unknown> = Promise.resolve()

  // 还没读到的调用最晚可能在何时:正在读的对话里更早的消息、排着的对话、还没列出来的对话,取最晚的。
  const frontier = () => Math.max(open?.oldest ?? Number.NEGATIVE_INFINITY, queue[0]?.updated ?? Number.NEGATIVE_INFINITY, listing.done ? Number.NEGATIVE_INFINITY : listing.last)
  const settled = () => {
    const edge = frontier()
    const index = found.findIndex((call) => call.at <= edge)
    return index < 0 ? found.slice() : found.slice(0, index)
  }
  const complete = () => listing.done && queue.length === 0 && !open

  async function step(signal?: AbortSignal) {
    const read = signal ? { signal } : undefined
    if (open) {
      const current = open
      const page = await api.message.list({ sessionID: current.id, type: "assistant", limit: PAGE, ...(current.cursor ? { cursor: current.cursor } : { order: "desc" as const }) }, read)
      for (const message of page.data) {
        if (message.type !== "assistant") continue
        for (const part of message.content) {
          const call = connectorCallOf(part, scope.origins)
          if (call) found.push(call)
        }
        const created = number(record(message.time)?.created)
        if (created !== undefined) current.oldest = Math.min(current.oldest, created)
      }
      found.sort((a, b) => b.at - a.at)
      if (page.data.length < PAGE || !page.cursor?.next) open = undefined
      else current.cursor = page.cursor.next
      return
    }
    const next = queue.shift()
    if (next) {
      open = { id: next.id, oldest: next.updated }
      return
    }
    const page = await api.session.list(listing.cursor ? { cursor: listing.cursor, limit: PAGE } : { ...(scope.directory ? { directory: scope.directory } : {}), order: "desc", limit: PAGE }, read)
    for (const session of page.data) {
      const updated = number(session.time?.updated) ?? 0
      queue.push({ id: session.id, updated })
      listing.last = Math.min(listing.last, updated)
    }
    if (page.data.length < PAGE || !page.cursor?.next) listing.done = true
    else listing.cursor = page.cursor.next
  }

  /** 至少最新的 `newest` 次,外加 `since` 之后的每一次,都成定论为止;`complete` = 范围里的对话都读过了。 */
  function read(want: { newest?: number; since?: number }, signal?: AbortSignal): Promise<{ calls: ConnectorCall[]; complete: boolean }> {
    const newest = want.newest ?? 0
    const since = want.since ?? Number.POSITIVE_INFINITY
    const run = tail.then(async () => {
      while (!complete() && (settled().length < newest || frontier() >= since)) {
        signal?.throwIfAborted()
        await step(signal)
      }
      return { calls: settled(), complete: complete() }
    })
    tail = run.catch(() => undefined)
    return run
  }
  return { read }
}
export type ConnectorCallReader = ReturnType<typeof connectorCallReader>

/**
 * 「本周」= 今天和之前六天,每天从本地零点算起(样张里本周调用的数就是旁边七天走势的和)。返回这七天各自的零点,最早的在前。
 */
export function recentWeek(now: number) {
  const date = new Date(now)
  return Array.from({ length: 7 }, (_, index) => new Date(date.getFullYear(), date.getMonth(), date.getDate() - 6 + index).getTime())
}

/** 一个工具在本连接器里的键(服务名 + 工具名),与工具表的行对上。 */
export const callKey = (origin: string, tool: string) => `${origin}\u0000${tool}`

/**
 * 详情页的几个数:本周调用(总数、每天、每个工具)、本周做完的调用的平均用时、最近一次使用。`days` 是 `recentWeek` 的七个零点。
 * 没有的就是 undefined(界面不显示),不拿 0 或「—」占位。
 */
export function connectorCallStats(calls: readonly ConnectorCall[], days: readonly number[]) {
  const since = days[0] ?? Number.POSITIVE_INFINITY
  const week = calls.filter((call) => call.at >= since)
  const byTool = new Map<string, number>()
  for (const call of week) byTool.set(callKey(call.origin, call.tool), (byTool.get(callKey(call.origin, call.tool)) ?? 0) + 1)
  const daily = days.map((start, index) => week.filter((call) => call.at >= start && (index === days.length - 1 || call.at < days[index + 1]!)).length)
  const timed = week.flatMap((call) => (call.ms === undefined ? [] : [call.ms]))
  return {
    week: week.length,
    daily,
    byTool,
    averageMs: timed.length > 0 ? timed.reduce((sum, ms) => sum + ms, 0) / timed.length : undefined,
    latest: calls.reduce<number | undefined>((latest, call) => (latest === undefined || call.at > latest ? call.at : latest), undefined),
  }
}

const pad = (value: number) => String(value).padStart(2, "0")
/** 今天 / 昨天 / 月-日,后跟时分(与运行记录同一写法)。 */
export function callTime(at: number, now = Date.now()) {
  const date = new Date(at)
  const today = new Date(now)
  const startOfToday = new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime()
  const clock = `${pad(date.getHours())}:${pad(date.getMinutes())}`
  if (at >= startOfToday) return t("codepuppy.ext.callToday", { time: clock })
  if (at >= startOfToday - 86_400_000) return t("codepuppy.ext.callYesterday", { time: clock })
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${clock}`
}

/** 不到一分钟写到十分之一秒;一分钟以上写「分 秒」。 */
export function callDuration(ms: number | undefined) {
  if (ms === undefined) return ""
  if (ms < 60_000) return t("codepuppy.ext.callSeconds", { seconds: (Math.round(ms / 100) / 10).toString() })
  const seconds = Math.round(ms / 1000)
  return t("codepuppy.ext.callMinutes", { minutes: Math.floor(seconds / 60), seconds: seconds % 60 })
}
