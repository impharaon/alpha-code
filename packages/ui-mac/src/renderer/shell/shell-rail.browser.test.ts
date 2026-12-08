import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// #shell-chat 窄轨与 #topbar-activity 顶栏在真浏览器里的样子:挂 test-visual/pages.tsx 的 shell-rail 场景 —— 生产
// 设计系统 AppShell + 外壳模式表(SHELL_MODULES)+ 头像菜单 + 顶栏「问题 N」,生产 CSS。设置在窄轨底部、紧挨头像上方;
// 「自动化」右上角是红色个数;「问题 N」是警示色徽标。v0.3.4:设置排在第四个(顶部),问题是灰色幽灵按钮。
const HARNESS = [resolve(import.meta.dir, "../../../test-visual/pages.vite.config.ts"), resolve(import.meta.dir, "../../../test-visual/pages.tsx")]
let browser: Browser
let server: ViteDevServer
let base: string

beforeAll(async () => {
  for (const file of HARNESS) if (!existsSync(file)) throw new Error(`场景文件不在:${file}`)
  server = await createServer({ configFile: HARNESS[0], cacheDir: join(tmpdir(), "vite-browser"), envFile: false, logLevel: "error", server: { port: 0, strictPort: false } })
  await server.listen()
  base = server.resolvedUrls!.local[0]!
  browser = await chromium.launch({
    executablePath: process.env.CHROMIUM_PATH ?? (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : undefined),
  })
}, 180_000)

afterAll(async () => {
  await browser?.close()
  await server?.close()
})

test("窄轨:设置在底部紧挨头像上方,「自动化」带红色个数;顶栏「问题 N」是警示色徽标", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}pages.html?scene=shell-rail`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.locator(".rail [aria-label='设置']").waitFor()
    const read = await page.evaluate(() => {
      const box = (el: Element | null) => {
        const r = el!.getBoundingClientRect()
        return { top: r.top, bottom: r.bottom, left: r.left, right: r.right, height: r.height }
      }
      const rail = document.querySelector(".rail")!
      const btn = (label: string) => rail.querySelector(`[aria-label='${label}']`)
      const badge = btn("自动化")!.querySelector(".ui-badge")
      const avatar = rail.querySelector(".rail-grow ~ :last-child")
      const problems = document.querySelector(".tb-right [aria-label='1 个未恢复问题']")
      const probe = document.createElement("span")
      probe.className = "ui-badge warning"
      document.querySelector(".ui-root")!.append(probe)
      const warning = getComputedStyle(probe).backgroundColor
      probe.remove()
      return {
        rail: box(rail),
        automations: box(btn("自动化")),
        settings: box(btn("设置")),
        avatar: box(avatar),
        badge: badge ? { box: box(badge), bg: getComputedStyle(badge).backgroundColor, text: badge.textContent } : null,
        errorSolid: getComputedStyle(document.documentElement).getPropertyValue("--a-error-solid").trim(),
        problems: problems ? { box: box(problems), bg: getComputedStyle(problems).backgroundColor, text: problems.textContent } : null,
        warning,
      }
    })
    // 设置在下半截、紧挨头像上方(中间没有别的按钮,间距不超过一个按钮)。
    expect(read.settings.top, "设置还在窄轨上方").toBeGreaterThan(read.rail.top + read.rail.height / 2)
    expect(read.settings.bottom).toBeLessThanOrEqual(read.avatar.top)
    expect(read.avatar.top - read.settings.bottom, "设置没紧挨头像").toBeLessThanOrEqual(12)
    expect(read.settings.top - read.automations.bottom, "设置没和上面三个模式分开").toBeGreaterThan(100)
    // 「自动化」右上角的红色个数,在按钮框内。
    expect(read.badge?.text).toBe("1")
    expect(read.badge!.box.right).toBeLessThanOrEqual(read.automations.right + 1)
    expect(read.badge!.box.top).toBeGreaterThanOrEqual(read.automations.top - 1)
    expect(read.badge!.bg).not.toBe("rgba(0, 0, 0, 0)")
    // 「问题 1」:警示色徽标底色、24px 高。
    expect(read.problems?.text).toContain("问题 1")
    expect(read.problems!.bg, "「问题」不是警示色").toBe(read.warning)
    expect(read.problems!.box.height).toBeCloseTo(24, 0)
  } finally {
    await page.close()
  }
}, 60_000)
