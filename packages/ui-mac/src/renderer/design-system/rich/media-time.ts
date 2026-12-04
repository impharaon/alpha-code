// MediaPlayer 的纯逻辑:时间显示、时间戳解析与在文字里找出 [mm:ss] 跳转点。

/** 65 → "1:05";3723 → "1:02:03"。负数与非法值按 0。 */
export function formatTime(seconds: number): string {
  const total = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0
  const h = Math.floor(total / 3600)
  const m = Math.floor((total % 3600) / 60)
  const s = total % 60
  const pad = (value: number) => String(value).padStart(2, "0")
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`
}

/** "mm:ss" / "h:mm:ss" / "[mm:ss]" → 秒;分、秒必须 < 60。不合法返回 null。 */
export function parseTimestamp(text: string): number | null {
  const match = /^\[?(?:(\d{1,2}):)?(\d{1,3}):(\d{2})\]?$/.exec(text.trim())
  if (!match) return null
  const hours = match[1] === undefined ? 0 : Number(match[1])
  const minutes = Number(match[2])
  const seconds = Number(match[3])
  if (seconds >= 60 || (match[1] !== undefined && minutes >= 60)) return null
  return hours * 3600 + minutes * 60 + seconds
}

export type TimestampHit = { index: number; length: number; seconds: number; text: string }

/** 找出文字里所有方括号时间戳,例如「[03:12] 讲到报价」。 */
export function findTimestamps(text: string): TimestampHit[] {
  const hits: TimestampHit[] = []
  for (const match of text.matchAll(/\[(?:\d{1,2}:)?\d{1,3}:\d{2}\]/g)) {
    const seconds = parseTimestamp(match[0])
    if (seconds !== null) hits.push({ index: match.index ?? 0, length: match[0].length, seconds, text: match[0] })
  }
  return hits
}

/** 夹到 [0, duration](duration 未知时只夹下界)。 */
export function clampTime(seconds: number, duration: number): number {
  const lower = Math.max(0, Number.isFinite(seconds) ? seconds : 0)
  return Number.isFinite(duration) && duration > 0 ? Math.min(lower, duration) : lower
}
