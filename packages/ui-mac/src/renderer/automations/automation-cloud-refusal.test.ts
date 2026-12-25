// [#969] 云档定时任务被拒绝时,**用户读到的那一行**。
//
// 保证(删掉本文件会失去什么):错误行可以整段回退成 `setError(r.reason)` —— 用户重新读到
// 「云端注册失败:schedule_limit_reached」这种给开发者看的标识符 —— 而全仓不会有任何东西变红。
// `#955` 只修 main 侧、票被关掉而症状仍在,就是这个形状。
//
// 判据挂在**生产自动化模式**上(左栏 + 主区页面;harness 见同目录的 -test-runtime.tsx),动作是真实 DOM
// 点击,断言是新建表单错误行 / 设置行 / 提示的 textContent。刻意不断言信号值、更不断言源码文本。
//
// 每格自带前提自检:点创建**之前**先确认表单真在云端、错误行不在场;点完确认 save 真被调用
// 过一次且入参 `execution === "cloud"`。少了这一步,「表单校验先行早返」会让后面的断言**空绿**。
//
// 同一个 harness 另挂几组判据(各自小节有说明):[#778] 任务详情里的云端停用理由、[#994] 删除 / 开关在
// 云端失败时的提示、[#1001] 保存时本机失败的错误行,以及 #shell-automations 的新建表单、任务详情与左栏。
//
// 边界(诚实声明):main → IPC 那一跳不在本文件里 —— renderer 结构上加载不到 main 模块,
// 这里的 `window.api.automations.save` 是 preload 边界上的桩。那一跳由 src/main 下走真实
// `ipcMain.handle` 的用例守着(automation-ipc-delete.cases.ts 的 [#969] 两条)。

import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import type * as Runtime from "./automation-refusal-test-runtime"
import { rendererRunRecord } from "../../shared/automation-types"
import { dict as en } from "../i18n/en"
import { dict as zh } from "../i18n/zh"

const runtimeDirectory = mkdtempSync(join(tmpdir(), "codepuppy-969-refusal-"))
await build({
  configFile: false,
  logLevel: "silent",
  plugins: [solidPlugin()],
  worker: { format: "es" },
  resolve: { dedupe: ["solid-js", "solid-js/web", "@solidjs/router"] },
  build: {
    emptyOutDir: true,
    outDir: runtimeDirectory,
    lib: {
      entry: join(import.meta.dir, "automation-refusal-test-runtime.tsx"),
      formats: ["es"],
      fileName: () => "automation-refusal-test-runtime.js",
    },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
})

GlobalRegistrator.register()
const runtime = (await import(
  pathToFileURL(join(runtimeDirectory, "automation-refusal-test-runtime.js")).href
)) as typeof Runtime

const disposers: Array<() => void> = []

// ── 独立字面量锚点 ────────────────────────────────────────────────────────────
// 这三张表是**手写**的,刻意不从 schedule-refusal-copy.ts import、也不从它派生:期望值取自被测
// 对象自己 = 自指等价链,一起改错就一起自洽(`ap#188` / `ap#197` 实测两次)。
// 平台侧的登记在 alpha-platform `packages/gateway/src/lib/schedules.ts` 的 SCHEDULE_REFUSAL_CODES
// 与 `docs/contracts/cloud-jobs-v1.md`;桌面自铸的 kebab 码在 codepuppy-cloud-schedules.ts。

/** 桌面**到得了**、因而必须给人话的码。 */
const MAPPED_CODES = [
  "schedule_limit_reached",
  "schedule_name_invalid",
  "schedule_cron_invalid",
  "schedule_interval_too_tight",
  "control_envelope_too_large",
  "rate_limited",
  "account_admission_rate_exceeded",
  "not-authenticated",
  "unauthorized",
  "no-cloud-endpoint",
  "network",
  "cloud-schedule-form-unsupported",
] as const

/**
 * 平台真实登记、但桌面注册信封**结构上发不出**的码 —— 刻意不映射(给它们写文案 = 写永不
 * 执行的死分支)。它们必须走回落、原样带着码上屏。
 */
const DELIBERATELY_UNMAPPED_CODES = [
  "schedule_autonomy_unsupported",
  "schedule_upload_unsupported",
  "schedule_budget_cap_exceeded",
  "denied_paths_unenforceable_for_execution_form",
] as const

/** 这些 i18n 键的文案质量由本文件守;与上表的映射码一一对应(顺序无关)。 */
const COPY_KEYS = [
  "codepuppy.auto.cloudErrLimitReached",
  "codepuppy.auto.cloudErrNameInvalid",
  "codepuppy.auto.cloudErrCronInvalid",
  "codepuppy.auto.cloudErrIntervalTooTight",
  "codepuppy.auto.cloudErrEnvelopeTooLarge",
  "codepuppy.auto.cloudErrRateLimited",
  "codepuppy.auto.cloudErrTenantRateLimited",
  "codepuppy.auto.cloudErrFormUnsupported",
  "codepuppy.ext.cloudErrAuth",
  "codepuppy.ext.cloudErrEndpoint",
  "codepuppy.ext.cloudErrNetwork",
] as const

beforeEach(() => {
  document.body.replaceChildren()
  runtime.installRootHost()
  runtime.installPreloadStub()
  runtime.resetHarness()
})

afterEach(() => disposers.splice(0).reverse().forEach((dispose) => dispose()))

afterAll(async () => {
  await GlobalRegistrator.unregister()
  rmSync(runtimeDirectory, { recursive: true, force: true })
})

async function flush() {
  for (let i = 0; i < 6; i++) await Promise.resolve()
  await new Promise((resolve) => setTimeout(resolve, 0))
}

function query<T extends Element>(selector: string): T {
  const el = document.querySelector<T>(selector)
  if (!el) throw new Error(`未找到元素:${selector}`)
  return el
}

function click(el: Element) {
  el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
}

const text = (el: Element | null | undefined) => (el?.textContent ?? "").trim()

/** 按下一个 Kobalte 控件(页签、菜单、选择框):它们在 pointerdown / pointerup 上响应。 */
function press(el: Element) {
  el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
  el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0 }))
  el.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
  click(el)
}

/** 主区里按可见文字找分段按钮(运行位置的「本机 / 云端」)。 */
function segment(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>(".cp-auto-page .ui-seg-item")].find((el) => text(el) === label)
  if (!found) throw new Error(`未找到分段按钮:${label}`)
  return found
}
const pressed = (el: Element) => el.getAttribute("aria-pressed") === "true" || el.hasAttribute("data-pressed")

/** 主区里按标题找设置行;没有就是 undefined。 */
const findRow = (title: string) => [...document.querySelectorAll<HTMLElement>(".cp-auto-page .sr-row")].find((row) => text(row.querySelector(".t")) === title)
function settingRow(title: string): HTMLElement {
  const found = findRow(title)
  if (!found) throw new Error(`未找到设置行:${title}`)
  return found
}

/** 按可见文字或可读名称找按钮。 */
function buttonIn(root: ParentNode, label: string): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((el) => text(el) === label || el.getAttribute("aria-label") === label)
  if (!found) throw new Error(`未找到按钮:${label}`)
  return found
}

/** 选择框:按下触发器,再点选项。 */
async function choose(row: Element, option: string): Promise<void> {
  press(row.querySelector(".ui-select")!)
  await flush()
  const item = [...document.querySelectorAll("[role='option']")].find((el) => text(el) === option)
  if (!item) throw new Error(`选择框里没有「${option}」`)
  press(item)
  await flush()
}

/** 新建表单的错误行。 */
const errorLine = () => {
  const el = document.querySelector("[data-automation-error] .tx")
  return el ? text(el) : null
}

/** 新建表单里写一句话。 */
async function typeSentence(value: string): Promise<void> {
  const box = query<HTMLTextAreaElement>(".cp-auto-page textarea")
  box.value = value
  box.dispatchEvent(new InputEvent("input", { bubbles: true }))
  await flush()
}

/** 挂上自动化模式(左栏 + 主区)。没有任务时主区就是新建表单。 */
async function mountAutomations(tasks: Runtime.ListedTask[] = []): Promise<void> {
  runtime.queueListedTasks(tasks)
  disposers.push(runtime.render(() => runtime.AutomationRefusalHarness(), query<HTMLElement>("#root")))
  runtime.openPanel()
  await flush()
}

/**
 * 走一遍真实用户路径:新建表单 → 写一句话 → 选运行位置 → 点「创建」。
 * 中间三条前提自检,任何一条不成立就抛(不让后面的断言空绿)。
 */
async function saveAsCloudTask(execution: "cloud" | "local" = "cloud"): Promise<void> {
  await mountAutomations()
  await typeSentence("每天 9 点检查本项目未处理的 TODO 并生成清单")
  const label = zh[execution === "cloud" ? "codepuppy.auto.execCloud" : "codepuppy.auto.execLocal"]
  click(segment(label))
  await flush()

  // 前提自检 ①:表单真在目标运行位置。
  expect(pressed(segment(label)), `运行位置没切到 ${execution}`).toBe(true)
  // 前提自检 ②:点创建之前错误行不在场(否则「错误行不含裸码」可能测的是上一格的残留)。
  expect(errorLine(), "点创建之前错误行就已经在了").toBeNull()

  click(buttonIn(query(".cp-auto-actions"), "创建"))
  await flush()

  // 前提自检 ③:保存真的被调用过一次,且入参确实是那个运行位置(表单早返会让它一次都不调)。
  const calls = runtime.saveCalls()
  expect(calls.length, "automations.save 没有被调用(表单在保存前就早返了)").toBe(1)
  expect(calls[0]!.execution).toBe(execution)
}

describe("[#969] 云档拒绝到达用户的那一跳", () => {
  test("前提自检:走通用户路径后,一个**成功**的保存不会留下任何错误行", async () => {
    runtime.queueSaveResult({ ok: true })
    await saveAsCloudTask()
    expect(errorLine()).toBeNull()
  })

  test("两个不同的可达码,各自渲染出各自的人话(不是同一句万能抱歉,也不是裸码)", async () => {
    runtime.queueSaveResult({ ok: false, reason: "云端注册失败:schedule_limit_reached", code: "schedule_limit_reached" })
    await saveAsCloudTask()
    const first = errorLine()

    // 先拆再清:harness 里的 toast 视口是挂在 body 上的 Portal,先清 body 会让它的拆除找不到节点。
    disposers.splice(0).reverse().forEach((dispose) => dispose())
    document.body.replaceChildren()
    runtime.installRootHost()
    runtime.resetHarness()
    runtime.queueSaveResult({ ok: false, reason: "云端注册失败:schedule_cron_invalid", code: "schedule_cron_invalid" })
    await saveAsCloudTask()
    const second = errorLine()

    expect(first).toBe(zh["codepuppy.auto.cloudErrLimitReached"])
    expect(second).toBe(zh["codepuppy.auto.cloudErrCronInvalid"])
    // 两段必须不等 —— 只断一个码杀不掉「所有码返回同一句」的实现。
    expect(first).not.toBe(second)
    for (const text of [first, second]) {
      expect(text).not.toContain("schedule_")
      expect(text).not.toContain("云端注册失败")
    }
  })

  test("刻意未映射的真码,原样出现在错误行上(不假装认识,也不是空行)", async () => {
    const code = "schedule_autonomy_unsupported"
    runtime.queueSaveResult({ ok: false, reason: `云端注册失败:${code}`, code })
    await saveAsCloudTask()

    const text = errorLine() ?? ""
    expect(text).toContain(code)
    // 走的是回落模板,不是任何一条人话文案。
    expect(text).toBe(zh["codepuppy.auto.cloudErrUnknown"].replace("{{code}}", code))
    for (const key of COPY_KEYS) expect(text).not.toBe(zh[key])
  })

  test("传输腿的伪码(未登录)也换成人话,不是一个英文 token", async () => {
    runtime.queueSaveResult({ ok: false, reason: "云端注册失败:not-authenticated", code: "not-authenticated" })
    await saveAsCloudTask()

    expect(errorLine()).toBe(zh["codepuppy.ext.cloudErrAuth"])
    expect(errorLine()).not.toContain("not-authenticated")
  })

  // 码取删除腿**真到得了**的那一个:DELETE /v1/cloud/schedules/:id 走的是
  // `schedAuth(c, "cloud.dispatch")`(rateLimit 默认 false)⇒ 两个 429 桶在这条腿上结构上发不出,
  // 拿 `rate_limited` 当夹具就是锚在到不了的形状上。`network` 由桌面自己的 authed() 铸,
  // 任何一条腿都到得了,且是有映射文案的码(不落回落模板 ⇒ 这条仍然断的是「给人话」)。
  test("云档改本地时云端删除被拒 ⇒ 同一行也给人话(main 走的是另一条腿,呈现必须一致)", async () => {
    runtime.queueSaveResult({ ok: false, reason: "云端删除失败:network", code: "network" })
    await saveAsCloudTask()

    expect(errorLine()).toBe(zh["codepuppy.ext.cloudErrNetwork"])
    expect(errorLine()).not.toContain("云端删除失败")
  })

  // [#1001] 改判:过去这一格断「原样显示 main 的 reason」—— 那正是用户读到英文串的缺陷本身。
  // main 现在每条保存失败都带 code;万一没带,面板说一句通用的人话,绝不把日志串上屏。
  test("没有 code 的失败 ⇒ 通用的保存失败人话,不上屏 main 给的 reason", async () => {
    runtime.queueSaveResult({ ok: false, reason: "invalid name" })
    await saveAsCloudTask()

    expect(errorLine()).toBe(zh["codepuppy.auto.saveFailed"])
    expect(errorLine()).not.toContain("invalid")
  })
})

