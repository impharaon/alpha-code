// #1911 Slice 3C 真组件用例:活动胶囊、账户与用量、模型与服务商、记忆与存储(含上下文圆环)、运行环境。
// 用 babel-preset-solid 编译真实 feature 组件,在 happy-dom 里挂载;window.api 只放本文件要的那几个 preload 面(§4.6 五个服务 +
// 既有 auth / cloud / models / providers / extensionStorage),断言用户看得到、点得到的结果与真正发出去的调用。
// 宿主见 src/renderer/subprocess-cases.test.ts。
//
// 反向验证(实测):把 ActivityPill 外层的 `items().length > 0` 门去掉 ⇒「空闲不占位」转红;把 activity-state 里暂存早到增量那段
// 去掉 ⇒「快照之前到的增量不丢」转红;把 RuntimesPage 的 act() 改成不调 installOrUpdate ⇒「安装」转红。
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import type { ActivityDelta, ActivityItem, MemoryItem, RuntimeStatus } from "../src/shared/domain-services"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)
const { render } = solidWeb

Bun.plugin({
  name: "domain-surfaces-component-tests",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

// 设计系统的 toast 落在 solid-sonner;本文件不挂 Toaster,把发出去的通知按种类与标题记下来 —— 那就是用户读到的那句话。
const toasts: Array<{ kind: string; title: string }> = []
const sonnerToast = Object.assign((title: string) => void toasts.push({ kind: "default", title }), {
  success: (title: string) => void toasts.push({ kind: "success", title }),
  error: (title: string) => void toasts.push({ kind: "error", title }),
  info: (title: string) => void toasts.push({ kind: "info", title }),
  dismiss: () => {},
})
mock.module("solid-sonner", () => ({ toast: sonnerToast, Toaster: () => null }))

const { ActivityPill } = await import("../src/renderer/features/activity/index")
const { BRAND_PATHS } = await import("../src/renderer/design-system/icon-paths")
const { AccountUsagePage } = await import("../src/renderer/features/account/index")
// 与页面导入的是同一个模块实例:共享的账户现值与登录态订阅是模块级的,账户用例之间要清掉。
const accountState = await import("../src/renderer/account-summary")
const { resetAuthRecoveryForTests } = await import("../src/renderer/auth-recovery")
const { ModelsProvidersPage } = await import("../src/renderer/features/models/index")
const { MemoryStoragePage, ContextMeter } = await import("../src/renderer/features/memory/index")
const { RuntimesPage, RuntimesSettings } = await import("../src/renderer/features/runtimes/index")

let host: HTMLDivElement
let dispose: (() => void) | undefined
const flush = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms))
const mount = (view: () => unknown) => {
  dispose = render(view as () => Element, host)
}
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, " ").trim() ?? ""
const click = (node: Element | null | undefined) => (node as HTMLElement).dispatchEvent(new MouseEvent("click", { bubbles: true }))
const byText = (root: ParentNode, selector: string, wanted: string) => [...root.querySelectorAll(selector)].find((node) => text(node) === wanted || node.getAttribute("aria-label") === wanted)
const api = (surfaces: Record<string, unknown>) => {
  ;(window as unknown as { api: Record<string, unknown> }).api = surfaces
}

beforeEach(() => {
  host = document.createElement("div")
  document.body.appendChild(host)
})
afterEach(() => {
  dispose?.()
  dispose = undefined
  host.remove()
  document.body.innerHTML = ""
})

const item = (id: string, status: ActivityItem["status"], extra: Partial<ActivityItem> = {}): ActivityItem => ({
  id, kind: "artifact-download", title: `文件 ${id}`, status, cancellable: status === "running", startedAt: 1, updatedAt: 2, ...extra,
})

function activityApi(initial: { revision: number; items: ActivityItem[] }, cancelResult: unknown = { ok: true }) {
  let push: (delta: ActivityDelta) => void = () => {}
  let resolveSnapshot: (value: { revision: number; items: ActivityItem[] }) => void = () => {}
  const cancels: string[] = []
  const snapshot = new Promise<{ revision: number; items: ActivityItem[] }>((resolve) => (resolveSnapshot = resolve))
  api({
    activity: {
      snapshot: () => snapshot,
      onUpdate: (cb: (delta: ActivityDelta) => void) => ((push = cb), () => {}),
      cancel: async (id: string) => (cancels.push(id), cancelResult),
    },
  })
  return { push: (delta: ActivityDelta) => push(delta), release: () => resolveSnapshot(initial), cancels }
}

