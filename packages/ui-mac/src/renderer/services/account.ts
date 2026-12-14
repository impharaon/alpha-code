// design §4.6 AccountService:账户摘要、账本与近 7 日用量。令牌只在 main,这里只转发。
// 摘要只有一个调用方:`account-summary.ts` 的 `readAccountSummary`(共享现值,#1739 / #1934);页面与菜单都读那份现值。
import type { AccountResult, AccountSummary, AccountTransaction } from "../../preload/types"
import type { DailyUsageDay } from "../../shared/domain-services"

export type { AccountResult, AccountSummary, AccountTransaction, AccountWindow, AuthState } from "../../preload/types"
export type { DailyUsageDay, SpendSource } from "../../shared/domain-services"

export type AccountService = {
  onRefresh(listener: () => void): () => void
  summary(): Promise<AccountResult<AccountSummary>>
  transactions(limit?: number): Promise<AccountResult<{ transactions: AccountTransaction[] }>>
  dailyUsage(days: 7): Promise<AccountResult<{ days: DailyUsageDay[] }>>
}

export const accountService: AccountService = {
  onRefresh: (listener) => window.api.account.onRefresh?.(listener),
  summary: () => window.api.account.summary(),
  transactions: (limit) => window.api.account.transactions(limit),
  dailyUsage: (days) => window.api.account.dailyUsage(days),
}

/**
 * 登录与订阅 / 充值入口:沿用既有 auth / cloud 通道。登录身份只经 `auth-recovery.ts` 的 `subscribeAuthState`(唯一订阅入口)。
 * 打开订阅 / 充值页之前由调用方 `markAccountSummaryStale()`(付款回来下一次回到窗口一定重取)。
 */
export const accountIdentity = {
  signIn: () => window.api.auth.start(),
  openRecharge: () => window.api.cloud.openBillingPage("recharge"),
  openPlans: () => window.api.cloud.openBillingPage("subscription"),
  openAccount: () => window.api.cloud.openBillingPage("account"),
}