describe("[#969] 映射表的边界与文案质量", () => {
  test("该给人话的码逐个都不落到回落模板上", () => {
    const fallbackOf = (code: string) => zh["codepuppy.auto.cloudErrUnknown"].replace("{{code}}", code)
    for (const code of MAPPED_CODES) {
      const copy = runtime.scheduleRefusalCopy(code)
      expect(copy, `${code} 没有人话文案`).not.toBe(fallbackOf(code))
      expect(copy, `${code} 的文案里出现了码本身`).not.toContain(code)
    }
    // 杀「复制粘贴同一句给多个码」:12 个映射码只允许收敛出 11 段文案 —— 唯一合并的是
    // not-authenticated / unauthorized 这对(同一件事,与 dispatch 面共用一句)。
    expect(new Set(MAPPED_CODES.map((c) => runtime.scheduleRefusalCopy(c))).size).toBe(COPY_KEYS.length)
  })

  test("结构上发不出的四个码逐个走回落、原样带码(顺手映射上去就红)", () => {
    for (const code of DELIBERATELY_UNMAPPED_CODES) {
      const copy = runtime.scheduleRefusalCopy(code)
      expect(copy, `${code} 被映射了 —— 桌面信封结构上发不出它,那是死分支`).toBe(
        zh["codepuppy.auto.cloudErrUnknown"].replace("{{code}}", code),
      )
      expect(copy).toContain(code)
    }
  })

  test("en 与 zh 的每条文案都真的解析出人话,且组内两两互异", () => {
    for (const [locale, dict] of [
      ["en", en],
      ["zh", zh],
    ] as const) {
      runtime.setLocale(locale)
      const seen = new Set<string>()
      for (const key of COPY_KEYS) {
        const copy = runtime.t(key)
        // t() 对缺失的键把 key 原样吐回 —— 那正是本票要消灭的「用户读到开发者标识符」。
        expect(copy, `${locale}/${key} 没有文案`).not.toBe(key)
        expect(copy, `${locale}/${key} 与字典不一致`).toBe(dict[key])
        // 只是个粗下界(真正钉死内容的是上面那条与字典逐字相等);zh 的「网络错误」本来就短。
        expect(copy.length, `${locale}/${key} 的文案太短,说不清发生了什么`).toBeGreaterThan(10)
        for (const code of [...MAPPED_CODES, ...DELIBERATELY_UNMAPPED_CODES]) {
          expect(copy, `${locale}/${key} 的文案里混进了分类码`).not.toContain(code)
        }
        seen.add(copy)
      }
      expect(seen.size, `${locale} 有重复文案`).toBe(COPY_KEYS.length)
    }
    runtime.setLocale("zh")
  })
})

// ── [#778] 云端停用理由:任务详情里那一句 ─────────────────────────────────────────────
//
// 理由值以 alpha-platform 主干 `packages/gateway/src/routes/cloud-schedules.ts` 的**写入点**为准
// (手写字面量,不从被测模块取):授权校验失败处写 execution_grant_missing / execution_grant_expired,
// 连续 overlap 熔断处写 stuck_job,连败熔断处写 consecutive_failures。四个值,平台今天只写这四个。
// 值 → 期望文案键的对应也是手写的独立锚点。

const DISABLED_REASON_COPY_KEYS = {
  consecutive_failures: "codepuppy.auto.cloudDisabledFailures",
  stuck_job: "codepuppy.auto.cloudDisabledStuck",
  execution_grant_missing: "codepuppy.auto.cloudDisabledGrantMissing",
  execution_grant_expired: "codepuppy.auto.cloudDisabledGrantExpired",
} as const

/** 平台今天不写、但设计稿里提过的一个值 —— 拿它当「面板不认识的理由」最贴近真实。 */
const UNKNOWN_DISABLED_REASON = "quota"

function cloudTask(id: string, cloudScheduleId: string): Runtime.ListedTask {
  return {
    id,
    name: `云端任务 ${id}`,
    nlText: "",
    schedule: { kind: "cron", expr: "0 9 * * *" },
    target: { projectDir: runtime.DEFAULT_DIR },
    prompt: "检查 TODO",
    execution: "cloud",
    cloudScheduleId,
    budget: { maxDurationMin: 15 },
    overlapPolicy: "skip",
    catchUpPolicy: "skip",
    notify: { system: true },
    enabled: true,
    createdAt: "2026-09-01T00:00:00.000Z",
    nextFireAt: null,
    running: false,
  }
}

/** 左栏的任务行。 */
const sideRows = () => [...document.querySelectorAll("aside[aria-label='自动化'] .cs-body .cs-item")]
const sideRow = (name: string) => sideRows().find((row) => text(row.querySelector(".stack .lbl")) === name)
const rowWhen = (name: string) => sideRow(name)?.querySelector("small")?.textContent

/** 任务详情里某个关键数字。 */
const kv = (label: string) => {
  const cell = [...document.querySelectorAll(".cp-auto-page .ui-kv > div")].find((item) => text(item.querySelector("dt")) === label)
  return cell ? text(cell.querySelector("dd")) : undefined
}

/** 任务详情的页签。 */
const tabButton = (label: string) => [...document.querySelectorAll(".cp-auto-page [role='tab']")].find((tab) => text(tab) === label)

/** 挂上自动化模式,在左栏点开这条任务(可选切到某个页签);返回详情根。前提自检:详情真打开了。 */
async function openTask(tasks: Runtime.ListedTask[], id: string, tab?: "运行记录" | "任务内容" | "设置"): Promise<HTMLElement> {
  await mountAutomations(tasks)
  const task = tasks.find((item) => item.id === id)!
  const row = sideRow(task.name)
  expect(row, `左栏没有「${task.name}」`).toBeDefined()
  click(row!.querySelector(".cs-hit")!)
  await flush()
  const detail = query<HTMLElement>(`[data-automation-detail='${id}']`)
  if (tab) {
    press(tabButton(tab)!)
    await flush()
  }
  return detail
}

/** 打开一条平台停用了的云端任务的详情,返回停用说明那一句。前提自检:云端回读真被调用过。 */
async function disabledNoticeFor(disabledReason: string): Promise<string> {
  disposers.splice(0).reverse().forEach((dispose) => dispose())
  document.body.replaceChildren()
  runtime.installRootHost()
  runtime.resetHarness()
  runtime.queueCloudSchedules([{ id: "sched_778", enabled: false, disabled_reason: disabledReason }])
  await openTask([cloudTask("auto-778", "sched_778")], "auto-778")
  expect(runtime.cloudSyncCalls(), "云端回读一次都没被调用 —— 后面的断言会空绿").toBeGreaterThan(0)
  return text(query("[data-automation-cloud-disabled]"))
}

describe("[U06] 云端任务显示平台上的真实启停与下次运行", () => {
  async function renderCloud(schedule: Runtime.CloudScheduleState): Promise<void> {
    runtime.queueCloudSchedules([schedule])
    await openTask([cloudTask("auto-u06", "sched_u06")], "auto-u06")
    expect(runtime.cloudSyncCalls(), "云端回读一次都没被调用 —— 后面的断言会空绿").toBeGreaterThan(0)
  }

  test("平台排了下一次 ⇒ 左栏与详情都写出那一次的时间(本机调度器不排云端任务,不能写「—」)", async () => {
    const next = new Date(2031, 0, 15, 7, 30).getTime()
    await renderCloud({ id: "sched_u06", enabled: true, next_fire_at: next, disabled_reason: null })
    expect(rowWhen("云端任务 auto-u06")).toBe(runtime.fmtWhen(next))
    expect(kv("下次运行")).toBe(runtime.fmtWhen(next))
    expect(query<HTMLInputElement>(".cp-auto-page input[aria-label='启用']").checked).toBe(true)
  })

  test("平台上已停用(本机记着开)⇒ 启用开关显示关,不写下次运行", async () => {
    await renderCloud({ id: "sched_u06", enabled: false, next_fire_at: new Date(2031, 0, 15, 7, 30).getTime(), disabled_reason: null })
    expect(query<HTMLInputElement>(".cp-auto-page input[aria-label='启用']").checked).toBe(false)
    expect(kv("下次运行")).toBe("已暂停")
    expect(rowWhen("云端任务 auto-u06")).toBe("已暂停")
  })
})