describe("ActivityPill", () => {
  test("空闲不占位:没有任何活动时不渲染任何东西", async () => {
    const feed = activityApi({ revision: 0, items: [] })
    mount(() => ActivityPill({}))
    feed.release()
    await flush(10)
    expect(host.innerHTML).toBe("")
  })

  test("先取在途快照再接增量:快照之前到的增量不丢,旧版本的增量不复活已移除的条目", async () => {
    const feed = activityApi({ revision: 3, items: [item("a", "running", { progress: { done: 86, total: 212, unit: "bytes" } })] })
    mount(() => ActivityPill({}))
    feed.push({ revision: 2, upserts: [item("stale", "running")], removed: [] })
    feed.push({ revision: 4, upserts: [item("b", "running", { kind: "mcp-task", title: "同步议题" })], removed: [] })
    feed.release()
    await flush(10)
    const trigger = host.querySelector(".cp-activity__trigger")
    expect(trigger?.getAttribute("aria-label")).toBe("后台活动:2 项进行中")
    click(trigger)
    await flush(20)
    const rows = [...document.body.querySelectorAll("[data-activity-id]")].map((node) => node.getAttribute("data-activity-id"))
    expect(rows.sort()).toEqual(["a", "b"])
    expect(text(document.body.querySelector('[data-activity-id="a"]'))).toContain("86 B / 212 B")
  })

  test("取消发给 main 的真实取消口;完成的进「最近完成」;全部移除后整个入口消失", async () => {
    const feed = activityApi({ revision: 1, items: [item("a", "running"), item("done", "success", { updatedAt: 5 })] })
    mount(() => ActivityPill({}))
    feed.release()
    await flush(10)
    click(host.querySelector(".cp-activity__trigger"))
    await flush(20)
    click(byText(document.body, "button", "取消 文件 a"))
    await flush(10)
    expect(feed.cancels).toEqual(["a"])
    expect(document.body.querySelector('[aria-label="最近完成"] [data-activity-id="done"]')).not.toBeNull()
    feed.push({ revision: 2, upserts: [], removed: ["a", "done"] })
    await flush(10)
    expect(host.querySelector(".cp-activity__trigger")).toBeNull()
  })

  // #2000:取消没成功时过去把来源的原话接在「没能取消:」后面(英文异常 / 平台原因码)。
  test("取消没成功:一句人话,不接来源的原话", async () => {
    const feed = activityApi({ revision: 1, items: [item("a", "running", { kind: "cloud-run", title: "调研" })] }, { ok: false, code: "failed", message: "http_503 upstream reset" })
    mount(() => ActivityPill({}))
    feed.release()
    await flush(10)
    click(host.querySelector(".cp-activity__trigger"))
    await flush(20)
    toasts.length = 0
    click(byText(document.body, "button", "取消 调研"))
    await flush(10)
    expect(feed.cancels).toEqual(["a"])
    expect(toasts).toEqual([{ kind: "error", title: "没能取消，请稍后再试" }])
  })

  // DESIGN-v033-shell-layout-a11y §4.17(`#1908` 补-活动来源):两个同名任务只能靠来源分开 —— 有项目目录的条目在说明里写项目名。
  test("同名任务分得出来源:有项目目录的条目在说明里写项目名,没有的不写", async () => {
    const feed = activityApi({
      revision: 1,
      items: [
        item("m1", "running", { kind: "mcp-task", title: "同步议题", origin: { directory: "/work/billing-api" } }),
        item("m2", "running", { kind: "mcp-task", title: "同步议题", origin: { directory: "/work/mobile-app/", sessionID: "ses_9" } }),
        item("m3", "running", { kind: "mcp-task", title: "同步议题" }),
      ],
    })
    mount(() => ActivityPill({ now: () => 1 }))
    feed.release()
    await flush(10)
    click(host.querySelector(".cp-activity__trigger"))
    await flush(20)
    const meta = (id: string) => text(document.body.querySelector(`[data-activity-id="${id}"] .cp-activity__meta`))
    expect(meta("m1")).toContain("billing-api")
    expect(meta("m1")).not.toContain("mobile-app")
    expect(meta("m2")).toContain("mobile-app")
    expect(meta("m2")).not.toContain("billing-api")
    expect(meta("m3")).not.toContain("billing-api")
    expect(meta("m3")).not.toContain("mobile-app")
    expect(meta("m1")).not.toBe(meta("m2"))
  })

  // DESIGN-v033-shell-layout-a11y §4.17(`#1975`):弹层固定 300px,内容自定的 320px 最小宽度把取消、回跳按钮画到了面板与窗口
  // 之外。happy-dom 不做布局,这里钉住承载几何的那几条声明:内容不自定最小宽度、窄窗口也不比视口宽、动作列不被挤压。
  test("弹层内容跟随设计系统弹层的宽度:不自定最小宽度,窄窗口不越出视口,动作列不收缩", async () => {
    const css = await Bun.file(new URL("../src/renderer/features/activity/activity.css", import.meta.url)).text()
    const rule = (selector: string) => css.match(new RegExp(`^${selector.replaceAll(".", "\\.")}\\s*\\{([^}]*)\\}`, "m"))?.[1]
    expect(rule(".cp-activity")).toBeDefined()
    expect(rule(".cp-activity")).not.toContain("min-width")
    expect(rule(".cp-activity")).toContain("max-width: calc(100vw - 24px)")
    expect(rule(".cp-activity__actions")).toMatch(/(^|;)\s*flex:\s*none\s*(;|$)/)
  })

  // #topbar-activity:胶囊写「N 项进行中」;每行行首是种类图标,云端任务标题后有「云端」;有总量的进度在说明里写还要多久;
  // 不在进行中的行在说明最前面写状态。v0.3.4:胶囊是「后台活动 + 个数」,行首是状态点,说明里写「下载产物」一类种类名。
  test("胶囊写 N 项进行中;行首种类图标、云端标记、还要多久与状态", async () => {
    const now = 600_000
    const feed = activityApi({
      revision: 1,
      items: [
        item("dl", "running", { title: "下载文档转换组件", kind: "runtime-download", startedAt: now - 60_000, progress: { done: 86, total: 212, unit: "steps" } }),
        item("cr", "running", { title: "竞品周报", kind: "cloud-run", startedAt: now - 252_000 }),
        item("mq", "warning", { title: "同步议题", kind: "mcp-task", startedAt: now - 1000 }),
      ],
    })
    mount(() => ActivityPill({ now: () => now }))
    feed.release()
    await flush(10)
    const trigger = host.querySelector(".cp-activity__trigger")!
    expect(text(trigger)).toBe("3 项进行中")
    expect(trigger.classList.contains("ui-activity")).toBe(true)
    click(trigger)
    await flush(20)
    const row = (id: string) => document.body.querySelector(`[data-activity-id="${id}"]`)!
    const lead = (id: string) => row(id).firstElementChild!
    expect(lead("dl").classList.contains("ui-logo")).toBe(true)
    expect(lead("dl").querySelector("[aria-label]")?.getAttribute("aria-label")).toBe("下载组件")
    expect(lead("cr").querySelector("[aria-label]")?.getAttribute("aria-label")).toBe("云端任务")
    expect(text(row("cr").querySelector(".cp-activity__title"))).toBe("竞品周报云端")
    expect(text(row("dl").querySelector(".cp-activity__title"))).toBe("下载文档转换组件")
    // 86 / 212 用了 1 分钟 ⇒ 剩下 126 约 1.5 分钟。
    expect(text(row("dl").querySelector(".cp-activity__meta"))).toBe("86 / 212 · 约 1 分钟 · 已用 1 分 0 秒")
    expect(text(row("cr").querySelector(".cp-activity__meta"))).toBe("已用 4 分 12 秒")
    expect(text(row("mq").querySelector(".cp-activity__meta"))).toContain("需注意")
    expect(row("dl").querySelector("[role='progressbar']")?.getAttribute("aria-valuenow")).toBe("41")
  })

  // #2000:行首对得上品牌的用设计系统现成的品牌标记(下载的 Word / Excel / PPT / PDF 文件、连接器、本机组件),其余仍是种类图标。
  test("下载的文件按类型、连接器与本机组件按来源用品牌标记;认不出的仍是通用图标", async () => {
    const feed = activityApi({
      revision: 1,
      items: [
        item("w", "running", { title: "季度经营分析.docx" }),
        item("p", "running", { title: "合同.PDF" }),
        item("z", "running", { title: "素材.zip" }),
        item("cr", "running", { title: "调研", kind: "cloud-run" }),
        item("gh", "running", { title: "同步议题", kind: "mcp-task", source: "github" }),
        item("gd", "running", { title: "整理文件", kind: "mcp-task", source: "Google Drive" }),
        item("wp", "running", { title: "发文章", kind: "mcp-task", source: "wordpress" }),
        item("lo", "running", { title: "下载文档转换组件", kind: "runtime-download", source: "libreoffice" }),
        item("sv", "running", { title: "下载本地语音识别模型", kind: "runtime-download", source: "sensevoice" }),
      ],
    })
    mount(() => ActivityPill({}))
    feed.release()
    await flush(10)
    click(host.querySelector(".cp-activity__trigger"))
    await flush(20)
    const lead = (id: string) => document.body.querySelector(`[data-activity-id="${id}"]`)!.firstElementChild!
    const brandPath = (id: string) => lead(id).querySelector("svg.brand")?.innerHTML
    const drawn = (markup: string) => {
      const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg")
      svg.innerHTML = markup
      return svg.innerHTML
    }
    expect(brandPath("w")).toBe(drawn(BRAND_PATHS.word))
    expect(brandPath("p")).toBe(drawn(BRAND_PATHS.pdf))
    expect(brandPath("gh")).toBe(drawn(BRAND_PATHS.github))
    expect(brandPath("gd")).toBe(drawn(BRAND_PATHS.drive))
    expect(brandPath("lo")).toBe(drawn(BRAND_PATHS.libreoffice))
    expect(lead("w").classList.contains("quiet")).toBe(false)
    expect(lead("w").querySelector("[aria-label]")?.getAttribute("aria-label")).toBe("下载产物")
    expect(lead("gh").querySelector("[aria-label]")?.getAttribute("aria-label")).toBe("连接器任务")
    // 认不出的来源(「wordpress」不是 Word)与没有品牌标记的组件仍用种类图标。
    for (const id of ["z", "cr", "wp", "sv"]) {
      expect(lead(id).querySelector("svg.brand"), `${id} 不该用品牌标记`).toBeNull()
      expect(lead(id).classList.contains("quiet")).toBe(true)
    }
  })

  test("有来源对话的条目可以回到那段对话", async () => {
    const feed = activityApi({ revision: 1, items: [item("r", "running", { kind: "cloud-run", origin: { directory: "/p", sessionID: "ses_1" } })] })
    const opened: unknown[] = []
    mount(() => ActivityPill({ onOpenOrigin: (origin: unknown) => opened.push(origin) }))
    feed.release()
    await flush(10)
    click(host.querySelector(".cp-activity__trigger"))
    await flush(20)
    click(byText(document.body, "button", "回到对话"))
    expect(opened).toEqual([{ directory: "/p", sessionID: "ses_1" }])
  })
})

