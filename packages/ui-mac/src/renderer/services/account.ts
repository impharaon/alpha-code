// design §4.6 AccountService:账户摘要、账本与近 7 日用量。令牌只在 main,这里只转发。
import type { AccountResult, AccountSummary, AccountTransaction, AuthState } from "../../preload/types"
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

/** 登录身份(账户页头)与充值入口:沿用既有 auth / cloud 通道。 */
export const accountIdentity = {
  state: (): Promise<AuthState> => window.api.auth.getState(),
  subscribe: (cb: (state: AuthState) => void) => window.api.auth.subscribe(cb),
  openRecharge: () => window.api.cloud.openBillingPage("recharge"),
}