describe("[#778] 云端停用理由逐个说清「发生了什么、该做什么」", () => {
  test("四个已知理由各自渲染出自己那一句,两两不同,都不是兜底", async () => {
    const seen = new Map<string, string>()
    for (const [reason, key] of Object.entries(DISABLED_REASON_COPY_KEYS)) {
      const notice = await disabledNoticeFor(reason)
      expect(zh[key], `zh 缺 ${key}`).toBeTruthy()
      expect(notice, `${reason} 没有渲染成它自己那一句`).toContain(zh[key])
      expect(notice, `${reason} 落进了兜底`).not.toContain(zh["codepuppy.auto.cloudDisabledUnknown"].split("{{")[0]!)
      // 理由的原始标识符不上屏(用户读到的是人话,不是 execution_grant_expired)。
      expect(notice).not.toContain(reason)
      seen.set(reason, zh[key])
    }
    expect(new Set(seen.values()).size, "有两个理由共用了同一句").toBe(4)
  })

  test("不认识的理由走明确的兜底,带出原始理由,且不与任何已知理由的文案混淆", async () => {
    const notice = await disabledNoticeFor(UNKNOWN_DISABLED_REASON)
    expect(notice).toContain(zh["codepuppy.auto.cloudDisabledUnknown"].replace("{{reason}}", UNKNOWN_DISABLED_REASON))
    for (const key of Object.values(DISABLED_REASON_COPY_KEYS)) expect(notice).not.toContain(zh[key])
  })

  test("文案质量:en/zh 都有、互不相同、没有开发标识符;两种授权失效都提示关掉再打开开关", () => {
    const keys = [...Object.values(DISABLED_REASON_COPY_KEYS), "codepuppy.auto.cloudDisabledUnknown"] as const
    for (const [locale, dict, reenable] of [
      ["en", en, "off and on again"],
      ["zh", zh, "关掉再打开开关"],
    ] as const) {
      runtime.setLocale(locale)
      const seen = new Set<string>()
      for (const key of keys) {
        const copy = runtime.t(key)
        expect(copy, `${locale}/${key} 没有文案`).not.toBe(key)
        expect(copy, `${locale}/${key} 与字典不一致`).toBe(dict[key])
        for (const reason of Object.keys(DISABLED_REASON_COPY_KEYS)) expect(copy).not.toContain(reason)
        expect(copy, `${locale}/${key} 里混进了开发术语`).not.toMatch(/grant|stuck job|REQ-|#\d/i)
        seen.add(copy)
      }
      expect(seen.size, `${locale} 有重复文案`).toBe(keys.length)
      expect(runtime.t("codepuppy.auto.cloudDisabledGrantMissing")).toContain(reenable)
      expect(runtime.t("codepuppy.auto.cloudDisabledGrantExpired")).toContain(reenable)
    }
    runtime.setLocale("zh")
  })
})

// ── [#994] 删除 / 开关在云端失败时不再静默 ────────────────────────────────────────────
//
// 码取各自那条腿**真到得了**的:删除腿 `network`(桌面 authed() 铸,任何腿都到得了);开关腿
// `not-authenticated`(同上)。两者都有映射文案 ⇒ 断的是「给人话」,不是回落模板。

/** 设计系统(sonner)的提示:详情与左栏的失败提示都落在这里。 */
const sonnerToasts = () =>
  [...document.querySelectorAll("[data-sonner-toast]")].map((el) => ({
    title: el.querySelector("[data-title]")?.textContent ?? "",
    detail: el.querySelector("[data-description]")?.textContent ?? "",
  }))

/** 打开一条任务的详情,并自检动作之前没有提示。 */
async function renderDetailWith(task: Runtime.ListedTask): Promise<void> {
  await openTask([task], task.id)
  expect(sonnerToasts(), "动作之前就已经有提示了").toEqual([])
}

/** 详情页头「更多」里的「删除任务」。 */
async function deleteFromMenu(): Promise<void> {
  press(query(".cp-auto-page button[aria-label='更多']"))
  await flush()
  const item = [...document.querySelectorAll("[role='menuitem']")].find((el) => text(el) === zh["codepuppy.auto.delete"])
  expect(item, "「更多」里没有「删除任务」").toBeDefined()
  press(item!)
  await flush()
  await flush()
}

/** 运行表一行的「更多操作」菜单里按文字找菜单项(先按下触发器)。 */
async function rowMenuItem(row: Element, label: string): Promise<HTMLElement> {
  press(row.querySelector("button[aria-label^='更多操作']")!)
  await flush()
  // 关过的菜单可能还在退场:取最后打开的那一份。
  const item = [...document.querySelectorAll<HTMLElement>("[role='menuitem']")].findLast((el) => text(el) === label)
  if (!item) throw new Error(`「更多操作」里没有「${label}」`)
  return item
}

/** 本机运行的结果抽屉(挂在 body 下)。 */
const runSheet = () => document.querySelector<HTMLElement>("[data-automation-run-sheet]")

const enabledSwitch = () => query<HTMLInputElement>(".cp-auto-page input[aria-label='启用']")

describe("[#994] 删除 / 开关在云端失败时给出说明", () => {
  test("删除被云端拒绝 ⇒ 弹出说明原因的错误提示,那条自动化仍在左栏、详情还开着", async () => {
    runtime.queueRemoveResult({ ok: false, reason: "云端删除失败:network", code: "network" })
    await renderDetailWith(cloudTask("auto-994-del", "sched_994_del"))
    await deleteFromMenu()

    // 前提自检:删除真的发出去了(否则「没有提示」与「有提示」都可能是空测)。
    expect(runtime.removeCalls()).toEqual(["auto-994-del"])
    expect(sonnerToasts()).toEqual([{ title: zh["codepuppy.auto.removeFailed"], detail: zh["codepuppy.ext.cloudErrNetwork"] }])
    expect(document.body.textContent).not.toContain("云端删除失败")
    expect(sideRow("云端任务 auto-994-del")).toBeDefined()
    expect(document.querySelector("[data-automation-detail='auto-994-del']")).not.toBeNull()
  })

  test("开关被云端拒绝 ⇒ 弹出说明原因的错误提示,开关保持原状态", async () => {
    runtime.queueToggleResult({ ok: false, reason: "云端状态更新失败:not-authenticated", code: "not-authenticated" })
    await renderDetailWith(cloudTask("auto-994-sw", "sched_994_sw"))
    expect(enabledSwitch().checked, "开关起始不是开").toBe(true)

    click(enabledSwitch())
    await flush()
    await flush()

    expect(runtime.toggleCalls()).toEqual([["auto-994-sw", false]])
    expect(sonnerToasts()).toEqual([{ title: zh["codepuppy.auto.toggleFailed"], detail: zh["codepuppy.ext.cloudErrAuth"] }])
    expect(document.body.textContent).not.toContain("not-authenticated")
    expect(enabledSwitch().checked).toBe(true)
  })

  test("[U01] 全部暂停时云端任务没停住 ⇒ 弹出说明原因的错误提示,按钮仍是「全部暂停」", async () => {
    runtime.queuePauseAllResult({ ok: false, reason: "云端状态更新失败:network", code: "network" })
    await renderDetailWith(cloudTask("auto-u01-pause", "sched_u01_pause"))
    // 样张没有「全部暂停」:它在左栏标题旁(暂停 / 恢复全部任务的一个按钮)。
    const pauseAll = () => query<HTMLButtonElement>("aside[aria-label='自动化'] [data-automation-pause-all]")
    expect(pauseAll().getAttribute("aria-label")).toBe("全部暂停")

    click(pauseAll())
    await flush()
    await flush()

    expect(runtime.pauseAllCalls()).toEqual([true])
    expect(sonnerToasts()).toEqual([{ title: zh["codepuppy.auto.pauseAllFailed"], detail: zh["codepuppy.ext.cloudErrNetwork"] }])
    expect(pauseAll().getAttribute("aria-label")).toBe("全部暂停")
    expect(pauseAll().getAttribute("data-automation-pause-all")).toBe("running")
  })

  test("对照:删除与开关都成功时不弹错误提示(证明上面两格的提示不是恒在)", async () => {
    await renderDetailWith(cloudTask("auto-994-ok", "sched_994_ok"))
    click(enabledSwitch())
    await flush()
    await deleteFromMenu()

    expect(runtime.toggleCalls().length).toBe(1)
    expect(runtime.removeCalls().length).toBe(1)
    expect(sonnerToasts()).toEqual([])
  })

  test("开关失败提示的标题 en/zh 都有、不等于键名", () => {
    for (const [locale, dict] of [
      ["en", en],
      ["zh", zh],
    ] as const) {
      runtime.setLocale(locale)
      expect(runtime.t("codepuppy.auto.toggleFailed")).not.toBe("codepuppy.auto.toggleFailed")
      expect(runtime.t("codepuppy.auto.toggleFailed")).toBe(dict["codepuppy.auto.toggleFailed"])
    }
    runtime.setLocale("zh")
  })
})

// ── [#1001] 保存时本机失败:错误行给当前语言的人话 ─────────────────────────────────────
//
// 本地结构码是手写的独立锚点(不从 shared/automation-types 或被测模块取)。它们由 main 的存储层
// 校验铸出(codepuppy-automations.ts),与平台 snake 码、桌面传输 kebab 码结构上不相交。

const LOCAL_STORE_CODE_KEYS = {
  "automation-invalid": "codepuppy.auto.localErrInvalid",
  "automation-name-invalid": "codepuppy.auto.localErrName",
  "automation-prompt-invalid": "codepuppy.auto.localErrPrompt",
  "automation-project-dir-invalid": "codepuppy.auto.localErrProjectDir",
  "automation-schedule-invalid": "codepuppy.auto.localErrSchedule",
  "automation-duration-invalid": "codepuppy.auto.localErrDuration",
  "automation-storage-failed": "codepuppy.auto.localErrStorage",
} as const

// ── `#1572` AC5:`network` 且 main 认出卡在哪一层(`netLayer`)⇒ 三个动作都说那一层的那一句 ──────────
// 没有 netLayer 的 `network` 逐字不变,由上面「云档改本地时云端删除被拒」与 [#994] 删除那一格守着(仍断 cloudErrNetwork)。
// 期望值是字典原文代入「对方服务器」:日程走 main 直连,界面拿不到云服务的主机名。
const layered = (key: "codepuppy.net.dns" | "codepuppy.net.tcp" | "codepuppy.net.tlsSilent") => zh[key].replace("{{host}}", zh["codepuppy.net.hostFallback"])

describe("`#1572` 日程保存 / 删除 / 开关的联网失败说出卡在哪一层", () => {
  test("保存:network + netLayer:dns ⇒ 错误行说「解析不了」,不是泛化的网络错误", async () => {
    runtime.queueSaveResult({ ok: false, reason: "云端注册失败:network", code: "network", netLayer: "dns" })
    await saveAsCloudTask()
    expect(errorLine()).toContain("解析不了")
    expect(errorLine()).toBe(layered("codepuppy.net.dns"))
    expect(errorLine()).not.toBe(zh["codepuppy.ext.cloudErrNetwork"])
  })

  test("删除:network + netLayer:tcp ⇒ 提示说「连不上」", async () => {
    runtime.queueRemoveResult({ ok: false, reason: "云端删除失败:network", code: "network", netLayer: "tcp" })
    await renderDetailWith(cloudTask("auto-1572-del", "sched_1572_del"))
    await deleteFromMenu()
    expect(runtime.removeCalls()).toEqual(["auto-1572-del"])
    expect(sonnerToasts()).toEqual([{ title: zh["codepuppy.auto.removeFailed"], detail: layered("codepuppy.net.tcp") }])
  })

  test("开关:network + netLayer:tls-silent ⇒ 提示说加密握手没有回应", async () => {
    runtime.queueToggleResult({ ok: false, reason: "云端状态更新失败:network", code: "network", netLayer: "tls-silent" })
    await renderDetailWith(cloudTask("auto-1572-sw", "sched_1572_sw"))
    click(enabledSwitch())
    await flush()
    await flush()
    expect(runtime.toggleCalls()).toEqual([["auto-1572-sw", false]])
    expect(sonnerToasts()).toEqual([{ title: zh["codepuppy.auto.toggleFailed"], detail: layered("codepuppy.net.tlsSilent") }])
  })
})

describe("[#1001] 保存时本机失败给人话", () => {
  test("本地档保存、本机校验不过 ⇒ 错误行是人话,不是英文串", async () => {
    runtime.queueSaveResult({ ok: false, reason: "projectDir not a directory", code: "automation-project-dir-invalid" })
    await saveAsCloudTask("local")

    expect(errorLine()).toBe(zh["codepuppy.auto.localErrProjectDir"])
    expect(errorLine()).not.toContain("projectDir")
  })

  test("云端注册成功但本机保存失败 ⇒ 错误行是人话,不是半英半中的拼接", async () => {
    runtime.queueSaveResult({ ok: false, reason: "invalid name(云端注册已回滚)", code: "automation-name-invalid" })
    await saveAsCloudTask("cloud")

    expect(errorLine()).toBe(zh["codepuppy.auto.localErrName"])
    expect(errorLine()).not.toContain("invalid")
    expect(errorLine()).not.toContain("云端注册已回滚")
  })

  test("每个本地结构码逐个有自己的人话:不落回落模板、不含码、两两不同", () => {
    const fallbackOf = (code: string) => zh["codepuppy.auto.cloudErrUnknown"].replace("{{code}}", code)
    const copies = new Set<string>()
    for (const [code, key] of Object.entries(LOCAL_STORE_CODE_KEYS)) {
      const copy = runtime.scheduleRefusalCopy(code)
      expect(copy, `${code} 落进了「云端拒绝」的回落模板`).not.toBe(fallbackOf(code))
      expect(copy, `${code} 没有渲染成它自己那一句`).toBe(zh[key])
      expect(copy).not.toContain(code)
      copies.add(copy)
    }
    expect(copies.size).toBe(Object.keys(LOCAL_STORE_CODE_KEYS).length)
  })

  test("en 与 zh 的本地失败文案都有、与字典一致、不含英文校验串", () => {
    const devStrings = ["projectDir", "maxDurationMin", "invalid", "must be", "not a directory", "not found"]
    for (const [locale, dict] of [
      ["en", en],
      ["zh", zh],
    ] as const) {
      runtime.setLocale(locale)
      const seen = new Set<string>()
      for (const key of Object.values(LOCAL_STORE_CODE_KEYS)) {
        const copy = runtime.t(key)
        expect(copy, `${locale}/${key} 没有文案`).not.toBe(key)
        expect(copy, `${locale}/${key} 与字典不一致`).toBe(dict[key])
        for (const s of devStrings) expect(copy, `${locale}/${key} 混进了开发者字符串 ${s}`).not.toContain(s)
        seen.add(copy)
      }
      expect(seen.size, `${locale} 有重复文案`).toBe(Object.keys(LOCAL_STORE_CODE_KEYS).length)
    }
    runtime.setLocale("zh")
  })
})

// ── [#1592] 自动化页说清本机与云端(批准稿 docs/design/2026-10-30-req236-ux-config-pages #automation)──────

/** 挂上自动化模式(没有任务 ⇒ 主区就是新建表单)、写好一句话;返回前确认表单真的出来了。 */
async function openCreateForm(sentence = "每天 9 点检查本项目未处理的 TODO 并生成清单"): Promise<void> {
  await mountAutomations()
  expect(text(document.querySelector(".cp-auto-page .page-h h1")), "新建表单没出来").toBe("新建自动化")
  await typeSentence(sentence)
}

/** 新建表单「没认出时间」那一行里的「用 AI 解析」。 */
const llmButton = () => [...document.querySelectorAll<HTMLButtonElement>(".cp-auto-heard button")].find((b) => text(b) === zh["codepuppy.auto.llmParse"])

const hasCjk = (text: string) => /[㐀-鿿]/.test(text)

function localTask(id: string): Runtime.ListedTask {
  return { ...cloudTask(id, "unused"), name: `本机任务 ${id}`, execution: "local", cloudScheduleId: undefined }
}

describe("#1592 AC1:「用 AI 解析」的结果显示解析出的周期,占位符全是双花括号", () => {
  test("codepuppy.auto.* 的占位符只用 {{x}},且中英集合逐键相等", () => {
    const placeholders = (copy: string) => [...copy.matchAll(/\{\{(\w+)\}\}/g)].map((match) => match[1]).sort()
    const keys = Object.keys(zh).filter((key) => key.startsWith("codepuppy.auto.")) as Array<keyof typeof zh>
    expect(keys.length).toBeGreaterThan(50)
    for (const key of keys) {
      for (const copy of [zh[key], en[key as keyof typeof en]]) {
        expect(copy, `en 缺 ${key}`).toBeDefined()
        // 去掉合法的 {{x}} 后不得再剩任何 { 或 } —— 单花括号 i18n 库不替换,会原样上屏。
        expect(copy.replace(/\{\{\w+\}\}/g, ""), key).not.toMatch(/[{}]/)
      }
      expect(placeholders(en[key as keyof typeof en]), key).toEqual(placeholders(zh[key]))
    }
  })

  test("解析成功 ⇒ 提示是「已识别:<周期>」,界面上没有字面 {desc};「时间」一行换成识别出的周期", async () => {
    runtime.queueNlLlmResult({ ok: true, name: "周报", schedule: { kind: "cron", expr: "0 9 * * 1" }, prompt: "写周报" })
    // 确定性规则解析不出周期的一句话,才会露出「用 AI 解析」。
    await openCreateForm("饭点前提醒我写周报")
    expect(llmButton(), "「用 AI 解析」按钮不在").toBeDefined()
    click(llmButton()!)
    await flush()

    const hint = text(query(".cp-auto-heard"))
    expect(hint.startsWith("已识别：")).toBe(true)
    expect(hint.length).toBeGreaterThan("已识别:".length)
    expect(hint).not.toContain("{")
    expect(text(settingRow("时间").querySelector(".ui-select"))).toBe("每周")
  })
})

describe("#1592 AC2:云端任务的手动运行如实标为「在本机试跑」", () => {
  const runButton = () => query<HTMLButtonElement>(".cp-auto-page [data-automation-run-now]")
  async function hint(): Promise<string> {
    runButton().dispatchEvent(new FocusEvent("focusin", { bubbles: true }))
    await flush()
    return text(document.querySelector(".ui-tooltip"))
  }

  test("本机任务「立即运行」(悬停说加入队列);云端任务「在本机试跑」(悬停说不改云端排程);点击都调同一个 runNow", async () => {
    await openTask([localTask("auto-local"), cloudTask("auto-cloud", "sched_1")], "auto-local")
    expect(text(runButton())).toBe("立即运行")
    expect(await hint()).toBe("加入队列，按顺序运行")
    click(runButton())
    await flush()

    click(sideRow("云端任务 auto-cloud")!.querySelector(".cs-hit")!)
    await flush()
    expect(text(runButton())).toBe("在本机试跑")
    expect(await hint()).toBe("在本机跑一次，不改云端排程")
    click(runButton())
    await flush()
    expect(runtime.runNowCalls()).toEqual(["auto-local", "auto-cloud"])
  })
})

describe("#1592 AC3:选「云端」时收起云端不看的两项,运行位置下说清云端的运行条件", () => {
  test("云端 ⇒ 完成后通知我不显示,四条条件出现;切回本机 ⇒ 它连同原值回来", async () => {
    await openCreateForm()
    click(settingRow("完成后通知我").querySelector("input")!)
    await flush()
    expect(settingRow("完成后通知我").querySelector<HTMLInputElement>("input")!.checked).toBe(false)

    click(segment(zh["codepuppy.auto.execCloud"]))
    await flush()
    expect(findRow("权限")).toBeUndefined()
    expect(findRow("完成后通知我")).toBeUndefined()
    const note = text(settingRow("运行位置").querySelector(".s"))
    for (const line of ["应用关着也按时运行", "只发送执行内容，不读项目文件", "结果在下次打开应用时存入项目", "单次运行有时长上限"]) expect(note).toContain(line)

    click(segment(zh["codepuppy.auto.execLocal"]))
    await flush()
    expect(text(settingRow("运行位置").querySelector(".s"))).not.toContain("应用关着也按时运行")
    expect(settingRow("完成后通知我").querySelector<HTMLInputElement>("input")!.checked).toBe(false)
  })
})

describe("#1592 AC4:云端按 Code Puppy 账户登录状态说明,不按认证模式", () => {
  test("没登录账户 ⇒ 选「云端」时说明「需登录 Code Puppy 账户」+「登录」(点了真的发起登录)", async () => {
    runtime.setAuth({ status: "logged-out", mode: "byok" })
    await openCreateForm()

    click(segment(zh["codepuppy.auto.execCloud"]))
    await flush()
    const where = settingRow("运行位置")
    expect(text(where.querySelector(".s"))).toContain("需登录 Code Puppy 账户")
    click(query("[data-automation-sign-in]"))
    await flush()
    expect(runtime.authStartCalls()).toBe(1)
  })

  test("已登录、正在用自带 Key(mode=byok)⇒ 选「云端」不提示登录", async () => {
    runtime.setAuth({ status: "logged-in", mode: "byok", platformStatus: "ready" })
    await openCreateForm()

    click(segment(zh["codepuppy.auto.execCloud"]))
    await flush()
    expect(pressed(segment(zh["codepuppy.auto.execCloud"]))).toBe(true)
    expect(document.querySelector("[data-automation-sign-in]")).toBeNull()
  })
})

// owner 2026-12-09「定时任务全部按照 自动 档。」:新建与设置都不再选权限,存下的任务不带档位,也没有改成「自动」前的确认。
describe("#2000 定时任务一律按自动档", () => {
  test("新建:没有「权限」一行;选「每日总结」模板点创建就直接保存,不出确认,存下的任务不带档位;全程不调 window.confirm", async () => {
    const confirmCalls: string[] = []
    const original = window.confirm
    window.confirm = ((message?: string) => {
      confirmCalls.push(String(message))
      return true
    }) as typeof window.confirm
    try {
      await mountAutomations()
      click(buttonIn(query(".cp-auto-templates"), zh["codepuppy.auto.tplDailyName"]))
      await flush()
      expect(findRow("运行位置"), "新建表单没出来").toBeDefined()
      expect(findRow("权限")?.textContent, "还有「权限」一行").toBeUndefined()
      click(buttonIn(query(".cp-auto-actions"), "创建"))
      await flush()
      await flush()
      expect(document.querySelector("[data-automation-standard-confirm]")).toBeNull()
      expect(runtime.saveCalls()).toHaveLength(1)
      const saved = runtime.saveCalls()[0]!
      expect(saved).not.toHaveProperty("permissionProfile")
      expect(saved.target).not.toHaveProperty("agent")
      expect(confirmCalls).toEqual([])
    } finally {
      window.confirm = original
    }
  })

  test("任务详情「设置」:没有「权限」一行", async () => {
    await openTask([localTask("auto-tier")], "auto-tier", "设置")
    expect(findRow("完成后通知我"), "设置页没出来").toBeDefined()
    expect(findRow("权限")?.textContent, "还有「权限」一行").toBeUndefined()
  })
})

describe("#1592 AC6:立即运行与 AI 解析的失败按结构码出文案,原文不上屏", () => {
  test("立即运行被拒 ⇒ 提示是码对应的人话,不是 main 的原因串", async () => {
    runtime.queueRunNowResult({ ok: false, code: "automation-run-not-found", reason: "task not found" })
    await renderDetailWith(localTask("auto-cap"))
    click(query("[data-automation-run-now='auto-cap']"))
    await flush()
    await flush()
    expect(sonnerToasts().map((toast) => toast.title)).toEqual(["任务已删除"])
    expect(document.body.textContent).not.toContain("daily run cap")
  })

  test("AI 解析失败 ⇒ 错误行是码对应的人话(没识别出周期),不是模型原文", async () => {
    runtime.queueNlLlmResult({
      ok: false,
      code: "automation-parse-no-schedule",
      reason: "模型返回的结构不合法(缺 name/schedule/prompt 或周期过密)",
    })
    await openCreateForm("饭点前提醒我写周报")
    click(llmButton()!)
    await flush()
    expect(errorLine()).toBe("没识别出周期，请手动选择")
    expect(document.body.textContent).not.toContain("name/schedule/prompt")
  })

  test("运行记录:已知原因码出人话;没有码的失败只写「没能完成」,原文(scheduler not started / JSON)不上屏;失败的行在「更多操作」里给「重新运行」", async () => {
    const history = [
      { at: "2026-10-30T00:00:00.000Z", status: "failed" as const, summary: "scheduler not started", reasonCode: "automation-run-not-ready" as const },
      { at: "2026-10-29T00:00:00.000Z", status: "failed" as const, summary: "模型未返回可解析的 JSON" },
    ]
    await openTask([{ ...localTask("auto-fail"), lastRun: history[0], history }], "auto-fail")
    const rows = [...document.querySelectorAll(".cp-auto-page tbody tr")]
    expect(rows).toHaveLength(2)
    const result = (row: Element) => text(row.querySelectorAll("td")[3])
    expect(result(rows[0]!)).toContain("应用未就绪，本次未运行")
    expect(result(rows[1]!)).toContain("没能完成")
    expect(document.querySelector(".cp-auto-page tbody")!.textContent).not.toMatch(/scheduler|JSON/)
    press(await rowMenuItem(rows[1]!, "重新运行"))
    await flush()
    expect(runtime.runNowCalls()).toEqual(["auto-fail"])
  })

  // alpha-code#2000(0.3.5 实机):「每日站会摘要」被拒在「list_allowed_directories」上,运行记录里只写了「没能完成」。
  // SPEC-unattended-run-permissions BR-06 / 设计 §4.4:失败的那一步要写明工具名(补充信息写连接器名),文案是规格那一句;
  // 内容安全审核拦下的运行写明没通过审核。记录的形状照调度器写的(unattended-run.engine.cases.ts 的 AC-04 / AC-05、
  // moderation-automation.cases.ts 断言同一个 `blocked`)。
  test("#2000 被拒 / 连接器要补充信息 / 发出前或运行中没通过内容安全审核 ⇒ 结果一栏写明是哪一步,不是「没能完成」", async () => {
    const history = [
      {
        at: "2026-12-09T04:13:45.566Z",
        status: "failed" as const,
        durationMs: 123548,
        summary: "「read」需要确认。请先将这项操作设为“始终允许”，或在工具设置中“启用”后再运行任务。",
        blocked: { kind: "denied" as const, reason: "refused" as const, tool: "read" },
      },
      {
        at: "2026-12-08T04:13:45.566Z",
        status: "failed" as const,
        summary: "「elicitor」要补充信息,运行时没人能填。",
        blocked: { kind: "elicitation" as const, connector: "elicitor" },
      },
      {
        at: "2026-12-07T04:13:45.566Z",
        status: "failed" as const,
        summary: "这条任务没有发出去:没有通过内容安全审核。修改任务内容后可以重新运行。",
        blocked: { kind: "moderation" as const, stage: "send" as const },
      },
      {
        at: "2026-12-06T04:13:45.566Z",
        status: "failed" as const,
        summary: "运行到一半没有通过内容安全审核,任务停下了。修改任务内容后可以重新运行。",
        blocked: { kind: "moderation" as const, stage: "run" as const },
      },
    ]
    await openTask([{ ...localTask("auto-blocked"), lastRun: history[0], history }], "auto-blocked")
    const rows = [...document.querySelectorAll(".cp-auto-page tbody tr")]
    expect(rows).toHaveLength(4)
    const result = (row: Element) => text(row.querySelectorAll("td")[3])
    // 结果一栏只放原因;重新运行在「操作」一栏的「更多操作」里(SPEC-desktop-execution-feedback AC-03)。
    expect(result(rows[0]!)).toBe("「read」需要确认。请先将这项操作设为“始终允许”，或在工具设置中“启用”后再运行任务。")
    expect(result(rows[1]!)).toBe("「elicitor」要补充信息,运行时没人能填。")
    expect(result(rows[2]!)).toBe("这条任务没有发出去:没有通过内容安全审核。修改任务内容后可以重新运行。")
    expect(result(rows[3]!)).toBe("运行到一半没有通过内容安全审核,任务停下了。修改任务内容后可以重新运行。")
  })

  test("每个本地动作码在 en 下是英文人话(不含中文),不认识的码回落 undefined", () => {
    const codes = [
      "automation-run-not-found",
      "automation-parse-no-schedule",
      "automation-parse-unavailable",
      "automation-parse-blocked",
      "automation-run-not-ready",
    ]
    runtime.setLocale("en")
    const seen = new Set<string>()
    for (const code of codes) {
      const copy = runtime.automationActionCopy(code)!
      expect(copy, code).toBeDefined()
      expect(hasCjk(copy), `${code} 的英文文案里有中文:${copy}`).toBe(false)
      expect(copy).not.toContain(code)
      expect(copy).not.toMatch(/\{\{/)
      seen.add(copy)
    }
    expect(seen.size).toBe(codes.length)
    expect(runtime.automationActionCopy("automation-something-new")).toBeUndefined()
    expect(runtime.automationActionCopy(undefined)).toBeUndefined()
    runtime.setLocale("zh")
  })
})

describe("#1592 AC7:其余文字与批准稿文案对照表(自动化部分)一致", () => {
  test("zh 文案逐条对照", () => {
    const expected: Partial<Record<keyof typeof zh, string>> = {
      // 冻结稿 #automation(界面版本):整句句末有「。」。
      "codepuppy.auto.offlineNote": "应用关着时，本机任务不运行。",
      "codepuppy.auto.platformCost": "本机任务消耗平台额度。",
      "codepuppy.auto.kind.cron": "自定义",
      "codepuppy.auto.cronFormat": "格式：分 时 日 月 周",
      "codepuppy.auto.fPrompt": "执行内容",
      "codepuppy.auto.execLocal": "本机",
      "codepuppy.auto.cloudRunTitle": "云端运行",
      "codepuppy.auto.cloudNeedsLogin": "需登录 Code Puppy 账户",
      "codepuppy.auto.runNow": "立即运行",
      "codepuppy.auto.runErrNotFound": "任务已删除",
      "codepuppy.auto.runErrBusy": "另一个任务在运行",
      "codepuppy.auto.runErrDailyCap": "今日已达 {{cap}} 次上限",
      "codepuppy.auto.llmNeedsDir": "先选择项目",
      "codepuppy.auto.parsedLlm": "已识别：{{desc}}",
      "codepuppy.auto.parseErrUnavailable": "AI 暂不可用",
      "codepuppy.auto.parseErrBlocked": "内容未通过安全审核",
      "codepuppy.auto.openRun": "打开结果",
      "codepuppy.auto.tplDaily": "每日总结模板",
      "codepuppy.auto.disabledBreaker": "连续失败 {{n}} 次，已停用",
      "codepuppy.auto.cloudErrFormUnsupported": "云端不支持此间隔，请改用本机",
      "codepuppy.auto.saving": "保存中…",
      "codepuppy.auto.runReasonNotReady": "应用未就绪，本次未运行",
    }
    for (const [key, value] of Object.entries(expected)) expect(zh[key as keyof typeof zh], key).toBe(value)
  })

  test("云端说明不复述平台的数值上限(轮数 / token / 分钟)", () => {
    const cloudKeys = Object.keys(zh).filter((key) => key.startsWith("codepuppy.auto.cloudRun")) as Array<keyof typeof zh>
    expect(cloudKeys.length).toBe(5)
    for (const key of cloudKeys) {
      for (const copy of [zh[key], en[key as keyof typeof en]]) expect(copy, key).not.toMatch(/\d|token/i)
    }
  })
})


test("R5 automation-history open records the task directory before navigating; loading history records nothing", async () => {
  // Existing task fixture; history uses the persisted AutomationRunRecord shape (shared/automation-types.ts).
  const task = { ...cloudTask("history-open", "schedule-history"), history: [{ at: "2026-11-19T10:00:00.000Z", status: "ok" as const, target: { kind: "local-session" as const, engine: "automation" as const, sessionID: "ses_history" } }] }
  const recorded: Array<{ server: string; directory: string }> = []
  let release!: () => void
  window.api.recordWorkspaceOpen = (input) => {
    recorded.push(input)
    return new Promise((resolve) => { release = () => resolve({ recorded: true }) })
  }
  // 旧记录没有关联:落点以原会话自己所在的目录为准(这里就是任务的项目)。
  runtime.queueSessionDirectories({ ses_history: task.target.projectDir })
  await openTask([task], "history-open")
  expect(recorded).toEqual([])
  // 运行行「查看结果」⇒ 结果抽屉 ⇒「打开会话」(SPEC-desktop-execution-feedback AC-03)。
  click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
  await flush()
  expect(recorded).toEqual([])
  click(buttonIn(runSheet()!, "打开会话"))
  await flush()
  expect(recorded).toEqual([{ server: "http://127.0.0.1:65534", directory: task.target.projectDir }])
  expect(runtime.openedRuns).toEqual([])
  release()
  await flush()
  expect(runtime.openedRuns).toEqual([{ serverKey: "http://127.0.0.1:65534", url: "http://127.0.0.1:65534", sessionID: "ses_history" }])
})

// ── DESIGN-v033-plugins-preview-office §4.9 ────────────────────────────────────────────────────────────

const PLATFORM_COST = "消耗平台额度"

describe("#1965 额度说明按运行位置", () => {
  test("任务详情「设置」:本机任务 ⇒ 运行位置下说消耗平台额度;云端任务 ⇒ 说云端的运行条件,不说平台额度", async () => {
    await openTask([localTask("c-local"), cloudTask("c-cloud", "sched_c")], "c-local", "设置")
    expect(text(settingRow("运行位置").querySelector(".s"))).toContain(PLATFORM_COST)
    click(sideRow("云端任务 c-cloud")!.querySelector(".cs-hit")!)
    await flush()
    press(tabButton("设置")!)
    await flush()
    const where = text(settingRow("运行位置").querySelector(".s"))
    expect(where).not.toContain(PLATFORM_COST)
    expect(where).toContain("单次运行有时长上限")
  })

  test("新建表单:选本机 ⇒ 说消耗平台额度;选云端 ⇒ 不说;切回本机又出现", async () => {
    await openCreateForm()
    const where = () => text(settingRow("运行位置").querySelector(".s"))
    expect(where()).toContain(PLATFORM_COST)
    click(segment(zh["codepuppy.auto.execCloud"]))
    await flush()
    expect(where()).not.toContain(PLATFORM_COST)
    expect(text(query(".cp-auto-page"))).not.toContain(PLATFORM_COST)
    click(segment(zh["codepuppy.auto.execLocal"]))
    await flush()
    expect(where()).toContain(PLATFORM_COST)
  })
})

const LOCAL_RUN = { at: "2026-12-01T09:00:00.000Z", status: "ok" as const, target: { kind: "local-session" as const, engine: "automation" as const, sessionID: "ses_local_run" } }
const CLOUD_RUN = { at: "2026-12-02T09:00:00.000Z", status: "ok" as const, target: { kind: "cloud-job" as const, jobId: "job_7" }, runDir: "/Users/tester/proj-a/.codepuppy/runs/job_7" }
/** 旧记录:只有 sessionID,没有 target(不迁移、不推断 ⇒ 不可打开)。 */
const LEGACY_RUN = { at: "2026-11-30T09:00:00.000Z", status: "ok" as const, sessionID: "job_old" } as never

/** 打开一条带运行历史的任务的详情;返回运行表的各行。 */
async function openHistory(history: unknown[]): Promise<HTMLElement[]> {
  const task = { ...cloudTask("hist-1951", "sched_1951"), name: "每日调研", history: history as never }
  await openTask([task], "hist-1951")
  const rows = [...document.querySelectorAll<HTMLElement>(".cp-auto-page tbody tr")]
  expect(rows.length, "运行表的行没渲染出来").toBe(history.length)
  return rows
}

const buttonsIn = (el: Element) => [...el.querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? text(b))

describe("#1951 运行记录按 target 给入口", () => {
  // SPEC-desktop-execution-feedback AC-03:每一行都在时间与状态旁给固定的「查看结果」;入口按 target 分流。
  test("每一行都有「查看结果」;本机会话 ⇒ 结果抽屉里有「打开会话」;云作业 ⇒ 云作业结果;只有 sessionID 的旧记录抽屉里不给「打开会话」", async () => {
    const [local, cloud, legacy] = await openHistory([LOCAL_RUN, CLOUD_RUN, LEGACY_RUN])
    for (const row of [local!, cloud!, legacy!]) expect(buttonsIn(row)).toContain("查看结果")
    expect(buttonsIn(local!)).not.toContain("打开会话")

    // 云作业的运行目录在「更多操作」里。
    press(await rowMenuItem(cloud!, "在访达中显示"))
    await flush()

    click(buttonIn(legacy!, "查看结果"))
    await flush()
    expect(buttonsIn(runSheet()!)).not.toContain("打开会话")
    click(buttonIn(runSheet()!.closest(".ui-sheet")!, "关闭"))
    await flush()
    expect(runSheet()).toBeNull()

    click(buttonIn(local!, "查看结果"))
    await flush()
    expect(buttonsIn(runSheet()!)).toContain("打开会话")
  })

  // R1 审计 #1:回执丢失后原输入迟到受理,原会话里还排着那条输入 —— 清单里那一次是主进程投影过的(rendererRunRecord),
  // 不能有进入原会话的入口;撤清、结算之后的那一次照常可打开。AC-03 起「打开会话」只在结果抽屉与行的「更多操作」里,
  // 两处都逐行查;已结算那一行在两处都给,是两条否定断言的正向对照(入口整个没了时它先红)。
  test("迟到受理后打开原行:待确认与未撤清的那一次不给「打开会话」;已结算且已撤清的那一次照常给", async () => {
    const target = (sessionID: string) => ({ kind: "local-session" as const, engine: "interactive" as const, sessionID })
    const association = (n: number) => ({ directory: "/Users/tester/proj-a", sessionId: `ses_late_${n}`, promptId: `msg_late_${n}`, activation: "requested" as const })
    const unconfirmed = { at: "2026-12-03T09:00:00.000Z", runId: "auto-late-3", status: "unconfirmed" as const, stage: "stage" as const, association: association(3), target: target("ses_late_3") }
    const stoppedNotCleaned = { at: "2026-12-02T09:00:00.000Z", runId: "auto-late-2", status: "stopped" as const, stage: "stage" as const, association: association(2), target: target("ses_late_2") }
    const cleaned = { at: "2026-12-01T09:00:00.000Z", runId: "auto-late-1", status: "failed" as const, association: association(1), target: target("ses_late_1") }
    const [pending, stopped, settled] = await openHistory([unconfirmed, stoppedNotCleaned, cleaned].map(rendererRunRecord))
    const sheetOffers = async (row: HTMLElement) => {
      click(buttonIn(row, "查看结果"))
      await flush()
      expect(runSheet(), "结果抽屉没打开").not.toBeNull()
      const offered = buttonsIn(runSheet()!).includes("打开会话")
      click(buttonIn(runSheet()!.closest(".ui-sheet")!, "关闭"))
      await flush()
      expect(runSheet()).toBeNull()
      return offered
    }
    const menuOffers = async (row: HTMLElement) => {
      press(row.querySelector("button[aria-label^='更多操作']")!)
      for (let i = 0; i < 10_000 && !document.querySelector("[role='menu']:not([data-closed])"); i++) await flush()
      const open = [...document.querySelectorAll<HTMLElement>("[role='menu']:not([data-closed]) [role='menuitem']")]
      expect(open.length, "「更多操作」菜单没打开").toBeGreaterThan(0)
      const offered = open.some((item) => text(item) === "打开会话")
      press(row.querySelector("button[aria-label^='更多操作']")!)
      for (let i = 0; i < 10_000 && document.querySelector("[role='menu']:not([data-closed])"); i++) await flush()
      expect(document.querySelector("[role='menu']:not([data-closed])"), "「更多操作」菜单没关上").toBeNull()
      return offered
    }
    expect(await sheetOffers(pending!), "待确认那一次的结果抽屉给了「打开会话」").toBe(false)
    expect(await sheetOffers(stopped!), "未撤清那一次的结果抽屉给了「打开会话」").toBe(false)
    expect(await sheetOffers(settled!), "已结算那一次的结果抽屉没给「打开会话」").toBe(true)
    expect(await menuOffers(pending!), "待确认那一次的「更多操作」给了「打开会话」").toBe(false)
    expect(await menuOffers(stopped!), "未撤清那一次的「更多操作」给了「打开会话」").toBe(false)
    expect(await menuOffers(settled!), "已结算那一次的「更多操作」没给「打开会话」").toBe(true)
  })

  test("「查看结果」⇒ 侧栏:状态一行 + 交付清单;点「打开」交给窗口登记的产物打开方式(目录 = 任务项目,runId = 作业 id)", async () => {
    runtime.queueCloudStatus({ schema_version: 1, job_id: "job_7", status: "completed", autonomy: "pipeline", progress: { phase: "done" }, artifact_ids: ["art_1"], error: null })
    const report = { id: "art_1", name: "report.pdf", mime: "application/pdf", size: 12 }
    runtime.queueCloudArtifacts({ schema_version: 1, job_id: "job_7", status: "completed", artifacts: [report], artifact_ids: ["art_1"], result: null })
    const [, cloud] = await openHistory([LOCAL_RUN, CLOUD_RUN])
    click(buttonIn(cloud!, "查看结果"))
    await flush()
    await flush()
    const sheet = query("[data-cloud-job-result='job_7']")
    expect(sheet.textContent).toContain("每日调研")
    expect(query("[data-cloud-job-result='job_7'] [data-cloud-job-status] .ui-status").getAttribute("data-status")).toBe("success")
    expect(runtime.runListCalls()).toEqual([[runtime.DEFAULT_DIR, "job_7"]])
    const item = query("[data-cloud-job-result='job_7'] [data-run-deliverable='art_1']")
    expect(item.textContent).toContain("report.pdf")
    click([...item.querySelectorAll("button")].find((b) => b.textContent?.trim() === "打开")!)
    await flush()
    expect(runtime.openedArtifacts).toEqual([{ directory: runtime.DEFAULT_DIR, target: { kind: "RunArtifact", runId: "job_7", artifactId: "art_1", cloudMeta: report } }])
  })

  test("云清单读不到 ⇒ 说读不到并给「重试」;重试再读一次,读到就列出来", async () => {
    runtime.queueCloudStatus({ schema_version: 1, job_id: "job_7", status: "completed", autonomy: "pipeline", progress: { phase: "done" }, artifact_ids: ["art_1"], error: null })
    const report = { id: "art_1", name: "report.pdf", mime: "application/pdf", size: 12 }
    runtime.queueCloudArtifacts({ error: "network" }, { schema_version: 1, job_id: "job_7", status: "completed", artifacts: [report], artifact_ids: ["art_1"], result: null })
    const [cloud] = await openHistory([CLOUD_RUN])
    click(buttonIn(cloud!, "查看结果"))
    await flush()
    await flush()
    const sheet = () => query("[data-cloud-job-result='job_7']")
    expect(sheet().querySelector("[data-run-deliverable]")).toBeNull()
    const retry = [...sheet().querySelectorAll("button")].find((b) => b.textContent?.trim() === "重试")
    expect(retry, "云清单失败时应给重试").toBeDefined()
    click(retry!)
    await flush()
    await flush()
    expect(runtime.cloudArtifactCalls()).toEqual(["job_7", "job_7"])
    expect(sheet().querySelector("[data-run-deliverable='art_1']")?.textContent).toContain("report.pdf")
  })

  test("一件已下到本机、另一件还在云端 ⇒ 本机那件照列、云清单照拉:读不到时给重试,重试读到就把还在云端的那件也列出来", async () => {
    runtime.queueCloudStatus({ schema_version: 1, job_id: "job_7", status: "completed", autonomy: "pipeline", progress: { phase: "done" }, artifact_ids: ["art_a", "art_b"], error: null })
    const local = {
      descriptor: { schemaVersion: 1, id: "art_a", source: "cloud", name: "a.pdf", size: 12, trust: "sandboxed", role: "primary", contentRef: { kind: "http-stream", url: "/v1/cloud/artifacts/art_a/content", auth: "bearer" }, verification: { status: "unverified" }, provenance: { producer: "pipeline", jobId: "job_7" } },
      local: { savedPath: "artifacts/a.pdf", downloadedAt: "2026-12-02T09:01:00.000Z", bytesOnDisk: 12, state: "verified", warnings: [] },
    }
    runtime.queueRunList({ ok: true, entries: [local], legacyFiles: [] })
    const a = { id: "art_a", name: "a.pdf", mime: "application/pdf", size: 12 }
    const b = { id: "art_b", name: "b.pdf", mime: "application/pdf", size: 20 }
    runtime.queueCloudArtifacts({ error: "network" }, { schema_version: 1, job_id: "job_7", status: "completed", artifacts: [a, b], artifact_ids: ["art_a", "art_b"], result: null })
    const [cloud] = await openHistory([CLOUD_RUN])
    click(buttonIn(cloud!, "查看结果"))
    await flush()
    await flush()
    const sheet = () => query("[data-cloud-job-result='job_7']")
    expect(sheet().querySelector("[data-run-deliverable='art_a']")?.textContent).toContain("a.pdf")
    expect(sheet().querySelector("[data-run-deliverable='art_b']")).toBeNull()
    const retry = [...sheet().querySelectorAll("button")].find((b) => b.textContent?.trim() === "重试")
    expect(retry, "本机已有一件时,云清单读不到也要给重试").toBeDefined()
    click(retry!)
    await flush()
    await flush()
    expect(runtime.cloudArtifactCalls()).toEqual(["job_7", "job_7"])
    expect(sheet().querySelector("[data-run-deliverable='art_a']")?.textContent).toContain("已校验")
    const remaining = sheet().querySelector("[data-run-deliverable='art_b']")
    expect(remaining?.textContent).toContain("b.pdf")
    expect(remaining?.textContent).toContain("在云端")
  })
})

// ── SPEC-desktop-execution-feedback AC-03 / AC-13:本机运行的结果抽屉 ─────────────────────────────────────
// 同次回复与已核实文件读原会话的原回合(DESIGN §4.2);点文件走真实点击路径:先记工作区,再把预览绑在原会话、打开原会话。

type MessageFixture = { info: { id: string; role: "user" | "assistant" }; parts: unknown[] }
const R2_DISPLAY = { identity: { source: "builtin", origin: "", name: "write" }, technicalId: "write", authority: { kind: "not-asserted" }, location: { kind: "local" } }
const r2Text = (value: string, synthetic = false) => ({ id: `t-${value}`, type: "text", text: value, ...(synthetic ? { synthetic: true } : {}) })
const r2Write = (path: string, end: number) => ({ id: `w-${path}`, type: "tool", tool: "write", callID: path, state: { status: "completed", input: { path, filePath: path, content: "x" }, metadata: {}, time: { start: end - 1, end } }, display: R2_DISPLAY })
const R2_SESSION: MessageFixture[] = [
  { info: { id: "msg_prompt", role: "user" }, parts: [r2Text("这是无人值守的定时任务…")] },
  { info: { id: "msg_a1", role: "assistant" }, parts: [r2Write("standup/2026-12-10.md", 10), r2Text("站会摘要已写好")] },
  { info: { id: "msg_human", role: "user" }, parts: [r2Text("再改一下标题")] },
  { info: { id: "msg_a2", role: "assistant" }, parts: [r2Write("later.md", 30), r2Text("改好了")] },
]
const R2_TARGET = { kind: "local-session" as const, engine: "automation" as const, sessionID: "ses_r2" }

describe("SPEC-desktop-execution-feedback 结果抽屉", () => {
  test("AC-03 查看结果 ⇒ 原回合的回复与已核实文件(人工追问后的文件不算);点文件 ⇒ 先记工作区,再按原会话绑定预览并打开原会话", async () => {
    const run = { at: "2026-12-10T01:17:00.000Z", status: "ok" as const, durationMs: 90_000, runId: "run_r2", target: R2_TARGET, association: { directory: runtime.DEFAULT_DIR, promptId: "msg_prompt", activation: "requested" as const } }
    runtime.queueSessionPages({ ses_r2: R2_SESSION })
    const recorded: unknown[] = []
    window.api.recordWorkspaceOpen = async (input) => {
      recorded.push(input)
      return { recorded: true }
    }
    await openTask([{ ...localTask("auto-r2"), history: [run], lastRun: run }], "auto-r2")
    click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
    await flush()
    await flush()
    const sheet = runSheet()!
    expect(text(sheet.querySelector("[data-automation-reply]"))).toBe("站会摘要已写好")
    expect([...sheet.querySelectorAll("[data-automation-open-file]")].map((el) => el.getAttribute("data-automation-open-file"))).toEqual(["standup/2026-12-10.md"])

    click(query("[data-automation-open-file='standup/2026-12-10.md']"))
    await flush()
    expect(recorded).toEqual([{ server: "http://127.0.0.1:65534", directory: runtime.DEFAULT_DIR }])
    expect(runtime.openedRuns).toEqual([{ serverKey: "http://127.0.0.1:65534", url: "http://127.0.0.1:65534", sessionID: "ses_r2" }])
    // 预览请求绑在原会话:别的会话取不走,原会话取得到。
    expect(runtime.takePreview(runtime.DEFAULT_DIR, { serverKey: "http://127.0.0.1:65534", sessionID: "ses_other" })).toBeUndefined()
    expect(runtime.takePreview(runtime.DEFAULT_DIR, { serverKey: "http://127.0.0.1:65534", sessionID: "ses_r2" })).toEqual({ kind: "WorkspaceFile", relPath: "standup/2026-12-10.md" })
  })

  test("AC-13 待确认的运行 ⇒ 写明停在哪一步、UTC 时刻与参考号;暂存未唤起不给打开会话;「重新查看」按原 runId 只读补核", async () => {
    const run = {
      at: "2026-12-10T01:17:00.000Z",
      status: "unconfirmed" as const,
      runId: "run_pending",
      stage: "wait" as const,
      target: R2_TARGET,
      association: { directory: runtime.DEFAULT_DIR, sessionId: "ses_r2", activation: "not-requested" as const },
    }
    await openTask([{ ...localTask("auto-r2p"), history: [run], lastRun: run }], "auto-r2p")
    click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
    await flush()
    const sheet = runSheet()!
    expect(buttonsIn(sheet)).not.toContain("打开会话")
    // 诊断按样张折叠着;展开后列出阶段、UTC 时刻与参考号。
    press(query("[data-automation-diagnostics] .ui-collapse-h"))
    await flush()
    const diagnostics = text(sheet.querySelector("[data-automation-diagnostics]"))
    expect(diagnostics).toContain("2026-12-10 01:17:00 UTC")
    expect(diagnostics).toContain("run_pending")
    expect(sheet.textContent).toContain(`停在「`)

    runtime.queueRecheck({ ok: true, record: { ...run, status: "ok", summary: "补核后已完成" } })
    click(query("[data-automation-recheck='run_pending']"))
    await flush()
    await flush()
    expect(runtime.recheckCalls()).toEqual([["auto-r2p", "run_pending"]])
    expect(runtime.runNowCalls()).toEqual([])
  })

  test("AC-13 运行中遇到故障、补核后已结算 ⇒ 诊断(屏上与复制的文本)仍写出当时的环节与 UTC 时刻", async () => {
    const run = {
      at: "2026-12-10T01:17:00.000Z",
      status: "ok" as const,
      runId: "run_fault",
      observed: { stage: "result" as const, at: "2026-12-10T01:19:05.000Z" },
      target: R2_TARGET,
      association: { directory: runtime.DEFAULT_DIR, promptId: "msg_prompt", activation: "requested" as const },
    }
    runtime.queueSessionPages({ ses_r2: R2_SESSION })
    const copiedText: string[] = []
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (value: string) => void copiedText.push(value) },
    })
    await openTask([{ ...localTask("auto-fault"), history: [run], lastRun: run }], "auto-fault")
    click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
    await flush()
    await flush()
    const sheet = runSheet()!
    press(query("[data-automation-diagnostics] .ui-collapse-h"))
    await flush()
    const diagnostics = text(sheet.querySelector("[data-automation-diagnostics]"))
    expect(diagnostics).toContain("读取结果")
    expect(diagnostics).toContain("2026-12-10 01:19:05 UTC")
    click(buttonIn(sheet, "复制脱敏诊断"))
    await flush()
    expect(copiedText).toHaveLength(1)
    expect(copiedText[0]).toContain("出问题的环节:读取结果")
    expect(copiedText[0]).toContain("出问题的时刻:2026-12-10 01:19:05 UTC")
  })

  test("AC-03 旧记录(没有关联)跑在 A,任务后来改到 B ⇒ 同次文件按原会话的目录 A 读(绝对路径回执不被过滤),点文件记 A、预览请求绑 A 与原会话", async () => {
    const A = "/Users/tester/proj-a-old"
    const run = { at: "2026-12-10T01:17:00.000Z", status: "ok" as const, target: R2_TARGET }
    runtime.queueSessionDirectories({ ses_r2: A })
    runtime.queueSessionPages({
      ses_r2: [
        { info: { id: "msg_prompt", role: "user" }, parts: [r2Text("这是无人值守的定时任务…")] },
        { info: { id: "msg_a1", role: "assistant" }, parts: [r2Write(`${A}/standup/old.md`, 10), r2Text("旧项目里写好了")] },
      ],
    })
    const recorded: unknown[] = []
    window.api.recordWorkspaceOpen = async (input) => (recorded.push(input), { recorded: true })
    await openTask([{ ...localTask("auto-moved"), target: { projectDir: "/Users/tester/proj-b-now" }, history: [run], lastRun: run }], "auto-moved")
    click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
    await flush()
    await flush()
    expect([...runSheet()!.querySelectorAll("[data-automation-open-file]")].map((el) => el.getAttribute("data-automation-open-file"))).toEqual(["standup/old.md"])
    click(query("[data-automation-open-file='standup/old.md']"))
    await flush()
    expect(recorded).toEqual([{ server: "http://127.0.0.1:65534", directory: A }])
    expect(runtime.pendingPreview()).toEqual({ directory: A, target: { kind: "WorkspaceFile", relPath: "standup/old.md" }, session: { serverKey: "http://127.0.0.1:65534", sessionID: "ses_r2" } })
    expect(runtime.takePreview("/Users/tester/proj-b-now", { serverKey: "http://127.0.0.1:65534", sessionID: "ses_r2" })).toBeUndefined()
    expect(runtime.takePreview(A, { serverKey: "http://127.0.0.1:65534", sessionID: "ses_r2" })).toEqual({ kind: "WorkspaceFile", relPath: "standup/old.md" })
  })

  test("AC-03 / AC-13 原会话读到、某个子任务的会话读不到 ⇒ 回复与其余已核实文件照常,单独说明读不到的子任务;失败记录里的原始报错不上屏", async () => {
    const subagent = (child: string, end: number) => ({ id: `sa-${child}`, type: "tool", tool: "subagent", callID: child, state: { status: "completed", input: { agent: "general" }, metadata: { sessionID: child, sessionId: child }, time: { start: end - 1, end } }, display: { ...R2_DISPLAY, identity: { ...R2_DISPLAY.identity, name: "subagent" }, technicalId: "subagent" } })
    const run = {
      at: "2026-12-10T01:17:00.000Z",
      status: "failed" as const,
      summary: "ENOENT: no such file or directory, open '/Users/tester/secret/token.txt'",
      runId: "run_kid",
      target: R2_TARGET,
      association: { directory: runtime.DEFAULT_DIR, promptId: "msg_prompt", activation: "requested" as const },
    }
    runtime.queueSessionPages({
      ses_r2: [
        { info: { id: "msg_prompt", role: "user" }, parts: [r2Text("这是无人值守的定时任务…")] },
        { info: { id: "msg_a1", role: "assistant" }, parts: [r2Write("standup/root.md", 10), subagent("ses_kid", 12), r2Text("主回复还在")] },
      ],
    })
    await openTask([{ ...localTask("auto-kid"), history: [run], lastRun: run }], "auto-kid")
    click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
    await flush()
    await flush()
    const sheet = runSheet()!
    expect(text(sheet.querySelector("[data-automation-reply]"))).toBe("主回复还在")
    expect([...sheet.querySelectorAll("[data-automation-open-file]")].map((el) => el.getAttribute("data-automation-open-file"))).toEqual(["standup/root.md"])
    expect(text(sheet.querySelector("[data-automation-unread]"))).toContain("有 1 个子任务的记录暂时读不到")
    expect(document.body.textContent).not.toContain("/Users/tester/secret")
  })

  test("AC-03 原输入已被编辑重发移走 ⇒ 说明找不到原输入,不拿之后的回复与文件冒充这次运行", async () => {
    const run = { at: "2026-12-10T01:17:00.000Z", status: "ok" as const, runId: "run_edit", target: R2_TARGET, association: { directory: runtime.DEFAULT_DIR, promptId: "msg_prompt", activation: "requested" as const } }
    runtime.queueSessionPages({
      ses_r2: [
        { info: { id: "msg_edit", role: "user" }, parts: [r2Text("改过的输入")] },
        { info: { id: "msg_b1", role: "assistant" }, parts: [r2Write("later.md", 30), r2Text("人工回合的回复")] },
      ],
    })
    await openTask([{ ...localTask("auto-edit"), history: [run], lastRun: run }], "auto-edit")
    click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
    await flush()
    await flush()
    const sheet = runSheet()!
    expect(sheet.querySelector("[data-automation-original-missing]")).not.toBeNull()
    expect(sheet.querySelector("[data-automation-reply]")).toBeNull()
    expect(sheet.querySelector("[data-automation-open-file]")).toBeNull()
    expect(sheet.textContent).not.toContain("人工回合的回复")
  })

  test("AC-01 手动「重新查看」仍待确认、随后后台补核结算 ⇒ 提示跟着同一条记录改成已结算,不留「仍没读到」", async () => {
    const pending = { at: "2026-12-10T01:17:00.000Z", status: "unconfirmed" as const, runId: "run_late", stage: "result" as const }
    const task = { ...localTask("auto-late"), history: [pending], lastRun: pending }
    await openTask([task], "auto-late")
    click(buttonIn(query(".cp-auto-page tbody tr"), "查看结果"))
    await flush()
    runtime.queueRecheck({ ok: true, record: pending })
    click(query("[data-automation-recheck='run_late']"))
    await flush()
    await flush()
    expect(runSheet()!.textContent).toContain("仍没读到最终结果")
    const settled = { at: pending.at, status: "ok" as const, runId: "run_late", summary: "迟到的结果" }
    runtime.queueListedTasks([{ ...task, history: [settled], lastRun: settled }])
    await runtime.refreshAutomations()
    await flush()
    expect(runSheet()!.textContent).not.toContain("仍没读到最终结果")
    expect(runSheet()!.textContent).toContain("已重新查看原运行：已完成")
  })

  test("AC-03 运行目录:正是原项目里这次运行的目录 ⇒ 交给 main 守卫复验 status.json 后显示;已移走 ⇒ 说明没打开;目录对不上 ⇒ 不交给 main,直接说明;待确认记录按任务项目复核", async () => {
    const run = (runId: string, runDir: string) => ({ at: `2026-12-10T01:1${runId.length % 10}:00.000Z`, status: "ok" as const, runId, runDir, target: R2_TARGET, association: { directory: runtime.DEFAULT_DIR, promptId: "msg_prompt", activation: "requested" as const } })
    const good = run("run_dir", `${runtime.DEFAULT_DIR}/.codepuppy/runs/run_dir`)
    const stray = run("run_stray", "/Users/tester/elsewhere/.codepuppy/runs/run_stray")
    // 待确认的记录 main 不带关联:任务项目只当候选根,与调度器写下的 runDir 逐字对上才交给 main。
    const pending = { at: "2026-12-10T01:30:00.000Z", status: "unconfirmed" as const, runId: "run_pending", runDir: `${runtime.DEFAULT_DIR}/.codepuppy/runs/run_pending` }
    await openTask([{ ...localTask("auto-dir"), history: [good, stray, pending], lastRun: good }], "auto-dir")
    const rows = [...document.querySelectorAll(".cp-auto-page tbody tr")]
    press(await rowMenuItem(rows[0]!, "在访达中显示"))
    await flush()
    expect(runtime.revealCalls).toEqual([[runtime.DEFAULT_DIR, ".codepuppy/runs/run_dir/status.json"]])
    expect(sonnerToasts()).toEqual([])

    runtime.queueReveal({ ok: false, code: "not-found" })
    press(await rowMenuItem(rows[0]!, "在访达中显示"))
    await flush()
    expect(sonnerToasts().map((toast) => toast.title)).toContain("这次运行的目录已不在原处或无法访问，没有打开。")

    press(await rowMenuItem(rows[1]!, "在访达中显示"))
    await flush()
    expect(runtime.revealCalls).toHaveLength(2)
    expect(sonnerToasts().filter((toast) => toast.title === "这次运行的目录已不在原处或无法访问，没有打开。")).toHaveLength(2)

    press(await rowMenuItem(rows[2]!, "在访达中显示"))
    await flush()
    expect(runtime.revealCalls.at(-1)).toEqual([runtime.DEFAULT_DIR, ".codepuppy/runs/run_pending/status.json"])
    expect(runtime.revealCalls).toHaveLength(3)
  })
})

