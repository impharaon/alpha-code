// 账户页与头像菜单的人话格式:金额(分 → 元)、剩余额度与重置时间、账本事实的类别。纯函数。
import type { AccountTransaction, AccountWindow } from "../../services/account"

export function yuan(fen: number, signed = false) {
  const sign = signed ? (fen > 0 ? "+" : fen < 0 ? "−" : "") : fen < 0 ? "−" : ""
  return `${sign}¥${(Math.abs(fen) / 100).toLocaleString("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`
}

export function compactTokens(tokens: number) {
  if (tokens >= 100_000_000) return `${(tokens / 100_000_000).toFixed(1)} 亿`
  if (tokens >= 10_000) return `${(tokens / 10_000).toFixed(1)} 万`
  return tokens.toLocaleString("zh-CN")
}

/** 额度窗口还剩多少(#1934:头像菜单与「账户与用量」同一句);用超了写 0,不写负数。 */
export function remainingCredits(quota: AccountWindow) {
  return `剩余 ${Math.max(0, quota.limitCredits - quota.usedCredits).toLocaleString("zh-CN")} 额度`
}

export function resetText(resetsInMin: number, now: number) {
  const at = new Date(now + resetsInMin * 60_000)
  const pad = (value: number) => String(value).padStart(2, "0")
  return resetsInMin < 24 * 60 ? `${pad(at.getHours())}:${pad(at.getMinutes())} 重置` : `${at.getMonth() + 1} 月 ${at.getDate()} 日重置`
}

export const LEDGER_KIND: Record<AccountTransaction["kind"], string> = {
  payment_credited: "充值",
  bonus_credited: "赠送",
  subscription_activated: "开通会员",
  reservation_created: "预扣",
  reservation_settled: "结算",
  reservation_expired: "预扣释放",
  usage_settled: "用量结算",
  allowance_consumed: "额度使用",
  allowance_window_rolled: "额度重置",
  allowance_expired: "额度过期",
  debt_incurred: "欠费",
  refund_applied: "退款",
  correction: "调整",
}

/** 钱包域是分,额度域是点数:两种单位分开写,永不相加。 */
export function ledgerAmount(entry: AccountTransaction) {
  if (entry.domain === "wallet") return yuan(entry.amount, true)
  const sign = entry.amount > 0 ? "+" : entry.amount < 0 ? "−" : ""
  return `${sign}${Math.abs(entry.amount).toLocaleString("zh-CN")} 额度`
}

export function ledgerTime(createdAt: number) {
  const at = new Date(createdAt)
  const pad = (value: number) => String(value).padStart(2, "0")
  return `${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${pad(at.getHours())}:${pad(at.getMinutes())}`
}
