import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// #shell-chat 窄轨与 #topbar-activity 顶栏在真浏览器里的样子:挂 test-visual/pages.tsx 的 shell-rail 场景 —— 生产
// 设计系统 AppShell + 外壳模式表(SHELL_MODULES)+ 头像菜单 + 顶栏「问题 N」,生产 CSS。设置在窄轨底部、紧挨头像上方;
// 「自动化」右上角是红色个数;「问题 N」是警示色徽标。v0.3.4:设置排在第四个(顶部),问题是灰色幽灵按钮。
// 场景与被量的源码写成字面路径:改它们时 affected-tests 会选中本文件。
const HARNESS = [
  resolve(import.meta.dir, "../../../test-visual/pages.vite.config.ts"),
  resolve(import.meta.dir, "../../../test-visual/pages.tsx"),
  resolve(import.meta.dir, "./rail-menu.tsx"),
  resolve(import.meta.dir, "./shell.css"),
  resolve(import.meta.dir, "../design-system/components.css"),
]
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
}, 120_000)

// #topbar-activity:胶囊是「N 项进行中」的圆角胶囊;弹层每行是 种类图标 | 标题与说明 | 动作 三列,长标题省略而「云端」与动作
// 都在面板内,进度条按真实比例画。v0.3.4:胶囊是灰色幽灵按钮「后台活动 3」,行首是状态点、没有种类图标与「云端」。
test("后台活动:胶囊写 N 项进行中,弹层三列行,长标题不挤走「云端」与动作", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}pages.html?scene=shell-rail`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    const trigger = page.locator(".tb-right .cp-activity__trigger")
    await trigger.waitFor()
    expect((await trigger.textContent())?.trim()).toBe("3 项进行中")
    const pill = await trigger.evaluate((el) => ({ radius: getComputedStyle(el).borderRadius, height: el.getBoundingClientRect().height }))
    expect(parseFloat(pill.radius), "胶囊不是圆角").toBeGreaterThanOrEqual(pill.height / 2 - 1)
    await trigger.click()
    await page.locator("[data-activity-id='dl']").waitFor()
    const rows = await page.evaluate(() => {
      const box = (el: Element | null) => {
        const r = el!.getBoundingClientRect()
        return { left: r.left, right: r.right, top: r.top, width: r.width }
      }
      const panel = document.querySelector(".ui-popover")!
      return {
        panel: box(panel),
        viewport: window.innerWidth,
        rows: [...panel.querySelectorAll("[data-activity-id]")].map((row) => {
          const title = row.querySelector(".cp-activity__title .ellipsis") as HTMLElement
          const bar = row.querySelector("[role='progressbar']")
          return {
            id: row.getAttribute("data-activity-id"),
            lead: box(row.querySelector(".ui-logo")),
            title: box(title),
            titleClipped: title.scrollWidth > title.clientWidth,
            badge: row.querySelector(".ui-badge") ? box(row.querySelector(".ui-badge")) : null,
            acts: box(row.querySelector(".cp-activity__actions")),
            body: box(row.querySelector(".cp-activity__body")),
            bar: bar ? { track: box(bar).width, fill: box(bar.querySelector("i")).width } : null,
          }
        }),
      }
    })
    expect(rows.panel.right).toBeLessThanOrEqual(rows.viewport)
    // 样张 #topbar-activity 的弹层宽 384(设计系统弹层默认 300,长标题与进度说明挤不下)。
    expect(rows.panel.width, "后台活动弹层不是样张的宽度").toBeCloseTo(384, 0)
    expect(rows.rows.map((row) => row.id).sort()).toEqual(["cr", "dl", "mq"])
    for (const row of rows.rows) {
      expect(row.lead.right, `${row.id}:种类图标不在标题左边`).toBeLessThanOrEqual(row.title.left)
      expect(row.acts.right, `${row.id}:动作出了面板`).toBeLessThanOrEqual(rows.panel.right)
      expect(row.acts.left, `${row.id}:动作压在说明上`).toBeGreaterThanOrEqual(row.body.right - 1)
    }
    const cloud = rows.rows.find((row) => row.id === "cr")!
    expect(cloud.titleClipped, "长标题没有省略").toBe(true)
    expect(cloud.badge, "云端任务没有「云端」").not.toBeNull()
    expect(cloud.badge!.right, "「云端」被挤出说明列").toBeLessThanOrEqual(cloud.body.right)
    const download = rows.rows.find((row) => row.id === "dl")!
    expect(download.bar!.fill / download.bar!.track).toBeCloseTo(86 / 212, 1)
  } finally {
    await page.close()
  }
}, 120_000)

// #2018 B3 #account-menu(样张 docs/design/2026-12-15-account-popover-classic):头像弹层是 288 宽的卡片式面板,从头像向右展开;
// 面板外框自身被聚焦时不出焦点环(以前是整框亮黄),焦点环只给面板里的按钮。
// 反向验证:去掉 components.css 里 `.ui-pop` 外框的焦点规则 ⇒「外框不出焦点环」转红;去掉 `contentClass="ui-acct-pop"` ⇒ 宽度转红。
test("头像弹层:288 宽卡片从头像向右展开,外框被聚焦不出焦点环,里面的按钮照常有焦点环", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}pages.html?scene=shell-rail`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    const trigger = page.locator(".rail [aria-label='账户与偏好']")
    await trigger.focus()
    await page.keyboard.press("Enter")
    await page.locator(".ui-acct-pop").waitFor()
    // 键盘进入面板后,再把焦点交给面板外框本身(打开即聚焦容器的那一种)。
    const read = await page.evaluate(async () => {
      const panel = document.querySelector(".ui-acct-pop") as HTMLElement
      const avatar = document.querySelector(".rail [aria-label='账户与偏好']")!.getBoundingClientRect()
      const probe = document.createElement("span")
      probe.style.boxShadow = "var(--a-focus)"
      panel.append(probe)
      const ring = getComputedStyle(probe).boxShadow
      probe.remove()
      if (!panel.hasAttribute("tabindex")) panel.setAttribute("tabindex", "-1")
      panel.focus()
      await Promise.all(panel.getAnimations().map((animation) => animation.finished))
      const box = panel.getBoundingClientRect()
      const style = getComputedStyle(panel)
      return { width: box.width, left: box.left, avatarRight: avatar.right, outline: style.outlineStyle, shadow: style.boxShadow, ring, focused: document.activeElement === panel }
    })
    expect(read.width, "头像弹层不是样张的 288 宽").toBeCloseTo(288, 0)
    expect(read.left, "头像弹层没在头像右侧展开").toBeGreaterThanOrEqual(read.avatarRight)
    expect(read.focused).toBe(true)
    expect(read.outline, "面板外框出了浏览器焦点框").toBe("none")
    expect(read.shadow.includes(read.ring), "面板外框出了焦点环").toBe(false)
    // 回到键盘:Tab 到面板里的按钮,按钮自己有焦点环。
    await page.keyboard.press("Tab")
    const inner = await page.evaluate(async () => {
      const active = document.activeElement as HTMLElement
      // 按钮的 box-shadow 带过渡:等过渡跑完再读,否则读到的是起点(透明)。
      await Promise.all(active.getAnimations().map((animation) => animation.finished))
      const probe = document.createElement("span")
      probe.style.boxShadow = "var(--a-focus)"
      active.append(probe)
      const ring = getComputedStyle(probe).boxShadow
      probe.remove()
      return { inside: Boolean(active.closest(".ui-acct-pop")), tag: active.tagName, shadow: getComputedStyle(active).boxShadow, ring }
    })
    expect(inner.inside, "Tab 跳出了面板").toBe(true)
    expect(inner.tag).toBe("BUTTON")
    expect(inner.shadow.includes(inner.ring), "面板里的按钮没有焦点环").toBe(true)
  } finally {
    await page.close()
  }
}, 120_000)
