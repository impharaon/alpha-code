// 平台 402 的业务码与额度载荷。OpenAI 形态把码放在 `error.code`；Anthropic 形态没有 code 槽，
// 码只在 message 尾标 `[failure_code=…]`，结构化额度在 `error.allowance`（alpha-platform#630）。
// 两条线路、以及引擎把正文放在 message 还是 responseBody，都必须得到同一个结论。
// `error.type = insufficient_quota` 不是业务码：额度用尽和线路停收都会被标成它。

export type AllowanceWindowId = "5h" | "7d"

export interface AllowanceFacts {
  windows: AllowanceWindowId[]
  resetAt?: string
  resetsInMin?: number
  balanceFen?: number
  topUpUrl?: string
}

export interface PlatformFailure {
  code?: string
  allowance?: AllowanceFacts
}

const FAILURE_CODE_MARK = /\[failure_code=([a-z][a-z0-9_]*)\]/

function recordOf(value: unknown): Record<string, unknown> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined
  return value as Record<string, unknown>
}

function jsonRecord(text: string): Record<string, unknown> | undefined {
  const start = text.indexOf("{")
  const end = text.lastIndexOf("}")
  if (start < 0 || end <= start) return undefined
  try {
    return recordOf(JSON.parse(text.slice(start, end + 1)))
  } catch {
    return undefined
  }
}

function stringCode(value: unknown): string | undefined {
  if (typeof value !== "string" || !/^[a-z][a-z0-9_]*$/.test(value)) return undefined
  return value
}

function codeFromRecord(record: Record<string, unknown>): string | undefined {
  const top = stringCode(record.code)
  if (top) return top
  const error = recordOf(record.error)
  return error ? stringCode(error.code) : undefined
}

function finiteNumber(value: unknown): number | undefined {
  if (typeof value !== "number" || !Number.isFinite(value)) return undefined
  return value
}

function allowanceFromRecord(record: Record<string, unknown>): AllowanceFacts | undefined {
  const error = recordOf(record.error)
  const raw = recordOf(record.allowance) ?? (error ? recordOf(error.allowance) : undefined)
  if (!raw) return undefined
  const windows: AllowanceWindowId[] = []
  if (Array.isArray(raw.windows)) {
    for (const item of raw.windows) {
      if ((item !== "5h" && item !== "7d") || windows.includes(item)) continue
      windows.push(item)
    }
  }
  const resetAt = typeof raw.reset_at === "string" && !Number.isNaN(Date.parse(raw.reset_at)) ? raw.reset_at : undefined
  const resetsRaw = finiteNumber(raw.resets_in_min)
  const resetsInMin = resetsRaw === undefined ? undefined : Math.max(0, Math.floor(resetsRaw))
  const balanceFen = finiteNumber(raw.balance_fen)
  const topUpUrl = typeof raw.top_up_url === "string" && raw.top_up_url.startsWith("https://") ? raw.top_up_url : undefined
  const recognized =
    windows.length > 0 ||
    resetAt !== undefined ||
    resetsInMin !== undefined ||
    balanceFen !== undefined ||
    topUpUrl !== undefined
  if (!recognized) return undefined
  return {
    windows,
    ...(resetAt ? { resetAt } : {}),
    ...(resetsInMin !== undefined ? { resetsInMin } : {}),
    ...(balanceFen !== undefined ? { balanceFen } : {}),
    ...(topUpUrl ? { topUpUrl } : {}),
  }
}

/**
 * 尾标优先于 JSON `code`。Anthropic 应答没有 code 槽；有的线路只把整段 JSON 放进 message，
 * 有的放进 responseBody。两段都读，先碰到的结构化字段与尾标合并成一份。
 * 没有码、但有 `allowance` 时按额度用尽认：这块载荷只出现在 `account_allowance_exhausted` 上。
 */
export function platformFailureOf(raw: string, body: string): PlatformFailure {
  let jsonCode: string | undefined
  let allowance: AllowanceFacts | undefined
  for (const text of [body, raw]) {
    const record = jsonRecord(text)
    if (!record) continue
    if (!jsonCode) jsonCode = codeFromRecord(record)
    if (!allowance) allowance = allowanceFromRecord(record)
  }
  const marked = `${raw}\n${body}`.match(FAILURE_CODE_MARK)?.[1]
  const code = marked ?? jsonCode ?? (allowance ? "account_allowance_exhausted" : undefined)
  return {
    ...(code ? { code } : {}),
    ...(allowance ? { allowance } : {}),
  }
}

/** 用户本地时区的「MM月DD日 HH:mm」。恢复时刻用本地钟面，不沿用服务端文案里的上海时间。 */
export function formatAllowanceReset(when: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0")
  return `${pad(when.getMonth() + 1)}月${pad(when.getDate())}日 ${pad(when.getHours())}:${pad(when.getMinutes())}`
}

export function allowanceResetDate(facts: { resetAt?: string }): Date | undefined {
  if (!facts.resetAt) return undefined
  const parsed = new Date(facts.resetAt)
  return Number.isNaN(parsed.getTime()) ? undefined : parsed
}

export type AllowanceMessageKey =
  | "codepuppy.timeline.turnErrorAllowance7d"
  | "codepuppy.timeline.turnErrorAllowance7dPlain"
  | "codepuppy.timeline.turnErrorAllowance5h"
  | "codepuppy.timeline.turnErrorAllowance5hPlain"
  | "codepuppy.timeline.turnErrorAllowanceBoth"
  | "codepuppy.timeline.turnErrorAllowanceBothPlain"
  | "codepuppy.timeline.turnErrorAllowancePlain"
  | "codepuppy.timeline.turnErrorAllowancePlainWhen"

export function allowanceMessageKey(windows: readonly AllowanceWindowId[], hasWhen: boolean): AllowanceMessageKey {
  const five = windows.includes("5h")
  const seven = windows.includes("7d")
  if (five && seven) return hasWhen ? "codepuppy.timeline.turnErrorAllowanceBoth" : "codepuppy.timeline.turnErrorAllowanceBothPlain"
  if (seven) return hasWhen ? "codepuppy.timeline.turnErrorAllowance7d" : "codepuppy.timeline.turnErrorAllowance7dPlain"
  if (five) return hasWhen ? "codepuppy.timeline.turnErrorAllowance5h" : "codepuppy.timeline.turnErrorAllowance5hPlain"
  return hasWhen ? "codepuppy.timeline.turnErrorAllowancePlainWhen" : "codepuppy.timeline.turnErrorAllowancePlain"
}
