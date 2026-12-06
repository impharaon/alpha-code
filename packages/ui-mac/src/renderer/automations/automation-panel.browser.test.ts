import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser, type Locator, type Page } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// DESIGN-v033-shell-layout-a11y §4.10。挂的是 test-visual/pages.tsx 的 automation 场景:生产 AutomationPanel + 生产 CSS,
// 只桩任务列表与 IPC。时间输入读不读得全、键盘先落到哪里,happy-dom 都量不出来,只能在真浏览器里看。
const HARNESS = [resolve(import.meta.dir, "../../../test-visual/pages.vite.config.ts"), resolve(import.meta.dir, "../../../test-visual/pages.tsx")]
let browser: Browser
let server: ViteDevServer
let base: string

beforeAll(async () => {
  // 场景与外壳源码:写成字面路径,改它们时 affected-tests 会选中本文件。
  for (const file of HARNESS) if (!existsSync(file)) throw new Error(`场景文件不在:${file}`)
  server = await createServer({
    configFile: HARNESS[0],
    // 与 test-visual/vite.config.ts 同一个依赖缓存目录:真浏览器文件并行跑时不争 packages/ui-mac/node_modules/.vite。
    cacheDir: join(tmpdir(), "vite-browser"),
    envFile: false,
    logLevel: "error",
    server: { port: 0, strictPort: false },
  })
  await server.listen()
  base = server.resolvedUrls!.local[0]!
  browser = await chromium.launch({
    executablePath:
      process.env.CHROMIUM_PATH ??
      (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : undefined),
  })
}, 180_000)

afterAll(async () => {
  await browser?.close()
  await server?.close()
})

async function openPanel(page: Page) {
  await page.goto(`${base}pages.html?scene=automation`, { waitUntil: "networkidle" })
  await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
  await page.getByText("检查未处理的 TODO").waitFor()
}

/** 时间输入放得下自己的内容:它的宽度不小于同一位置上一个不限宽的同款输入(含时、分与选择入口)。 */
async function fitsContent(input: Locator) {
  return input.evaluate((element) => {
    const field = element as HTMLInputElement
    const probe = field.cloneNode() as HTMLInputElement
    probe.style.width = "max-content"
    field.after(probe)
    const needed = probe.getBoundingClientRect().width
    probe.remove()
    return { value: field.value, width: field.getBoundingClientRect().width, needed }
  })
}

test("#1966 时间输入:zh-CN 下 21:00 与 09:00 完整可读", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openPanel(page)
    await page.getByRole("button", { name: "每日总结模板" }).click()
    const time = page.locator('input[type="time"]')
    await time.waitFor()
    for (const value of ["21:00", "09:00"]) {
      if ((await time.inputValue()) !== value) await time.fill(value)
      const box = await fitsContent(time)
      expect(box.value).toBe(value)
      expect(box.width, `时间输入窄于它的内容,${value} 读不全`).toBeGreaterThanOrEqual(box.needed - 0.5)
    }
  } finally {
    await page.close()
  }
})

test("#1948 自动化列表:列表 / 列表项;任务名是能用键盘打开详情的按钮,Tab 顺序为任务名 → 立即运行 → 开关", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openPanel(page)
    const list = page.getByRole("list").filter({ has: page.getByText("检查未处理的 TODO") })
    expect(await list.count(), "任务列表没有列表角色").toBe(1)
    expect(await list.getByRole("listitem").count()).toBe(3)
    // 行尾两个动作同一行、居中对齐,中间留 14px。
    const run = (await page.locator("[data-codepuppy-auto-run-now='a1']").boundingBox())!
    const toggle = (await list.getByRole("listitem").first().locator(".codepuppy-ext-sw").boundingBox())!
    expect(Math.abs(run.y + run.height / 2 - (toggle.y + toggle.height / 2)), "「立即运行」与开关不在同一行").toBeLessThanOrEqual(1)
    expect(Math.round(toggle.x - (run.x + run.width)), "「立即运行」与开关的间距").toBe(14)

    const focused = () =>
      page.evaluate(() => {
        const active = document.activeElement as HTMLElement | null
        return active ? `${active.tagName}|${active.getAttribute("aria-label") ?? ""}|${active.getAttribute("data-codepuppy-auto-run-now") ?? ""}|${active.classList.contains("codepuppy-ext-sw") ? "switch" : ""}` : ""
      })
    // 从列表前面那个按钮开始按 Tab。
    await page.getByRole("button", { name: "每日总结模板" }).focus()
    await page.keyboard.press("Tab")
    expect(await focused(), "Tab 先落到的不是第一个任务的名字").toBe("BUTTON|检查未处理的 TODO||")
    await page.keyboard.press("Tab")
    expect(await focused(), "任务名之后不是「立即运行」").toBe("BUTTON||a1|")
    await page.keyboard.press("Tab")
    expect(await focused(), "「立即运行」之后不是开关").toMatch(/^BUTTON\|.*\|\|switch$/)
    await page.keyboard.press("Tab")
    expect(await focused(), "第一行之后不是第二个任务的名字").toBe("BUTTON|汇总上周提交写成周报||")

    await page.keyboard.press("Shift+Tab")
    await page.keyboard.press("Shift+Tab")
    await page.keyboard.press("Shift+Tab")
    expect(await focused()).toBe("BUTTON|检查未处理的 TODO||")
    await page.keyboard.press("Enter")
    const time = page.locator('input[type="time"]')
    await time.waitFor()
    expect(await time.inputValue(), "回车打开的不是这个任务的详情").toBe("09:00")
  } finally {
    await page.close()
  }
})

test("#1948 点「立即运行」只跑一次,不打开详情", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openPanel(page)
    await page.locator("[data-codepuppy-auto-run-now='a1']").click()
    await page.waitForFunction(() => (window as unknown as { __runNowCalls?: string[] }).__runNowCalls?.length === 1)
    expect(await page.evaluate(() => (window as unknown as { __runNowCalls?: string[] }).__runNowCalls)).toEqual(["a1"])
    expect(await page.locator('input[type="time"]').count(), "点「立即运行」打开了详情").toBe(0)
  } finally {
    await page.close()
  }
})