// ── #shell-automations 主区:任务详情与新建表单(owner 第 28 项)──────────────────────────────────────────
// 过去主区是「全部任务」列表 + 一句话输入 + 编辑表单 + 运行历史的散列;现在按样张:左栏选中的任务的详情(页头、三个关键数字、
// 运行记录 / 任务内容 / 设置),或新建表单(一句话、模板、计划设置卡、接下来三次运行、取消 / 创建)。

const OK_RUN = (at: string, durationMs: number, summary = "没有发现问题") => ({ at, status: "ok" as const, durationMs, summary })

describe("#shell-automations 任务详情", () => {
  test("页头 = 名称 + 周期 · 位置 · 项目(不写档位),右侧启用 / 立即运行 / 更多;三个关键数字;页签 运行记录 / 任务内容 / 设置", async () => {
    const history = [OK_RUN("2026-12-02T02:00:00", 149_000), { at: "2026-12-01T02:00:00", status: "failed" as const, durationMs: 41_000 }, OK_RUN("2026-11-30T02:00:00", 153_000, "2 个依赖可升级")]
    const task = { ...localTask("auto-dep"), name: "依赖安全巡检", schedule: { kind: "cron" as const, expr: "0 2 * * *" }, history, lastRun: history[0] }
    await openTask([task], "auto-dep")
    const header = query(".cp-auto-page .ui-entity")
    expect(text(header.querySelector("h2"))).toBe("依赖安全巡检")
    expect(text(header.querySelector(".sub"))).toMatch(/每天.*02:00.*本机.*proj-a/)
    // 定时任务一律按自动档(owner 2026-12-09),页头不再写「只读」「自动」。
    expect(text(header.querySelector(".sub"))).not.toMatch(/只读|自动/)
    expect(header.querySelector("input[aria-label='启用']")).not.toBeNull()
    expect(text(header.querySelector("[data-automation-run-now]"))).toBe("立即运行")
    expect(header.querySelector("[data-automation-stop]")).toBeNull()
    expect(header.querySelector("button[aria-label='更多']")).not.toBeNull()

    // SPEC-desktop-execution-feedback AC-04:成功率只按已结束记录算,口径写在格子里。
    expect([...document.querySelectorAll(".cp-auto-page .ui-kv dt")].map((dt) => text(dt))).toEqual(["下次运行", "已结束成功", "成功平均用时"])
    expect(kv("已结束成功")).toContain("2 / 3")
    expect(kv("成功平均用时")).toContain("2 分 31 秒")
    // 本月花费:账户的用量里没有按任务分的花费 ⇒ 不显示这一格(不放一个空值)。
    expect(document.querySelector(".cp-auto-page .ui-kv")!.textContent).not.toContain("花费")

    expect([...document.querySelectorAll(".cp-auto-page [role='tab']")].map((tab) => text(tab))).toEqual(["运行记录", "任务内容", "设置"])
    expect([...document.querySelectorAll(".cp-auto-page thead th")].map((th) => text(th))).toEqual(["开始时间", "状态", "用时", "结果", "操作"])
    const first = [...document.querySelectorAll(".cp-auto-page tbody tr")][0]!.querySelectorAll("td")
    expect(text(first[1])).toBe("已完成")
    expect(text(first[2])).toBe("02:29")
    expect(text(first[3])).toBe("没有发现问题")
  })

  test("停止本次:本机任务在跑时页头是「停止本次」与运行中的已用时,点了交给 main 停这一次;没在跑时是「立即运行」", async () => {
    const running = { ...localTask("auto-live"), running: true, runningSince: Date.now() - 134_000, activeRun: { runId: "auto-live-run", progress: { status: "running" as const, stage: "wait" as const } } }
    await openTask([running], "auto-live")
    const header = query(".cp-auto-page .ui-entity")
    expect(text(header.querySelector(".title-row .ui-status"))).toMatch(/^运行中 02:1[45]$/)
    expect(header.querySelector("[data-automation-run-now]")).toBeNull()
    const stop = query<HTMLButtonElement>("[data-automation-stop='auto-live']")
    expect(text(stop)).toBe("停止本次")
    // 运行表最上面是正在跑的这一次。
    expect(text(document.querySelector(".cp-auto-page tbody tr td:nth-child(2)"))).toBe("运行中")

    // main 停下这一次后,清单里这条不再在跑,运行记录多一条「已停止」。
    const at = new Date().toISOString()
    runtime.queueListedTasks([{ ...running, running: false, runningSince: null, activeRun: null, lastRun: { at, runId: "auto-live-run", status: "stopped" as const, durationMs: 140_000 }, history: [{ at, runId: "auto-live-run", status: "stopped" as const, durationMs: 140_000 }] }])
    click(stop)
    await flush()
    await flush()
    // 停的是正在跑的那一次(同一 runId),不是这个任务的任意一次。
    expect(runtime.stopCalls()).toEqual(["auto-live/auto-live-run"])
    expect(runtime.runNowCalls()).toEqual([])
    expect(document.querySelector("[data-automation-stop]")).toBeNull()
    expect(text(query("[data-automation-run-now='auto-live']"))).toBe("立即运行")
    const row = query(".cp-auto-page tbody tr")
    expect(text(row.querySelectorAll("td")[1])).toBe("已停止")
    expect(text(row.querySelectorAll("td")[3])).toBe("你停止了这次运行")
  })

  test("设置逐行自动保存:改「完成后通知我」立刻只保存这一项(清单里的运行态不写回),行尾显示已保存;没保存成功说原因并给重试", async () => {
    const task = { ...localTask("auto-set"), history: [OK_RUN("2026-12-02T02:00:00", 149_000)], nextFireAt: Date.now() + 3_600_000 }
    await openTask([task], "auto-set", "设置")
    expect(text(settingRow("时间").querySelector(".ui-select"))).toBe("每天")
    click(settingRow("完成后通知我").querySelector("input")!)
    await flush()
    await flush()
    // 只送这一行的改动,由 main 叠到磁盘上的那条上(清单里的运行态、别的字段都不经过 renderer 写回)。
    expect(runtime.editCalls()).toEqual([["auto-set", { notify: false }]])
    expect(runtime.saveCalls()).toHaveLength(0)
    expect(text(settingRow("完成后通知我").querySelector(".save"))).toBe("已保存")

    runtime.queueSaveResult({ ok: false, reason: "projectDir not a directory", code: "automation-project-dir-invalid" })
    await choose(settingRow("时间"), "每周")
    await flush()
    const row = settingRow("时间")
    expect(text(row.querySelector(".save"))).toBe(zh["codepuppy.auto.localErrProjectDir"])
    expect(text(row.querySelector(".ui-select")), "没保存成功时用户的选择留着").toBe("每周")
    runtime.queueSaveResult({ ok: true })
    click(buttonIn(row, "重试"))
    await flush()
    await flush()
    expect(runtime.editCalls()).toHaveLength(3)
    expect(runtime.editCalls()[2]).toEqual(["auto-set", { schedule: { kind: "cron", expr: "0 9 * * 1" } }])
  })

  // 复审 2-1:过去每行把手里的整条任务写回 ⇒ 改名还在保存时改了时间,第二次带着旧名字,两次都显示成功,名字却退回去了。
  test("前一行还在保存时改下一行:第二次只送时间,不带旧名字;两行都保存好后名字与时间都是新的", async () => {
    await openTask([localTask("auto-race")], "auto-race", "任务内容")
    let release!: () => void
    runtime.holdEdits(new Promise<void>((resolve) => (release = resolve)))
    const name = query<HTMLInputElement>("[data-automation-content] input")
    name.value = "每日依赖巡检"
    name.dispatchEvent(new InputEvent("input", { bubbles: true }))
    name.dispatchEvent(new FocusEvent("blur"))
    name.dispatchEvent(new FocusEvent("focusout", { bubbles: true }))
    await flush()
    press(tabButton("设置")!)
    await flush()
    await choose(settingRow("时间"), "每周")
    await flush()
    release()
    runtime.holdEdits(undefined)
    for (let i = 0; i < 4; i++) await flush()
    expect(runtime.editCalls()).toEqual([
      ["auto-race", { name: "每日依赖巡检" }],
      ["auto-race", { schedule: { kind: "cron", expr: "0 9 * * 1" } }],
    ])
    const listed = runtime.listedTask("auto-race")!
    expect(listed.name).toBe("每日依赖巡检")
    expect(listed.schedule).toEqual({ kind: "cron", expr: "0 9 * * 1" })
  })

  test("任务内容:改名失焦即保存;改成空的不保存并说明", async () => {
    await openTask([localTask("auto-name")], "auto-name", "任务内容")
    const name = query<HTMLInputElement>("[data-automation-content] input")
    name.value = "每日依赖巡检"
    name.dispatchEvent(new InputEvent("input", { bubbles: true }))
    name.dispatchEvent(new FocusEvent("blur"))
    name.dispatchEvent(new FocusEvent("focusout", { bubbles: true }))
    await flush()
    await flush()
    expect(runtime.editCalls()).toEqual([["auto-name", { name: "每日依赖巡检" }]])

    name.value = "  "
    name.dispatchEvent(new InputEvent("input", { bubbles: true }))
    name.dispatchEvent(new FocusEvent("blur"))
    name.dispatchEvent(new FocusEvent("focusout", { bubbles: true }))
    await flush()
    expect(runtime.editCalls()).toHaveLength(1)
    expect(text(query("[data-automation-content]"))).toContain(zh["codepuppy.auto.errName"])
  })

  test("运行记录默认列最近 10 次,「查看全部」列出其余", async () => {
    const history = Array.from({ length: 12 }, (_, index) => OK_RUN(new Date(2026, 10, 30 - index, 2).toISOString(), 150_000))
    await openTask([{ ...localTask("auto-many"), history, lastRun: history[0] }], "auto-many")
    expect(document.querySelectorAll(".cp-auto-page tbody tr")).toHaveLength(10)
    expect(text(query(".cp-auto-page .ui-table-foot"))).toContain("最近 10 次")
    click(buttonIn(query(".cp-auto-page .ui-table-foot"), "查看全部"))
    await flush()
    expect(document.querySelectorAll(".cp-auto-page tbody tr")).toHaveLength(12)
  })
})

