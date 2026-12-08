// #1739:账户状态(订阅 / 余额 / 5 小时与 7 日用量)在渲染层只有这一份。头像菜单、设置「账户与用量」、模型选择器、
// 输入框(能否用平台模型)都读它;取值只走 `readAccountSummary`(三处原来各取各的,谁取到谁自己知道,别人要等下一次登录事件)。
//
// 取值时刻(SPEC-account-balance-presentation BR-04):登录身份变化时各消费方自己的首取(保持原样)、回到应用窗口时
// (距上次取值超过 30 秒)、打开头像菜单或「账户与用量」时、一轮对话结束后。不轮询、不持久化。
// 失败:只有成功的回复才会成为共享现值;失败保留上一次的内容,不清空、不报错。
// 换号(#1934):本模块自己订阅登录态(`subscribeAuthState`,与回到窗口的监听同处),登出或账号身份变了就清空,代号前进 ——
// 较早发出、较晚回来的回复(可能属于上一个账号)不再写进共享现值(消费方自己那一份回复照旧自己处理,#1686)。

import { createSignal } from "solid-js"
import type { AccountSummary, AuthState } from "../preload/types"
import { subscribeAuthState } from "./auth-recovery"
import { accountService } from "./services/account"

/** 回到应用窗口时「上次取值已经太旧」的门槛;语义同云任务表单预检区的焦点刷新(cloud-preflight.tsx)。 */
export const ACCOUNT_SUMMARY_STALE_MS = 30_000

/**
 * 账号身份的唯一写法(#1934):共享现值、头像菜单、设置「账户与用量」都按它判「换了一个账号」。
 * 已登录时由登录代与邮箱组成 —— 签发端不给邮箱、不先退出就换号时只有登录代在变(与输入框模型链同一口径);
 * 未登录或尚未读到登录态时没有身份。凭证续期只改 platformStatus,身份不变。
 */
export function accountIdentityKey(state: AuthState | undefined): string | undefined {
  if (state?.status !== "logged-in") return undefined
  return `${state.identityEpoch ?? ""}\u0000${state.account?.email ?? ""}`
}

const [shared, setShared] = createSignal<AccountSummary | null>(null)
/** 当前账号最近一次成功取到的账户状态;未取到 / 已登出 / 换号后为 null。 */
export const accountSummary = shared

let generation = 0
/** 取值的发出序号与已写入共享现值的最大序号:同一个登录里,先发出、后到的回复不得盖掉后发出的(较新的)现值。 */
let sent = 0
let published = 0
/** 上次发出取值的时刻;失败的取值不算数(下次回到窗口照样取)。 */
let requestedAt: number | undefined
/** 共享现值是什么时候取到的(#2000 F6)。 */
let publishedAt: number | undefined

const isSummary = (result: unknown): result is AccountSummary =>
  !!result && typeof result === "object" && !("error" in result)

/** 从应用打开了订阅 / 充值页面:付款可能不到 30 秒就回来,下一次回到窗口一定取。 */
let walletPageOpened = false
export function markAccountSummaryStale() {
  walletPageOpened = true
}

/** 本模块上一次见到的账号身份;尚未收到登录态时为 undefined(与已登出的 `{ key: undefined }` 不同)。 */
let seenIdentity: { key: string | undefined } | undefined

function followIdentity(state: AuthState) {
  const key = accountIdentityKey(state)
  const switched = seenIdentity !== undefined && seenIdentity.key !== key
  seenIdentity = { key }
  if (switched || key === undefined) clearAccountSummary()
}

let stopWatching: (() => void) | undefined

/** 回到应用窗口(付款回来的那一下)与登录身份变化,都由本模块自己盯,随应用一直在,不挂在某个组件上。 */
function watch() {
  if (stopWatching) return
  window.addEventListener("focus", refreshAccountSummaryIfStale)
  const unsubscribe = subscribeAuthState(followIdentity)
  stopWatching = () => {
    window.removeEventListener("focus", refreshAccountSummaryIfStale)
    unsubscribe()
  }
}

/** 渲染层里唯一调 `accountService.summary()` 的地方。原样返回回复;成功的回复同时成为共享现值。 */
export function readAccountSummary() {
  watch()
  const mine = generation
  const seq = ++sent
  requestedAt = Date.now()
  return accountService.summary().then(
    (result) => {
      if (isSummary(result)) {
        if (mine === generation && seq > published) {
          published = seq
          publishedAt = Date.now()
          setShared(result)
        }
      } else if (mine === generation) requestedAt = undefined
      return result
    },
    (error) => {
      if (mine === generation) requestedAt = undefined
      throw error
    },
  )
}

/** 登出或换号:丢掉上一个账号的数,并让仍在途的取值不再写进共享现值。 */
export function clearAccountSummary() {
  generation++
  walletPageOpened = false
  published = sent
  requestedAt = undefined
  publishedAt = undefined
  setShared(null)
}

/**
 * #2000 F6:输入框每次挂上(每次切会话)都要账户状态。同一个账号 30 秒内刚取到的共享现值就是现值,直接用,不再问一次;
 * 没有或已旧才取。从应用打开过订阅 / 充值页面之后不复用(付款可能刚改了余额)。
 */
export function currentAccountSummary(): ReturnType<typeof readAccountSummary> {
  const value = shared()
  if (value && !walletPageOpened && publishedAt !== undefined && Date.now() - publishedAt <= ACCOUNT_SUMMARY_STALE_MS) return Promise.resolve(value)
  return readAccountSummary()
}

/** 打开头像菜单 / 「账户与用量」、一轮对话结束:现在就取。失败静默(保留已显示的内容)。 */
export function refreshAccountSummary() {
  void readAccountSummary().catch(() => {})
}

/** 回到应用窗口:距上次取值超过 30 秒才取;从应用打开过订阅 / 充值页面之后的那一次不受 30 秒限制。 */
export function refreshAccountSummaryIfStale() {
  if (!walletPageOpened && requestedAt !== undefined && Date.now() - requestedAt <= ACCOUNT_SUMMARY_STALE_MS) return
  walletPageOpened = false
  refreshAccountSummary()
}

/** 测试用:清空共享现值与取值记录,摘掉回到窗口与登录态的监听(下一次取值重新挂上)。 */
export function resetAccountSummaryForTests() {
  stopWatching?.()
  stopWatching = undefined
  seenIdentity = undefined
  clearAccountSummary()
}
