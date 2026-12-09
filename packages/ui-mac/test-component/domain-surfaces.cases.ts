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
const { createSettingsStore } = await import("../src/renderer/features/settings/index")
const { CODEPUPPY_SETTINGS_DEFAULTS } = await import("../src/shared/settings-adapters")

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

  // #2000 item 29(owner 2026-12-09「显示任务自己报的当前状态（推荐）」;样张 #topbar-activity 的「正在分析来源 · 已用 …」):
  // 进行中的行在说明最前面写任务自己报的当前状态,后面是完成数 / 总数。
  test("进行中的连接器任务:说明先写任务自己报的当前状态,再写完成数 / 总数", async () => {
    const now = 600_000
    const feed = activityApi({
      revision: 1,
      items: [item("gh", "running", { title: "同步 GitHub 议题", kind: "mcp-task", startedAt: now - 30_000, detail: "正在拉取第 3 页", progress: { done: 128, total: 300, unit: "steps" } })],
    })
    mount(() => ActivityPill({ now: () => now }))
    feed.release()
    await flush(10)
    click(host.querySelector(".cp-activity__trigger")!)
    await flush(20)
    const meta = text(document.body.querySelector('[data-activity-id="gh"] .cp-activity__meta'))
    expect(meta, "进行中的行没有写任务自己报的状态").toMatch(/^正在拉取第 3 页 · 128 \/ 300 · /)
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
  // 每天花 fen 分,全在「对话」上。
  const dailyOf = (fen: number) => ({ days: Array.from({ length: 7 }, (_, index) => ({ date: `2026-12-0${index + 1}`, tokens: 0, spendFen: fen, spendBySource: { chat: fen } })) })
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
        dailyUsage: () => (seen.daily++, replies.daily ? replies.daily(current) : Promise.resolve(dailyOf(100))),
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

  // I-24:平台仍给 window5h(Lite / Max),页面不再显示 5 小时额度。
  test("余额、7 天额度(标题只写一次,标题行是百分比与重置时间,脚注是剩余额度)、没有 5 小时额度、近 7 日花费、账单;没有自动充值;摘要就是共享现值", async () => {
    let balance = 128450
    const main = accountApi(accountA, { summary: () => activeSummary(balance) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    const page = text(host)
    expect(page).toContain("a@example.com")
    expect(page).toContain("专业版")
    expect(page).toContain("¥1,284.50")
    const meter7d = host.querySelector('[role="meter"][aria-label="7 天额度"]')!
    expect(host.querySelectorAll('[role="meter"]').length).toBe(1)
    expect(page).not.toMatch(/5 ?小时/)
    expect(page).not.toContain("免费额度")
    expect(meter7d.getAttribute("aria-valuenow")).toBe("38")
    expect(text(meter7d).split("7 天额度").length - 1).toBe(1)
    expect(text(meter7d.querySelector(".ui-meter-f"))).toContain("剩余 62 额度")
    expect(text(meter7d.querySelector(".ui-meter-h .v"))).toMatch(/^38% · \d+ 月 \d+ 日重置$/)
    expect(page).toContain("合计 ¥7.00")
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

  test("没有会员:账户卡上有「查看套餐」,余额卡上有「充值」;打开套餐页之前标记过期,回到窗口一定重取", async () => {
    const main = accountApi(accountA, { summary: () => ({ ...activeSummary(500), plan: { id: "none", status: "none" } }) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    expect(text(host)).toContain("未开通会员")
    expect(host.querySelector('[role="meter"]')).toBeNull()
    // I-24:免费用户只说明每月有免费额度,不写数额(平台还没有这个字段)。
    const freeLine = text(host.querySelector(".sr-row .s"))
    expect(freeLine).toBe("免费用户每月有免费额度")
    expect(freeLine).not.toMatch(/\d/)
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
    release("b@example.com", "daily", dailyOf(100))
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
    expect(page).toContain("合计 ¥7.00")
    expect(page).not.toContain("合计 ¥0.07")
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

  // #2000 样张 #settings-account-usage:账户卡(头像、名字、会员、管理账户);手机号登录没有邮箱时不写「已登录」。
  test("#2000 账户卡:头像与名字,会员标记,「管理账户」打开网页账户页;没有邮箱写「我的账户」、头像「我」", async () => {
    const main = accountApi({ ...accountA, account: {} }, { summary: () => activeSummary(128450) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    const card = host.querySelector(".sr-row")!
    expect(text(card.querySelector(".avatar"))).toBe("我")
    expect(text(card.querySelector(".t"))).toBe("我的账户专业版")
    expect(card.querySelector(".ui-badge.ink")).not.toBeNull()
    expect(text(host)).not.toContain("已登录")
    expect(byText(host, "button", "查看套餐")).toBeUndefined()
    click(byText(card, "button", "管理账户"))
    await flush()
    expect(main.seen.billing).toEqual(["account"])
    // 余额在余额卡里,与充值同一张卡;额度条也在这张卡里。
    const wallet = host.querySelector(".cp-account__wallet")!
    expect(text(wallet.querySelector(".ui-kpi"))).toBe("余额¥1,284.50")
    expect(byText(wallet, "button", "充值")).toBeDefined()
    expect(wallet.querySelectorAll('[role="meter"]').length).toBe(1)
  })

  test("#2000 手机号登录没有邮箱:账户卡的名字写打码手机号,头像写它的第一个字;有邮箱仍写邮箱", async () => {
    const main = accountApi({ ...accountA, account: { phone: "138****0002" } }, { summary: () => activeSummary(128450) })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    const card = () => host.querySelector(".sr-row")!
    expect(text(card().querySelector(".avatar"))).toBe("1")
    expect(text(card().querySelector(".t"))).toBe("138****0002专业版")
    expect(text(host)).not.toContain("我的账户")

    await main.set({ ...accountA, account: { email: "a@example.com", phone: "138****0002" } })
    expect(text(card().querySelector(".avatar"))).toBe("A")
    expect(text(card().querySelector(".t"))).toBe("a@example.com专业版")
  })

  test("#2000 花费按来源叠加成一根柱,图例写来源、行尾写合计;悬停一天写出当天花费;页面不出现「token」", async () => {
    const day = (date: string, chat: number, web: number) => ({ date, tokens: 123_456, spendFen: chat + web, spendBySource: { ...(chat ? { chat } : {}), ...(web ? { web } : {}) } })
    accountApi(accountA, {
      summary: () => activeSummary(128450),
      daily: async () => ({ days: [day("2026-11-28", 620, 120), day("2026-11-29", 0, 0), day("2026-11-30", 180, 0), day("2026-12-01", 740, 640), day("2026-12-02", 890, 0), day("2026-12-03", 660, 220), day("2026-12-04", 510, 110)] }),
    })
    mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
    await flush(30)
    const figure = host.querySelector(".ui-chart-fig")!
    const bars = [...figure.querySelectorAll("rect.bar")]
    // 11-29 没花钱不画;其余 6 天有对话,4 天有联网。
    expect(bars.length).toBe(10)
    expect(new Set(bars.map((bar) => bar.getAttribute("fill")))).toEqual(new Set(["var(--a-chart-1)", "var(--a-chart-2)"]))
    expect([...figure.querySelector(".ui-legend")!.children].map((node) => text(node)).filter(Boolean)).toEqual(["对话", "联网搜索与读网页", "合计 ¥46.90"])
    expect([...figure.querySelectorAll("text.lbl")].map((node) => text(node)).at(-1)).toBe("今天")
    // 叠加:同一天的两段上下相接、同一个 x。
    const [chat, web] = bars.filter((bar) => text(bar.querySelector("title")).startsWith("12-01"))
    expect(chat!.getAttribute("x")).toBe(web!.getAttribute("x"))
    expect(Number(web!.getAttribute("y")) + Number(web!.getAttribute("height"))).toBeCloseTo(Number(chat!.getAttribute("y")), 5)
    expect(text(web!.querySelector("title"))).toBe("12-01 · 联网搜索与读网页:¥6.40")
    // 刻度写钱,不写 token。
    expect([...figure.querySelectorAll("text.axis")].map((node) => text(node))).toContain("¥0")
    const hits = [...figure.querySelectorAll("rect.hit")]
    hits[3]!.dispatchEvent(new Event("pointerenter"))
    expect(text(figure.querySelector("[data-chart-readout]"))).toBe("¥13.80")
    hits[3]!.dispatchEvent(new Event("pointerleave"))
    expect(figure.querySelector("[data-chart-readout]")).toBeNull()
    expect(text(host).toLowerCase()).not.toContain("token")
  })

  test("#2000 账单:时间、内容、类型、金额;按金额排序按数排、按时间排序按记账时刻(同一分钟也分先后)、导出写原值与到秒的时间", async () => {
    const at = Date.UTC(2026, 11, 4, 2, 21)
    // 三笔落在同一分钟里,服务端给的顺序不是时间顺序。
    const fact = (seq: number, second: number, kind: string, amount: number, source?: string) => ({ seq, opId: `o${seq}`, kind, domain: "wallet", amount, createdAt: at + second * 1000, ...(source ? { source } : {}) })
    accountApi(accountA, {
      summary: () => activeSummary(128450),
      ledger: async () => ({ transactions: [fact(3, 30, "usage_settled", -284, "chat"), fact(2, 50, "payment_credited", 50_000), fact(1, 10, "usage_settled", -1200, "web")] }),
    })
    const blobs: Blob[] = []
    const original = { create: URL.createObjectURL, revoke: URL.revokeObjectURL, click: HTMLAnchorElement.prototype.click }
    URL.createObjectURL = (blob: Blob) => (blobs.push(blob), "blob:test")
    URL.revokeObjectURL = () => {}
    HTMLAnchorElement.prototype.click = () => {}
    try {
      mount(() => AccountUsagePage({ now: () => Date.UTC(2026, 11, 4) }))
      await flush(30)
      const table = host.querySelector('table[aria-label="账单"]')!
      expect([...table.querySelectorAll("thead th")].map((th) => text(th))).toEqual(["时间", "内容", "类型", "金额"])
      const contents = () => [...table.querySelectorAll("tbody tr")].map((row) => [...row.querySelectorAll("td")].slice(1).map((td) => text(td)))
      expect(contents()).toEqual([
        ["对话", "用量结算", "−¥2.84"],
        ["充值", "—", "+¥500.00"],
        ["联网搜索与读网页", "用量结算", "−¥12.00"],
      ])
      click(table.querySelector("thead th:nth-child(4) button"))
      await flush()
      expect(contents().map((row) => row[2])).toEqual(["−¥12.00", "−¥2.84", "+¥500.00"])
      click(table.querySelector("thead th:nth-child(1) button"))
      await flush()
      expect(contents().map((row) => row[0])).toEqual(["联网搜索与读网页", "对话", "充值"])
      click(byText(host, "button", "导出"))
      await flush()
      expect(blobs.length).toBe(1)
      const csv = (await blobs[0]!.text()).replace(/^\uFEFF/, "").split("\r\n")
      expect(csv[0]).toBe("时间,内容,类型,金额")
      expect(csv.slice(1).map((line) => line.split(",").slice(1))).toEqual([
        ["对话", "用量结算", "-2.84"],
        ["充值", "—", "500"],
        ["联网搜索与读网页", "用量结算", "-12"],
      ])
      // 导出写到秒:同一分钟的三笔各是各的时间。
      expect(csv.slice(1).map((line) => line.split(",")[0]!.match(/^2026-12-0\d \d\d:\d\d:(\d\d)$/)?.[1])).toEqual(["30", "50", "10"])
    } finally {
      URL.createObjectURL = original.create
      URL.revokeObjectURL = original.revoke
      HTMLAnchorElement.prototype.click = original.click
    }
  })
})

describe("ModelsProvidersPage", () => {
  const catalog = (platformModels?: unknown[]) => ({
    platformProvider: { id: "codepuppy", name: "Code Puppy", npm: "" },
    pricingBasisModelId: "flash",
    platformModels: platformModels ?? [
      { id: "opus", name: "Claude Opus 5.5", brand: "anthropic", pricing: { input: 5, output: 5 }, limit: { context: 1_000_000, output: 128_000 }, imageInput: true },
      { id: "flash", name: "DeepSeek V4 Flash", brand: "deepseek", pricing: { input: 1, output: 1 }, limit: { context: 128_000, output: 32_000 }, imageInput: false },
    ],
    byokProviders: [
      { id: "anthropic", name: "Anthropic", brand: "anthropic", compat: "anthropic", baseURL: "https://api.anthropic.com", models: ["claude"] },
      { id: "deepseek", name: "DeepSeek", brand: "deepseek", compat: "openai", baseURL: "https://api.deepseek.com/v1", models: ["deepseek-chat"] },
    ],
  })
  const providersApi = (calls: unknown[], overrides: Record<string, unknown> = {}) => ({
    keyStatus: async () => ({ anthropic: { configured: true, source: "keychain", hint: "3f9a" }, deepseek: { configured: false, source: "none" }, "corp-gw": { configured: true, source: "keychain", hint: "9z9z" } }),
    listCustom: async () => [{ id: "corp-gw", name: "公司内网网关", compat: "openai", baseURL: "https://llm.corp.example/v1", models: ["qwen"] }],
    test: async (input: unknown) => (calls.push(["test", input]), { ok: true, ms: 320 }),
    testSaved: async (id: string, model: string) => (calls.push(["testSaved", id, model]), id === "corp-gw" ? { ok: false, reason: "密钥被拒绝" } : { ok: true, ms: 320 }),
    setKey: async (id: string, key: string) => (calls.push(["setKey", id, key]), { ok: true }),
    add: async (input: unknown) => (calls.push(["add", input]), { ok: true }),
    removeKey: async () => ({ ok: true }),
    remove: async () => ({ ok: true }),
    ...overrides,
  })
  const typeInto = (label: string, value: string) => {
    const field = [...document.body.querySelectorAll(".ui-dialog .ui-field")].find((node) => text(node.querySelector(".ui-label")) === label)!
    const input = field.querySelector("input") as HTMLInputElement
    input.value = value
    input.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
  }
  const pickOption = async (label: string, option: string) => {
    const field = [...document.body.querySelectorAll(".ui-dialog .ui-field")].find((node) => text(node.querySelector(".ui-label")) === label)!
    field.querySelector(".ui-select")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    await flush()
    click([...document.querySelectorAll("[role='option']")].find((node) => text(node) === option))
    await flush()
  }

  test("自带密钥只列接上的服务商:品牌标、可用、密钥后 4 位;每行测试走 main 的已保存密钥,失败的行标红给「更新密钥」", async () => {
    const calls: unknown[] = []
    api({ models: { catalog: async () => catalog(), subscribeCatalog: () => () => {} }, providers: providersApi(calls) })
    mount(() => ModelsProvidersPage())
    await flush(30)
    const rows = [...host.querySelectorAll("[data-provider-row]")].map((row) => row.getAttribute("data-provider-row"))
    expect(rows).toEqual(["anthropic", "corp-gw"])
    expect(text(host)).not.toContain("未配置密钥")
    const anthropic = host.querySelector('[data-provider-row="anthropic"]')!
    expect(anthropic.querySelector("svg[data-provider-mark='anthropic']")).not.toBeNull()
    expect(text(anthropic)).toContain("可用")
    expect(text(anthropic)).toContain("••••••••3f9a")
    click(byText(anthropic, "button", "测试"))
    await flush(10)
    expect(calls).toContainEqual(["testSaved", "anthropic", "claude"])
    expect(text(host.querySelector('[data-provider-row="anthropic"]'))).toContain("可用 · 320 毫秒")
    const gateway = () => host.querySelector('[data-provider-row="corp-gw"]')!
    expect(text(gateway())).toContain("llm.corp.example")
    click(byText(gateway(), "button", "测试"))
    await flush(10)
    expect(gateway().querySelector(".sr-row")!.classList.contains("is-error")).toBe(true)
    expect(text(gateway())).toContain("连不上")
    expect(text(gateway())).toContain("密钥被拒绝")
    expect(byText(gateway(), "button", "更新密钥")).toBeDefined()
    // 没有单独的「测试自定义节点」表单卡。
    expect(text(host)).not.toContain("测试自定义节点")
  })

  test("添加服务商:目录里的只填密钥;接入其它服务先测再存成一行(经 providers.add);换服务商时密钥与结果清空", async () => {
    const calls: unknown[] = []
    api({ models: { catalog: async () => catalog(), subscribeCatalog: () => () => {} }, providers: providersApi(calls) })
    mount(() => ModelsProvidersPage())
    await flush(30)
    click(byText(host, "button", "添加服务商"))
    await flush(20)
    typeInto("密钥", "sk-anthropic")
    await flush()
    click(byText(document.body, ".ui-dialog button", "测试"))
    await flush(10)
    expect(calls).toContainEqual(["test", { compat: "anthropic", baseURL: "https://api.anthropic.com", apiKey: "sk-anthropic", model: "claude" }])
    expect(text(document.body.querySelector(".ui-dialog"))).toContain("连通,320 毫秒")
    // 换成「其它服务」:上一家的密钥与测试结果不带过去。
    await pickOption("服务商", "其它服务(OpenAI / Anthropic 兼容)")
    expect((document.body.querySelector('.ui-dialog input[type="password"]') as HTMLInputElement).value).toBe("")
    expect(text(document.body.querySelector(".ui-dialog"))).not.toContain("连通")
    typeInto("名称", "Corp Gateway")
    typeInto("地址", "https://llm.corp.example/v1")
    typeInto("模型", "qwen-max, qwen-plus")
    typeInto("密钥", "sk-corp")
    await flush()
    click(byText(document.body, ".ui-dialog button", "保存"))
    await flush(10)
    expect(calls).toContainEqual(["add", { id: "corp-gateway", name: "Corp Gateway", compat: "openai", baseURL: "https://llm.corp.example/v1", apiKey: "sk-corp", models: ["qwen-max", "qwen-plus"] }])
    expect(calls.filter((call) => (call as unknown[])[0] === "setKey")).toEqual([])
  })

  // #2000 复审:中文名都落到 custom,第二家会把第一家整个换掉;取 id 时避开已有的服务与目录里的服务商。
  test("#2000 接入第二个中文名的服务:取一个没人用的 id,不覆盖已有的那一家", async () => {
    const calls: unknown[] = []
    const providers = providersApi(calls, {
      listCustom: async () => [{ id: "custom", name: "公司内网网关", compat: "openai", baseURL: "https://llm.corp.example/v1", models: ["qwen"] }],
    })
    api({ models: { catalog: async () => catalog(), subscribeCatalog: () => () => {} }, providers })
    mount(() => ModelsProvidersPage())
    await flush(30)
    for (const name of ["私人服务", "Anthropic"]) {
      click(byText(host, "button", "添加服务商"))
      await flush(20)
      await pickOption("服务商", "其它服务(OpenAI / Anthropic 兼容)")
      typeInto("名称", name)
      typeInto("地址", "https://llm.home.example/v1")
      typeInto("模型", "glm")
      typeInto("密钥", "sk-home")
      await flush()
      click(byText(document.body, ".ui-dialog button", "保存"))
      await flush(10)
    }
    expect(calls.filter((call) => (call as unknown[])[0] === "add").map((call) => ((call as unknown[])[1] as { id: string }).id)).toEqual(["custom-2", "anthropic-2"])
  })

  // #2000 复审:自定义服务「更新密钥」只写密钥(定义里的识图等声明不能被一次整条重写丢掉);存成功后上一次「连不上」清掉,「测试」回来。
  test("#2000 自定义服务测试失败后更新密钥:只写密钥,不重写定义;这一行回到可用并重新给「测试」", async () => {
    const calls: unknown[] = []
    api({ models: { catalog: async () => catalog(), subscribeCatalog: () => () => {} }, providers: providersApi(calls) })
    mount(() => ModelsProvidersPage())
    await flush(30)
    const gateway = () => host.querySelector('[data-provider-row="corp-gw"]')!
    click(byText(gateway(), "button", "测试"))
    await flush(10)
    expect(text(gateway())).toContain("连不上")
    click(byText(gateway(), "button", "更新密钥"))
    await flush(20)
    typeInto("密钥", "sk-new")
    await flush()
    click(byText(document.body, ".ui-dialog button", "保存"))
    await flush(20)
    expect(calls).toContainEqual(["setKey", "corp-gw", "sk-new"])
    expect(calls.filter((call) => (call as unknown[])[0] === "add")).toEqual([])
    expect(text(gateway())).not.toContain("连不上")
    expect(gateway().querySelector(".sr-row")!.classList.contains("is-error")).toBe(false)
    expect(byText(gateway(), "button", "测试")).toBeDefined()
  })

  // #2000 复审 R2:旧密钥的测试还在路上时存了新密钥 ⇒ 那次测试晚到的「连不上」不再算数(不把行标红、不藏「测试」)。
  test("#2000 测试还没回来就更新了密钥:旧密钥那次测试晚到的结果作废,这一行仍可用、「测试」还在", async () => {
    const calls: unknown[] = []
    let finishOld: (outcome: unknown) => void = () => {}
    api({
      models: { catalog: async () => catalog(), subscribeCatalog: () => () => {} },
      providers: providersApi(calls, {
        testSaved: (id: string, model: string) => (calls.push(["testSaved", id, model]), new Promise((resolve) => (finishOld = resolve))),
      }),
    })
    mount(() => ModelsProvidersPage())
    await flush(30)
    const anthropic = () => host.querySelector('[data-provider-row="anthropic"]')!
    click(byText(anthropic(), "button", "测试"))
    await flush(10)
    expect(calls).toContainEqual(["testSaved", "anthropic", "claude"])

    const more = anthropic().querySelector('[aria-label="Anthropic 更多操作"]')!
    more.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }))
    click(more)
    await flush(20)
    const update = [...document.querySelectorAll('[role="menuitem"]')].find((node) => text(node) === "更新密钥")!
    update.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, pointerType: "mouse" }))
    click(update)
    await flush(20)
    typeInto("密钥", "sk-new")
    await flush()
    click(byText(document.body, ".ui-dialog button", "保存"))
    await flush(20)
    expect(calls).toContainEqual(["setKey", "anthropic", "sk-new"])

    finishOld({ ok: false, reason: "密钥被拒绝" })
    await flush(20)
    expect(text(anthropic())).not.toContain("连不上")
    expect(anthropic().querySelector(".sr-row")!.classList.contains("is-error")).toBe(false)
    expect(byText(anthropic(), "button", "测试")).toBeDefined()
  })

  test("#2000 新对话默认模型:默认「自动」;选项是平台模型与已接上的自带密钥服务的模型;选一个即存成 服务商/模型", async () => {
    const calls: unknown[] = []
    api({ models: { catalog: async () => catalog(), subscribeCatalog: () => () => {} }, providers: providersApi(calls) })
    let settingsValue = structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)
    const settings = createSettingsStore({
      read: async () => ({ ok: true, value: settingsValue, revision: "r0" }),
      update: async (change) => ((settingsValue = change(settingsValue)), { value: settingsValue, revision: "r1" }),
      repair: async () => ({ value: settingsValue, revision: "r1" }),
      subscribe: () => () => {},
    })
    mount(() => ModelsProvidersPage({ settings }))
    await flush(30)
    const row = () => [...host.querySelectorAll(".sr-row")].find((node) => text(node).startsWith("新对话默认模型"))!
    expect(text(row().querySelector(".ui-select"))).toBe("自动")
    const trigger = row().querySelector<HTMLButtonElement>(".ui-select")!
    expect(trigger.disabled).toBe(false)
    trigger.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
    await flush(5)
    const options = [...document.querySelectorAll("[role='option']")]
    expect(options.map((node) => text(node))).toEqual(["自动", "Claude Opus 5.5", "DeepSeek V4 Flash", "claudeAnthropic", "qwen公司内网网关"])
    expect(options[1]!.querySelector("svg[data-provider-mark='anthropic']")).not.toBeNull()
    click(options[1])
    await flush(10)
    expect(settingsValue.models.newChat).toBe("codepuppy/opus")
    expect(text(row().querySelector(".ui-select"))).toBe("Claude Opus 5.5")
    expect(row().querySelector(".ui-select svg[data-provider-mark='anthropic']")).not.toBeNull()
    expect(text(row())).toContain("已保存")
  })

  test("平台模型表:窗口、单次输出、倍率、「基准」;输入输出倍率不同时表头说明顺序;都不识图时不显示识图列;表外不再套一层卡", async () => {
    api({
      models: {
        catalog: async () =>
          catalog([
            { id: "flash", name: "DeepSeek V4 Flash", brand: "deepseek", pricing: { input: 1, output: 1 }, limit: { context: 128_000, output: 32_000 }, imageInput: false },
            { id: "pro", name: "DeepSeek V4 Pro", brand: "deepseek", pricing: { input: 2, output: 4 }, limit: { context: 1_000_000, output: 64_000 }, imageInput: false },
          ]),
        subscribeCatalog: () => () => {},
      },
      providers: providersApi([]),
    })
    mount(() => ModelsProvidersPage())
    await flush(30)
    const headers = [...host.querySelectorAll("th")].map((th) => text(th))
    expect(headers).toEqual(["模型", "上下文", "单次输出", "价格(输入 / 输出)"])
    expect(text(host)).toContain("100 万")
    expect(text(host)).toContain("×2.0 / ×4.0")
    const basis = [...host.querySelectorAll(".cp-models__name")].find((name) => text(name).includes("基准"))!
    expect(basis.querySelector(".ui-badge")).not.toBeNull()
    expect(host.querySelector(".sg .ui-table-wrap")).toBeNull()
    // #2000:模型页按「万」与价格倍数说话,不写「token」「词元」。
    expect(text(host)).not.toMatch(/token|词元/i)
  })
})

describe("MemoryStoragePage 与 ContextMeter", () => {
  const memory = (id: string, state: MemoryItem["state"], scope: MemoryItem["scope"]): MemoryItem => ({ id, title: `记忆 ${id}`, scope, revision: "r1", relPath: `Memory/${id}.md`, updatedAt: 1, state })

  // #2000 样张 #settings-memory-storage:本机存储标题行写总量,卡里按类分段(以前只有缓存条目个数、五格数字);
  // 「可回收的缓存」一行一句话;「在对话中使用记忆」开关即存;有待确认的新记忆先给一条提示;条目可按全部 / 当前项目筛,写归属与日期。
  test("记忆与存储:按类占用与总量;可回收缓存一行;记忆开关即存;新记忆提示与查看;全部 / 当前项目筛选;确认、删除、打开文件夹、回收", async () => {
    const calls: unknown[] = []
    const updatedAt = new Date(2026, 10, 28, 9).getTime()
    api({
      storageUsage: async () => ({
        total: 8_400_000_000,
        categories: [
          { id: "sessions", bytes: 3_900_000_000 },
          { id: "extensions", bytes: 2_600_000_000 },
          { id: "cache", bytes: 1_200_000_000 },
          { id: "backups", bytes: 700_000_000 },
        ],
      }),
      extensionStorage: {
        snapshot: async () => ({ state: "ready", result: { code: "ok", blobsTotal: 3204, sweepableCount: 12, sweptCount: 0, keptByGrace: 4, warningCount: 0 } }),
        inspect: async () => ({ code: "ok", blobsTotal: 3204, sweepableCount: 12, sweptCount: 0, keptByGrace: 4, warningCount: 0 }),
        collect: async () => (calls.push("collect"), { code: "ok", blobsTotal: 3192, sweepableCount: 0, sweptCount: 12, keptByGrace: 4, warningCount: 0 }),
      },
      memory: {
        list: async () => [
          { ...memory("a", "active", { kind: "project", projectKey: "/repo" }), updatedAt },
          { ...memory("b", "active", { kind: "project", projectKey: "/other" }), updatedAt },
          { ...memory("c", "candidate", { kind: "user-private" }), updatedAt },
        ],
        read: async () => ({ ok: false, code: "not-found", message: "" }),
        upsert: async () => ({ ok: false, code: "invalid", message: "" }),
        delete: async (ids: string[]) => (calls.push(["delete", ids]), { ok: true, deleted: ids }),
        confirmCandidate: async (id: string) => (calls.push(["confirm", id]), { ok: true, item: memory(id, "active", { kind: "user-private" }) }),
        openFolder: async () => void calls.push("open"),
        onChange: () => () => {},
      },
    })
    let settingsValue = structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)
    const settings = createSettingsStore({
      read: async () => ({ ok: true, value: settingsValue, revision: "r0" }),
      update: async (change) => ((settingsValue = change(settingsValue)), { value: settingsValue, revision: "r1" }),
      repair: async () => ({ value: settingsValue, revision: "r1" }),
      subscribe: () => () => {},
    })
    mount(() => MemoryStoragePage({ projectDirectory: "/repo", settings }))
    await flush(30)
    // 本机存储:总量在标题行,四类按顺序分段。
    expect(text(host.querySelector("[data-storage-total]"))).toBe("7.8 GB")
    // 样张:图例四列,每列「名字 数」在一起。
    expect([...host.querySelectorAll(".cp-storage__usage .ui-legend > span")].map(text)).toEqual(["会话记录 3.6 GB", "扩展与组件 2.4 GB", "缓存 1.1 GB", "备份 668 MB"])
    const cacheRow = [...host.querySelectorAll(".sr-row")].find((row) => text(row).startsWith("可回收的缓存"))!
    expect(text(cacheRow)).toContain("12 个可回收 · 共 3,204 个 · 4 个刚用过,先留着 · 已安装的扩展不受影响")
    expect(host.querySelector(".ui-kv")).toBeNull()

    // 在对话中使用记忆:关掉即写进设置。
    const useMemory = [...host.querySelectorAll(".sr-row")].find((row) => text(row).startsWith("在对话中使用记忆"))!
    click(useMemory.querySelector("input"))
    await flush(10)
    expect(settingsValue.memory.inject).toBe(false)

    // 每次最多带入:默认 5 条,步进即写进设置。
    const maxItems = [...host.querySelectorAll(".sr-row")].find((row) => text(row).startsWith("每次最多带入"))!
    expect((maxItems.querySelector("input") as HTMLInputElement).value).toBe("5")
    expect(text(maxItems)).toContain("条")
    click(maxItems.querySelector('[aria-label="增加 每次最多带入"]'))
    await flush(10)
    expect(settingsValue.memory.maxItems).toBe(6)

    // 新记忆提示 → 查看:焦点落在那条的「确认」上。
    expect(text(host.querySelector(".cp-memory__notice"))).toContain("有 1 条来自对话的新记忆等你确认")
    click(byText(host.querySelector(".cp-memory__notice")!, "button", "查看"))
    await flush(5)
    expect((document.activeElement as HTMLElement | null)?.textContent?.trim()).toBe("确认")

    // 筛选:全部 3 / 当前项目 2(本项目 + 所有项目);每条写归属与日期。
    expect([...host.querySelectorAll(".ui-seg-item")].map(text)).toEqual(["全部3", "当前项目2"])
    const titles = () => [...host.querySelectorAll(".cp-memory__list .sr-row .t")].map((node) => text(node).replace("待确认", ""))
    expect(titles()).toEqual(["记忆 c", "记忆 a", "记忆 b"])
    expect(text([...host.querySelectorAll(".cp-memory__list .sr-row")].find((row) => text(row).includes("记忆 a")))).toContain("本项目 · 11-28")
    click([...host.querySelectorAll(".ui-seg-item")].find((node) => text(node).startsWith("当前项目")))
    await flush(5)
    expect(titles()).toEqual(["记忆 c", "记忆 a"])

    click(byText(host, "button", "确认"))
    click(byText(host, "button", "删除 记忆 a"))
    click(byText(host, "button", "打开记忆文件夹"))
    click(byText(host, "button", "立即回收"))
    await flush(10)
    expect(calls).toEqual([["confirm", "c"], ["delete", ["a"]], "open", "collect"])
  })

  // #2000 样张 #settings-memory-storage 弹层:百分比、「已用 X 万 / 共 Y 万」、规则与记忆 / 技能 / 对话 / 文件与工具结果 / 剩余的分段条(按万),
  // 本次带入逐项写多少(连接器量不出大小,只写名字与「连接器」),「压缩对话」交给引擎后重读。以前是一列字节数(「2.0 KB」),没有分段与压缩。
  test("上下文圆环:百分比与已用 / 共;按类分段的占用条与图例(万),含文件与工具结果;本次带入逐项写多少、连接器只写名字;压缩对话", async () => {
    const refs: unknown[] = []
    const detailRefs: unknown[] = []
    let compacted = 0
    api({
      sessionInspector: {
        contextBreakdown: async (ref: unknown) => (refs.push(ref), { ok: true, usedTokens: 88_000, windowTokens: 200_000 }),
        contextDetail: async (ref: unknown) => (
          detailRefs.push(ref),
          {
            ok: true,
            usedTokens: 88_000,
            windowTokens: 200_000,
            groups: { rules: 18_000, skills: 4_000, conversation: 42_000, files: 24_000 },
            sources: [
              { kind: "instruction", id: "i", label: "Code Puppy 行为规则", tokens: 1_200 },
              { kind: "skill", id: "s", label: "代码审查", tokens: 4_000 },
              { kind: "mcp", id: "sqlite", label: "SQLite" },
              { kind: "memory", id: "m", label: "长期记忆", tokens: 16_800 },
            ],
          }
        ),
      },
    })
    mount(() => ContextMeter({ session: { directory: "/repo", sessionID: "ses_1" }, onCompact: async () => void compacted++ }))
    await flush(20)
    const trigger = host.querySelector(".cp-context__trigger")
    expect(trigger?.getAttribute("aria-label")).toBe("上下文 44%")
    // 圆环只读水位;来源与分项等打开弹层才读。
    expect(detailRefs).toEqual([])
    click(trigger)
    await flush(20)
    expect(detailRefs).toEqual([{ directory: "/repo", sessionID: "ses_1" }])
    const panel = document.querySelector(".cp-context")!
    expect(text(panel.querySelector("[data-context-percent]"))).toBe("44%")
    expect(text(panel.querySelector("[data-context-amount]"))).toBe("已用 8.8 万 / 共 20.0 万")
    const bar = panel.querySelector(".ui-meter-bar.stack")!
    expect([...bar.querySelectorAll("i")].map((segment) => [segment.getAttribute("data-segment"), (segment as HTMLElement).style.width])).toEqual([
      ["规则与记忆", "9%"],
      ["技能", "2%"],
      ["对话", "21%"],
      ["文件与工具结果", "12%"],
    ])
    expect([...panel.querySelectorAll(".ui-legend > *")].map(text)).toEqual(["规则与记忆", "1.8 万", "技能", "4,000", "对话", "4.2 万", "文件与工具结果", "2.4 万", "剩余", "11.2 万"])
    expect([...panel.querySelectorAll(".cp-context__row")].map((row) => [row.getAttribute("data-kind"), text(row)])).toEqual([
      ["instruction", "Code Puppy 行为规则规则1,200"],
      ["skill", "代码审查技能4,000"],
      ["mcp", "SQLite连接器"],
      ["memory", "长期记忆长期记忆1.7 万"],
    ])
    expect(panel.querySelector(".cp-context__row svg")).not.toBeNull()
    expect(refs[0]).toEqual({ directory: "/repo", sessionID: "ses_1" })
    click(byText(panel, "button", "压缩对话"))
    await flush(20)
    expect(compacted).toBe(1)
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

  // owner 报:toast 说「已就绪」,徽标还停在「未安装」。下载中与装完的状态都要跟着 main 的推送走,状态只说一次。
  test("安装:徽标跟着推送从「正在下载」到「就绪」;下载中一条进度条与「已下 / 总量」,点过的按钮原地转圈,旁边可取消", async () => {
    let current: RuntimeStatus = { id: "sensevoice", state: "missing", version: "2024-07-17", actions: ["install"] }
    let changed: () => void = () => {}
    let finish: (value: { ok: true }) => void = () => {}
    const cancels: string[] = []
    api({
      runtimes: {
        status: async () => [current],
        installOrUpdate: () => new Promise((resolve) => (finish = resolve)),
        cancel: async (id: string) => (cancels.push(id), true),
        onChange: (cb: () => void) => ((changed = cb), () => {}),
      },
    })
    mount(() => RuntimesPage({}))
    await flush(30)
    const row = () => host.querySelector('[data-runtime="sensevoice"]')!.closest(".sr-row")!
    expect(text(row())).toContain("未安装")
    click(byText(host, "button", "安装"))
    current = { id: "sensevoice", state: "installing", version: "2024-07-17", progress: { done: 90 * 1024 * 1024, total: 212 * 1024 * 1024 }, actions: [] }
    changed()
    await flush(30)
    expect(text(row())).toContain("正在下载")
    expect(text(row())).not.toContain("未安装")
    expect(text(row().querySelector("[data-runtime-progress]"))).toBe("90 MB / 212 MB")
    expect(row().querySelectorAll("[role='meter']")).toHaveLength(1)
    expect(row().querySelector(".ui-meter-h")).toBeNull()
    expect(byText(row(), "button", "安装")?.getAttribute("aria-busy")).toBe("true")
    click(byText(row(), "button", "取消下载本地语音识别模型"))
    expect(cancels).toEqual(["sensevoice"])
    current = { id: "sensevoice", state: "ready", version: "2024-07-17", actions: [] }
    finish({ ok: true })
    await flush(30)
    expect(text(row())).toContain("就绪")
    expect(text(row())).not.toContain("正在下载")
    expect(byText(row(), "button", "安装")).toBeUndefined()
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

  // #2000 样张 #settings-memory-storage 运行环境:行首品牌标 / 图标;说明行写版本与包大小;下面一张「版本」卡,「复制」给报问题用的一整行。
  test("运行环境:行首有标,说明写版本与大小;版本卡写版本、渠道、构建日期与系统,复制一整行", async () => {
    const copied: string[] = []
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (value: string) => void copied.push(value) } })
    api({
      runtimes: {
        status: async () => [
          { id: "libreoffice", state: "ready", version: "24.8", bytes: 432_013_312, actions: [] },
          { id: "sensevoice", state: "missing", version: "2024-07-17", bytes: 241_172_480, actions: ["install"] },
          { id: "cli", state: "ready", detail: "终端里输入 codepuppy 打开", actions: [] },
        ],
        installOrUpdate: async () => ({ ok: true }),
        onChange: () => () => {},
      },
      buildIdentity: async () => ({ version: "0.3.5", channel: "prod", commit: "abc1234", date: "2026-12-08", origin: "release", os: "macOS 15.3", arch: "arm64", engine: "2.2.5" }),
    })
    mount(() => RuntimesSettings({}))
    await flush(30)
    expect([...host.querySelectorAll("[data-runtime-mark]")].map((mark) => [mark.getAttribute("data-runtime-mark"), mark.querySelector("svg") !== null])).toEqual([
      ["libreoffice", true],
      ["sensevoice", true],
      ["cli", true],
    ])
    expect(text(host.querySelector('[data-runtime="libreoffice"]'))).toContain("版本 24.8 · 412 MB")
    expect(text(host.querySelector('[data-runtime="sensevoice"]'))).toContain("版本 2024-07-17 · 230 MB")
    const card = host.querySelector("[data-version-card]")!
    // #2000 样张 #settings-memory-storage「版本」卡:Code Puppy / 构建 / 内核(随包引擎的版本)。
    expect([...card.querySelectorAll("dt, dd")].map(text)).toEqual(["Code Puppy", "0.3.5 · 正式版", "构建", "2026-12-08 · macOS 15.3 arm64", "内核", "2.2.5"])
    click(byText(card, "button", "复制"))
    await flush(5)
    expect(copied).toEqual(["Code Puppy 0.3.5 · 正式 · abc1234 · 2026-12-08 · 正式发布 · macOS 15.3 arm64"])
    expect(byText(card, "button", "已复制")).toBeDefined()
  })
})