describe("#shell-automations 新建表单", () => {
  test("模板一点填好一句话,认出的时间变成「时间」一行;「接下来」列出三次运行;创建后打开新任务的详情", async () => {
    await mountAutomations()
    click(buttonIn(query(".cp-auto-templates"), "每日站会摘要"))
    await flush()
    expect(query<HTMLTextAreaElement>(".cp-auto-page textarea").value).toContain("每个工作日早上 9 点")
    expect(text(settingRow("时间").querySelector(".ui-select"))).toBe("每个工作日")
    expect([...document.querySelectorAll(".cp-auto-upcoming .ui-badge")].map((badge) => text(badge))).toHaveLength(3)
    for (const badge of document.querySelectorAll(".cp-auto-upcoming .ui-badge")) expect(text(badge)).toMatch(/^\d+ 月 \d+ 日 周[一二三四五] 09:00$/)

    click(buttonIn(query(".cp-auto-actions"), "创建"))
    await flush()
    await flush()
    const created = runtime.saveCalls()[0]!
    expect(created.name).toBe("每日站会摘要")
    expect(created.schedule).toEqual({ kind: "cron", expr: "0 9 * * 1-5" })
    expect(created.target.projectDir).toBe(runtime.DEFAULT_DIR)
    expect(document.querySelector(`[data-automation-detail='${created.id}']`), "创建后没有打开新任务").not.toBeNull()
    expect(sideRow("每日站会摘要")?.querySelector(".cs-hit")?.getAttribute("aria-current")).toBe("page")

    // 「+」再开一次新建表单;取消回到刚建好的那条任务。
    click(query("aside[aria-label='自动化'] button[aria-label='新建自动化']"))
    await flush()
    click(buttonIn(query(".cp-auto-actions"), "取消"))
    await flush()
    expect(document.querySelector(`[data-automation-detail='${created.id}']`)).not.toBeNull()
  })

  test("一句话为空或没选项目时点创建 ⇒ 错误行说要补什么,不调保存", async () => {
    await mountAutomations()
    click(buttonIn(query(".cp-auto-actions"), "创建"))
    await flush()
    expect(errorLine()).toBe(zh["codepuppy.auto.errPrompt"])
    expect(runtime.saveCalls()).toHaveLength(0)
  })
})

