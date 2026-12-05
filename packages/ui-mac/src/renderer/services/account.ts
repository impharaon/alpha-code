// design §4.6 AccountService:账户摘要、账本与近 7 日用量。令牌只在 main,这里只转发。
import type { AccountResult, AccountSummary, AccountTransaction } from "../../preload/types"
import type { DailyUsageDay } from "../../shared/domain-services"

export type { AccountResult, AccountSummary, AccountTransaction, AuthState } from "../../preload/types"
export type { DailyUsageDay } from "../../shared/domain-services"

export type AccountService = {
  summary(): Promise<AccountResult<AccountSummary>>
  transactions(limit?: number): Promise<AccountResult<{ transactions: AccountTransaction[] }>>
  dailyUsage(days: 7): Promise<AccountResult<{ days: DailyUsageDay[] }>>
}

export const accountService: AccountService = {
  summary: () => window.api.account.summary(),
  transactions: (limit) => window.api.account.transactions(limit),
  dailyUsage: (days) => window.api.account.dailyUsage(days),
}

/** 充值入口:沿用既有 cloud 通道。登录身份只经 `auth-recovery.ts` 的 `subscribeAuthState`(唯一订阅入口)。 */
export const accountIdentity = {
  openRecharge: () => window.api.cloud.openBillingPage("recharge"),
}
