import { afterEach, describe, expect, test } from "bun:test"
import type { AccountResult, AccountSummary, AuthState } from "../preload/types"
import { accountIdentityKey, accountSummary, currentAccountSummary, markAccountSummaryStale, readAccountSummary, resetAccountSummaryForTests } from "./account-summary"
import { resetAuthRecoveryForTests } from "./auth-recovery"

// #1934(DESIGN-v033-shell-layout-a11y §4.13):账户共享现值随登录身份走。账号身份只有 `accountIdentityKey` 一种写法;
// 登出或换号之后,共享现值清空,换号前发出、换号后才回来的那份回复不得再写进来。
// 用例走真的 auth-recovery(唯一的登录态订阅入口),window 只放这两个模块要的 preload 面。

const summaryOf = (balanceFen: number): AccountSummary => ({
  balanceFen,
  walletUsedFen: 0,
  plan: { id: "none", status: "none" },
  usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
  usageSeries: [],
})

const accountA: AuthState = { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 1, account: { email: "a@example.com" } }
const accountB: AuthState = { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 2 }
const loggedOut: AuthState = { status: "logged-out", mode: "byok" }

let restoreWindow: (() => void) | undefined

/** main 那一侧:登录态现值与推送、账户摘要的回复(可以压住不回)。 */
function installMain(initial: AuthState) {
  let current = initial
  const listeners: Array<(state: AuthState) => void> = []
  let reply: () => Promise<AccountResult<AccountSummary>> = async () => summaryOf(100)
  const main = {
    summaryCalls: 0,
    set(state: AuthState) {
      current = state
      for (const listener of Array.from(listeners)) listener(state)
    },
    reply(next: () => Promise<AccountResult<AccountSummary>>) {
      reply = next
    },
  }
  const target = new EventTarget()
  const api = {
    auth: {
      getState: async () => current,
      subscribe: (listener: (state: AuthState) => void) => {
        listeners.push(listener)
        return () => {
          const at = listeners.indexOf(listener)
          if (at >= 0) listeners.splice(at, 1)
        }
      },
    },
    account: {
      summary: () => {
        main.summaryCalls++
        return reply()
      },
    },
  }
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, "window")
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    writable: true,
    value: Object.assign(target, { api }),
  })
  restoreWindow = () => {
    if (descriptor) Object.defineProperty(globalThis, "window", descriptor)
    else delete (globalThis as { window?: unknown }).window
  }
  return main
}

/** 登录态推送经 auth-recovery 的自读与微任务广播才到订阅者:等一轮定时器 + 微任务走完。 */
const settle = async () => {
  for (let round = 0; round < 3; round++) {
    await new Promise((resolve) => setTimeout(resolve, 5))
    for (let index = 0; index < 20; index++) await Promise.resolve()
  }
}

const deferred = <T>() => {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => (resolve = done))
  return { promise, resolve }
}

afterEach(() => {
  resetAccountSummaryForTests()
  resetAuthRecoveryForTests()
  restoreWindow?.()
  restoreWindow = undefined
})

describe("accountIdentityKey", () => {
  test("未登录或尚未读到登录态没有身份;已登录按登录代与邮箱区分,没有邮箱也算已登录", () => {
    expect(accountIdentityKey(undefined)).toBeUndefined()
    expect(accountIdentityKey(loggedOut)).toBeUndefined()
    expect(accountIdentityKey(accountA)).toBe("1\u0000a@example.com")
    expect(accountIdentityKey(accountB)).toBe("2\u0000")
    // 不先退出就换号:签发端不给邮箱时只有登录代在变。
    expect(accountIdentityKey({ ...accountB, identityEpoch: 3 })).not.toBe(accountIdentityKey(accountB))
    // 凭证续期只改 platformStatus,不是换号。
    expect(accountIdentityKey({ ...accountA, platformStatus: "recovering" })).toBe(accountIdentityKey(accountA))
  })
})

describe("共享现值随登录身份清空(#1934)", () => {
  test("登出:共享现值清空;登出前发出、登出后才回来的回复不写回", async () => {
    const main = installMain(accountA)
    await readAccountSummary()
    await settle()
    expect(accountSummary()?.balanceFen).toBe(100)

    const late = deferred<AccountResult<AccountSummary>>()
    main.reply(() => late.promise)
    const inFlight = readAccountSummary()
    main.set(loggedOut)
    await settle()
    expect(accountSummary()).toBeNull()

    late.resolve(summaryOf(100))
    await inFlight
    await settle()
    expect(accountSummary()).toBeNull()
  })

  test("换号(登录代变了,邮箱缺席):共享现值清空,上一个账号的数不留", async () => {
    const main = installMain(accountA)
    await readAccountSummary()
    await settle()
    expect(accountSummary()?.balanceFen).toBe(100)

    main.set(accountB)
    await settle()
    expect(accountSummary()).toBeNull()

    main.reply(async () => summaryOf(500))
    await readAccountSummary()
    await settle()
    expect(accountSummary()?.balanceFen).toBe(500)
  })

  test("同一个账号的登录态更新(凭证续期)不清空", async () => {
    const main = installMain(accountA)
    await readAccountSummary()
    await settle()

    main.set({ ...accountA, platformStatus: "recovering" })
    await settle()
    main.set(accountA)
    await settle()
    expect(accountSummary()?.balanceFen).toBe(100)
  })
})

// #2000 F6:输入框每次挂上(每次切会话)都要账户状态;30 秒内刚取到的共享现值直接用,不再问 main。
// 红在 08c18a2c30:没有这个入口,输入框每挂一次就取一次。
describe("切会话时输入框复用刚取到的账户状态(#2000 F6)", () => {
  test("刚取到就复用;登出 / 换号后、打开过付款页之后都重新取", async () => {
    const main = installMain(accountA)
    await readAccountSummary()
    await settle()
    expect(main.summaryCalls).toBe(1)
    expect((await currentAccountSummary()) as AccountSummary).toMatchObject({ balanceFen: 100 })
    expect((await currentAccountSummary()) as AccountSummary).toMatchObject({ balanceFen: 100 })
    expect(main.summaryCalls).toBe(1)

    markAccountSummaryStale()
    await currentAccountSummary()
    expect(main.summaryCalls).toBe(2)

    main.set(accountB)
    await settle()
    main.reply(async () => summaryOf(500))
    expect((await currentAccountSummary()) as AccountSummary).toMatchObject({ balanceFen: 500 })
    expect(main.summaryCalls).toBe(3)
  })
})