// [#1908] 自动化页在外壳主区的文档流里:⌘K、结果抽屉这类叠在页上的对话框用 Esc 关闭时,不能连带退出
// 自动化页。
describe("自动化页的 Esc", () => {
  const page = () => document.querySelector('[data-top-level-page="automation"]')
  const escape = (target: EventTarget = document) => {
    const event = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })
    target.dispatchEvent(event)
  }
  async function openPage(): Promise<void> {
    await mountAutomations()
    expect(page(), "自动化页没打开").not.toBeNull()
  }

  test("页上叠着对话框时按 Esc,自动化页留着;对话框走了以后 Esc 照常退出", async () => {
    await openPage()
    for (const role of ["dialog", "alertdialog"]) {
      const overlay = document.createElement("div")
      overlay.setAttribute("role", role)
      document.body.append(overlay)
      escape()
      await flush()
      expect(page(), `${role} 在场时 Esc 不该退出自动化页`).not.toBeNull()
      overlay.remove()
    }
    escape()
    await flush()
    expect(page()).toBeNull()
  })

  test("别处已经处理掉的 Esc(defaultPrevented)不连带退出自动化页", async () => {
    await openPage()
    const owner = document.createElement("div")
    owner.addEventListener("keydown", (event) => event.preventDefault())
    document.body.append(owner)
    escape(owner)
    await flush()
    expect(page()).not.toBeNull()
  })

  test("新建表单里按 Esc 回到之前看的任务,自动化页留着", async () => {
    await openTask([localTask("auto-esc")], "auto-esc")
    click(query("aside[aria-label='自动化'] button[aria-label='新建自动化']"))
    await flush()
    await typeSentence("每天 9 点整理笔记(未创建)")
    escape()
    await flush()
    expect(document.querySelector(".cp-auto-page textarea")).toBeNull()
    expect(document.querySelector("[data-automation-detail='auto-esc']"), "没有回到之前看的任务").not.toBeNull()
    expect(page()).not.toBeNull()
    expect(runtime.saveCalls()).toHaveLength(0)
  })
})

