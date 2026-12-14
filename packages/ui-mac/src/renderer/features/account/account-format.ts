// 账户页与头像菜单的人话格式:金额(分 → 元)、剩余额度与重置时间、账本事实的类别。纯函数。
import type { AccountTransaction, AccountWindow, AuthState, SpendSource } from "../../services/account"

export function yuan(fen: number, signed = false) {
  const sign = signed ? (fen > 0 ? "+" : fen < 0 ? "−" : "") : fen < 0 ? "−" : ""
  return `${sign}¥${(Math.abs(fen) / 100).toLocaleString("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`
}

export function compactTokens(tokens: number) {
  if (tokens >= 100_000_000) return `${(tokens / 100_000_000).toFixed(1)} 亿`
  if (tokens >= 10_000) return `${(tokens / 10_000).toFixed(1)} 万`
  return tokens.toLocaleString("zh-CN")
}

/**
 * 没开会员时头像菜单与「账户与用量」同一句(INT-web-ux-greenfield I-24,与官网同一说法):只说有,不写数额 ——
 * 平台账户摘要还没有免费额度字段。
 */
export const FREE_ALLOWANCE_TEXT = "免费用户每月有免费额度"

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
  reservation_created: "预扣冻结",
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
  if (entry.kind === "reservation_created") return entry.domain === "wallet" ? yuan(Math.abs(entry.amount)) : `${Math.abs(entry.amount).toLocaleString("zh-CN")} 额度`
  if (entry.domain === "wallet") return yuan(entry.amount, true)
  const sign = entry.amount > 0 ? "+" : entry.amount < 0 ? "−" : ""
  return `${sign}${Math.abs(entry.amount).toLocaleString("zh-CN")} 额度`
}

export function ledgerTime(createdAt: number) {
  const at = new Date(createdAt)
  const pad = (value: number) => String(value).padStart(2, "0")
  return `${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${pad(at.getHours())}:${pad(at.getMinutes())}`
}

/** 花费来源的叫法(图例、账单「内容」)。 */
export const SPEND_SOURCE_LABEL: Record<SpendSource, string> = {
  chat: "对话",
  web: "联网搜索与读网页",
  vision: "识图与视频",
  generate: "生成图片与文档",
  decide: "批量判断",
  other: "其它",
}
export const SPEND_SOURCE_ORDER: ReadonlyArray<SpendSource> = ["chat", "web", "vision", "generate", "decide", "other"]

/**
 * 账户的名字(#2000):有邮箱写邮箱,手机号登录没有邮箱写打码手机号(`138****1234`,登录服务给的);都没有 ⇒ undefined,
 * 由各处写自己的兜底(账户卡「我的账户」、头像菜单「已登录」)。头像字取这个名字的第一个字,没有名字写「我」。
 */
export function accountDisplayName(auth: AuthState | undefined): string | undefined {
  return auth?.account?.email || auth?.account?.phone || undefined
}
export function accountName(auth: AuthState | undefined) {
  return accountDisplayName(auth) ?? "我的账户"
}
export function accountInitial(auth: AuthState | undefined) {
  const name = accountDisplayName(auth)
  return name ? name.slice(0, 1).toUpperCase() : "我"
}

/** 账单一行:时间按记账时刻排序、按「年-月-日 时:分:秒」导出,表里只显示月日时分;金额按数排序与导出(余额是元、会员额度是点数)。 */
export function ledgerRow(entry: AccountTransaction) {
  const pad = (value: number) => String(value).padStart(2, "0")
  const at = new Date(entry.createdAt)
  const kind = LEDGER_KIND[entry.kind] ?? entry.kind
  return {
    seq: entry.seq,
    createdAt: entry.createdAt,
    at: `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${pad(at.getHours())}:${pad(at.getMinutes())}:${pad(at.getSeconds())}`,
    content: entry.source ? SPEND_SOURCE_LABEL[entry.source] : kind,
    kind: entry.source ? kind : "—",
    amount: entry.domain === "wallet" ? entry.amount / 100 : entry.amount,
    amountText: ledgerAmount(entry),
    positive: entry.kind !== "reservation_created" && entry.amount > 0,
  }
}
