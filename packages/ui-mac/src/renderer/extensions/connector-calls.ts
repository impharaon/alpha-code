// #2000「调用记录」的读法(纯数据,无界面):这个连接器在各段对话里的工具调用,最新的在上。
// 唯一数据源是引擎存着的工具调用(会话消息里的 tool part);哪个调用属于这个连接器,只认策略层写在调用上的身份快照
// (`state.metadata.codepuppyDisplay.identity`,来源 mcp + 服务名),不按工具名前缀猜。
import type { EngineApi } from "../../shared/engine-types"
import { t } from "../i18n"

export type ConnectorCall = { id: string; at: number; tool: string; result: "success" | "error" | "running"; ms: number | undefined }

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
  return { id: String(tool.id), at, tool: identity.name, result, ms: result !== "running" && completed !== undefined ? Math.max(0, completed - at) : undefined }
}

/**
 * 最新的 `limit` 次调用(新的在前)。对话按最后更新时间从新到旧读;已经攒够、而下一段对话最后一次更新也早于攒到的最早一条时停 ——
 * 它里面不会有更新的调用。`more` = 可能还有更早的。
 */
export async function readConnectorCalls(api: EngineApi, origins: ReadonlySet<string>, limit: number, signal?: AbortSignal): Promise<{ calls: ConnectorCall[]; more: boolean }> {
  const read = signal ? { signal } : undefined
  const sessions: { id: string; updated: number }[] = []
  for (let cursor: string | undefined; ; ) {
    const page = await api.session.list({ limit: PAGE, ...(cursor ? { cursor } : {}) }, read)
    for (const session of page.data) sessions.push({ id: session.id, updated: number(session.time?.updated) ?? 0 })
    if (page.data.length < PAGE || !page.cursor?.next) break
    cursor = page.cursor.next
  }
  sessions.sort((a, b) => b.updated - a.updated)
  const calls: ConnectorCall[] = []
  let index = 0
  for (; index < sessions.length; index++) {
    const session = sessions[index]!
    if (calls.length >= limit && session.updated < calls[limit - 1]!.at) break
    for (let cursor: string | undefined; ; ) {
      const page = await api.message.list({ sessionID: session.id, type: "assistant", limit: PAGE, ...(cursor ? { cursor } : { order: "desc" as const }) }, read)
      for (const message of page.data) {
        if (message.type !== "assistant") continue
        for (const part of message.content) {
          const call = connectorCallOf(part, origins)
          if (call) calls.push(call)
        }
      }
      if (page.data.length < PAGE || !page.cursor?.next) break
      cursor = page.cursor.next
    }
    calls.sort((a, b) => b.at - a.at)
  }
  return { calls: calls.slice(0, limit), more: calls.length > limit || index < sessions.length }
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