// #shell-automations 左栏:运行位置筛选带个数;任务行两行(状态点在前,第二行说下次运行 / 运行中 · 已用时 / 已暂停 /
// 上次失败 · 日期),云端任务行尾一朵云;标题旁「+」新建、「全部暂停」;底部「登录时启动」。主区打开的那条任务行高亮。
describe("#shell-automations 自动化左栏", () => {
  test("全部 / 本机 / 云端带个数,点「云端」只列云端任务;云端行尾有云", async () => {
    await mountAutomations([localTask("auto-a"), localTask("auto-b"), cloudTask("auto-c", "sched_c")])
    const segments = [...document.querySelectorAll("aside[aria-label='自动化'] .ui-seg-item")]
    expect(segments.map((item) => item.textContent)).toEqual(["全部3", "本机2", "云端1"])
    expect(sideRows()).toHaveLength(3)
    click(segments[2]!)
    await flush()
    expect(sideRows().map((row) => row.querySelector(".stack .lbl")?.textContent)).toEqual(["云端任务 auto-c"])
    expect(sideRows()[0]!.querySelector(".meta [aria-label='云端']")).not.toBeNull()
    click(segments[0]!)
    await flush()
  })

  test("任务行两行:状态点在最前;第二行依次是 运行中 · 已用时 / 已暂停 / 上次失败 · 日期 / 下次运行;手动停止的不算失败", async () => {
    const running = { ...localTask("auto-run"), name: "依赖安全巡检", running: true, runningSince: Date.now() - 134_000 }
    const paused = { ...localTask("auto-off"), name: "清理临时分支", enabled: false }
    const failed = { ...localTask("auto-err"), name: "月度账单对账", lastRun: { at: "2026-12-01T02:00:00", status: "failed" as const } }
    const stopped = { ...localTask("auto-stop"), name: "竞品周报", lastRun: { at: "2026-12-01T02:00:00", status: "stopped" as const } }
    const tomorrow = new Date()
    tomorrow.setDate(tomorrow.getDate() + 1)
    tomorrow.setHours(9, 0, 0, 0)
    const next = { ...localTask("auto-next"), name: "每日站会摘要", nextFireAt: tomorrow.getTime() }
    await mountAutomations([running, paused, failed, stopped, { ...next }])
    expect(rowWhen("依赖安全巡检")).toMatch(/^运行中 · 02:1[45]$/)
    expect(rowWhen("清理临时分支")).toBe("已暂停")
    expect(rowWhen("月度账单对账")).toBe("上次失败 · 12-01")
    expect(rowWhen("竞品周报")).toBe("—")
    expect(sideRow("竞品周报")!.querySelector(".ui-status")!.getAttribute("data-status")).toBe("cancelled")
    expect(rowWhen("每日站会摘要")).toBe("明天 09:00")
    for (const row of sideRows()) expect(row.querySelector(".cs-hit")!.firstElementChild?.classList.contains("ui-status"), "状态点不在行首").toBe(true)
  })

  // 复审 5:恢复做了一半(一条云端任务在平台上开起来了、又没能改回去),本机仍记着全部暂停 —— 那条真的在按时跑,
  // 行上写它的下次运行,不写「已暂停」;平台上停着的那条照写「已暂停」。
  test("全部暂停没能完全撤回:平台上开着的云端任务写下次运行,停着的写已暂停", async () => {
    const next = new Date(2031, 0, 15, 7, 30).getTime()
    runtime.queuePausedAll(true)
    runtime.queueCloudSchedules([
      { id: "sched_live", enabled: true, next_fire_at: next, disabled_reason: null },
      { id: "sched_held", enabled: false, next_fire_at: next, disabled_reason: null },
    ])
    await mountAutomations([{ ...cloudTask("auto-live", "sched_live"), name: "开着的云端任务" }, { ...cloudTask("auto-held", "sched_held"), name: "停着的云端任务" }])
    expect(runtime.cloudSyncCalls(), "云端回读一次都没被调用 —— 后面的断言会空绿").toBeGreaterThan(0)
    expect(rowWhen("开着的云端任务")).toBe(runtime.fmtWhen(next))
    expect(rowWhen("停着的云端任务")).toBe("已暂停")
  })

  // 复审 2-4:全部恢复时 A 在平台上开起来了、B 没开起来、A 又没能改回去,随后平台回读也失败 ⇒ 过去 A 仍写「已暂停」
  // (本机还记着全部暂停),其实它在按时跑。没改回去的那条按它在平台上被改成的样子显示,直到回读成功给出真实状态。
  test("全部恢复做了一半、平台回读又失败:没改回去的那条不写「已暂停」;回读成功后按平台上的真实状态", async () => {
    runtime.queuePausedAll(true)
    runtime.queueCloudSchedules(null)
    await mountAutomations([{ ...cloudTask("auto-a", "sched_a"), name: "云端任务 A" }, { ...cloudTask("auto-b", "sched_b"), name: "云端任务 B" }])
    expect(rowWhen("云端任务 A")).toBe("已暂停")
    runtime.queuePauseAllResult({ ok: false, reason: "云端状态更新失败:http-503", code: "http-503", uncompensated: ["sched_a"] })
    const syncsBefore = runtime.cloudSyncCalls()
    click(query("aside[aria-label='自动化'] [data-automation-pause-all]"))
    for (let i = 0; i < 4; i++) await flush()
    expect(runtime.pauseAllCalls()).toEqual([false])
    expect(runtime.cloudSyncCalls(), "做完之后没有回读平台 —— 后面的断言会空绿").toBeGreaterThan(syncsBefore)
    expect(rowWhen("云端任务 A"), "A 在平台上开着,不能写已暂停").not.toBe("已暂停")
    expect(rowWhen("云端任务 B")).toBe("已暂停")
    expect(document.querySelector("[data-automation-detail='auto-a'] .ui-entity .ui-badge")?.textContent ?? "").not.toBe("已暂停")

    // 回读成功:平台上的真实状态说了算(A 其实又被停住了)。
    const next = new Date(2031, 0, 15, 7, 30).getTime()
    runtime.queueCloudSchedules([
      { id: "sched_a", enabled: false, next_fire_at: next, disabled_reason: null },
      { id: "sched_b", enabled: false, next_fire_at: next, disabled_reason: null },
    ])
    await runtime.refreshAutomations()
    await flush()
    expect(rowWhen("云端任务 A")).toBe("已暂停")
  })

  // 复审 2-4 续:没改回去的那条记在本机状态里 —— 应用重启后平台回读仍失败,它照样不写「已暂停」(过去只记在窗口内存里,
  // 一重启就丢,本机的「全部暂停」又把在平台上开着的那条写成已暂停)。
  test("重启后平台回读仍失败:本机状态里记着没改回去的那条照它在平台上的样子显示,不写「已暂停」", async () => {
    runtime.queuePausedAll(true)
    runtime.queueUncompensated({ sched_a: true })
    runtime.queueCloudSchedules(null)
    await mountAutomations([{ ...cloudTask("auto-a", "sched_a"), name: "云端任务 A" }, { ...cloudTask("auto-b", "sched_b"), name: "云端任务 B" }])
    expect(runtime.cloudSyncCalls(), "云端回读一次都没被调用 —— 后面的断言会空绿").toBeGreaterThan(0)
    expect(rowWhen("云端任务 A"), "A 在平台上开着,不能写已暂停").not.toBe("已暂停")
    expect(rowWhen("云端任务 B")).toBe("已暂停")
  })

  test("主区先打开第一条任务并在左栏高亮;点另一条 ⇒ 主区换成它、高亮跟着走", async () => {
    await mountAutomations([localTask("auto-1"), localTask("auto-2")])
    const current = () => [...document.querySelectorAll("aside[aria-label='自动化'] .cs-hit[aria-current='page']")].map((hit) => text(hit.querySelector(".stack .lbl")))
    expect(document.querySelector("[data-automation-detail='auto-1']")).not.toBeNull()
    expect(current()).toEqual(["本机任务 auto-1"])
    click(sideRow("本机任务 auto-2")!.querySelector(".cs-hit")!)
    await flush()
    expect(document.querySelector("[data-automation-detail='auto-2']")).not.toBeNull()
    expect(current()).toEqual(["本机任务 auto-2"])
  })

  test("标题旁「+」打开新建表单;「全部暂停」在标题旁(样张底部只有「登录时启动」),做成后换成「全部恢复」", async () => {
    await mountAutomations([localTask("auto-a")])
    expect([...document.querySelectorAll(".cs-foot input")].map((input) => input.getAttribute("aria-label"))).toEqual(["登录时启动 Code Puppy"])
    click(query("input[aria-label='登录时启动 Code Puppy']"))
    await flush()
    expect(runtime.loginItemCalls()).toEqual([true])

    const pauseAll = () => query<HTMLButtonElement>("aside[aria-label='自动化'] [data-automation-pause-all]")
    expect(pauseAll().getAttribute("aria-label")).toBe("全部暂停")
    click(pauseAll())
    await flush()
    await flush()
    expect(runtime.pauseAllCalls()).toEqual([true])
    expect(pauseAll().getAttribute("aria-label")).toBe("全部恢复")
    expect(rowWhen("本机任务 auto-a")).toBe("已暂停")

    click(query("aside[aria-label='自动化'] button[aria-label='新建自动化']"))
    await flush()
    expect(text(query(".cp-auto-page .page-h h1"))).toBe("新建自动化")
    expect(document.querySelector("aside[aria-label='自动化'] .cs-hit[aria-current='page']"), "新建时不该高亮某条任务").toBeNull()
  })
})


test("项目内新建任务沿用当前目录和所选模型", async () => {
  runtime.setComposerModel({ providerID: "codepuppy", id: "m", name: "所选模型", variants: [] })
  runtime.queueListedTasks([])
  disposers.push(runtime.render(() => runtime.AutomationRefusalHarness({ projectDir: "/work/current-project" }), query<HTMLElement>("#root")))
  runtime.openPanel()
  await flush()
  try {
    await typeSentence("每天 9 点检查本项目")
    click(buttonIn(query(".cp-auto-actions"), "创建"))
    await flush()
    expect(runtime.saveCalls()).toHaveLength(1)
    expect(runtime.saveCalls()[0]!.target).toEqual({ projectDir: "/work/current-project", model: "codepuppy/m" })
  } finally { runtime.setComposerModel(null) }
})