// #1934(DESIGN-v033-shell-layout-a11y §4.13):摘要读共享现值(与头像菜单、模型选择器同一份);账本与七日用量按账号身份取,
// 登出 / 换号即清,旧账号迟到的回复丢掉;未登录只有一张登录引导卡。
// 反向验证(实测):把摘要改回 `accountService.summary()` 自己取 ⇒「摘要就是共享现值」与「换号」转红;把账本 / 七日用量的来源
// 改回不依赖账号 ⇒「换号」「登出」转红。
describe("AccountUsagePage", () => {
  type AuthStateFixture = import("../src/preload/types").AuthState
  type AccountSummaryFixture = import("../src/preload/types").AccountSummary

  const accountA: AuthStateFixture = { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 1, account: { email: "a@example.com" } }
  const accountB: AuthStateFixture = { status: "logged-in", mode: "platform", platformStatus: "ready", identityEpoch: 2, account: { email: "b@example.com" } }
  const loggedOut: AuthStateFixture = { status: "logged-out", mode: "platform" }

  const activeSummary = (balanceFen: number): AccountSummaryFixture => ({
    balanceFen,
    walletUsedFen: 0,
    plan: { id: "pro", name: "专业版", status: "active", window5h: { usedCredits: 62, limitCredits: 100, resetsInMin: 30 }, window7d: { usedCredits: 38, limitCredits: 100, resetsInMin: 6000 }, renewsAt: "", daysLeft: 3 },
    usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
    usageSeries: [],
  })
  const dailyOf = (tokens: number) => ({ days: Array.from({ length: 7 }, (_, index) => ({ date: `2026-12-0${index + 1}`, tokens: tokens * (index + 1), spendFen: 100 })) })
  const ledgerOf = (amount: number) => ({ transactions: [{ seq: 1, opId: "o", kind: "usage_settled", domain: "wallet", amount, createdAt: Date.UTC(2026, 11, 4, 2, 21) }] })

  /** main 那一侧的账户面:登录态可以推送;各条回复按当时的登录态给出,账本与七日用量可以压住不回。 */
  function accountApi(
    initial: AuthStateFixture,
    replies: {
      summary: (auth: AuthStateFixture) => unknown
      daily?: (auth: AuthStateFixture) => Promise<unknown>
      ledger?: (auth: AuthStateFixture) => Promise<unknown>
    },
  ) {
    let current = initial
    let push: (state: AuthStateFixture) => void = () => {}
    const seen = { summary: 0, daily: 0, ledger: 0, billing: [] as string[], signIns: 0 }
    api({
      auth: {
        getState: async () => current,
        subscribe: (callback: (state: AuthStateFixture) => void) => ((push = callback), () => {}),
        start: async () => void seen.signIns++,
      },
      cloud: { openBillingPage: async (page: string) => void seen.billing.push(page) },
      account: {
        summary: async () => (seen.summary++, replies.summary(current)),
        dailyUsage: () => (seen.daily++, replies.daily ? replies.daily(current) : Promise.resolve(dailyOf(10_000))),
        transactions: () => (seen.ledger++, replies.ledger ? replies.ledger(current) : Promise.resolve(ledgerOf(-284))),
      },
    })
    return {
      seen,
      set: async (state: AuthStateFixture) => {
        current = state
        push(state)
        await flush(30)
      },
    }
  }

  beforeEach(() => {
    resetAuthRecoveryForTests()
    accountState.resetAccountSummaryForTests()
  })
  afterEach(() => {
    resetAuthRecoveryForTests()
    accountState.resetAccountSummaryForTests()
  })

  test("余额、5h / 7d 额度(标题只写一次,脚注是剩余额度与重置时间)、近 7 日 token 与花费、账单;没有自动充值;摘要就是共享现值", async () => {
    let balance = 128450
    const main = accountApi(accountA, { summary: () => activeSummary(balance) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    const page = text(host)
    expect(page).toContain("a@example.com")
    expect(page).toContain("专业版")
    expect(page).toContain("¥1,284.50")
    const meter5h = host.querySelector('[role="meter"][aria-label="5 小时额度"]')!
    const meter7d = host.querySelector('[role="meter"][aria-label="7 天额度"]')!
    expect(meter5h.getAttribute("aria-valuenow")).toBe("62")
    expect(meter7d.getAttribute("aria-valuenow")).toBe("38")
    expect(text(meter5h).split("5 小时额度").length - 1).toBe(1)
    expect(text(meter7d).split("7 天额度").length - 1).toBe(1)
    expect(text(meter5h.querySelector(".ui-meter-f"))).toContain("剩余 38 额度")
    expect(text(meter7d.querySelector(".ui-meter-f"))).toContain("剩余 62 额度")
    expect(page).toContain("合计 28.0 万 token")
    expect(page).toContain("花费 ¥7.00")
    expect(page).toContain("用量结算")
    expect(page).toContain("−¥2.84")
    expect(page).not.toContain("自动充值")

    // 别处(菜单打开、回到窗口……)取新了共享现值,本页跟着变,本页自己不再取。
    balance = 99900
    const reads = main.seen.summary
    accountState.refreshAccountSummary()
    await flush(30)
    expect(main.seen.summary).toBe(reads + 1)
    expect(text(host)).toContain("¥999.00")
    expect(accountState.accountSummary()?.balanceFen).toBe(99900)

    // 打开充值页之前标记过期:付款回来不到 30 秒,回到窗口也一定重取。
    click(byText(host, "button", "充值"))
    expect(main.seen.billing).toEqual(["recharge"])
    const beforeFocus = main.seen.summary
    window.dispatchEvent(new Event("focus"))
    await flush(30)
    expect(main.seen.summary).toBe(beforeFocus + 1)
  })

  test("未登录:整页只有一张登录引导卡,不出带重试的错误卡,也不去取账户数据;「登录」打开登录", async () => {
    const main = accountApi(loggedOut, {
      summary: () => ({ error: "not-authenticated" }),
      daily: async () => ({ error: "not-authenticated" }),
      ledger: async () => ({ error: "not-authenticated" }),
    })
    mount(() => AccountUsagePage({}))
    await flush(30)
    expect(text(host).split("登录后可以查看账户与用量").length - 1).toBe(1)
    expect(host.querySelectorAll('[role="alert"]').length).toBe(0)
    expect(byText(host, "button", "重试")).toBeUndefined()
    expect(host.querySelector('[role="meter"]')).toBeNull()
    expect({ summary: main.seen.summary, daily: main.seen.daily, ledger: main.seen.ledger }).toEqual({ summary: 0, daily: 0, ledger: 0 })
    click(byText(host, "button", "登录"))
    await flush()
    expect(main.seen.signIns).toBe(1)
  })

  test("没有会员:页头「查看套餐」与「充值」并列;打开套餐页之前标记过期,回到窗口一定重取", async () => {
    const main = accountApi(accountA, { summary: () => ({ ...activeSummary(500), plan: { id: "none", status: "none" } }) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    expect(text(host)).toContain("未开通会员")
    expect(host.querySelector('[role="meter"]')).toBeNull()
    expect(byText(host, "button", "充值")).toBeDefined()
    click(byText(host, "button", "查看套餐"))
    await flush()
    expect(main.seen.billing).toEqual(["subscription"])
    const beforeFocus = main.seen.summary
    window.dispatchEvent(new Event("focus"))
    await flush(30)
    expect(main.seen.summary).toBe(beforeFocus + 1)
  })

  test("已登录但摘要取不到:说清原因并给重试,重试成功后显示", async () => {
    let fail = true
    accountApi(accountA, { summary: () => (fail ? { error: "network" } : activeSummary(128450)) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    expect(text(host)).toContain("暂时连不上账户服务")
    fail = false
    click(byText(host, "button", "重试"))
    await flush(30)
    expect(text(host)).toContain("¥1,284.50")
    expect(text(host)).not.toContain("暂时连不上账户服务")
  })

  test("换号:上一个账号的摘要、账本与七日用量不留;换号前发出、换号后才回来的回复丢掉", async () => {
    const held: Array<{ who: string; kind: "daily" | "ledger"; resolve: (value: unknown) => void }> = []
    const hold = (kind: "daily" | "ledger") => (auth: AuthStateFixture) =>
      new Promise<unknown>((resolve) => held.push({ who: auth.account?.email ?? "", kind, resolve }))
    const release = (who: string, kind: "daily" | "ledger", value: unknown) =>
      held.filter((entry) => entry.who === who && entry.kind === kind).forEach((entry) => entry.resolve(value))
    const main = accountApi(accountA, {
      summary: (auth) => activeSummary(auth.account?.email === "b@example.com" ? 500 : 128450),
      daily: hold("daily"),
      ledger: hold("ledger"),
    })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    expect(text(host)).toContain("¥1,284.50")

    await main.set(accountB)
    release("b@example.com", "ledger", ledgerOf(-284))
    release("b@example.com", "daily", dailyOf(10_000))
    await flush(10)
    // A 的账本与用量是换号之前发出的,这时才回来。
    release("a@example.com", "ledger", ledgerOf(10_000))
    release("a@example.com", "daily", dailyOf(1))
    await flush(30)

    const page = text(host)
    expect(page).toContain("b@example.com")
    expect(page).not.toContain("a@example.com")
    expect(page).toContain("¥5.00")
    expect(page).not.toContain("¥1,284.50")
    expect(page).toContain("−¥2.84")
    expect(page).not.toContain("+¥100.00")
    expect(page).toContain("合计 28.0 万 token")
    expect(page).not.toContain("合计 28 token")
  })

  test("登出:换成登录引导卡,上一个账号的数一个不留,共享现值也清空", async () => {
    const main = accountApi(accountA, { summary: () => activeSummary(128450) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    expect(text(host)).toContain("¥1,284.50")
    expect(text(host)).toContain("−¥2.84")

    await main.set(loggedOut)
    const page = text(host)
    expect(page).toContain("登录后可以查看账户与用量")
    for (const gone of ["a@example.com", "¥1,284.50", "−¥2.84", "合计"]) expect(page).not.toContain(gone)
    expect(accountState.accountSummary()).toBeNull()
  })
})

describe("ModelsProvidersPage", () => {
  test("平台模型矩阵给出窗口、单次输出、识图与倍率;自带密钥保存前可以测连通,密钥只发给 main", async () => {
    const tests: unknown[] = []
    const saved: unknown[] = []
    api({
      models: {
        catalog: async () => ({
          pricingBasisModelId: "flash",
          platformModels: [
            { id: "opus", name: "Claude Opus 5.5", brand: "anthropic", pricing: { input: 5, output: 5 }, limit: { context: 1_000_000, output: 128_000 }, imageInput: true },
            { id: "flash", name: "DeepSeek V4 Flash", brand: "deepseek", pricing: { input: 1, output: 1 }, limit: { context: 128_000, output: 32_000 }, imageInput: false },
          ],
          byokProviders: [{ id: "anthropic", name: "Anthropic", compat: "anthropic", baseURL: "https://api.anthropic.com", models: ["claude"] }],
        }),
        subscribeCatalog: () => () => {},
      },
      providers: {
        keyStatus: async () => ({ anthropic: { configured: true, source: "keychain", hint: "3f9a" } }),
        test: async (input: unknown) => (tests.push(input), { ok: true, ms: 320 }),
        setKey: async (id: string, key: string) => (saved.push([id, key]), { ok: true }),
        removeKey: async () => ({ ok: true }),
      },
    })
    mount(() => ModelsProvidersPage())
    await flush(30)
    const page = text(host)
    expect(page).toContain("可用 · ••••3f9a")
    expect(page).toContain("100 万")
    expect(page).toContain("12.8 万")
    expect(page).toContain("×5.0")
    expect(page).toContain("基准")
    click(byText(host, "button", "更新密钥"))
    await flush(20)
    const input = document.body.querySelector('.ui-dialog input[type="password"]') as HTMLInputElement
    input.value = "sk-new"
    input.dispatchEvent(new InputEvent("input", { bubbles: true, data: "sk-new" }))
    await flush()
    click(byText(document.body, "button", "测试"))
    await flush(10)
    expect(tests).toEqual([{ compat: "anthropic", baseURL: "https://api.anthropic.com", apiKey: "sk-new", model: "claude" }])
    expect(text(document.body)).toContain("连通,320 毫秒")
    click(byText(document.body, "button", "保存"))
    await flush(10)
    expect(saved).toEqual([["anthropic", "sk-new"]])
  })
})

describe("MemoryStoragePage 与 ContextMeter", () => {
  const memory = (id: string, state: MemoryItem["state"], scope: MemoryItem["scope"]): MemoryItem => ({ id, title: `记忆 ${id}`, scope, revision: "r1", relPath: `Memory/${id}.md`, updatedAt: 1, state })

  test("长期记忆:候选可确认、条目可删除(只删点的那条)、可打开文件夹;可回收缓存的数字直接给出", async () => {
    const calls: unknown[] = []
    api({
      extensionStorage: {
        snapshot: async () => ({ state: "ready", result: { code: "ok", blobsTotal: 3204, sweepableCount: 12, sweptCount: 0, keptByGrace: 4, warningCount: 0 } }),
        inspect: async () => ({ code: "ok", blobsTotal: 3204, sweepableCount: 12, sweptCount: 0, keptByGrace: 4, warningCount: 0 }),
        collect: async () => (calls.push("collect"), { code: "ok", blobsTotal: 3192, sweepableCount: 0, sweptCount: 12, keptByGrace: 4, warningCount: 0 }),
      },
      memory: {
        list: async () => [memory("a", "active", { kind: "project", projectKey: "/repo" }), memory("c", "candidate", { kind: "user-private" })],
        read: async () => ({ ok: false, code: "not-found", message: "" }),
        upsert: async () => ({ ok: false, code: "invalid", message: "" }),
        delete: async (ids: string[]) => (calls.push(["delete", ids]), { ok: true, deleted: ids }),
        confirmCandidate: async (id: string) => (calls.push(["confirm", id]), { ok: true, item: memory(id, "active", { kind: "user-private" }) }),
        openFolder: async () => void calls.push("open"),
        onChange: () => () => {},
      },
    })
    mount(() => MemoryStoragePage({ projectDirectory: "/repo" }))
    await flush(30)
    const page = text(host)
    expect(page).toContain("3,204")
    expect(page).toContain("待确认")
    expect(page).toContain("本项目")
    expect(page).toContain("所有项目")
    click(byText(host, "button", "确认"))
    click(byText(host, "button", "删除 记忆 a"))
    click(byText(host, "button", "打开记忆文件夹"))
    click(byText(host, "button", "立即回收"))
    await flush(10)
    expect(calls).toEqual([["confirm", "c"], ["delete", ["a"]], "open", "collect"])
  })

  test("上下文圆环:已用 / 窗口,点开看本次带入的规则、技能与记忆", async () => {
    const refs: unknown[] = []
    api({
      sessionInspector: {
        contextBreakdown: async (ref: unknown) => (
          refs.push(ref),
          { ok: true, usedTokens: 88_000, windowTokens: 200_000, sources: [{ kind: "instruction", id: "i", label: "Code Puppy 行为规则", bytes: 2048 }, { kind: "skill", id: "s", label: "代码审查", bytes: 40 }, { kind: "memory", id: "m", label: "长期记忆", bytes: 900 }] }
        ),
      },
    })
    mount(() => ContextMeter({ session: { directory: "/repo", sessionID: "ses_1" } }))
    await flush(20)
    const trigger = host.querySelector(".cp-context__trigger")
    expect(trigger?.getAttribute("aria-label")).toBe("上下文 44%")
    click(trigger)
    await flush(20)
    const panel = text(document.body)
    expect(panel).toContain("8.8 万 / 20.0 万")
    expect(panel).toContain("Code Puppy 行为规则")
    expect(panel).toContain("2.0 KB")
    expect(panel).toContain("代码审查")
    expect(refs[0]).toEqual({ directory: "/repo", sessionID: "ses_1" })
  })
})

describe("RuntimesPage", () => {
  test("组件就绪结果一目了然;安装走 main 的安装器;WSL 只跳设置", async () => {
    const installs: string[] = []
    const opened: string[] = []
    const status: RuntimeStatus[] = [
      { id: "libreoffice", state: "ready", version: "24.8", actions: [] },
      { id: "sensevoice", state: "missing", version: "2024-07-17", actions: ["install"] },
      { id: "cli", state: "unsupported", detail: "这个版本不提供命令行工具", actions: [] },
      { id: "wsl", state: "ready", actions: ["open-settings"] },
    ]
    api({ runtimes: { status: async () => status, installOrUpdate: async (id: string) => (installs.push(id), { ok: true }), onChange: () => () => {} } })
    mount(() => RuntimesPage({ onOpenSettings: (id: string) => opened.push(id) }))
    await flush(30)
    expect(host.querySelector('[data-runtime="libreoffice"]')?.getAttribute("data-state")).toBe("ready")
    expect(text(host)).toContain("这个版本不提供命令行工具")
    click(byText(host, "button", "安装"))
    click(byText(host, "button", "打开设置"))
    await flush(10)
    expect(installs).toEqual(["sensevoice"])
    expect(opened).toEqual(["wsl"])
  })

  // DESIGN-v033-shell-layout-a11y §4.16(`#1974`):主动取消下载不是失败 —— 给一句「已取消」,不报「没能安装」;真正的失败照旧报错。
  test("主动取消下载给「已取消」提示,不报「没能安装」;真正的失败照旧报错", async () => {
    toasts.length = 0
    const results = [{ ok: false, code: "cancelled" }, { ok: false, code: "failed", message: "relay refused" }]
    api({
      runtimes: {
        status: async () => [{ id: "sensevoice", state: "missing", version: "2024-07-17", actions: ["install"] }],
        installOrUpdate: async () => results.shift(),
        onChange: () => () => {},
      },
    })
    mount(() => RuntimesPage({}))
    await flush(30)
    click(byText(host, "button", "安装"))
    await flush(30)
    expect(toasts).toEqual([{ kind: "info", title: "已取消下载本地语音识别模型" }])
    click(byText(host, "button", "安装"))
    await flush(30)
    expect(toasts).toEqual([
      { kind: "info", title: "已取消下载本地语音识别模型" },
      { kind: "error", title: "没能安装本地语音识别模型" },
    ])
  })
})

describe("运行环境 → WSL 设置(spec 设置能力保留映射「WSL」)", () => {
  test("「打开设置」打开 WSL 对话框:本体与发行版状态来自 main;连接、启动、移除、刷新都交给 main", async () => {
    const calls: string[] = []
    let push: (event: { type: "state"; state: unknown }) => void = () => {}
    const state = {
      runtime: { available: true, version: "2.3.24", error: null },
      installed: [
        { name: "Ubuntu", version: 2, isDefault: true },
        { name: "Debian", version: 2, isDefault: false },
      ],
      online: [],
      distroProbes: {},
      opencodeChecks: {},
      pendingRestart: false,
      servers: [{ config: { id: "wsl:Ubuntu", distro: "Ubuntu" }, runtime: { kind: "stopped" } }],
      job: null,
    }
    const wsl = {
      getState: async () => state,
      subscribe: (cb: typeof push) => ((push = cb), () => {}),
      probeRuntime: async () => void calls.push("probe"),
      refreshDistros: async () => void calls.push("distros"),
      installWsl: async () => void calls.push("install-wsl"),
      installDistro: async () => {},
      probeAddable: async () => {},
      installOpencode: async () => {},
      openTerminal: async (name: string) => void calls.push(`terminal:${name}`),
      addServer: async (distro: string) => (calls.push(`add:${distro}`), { id: `wsl:${distro}`, distro }),
      removeServer: async (id: string) => void calls.push(`remove:${id}`),
      startServer: async (id: string) => void calls.push(`start:${id}`),
    }
    api({ runtimes: { status: async () => [{ id: "wsl", state: "ready", actions: ["open-settings"] }], installOrUpdate: async () => ({ ok: true }), onChange: () => () => {} } })
    mount(() => RuntimesSettings({ wsl: wsl as never }))
    await flush(30)
    expect(document.querySelector("[data-wsl-settings]")).toBeNull()
    click(byText(host, "button", "打开设置"))
    await flush(30)
    const dialog = document.querySelector("[data-wsl-settings]")!
    expect(dialog).not.toBeNull()
    expect(text(dialog)).toContain("版本 2.3.24")
    expect(text(dialog)).toContain("已停止")
    click(byText(dialog, "button", "启动"))
    await flush(10)
    click(byText(dialog, "button", "连接"))
    await flush(10)
    push({ type: "state", state: { ...state, servers: [{ config: { id: "wsl:Ubuntu", distro: "Ubuntu" }, runtime: { kind: "failed", message: "端口被占用" } }] } })
    await flush(10)
    expect(text(document.querySelector("[data-wsl-settings]"))).toContain("端口被占用")
    click(byText(document.body, "button", "刷新"))
    await flush(10)
    expect(calls).toEqual(["start:wsl:Ubuntu", "add:Debian", "probe", "distros"])
  })

  test("没有 WSL 管理器(非 Windows)时不出「打开设置」", async () => {
    api({ runtimes: { status: async () => [{ id: "wsl", state: "ready", actions: ["open-settings"] }], installOrUpdate: async () => ({ ok: true }), onChange: () => () => {} } })
    mount(() => RuntimesSettings({}))
    await flush(30)
    expect(byText(host, "button", "打开设置")).toBeUndefined()
  })
})
