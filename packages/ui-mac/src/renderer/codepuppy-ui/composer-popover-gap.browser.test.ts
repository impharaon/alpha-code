import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { resolve } from "node:path"
import { chromium, type Browser, type Page } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// 界面优化 BR-04(SPEC-desktop-ui-refresh,冻结稿 #session / #plus-menu):对话页输入框的弹层一律朝上,下沿停在
// 输入框上沿之上 6px。挂的是 test-visual/main.tsx 的 composer-session 场景 —— 生产 CodePuppyComposerRuntime 装在
// 会话页同一套 dock 外壳里(.a-swk-composer-dock › .a-swk-composer-host › .a-swk-dock)+ 生产 CSS,只桩数据与 IPC。
// happy-dom 没有几何,只能在真浏览器里量。量的是**入场动画结束后**的终态:.a-pop 的 a-pop-in 首帧带
// translateY(6px) scale(0.98),那一帧下沿恰好贴住输入框(0px、宽 ×0.98)—— 0.2.4 实包验收量到的 0px / 333.2 宽
// 就是这一帧(窗口没在出帧),不是终态版式。
const HARNESS = [resolve(import.meta.dir, "../../../test-visual/vite.config.ts"), resolve(import.meta.dir, "../../../test-visual/main.tsx")]
let browser: Browser
let server: ViteDevServer
let base: string

beforeAll(async () => {
  // 场景与外壳源码:写成字面路径,改它们时 affected-tests 会选中本文件。
  for (const file of HARNESS) if (!existsSync(file)) throw new Error(`场景文件不在:${file}`)
  server = await createServer({
    configFile: HARNESS[0],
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

const POPOVERS = [
  { name: "「+」菜单", trigger: ".a-comp-bar .a-chip-icon", popover: ".a-comp-auto" },
  { name: "权限档", trigger: ".a-chip-perm", popover: ".a-pop-fixed" },
  { name: "模型", trigger: ".a-chip-model", popover: ".a-pop-fixed" },
  { name: "推理强度", trigger: "[data-kind='effort'] .a-chip", popover: ".a-pop-fixed" },
] as const

async function settledGap(page: Page, trigger: string, popover: string) {
  await page.locator(trigger).first().click()
  await page.locator(popover).first().waitFor({ state: "visible" })
  await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished)))
  return page.evaluate((selector) => {
    const composer = document.querySelector(".a-comp")!.getBoundingClientRect()
    const menu = document.querySelector(selector)!.getBoundingClientRect()
    return { gap: composer.top - menu.bottom, above: menu.top < composer.top, height: menu.height }
  }, popover)
}

for (const size of [{ width: 1440, height: 900 }, { width: 1280, height: 800 }]) {
  test(`BR-04 对话页 ${size.width}×${size.height}:+ / 权限 / 模型 / 推理强度弹层朝上,终态下沿离输入框上沿 6px`, async () => {
    const page = await browser.newPage({ viewport: size, locale: "zh-CN" })
    try {
      await page.goto(`${base}?scene=composer-session`, { waitUntil: "networkidle" })
      await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
      for (const item of POPOVERS) {
        const measured = await settledGap(page, item.trigger, item.popover)
        expect(measured.height, `${item.name}没有打开 —— 本次测量作废`).toBeGreaterThan(20)
        expect(measured.above, `${item.name}应朝上展开`).toBe(true)
        expect(Math.abs(measured.gap - 6), `${item.name}与输入框间距 ${measured.gap}px`).toBeLessThanOrEqual(0.5)
        await page.keyboard.press("Escape")
        await page.locator(item.popover).first().waitFor({ state: "detached" })
      }
    } finally {
      await page.close()
    }
  })
}

// #2000 owner:「这个无沙盒模式,直接显示全部批准……太醒目了,看起来太吓人了。不要这么吸睛。」「这里的 title 也去掉无沙盒,
// 下面的按钮改为全部批准。」—— 芯片与其它档同一个样子(不铺底色、没有警告三角,只换档位色),确认框标题与按钮不提「无沙盒」、按钮不是红的。
test("#2000 全部批准:确认框标题与按钮写「全部批准」、按钮不红;芯片与其它档同样子,只换档位色", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}?scene=composer-session`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    const chipLook = () =>
      page.locator(".a-chip-perm").evaluate(async (pill) => {
        await Promise.all(pill.getAnimations().map((animation) => animation.finished))
        const token = (name: string) => {
          const probe = document.createElement("span")
          probe.style.color = `var(${name})`
          document.body.append(probe)
          const value = getComputedStyle(probe).color
          probe.remove()
          return value
        }
        const style = getComputedStyle(pill)
        return { text: pill.textContent!.trim(), color: style.color, background: style.backgroundColor, tierColor: token("--a-perm-unsandboxed"), warning: pill.querySelector("[data-perm-warning]") !== null }
      })
    const before = await chipLook()
    await page.locator(".a-chip-perm").click()
    expect(await page.getByRole("menuitemradio").count()).toBe(4)
    await page.locator('[data-perm="unsandboxed"]').click()
    const dialog = page.getByRole("dialog")
    await dialog.waitFor()
    await dialog.evaluate(async (node) => { await Promise.all(node.getAnimations({ subtree: true }).map((animation) => animation.finished)) })
    const confirm = page.getByRole("button", { name: "全部批准", exact: true })
    const look = await confirm.evaluate((button) => {
      const probe = document.createElement("span")
      probe.style.color = "var(--a-error)"
      document.body.append(probe)
      const error = getComputedStyle(probe).color
      probe.remove()
      return { background: getComputedStyle(button).backgroundColor, error }
    })
    expect(look.background).not.toBe(look.error)
    expect(await dialog.textContent()).toContain("开启全部批准？")
    expect(await dialog.textContent()).not.toContain("无沙盒")
    expect(await page.locator(".a-chip-perm").getAttribute("data-mode")).toBe("allow")
    await page.getByRole("button", { name: "取消", exact: true }).click()
    await page.locator(".a-chip-perm").click()
    await page.locator('[data-perm="unsandboxed"]').click()
    await confirm.click()
    expect(await page.locator(".a-chip-perm").getAttribute("data-mode")).toBe("unsandboxed")
    for (const theme of ["light", "dark"] as const) {
      await page.evaluate((theme) => document.documentElement.setAttribute("data-color-scheme", theme), theme)
      const after = await chipLook()
      // 与「自动」档同一个底(都不铺色),只有文字 / 图标是档位色。
      expect({ text: after.text, background: after.background, warning: after.warning, tinted: after.color === after.tierColor }).toEqual({
        text: "全部批准",
        background: before.background,
        warning: false,
        tinted: true,
      })
    }
  } finally { await page.close() }
})

// DESIGN-v033-shell-layout-a11y §4.9(#1928):工具条永远单行、发送永远在最右;模型标签先截断但不窄于 84px;输入框窄于
// 断点时权限、计划、推理档三颗芯片收进一个「更多」,「更多」里选无沙盒同样先确认。工具条里看得见的控件一样高。
// 会话页输入框宽 = min(680, 视口 − 64):1280 宽是宽态,480(会话区最小宽度)与 420 是窄态。
async function toolbar(page: Page) {
  return page.evaluate(() => {
    const shown = (el: Element | null) => {
      const r = el?.getBoundingClientRect()
      return !!r && r.width > 0 && r.height > 0
    }
    const comp = document.querySelector(".a-comp")!.getBoundingClientRect()
    const controls = [...document.querySelectorAll<HTMLElement>(".a-comp-bar button")].filter(shown).map((el) => {
      const r = el.getBoundingClientRect()
      return { name: el.getAttribute("aria-label") ?? el.className, center: (r.top + r.bottom) / 2, height: r.height, right: r.right }
    })
    const send = document.querySelector(".a-comp-send")!.getBoundingClientRect()
    return {
      composer: comp.width,
      composerRight: comp.right,
      controls,
      sendRight: send.right,
      labelWidth: document.querySelector(".a-chip-model .a-chip-label")!.getBoundingClientRect().width,
      perm: shown(document.querySelector("[data-kind='perm']")),
      effort: shown(document.querySelector("[data-kind='effort']")),
      more: shown(document.querySelector("[data-kind='more']")),
    }
  })
}

function expectSingleRow(bar: Awaited<ReturnType<typeof toolbar>>) {
  expect(bar.controls.length, "工具条一个控件都没量到 —— 本次测量作废").toBeGreaterThan(3)
  expect(bar.controls.some((control) => control.name.includes("上下文")), "上下文圆环没渲染 —— 同高断言测不到它").toBe(true)
  const centers = bar.controls.map((control) => control.center)
  expect(Math.max(...centers) - Math.min(...centers), `工具条换行了:${JSON.stringify(bar.controls)}`).toBeLessThanOrEqual(1)
  const heights = bar.controls.map((control) => control.height)
  expect(Math.max(...heights) - Math.min(...heights), `工具条控件不一样高:${JSON.stringify(bar.controls)}`).toBeLessThanOrEqual(0.5)
  expect(bar.sendRight, "发送不在最右").toBe(Math.max(...bar.controls.map((control) => control.right)))
  expect(bar.sendRight, "发送超出输入框").toBeLessThanOrEqual(bar.composerRight)
}

test("#1928 宽输入框:三颗芯片原样在工具条上,「更多」不出现,工具条单行", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}?scene=composer-session`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.locator(".cp-context__trigger").waitFor()
    const bar = await toolbar(page)
    expect(bar.composer).toBeGreaterThan(560)
    expect({ perm: bar.perm, effort: bar.effort, more: bar.more }).toEqual({ perm: true, effort: true, more: false })
    expectSingleRow(bar)

    await page.locator(".a-chip-perm").click()
    await page.locator('[data-perm="unsandboxed"]').click()
    await page.getByRole("dialog").waitFor()
    await page.getByRole("button", { name: "取消", exact: true }).click()
    await page.getByRole("dialog").waitFor({ state: "detached" })
    expect(await page.evaluate(() => document.activeElement === document.querySelector(".a-chip-perm")), "确认关闭后焦点没回到看得见的权限芯片").toBe(true)
    expect(await page.evaluate(() => document.querySelector("#root")?.getAttribute("aria-hidden") ?? null), "确认关闭后页面仍对读屏隐藏").toBe(null)
  } finally {
    await page.close()
  }
})

for (const width of [480, 420]) {
  test(`#1928 窄输入框(视口 ${width}):低频三项收进「更多」、工具条单行、发送在最右、模型标签不窄于 84px;「更多」里选无沙盒先确认`, async () => {
    const page = await browser.newPage({ viewport: { width, height: 800 }, locale: "zh-CN" })
    try {
      await page.goto(`${base}?scene=composer-session`, { waitUntil: "networkidle" })
      await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
      await page.locator(".cp-context__trigger").waitFor()
      const bar = await toolbar(page)
      expect(bar.composer, "输入框不够窄 —— 本次测量作废").toBeLessThan(560)
      expect({ perm: bar.perm, effort: bar.effort, more: bar.more }).toEqual({ perm: false, effort: false, more: true })
      expectSingleRow(bar)
      expect(bar.labelWidth, "模型标签被压得比 84px 还窄").toBeGreaterThanOrEqual(84)

      const more = page.locator("[data-kind='more'] button")
      expect(await more.getAttribute("aria-label")).toMatch(/^更多：自动 · 计划关 · 推理 /)
      await more.click()
      const menu = page.getByRole("menu")
      await menu.waitFor()
      const box = (await menu.boundingBox())!
      expect(box.width, "「更多」菜单比窗口宽").toBeLessThanOrEqual(width - 24)
      expect(box.x).toBeGreaterThanOrEqual(0)
      expect(box.x + box.width).toBeLessThanOrEqual(width)

      await page.getByRole("menuitem", { name: /全部批准/ }).click()
      await page.getByRole("dialog").waitFor()
      expect(await page.locator(".a-chip-perm").getAttribute("data-mode"), "没确认就切到了无沙盒").toBe("allow")
      await page.getByRole("button", { name: "取消", exact: true }).click()
      await page.getByRole("dialog").waitFor({ state: "detached" })
      expect(await page.evaluate(() => document.activeElement === document.querySelector("[data-kind='more'] button")), "确认关闭后焦点没回到看得见的「更多」").toBe(true)
      expect(await page.evaluate(() => document.querySelector("#root")?.getAttribute("aria-hidden") ?? null), "确认关闭后页面仍对读屏隐藏").toBe(null)

      await more.click()
      await page.getByRole("menuitem", { name: /全部批准/ }).click()
      await page.getByRole("button", { name: "全部批准", exact: true }).click()
      await page.getByRole("dialog").waitFor({ state: "detached" })
      expect(await page.locator(".a-chip-perm").getAttribute("data-mode")).toBe("unsandboxed")
      expect(await more.getAttribute("aria-label")).toContain("全部批准")
      expect(await more.getAttribute("aria-label")).not.toContain("无沙盒")
      expectSingleRow(await toolbar(page))
    } finally {
      await page.close()
    }
  })
}

test("#1928 360px 窗口:模型选择器不越出窗口(左右各留 12px)", async () => {
  const page = await browser.newPage({ viewport: { width: 360, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}?scene=composer-session`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.locator(".a-chip-model").click()
    const pop = page.locator(".a-pop-fixed")
    await pop.waitFor()
    const box = (await pop.boundingBox())!
    expect(box.x, "模型选择器越出窗口左边").toBeGreaterThanOrEqual(12)
    expect(box.x + box.width, "模型选择器越出窗口右边").toBeLessThanOrEqual(360 - 12)
  } finally {
    await page.close()
  }
})

test("#1928 确认框开着时窗口跨过断点:取消后焦点回到现在看得见的那个按钮(芯片 → 「更多」)", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}?scene=composer-session`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.locator(".a-chip-perm").click()
    await page.locator('[data-perm="unsandboxed"]').click()
    await page.getByRole("dialog").waitFor()
    await page.setViewportSize({ width: 480, height: 800 })
    await page.waitForFunction(() => (document.querySelector("[data-kind='more'] button")?.getClientRects().length ?? 0) > 0)
    await page.getByRole("button", { name: "取消", exact: true }).click()
    await page.getByRole("dialog").waitFor({ state: "detached" })
    expect(await page.evaluate(() => document.activeElement === document.querySelector("[data-kind='more'] button")), "焦点没回到看得见的「更多」").toBe(true)
  } finally {
    await page.close()
  }
})

// owner 0.3.5 实机:「这个超出了」—— 上下文弹层的右列数字、来源行尾的「规则 240」与「压缩对话」越过弹层右边,露出背后的对话正文。
// 弹层里看得见的每一样都在弹层的底色之内,弹层整块在窗口里,底色不透明。窄窗口(会话列只剩 480)同样成立。
for (const size of [{ width: 1280, height: 800 }, { width: 480, height: 800 }]) {
  test(`上下文弹层 ${size.width}×${size.height}:内容全在弹层底色之内、弹层整块在窗口里、底色不透明`, async () => {
    const page = await browser.newPage({ viewport: size, locale: "zh-CN" })
    try {
      await page.goto(`${base}?scene=composer-session`, { waitUntil: "networkidle" })
      await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
      await page.locator(".cp-context__trigger").click()
      await page.locator("[data-context-amount]").waitFor()
      await page.getByRole("button", { name: "压缩对话" }).waitFor()
      await page.evaluate(() => Promise.all(document.getAnimations().map((animation) => animation.finished)))
      const read = await page.evaluate(() => {
        const pop = document.querySelector<HTMLElement>(".ui-popover")!
        const box = pop.getBoundingClientRect()
        const outside = [...pop.querySelectorAll<HTMLElement>("*")]
          .filter((el) => el.getClientRects().length > 0)
          .map((el) => ({ el, r: el.getBoundingClientRect() }))
          .filter(({ r }) => r.width > 0 && (r.left < box.left - 0.5 || r.right > box.right + 0.5 || r.top < box.top - 0.5 || r.bottom > box.bottom + 0.5))
          .map(({ el, r }) => `${el.tagName.toLowerCase()}.${el.className} 「${el.textContent?.trim().slice(0, 12)}」 ${Math.round(r.left)}–${Math.round(r.right)}`)
        return {
          outside,
          box: { left: box.left, right: box.right, top: box.top, bottom: box.bottom },
          viewport: { width: window.innerWidth, height: window.innerHeight },
          background: getComputedStyle(pop).backgroundColor,
          amount: document.querySelector("[data-context-amount]")!.textContent,
          rows: pop.querySelectorAll(".cp-context__row").length,
        }
      })
      expect(read.amount, "弹层没读到分项 —— 本次测量作废").toBe("已用 14.7 万 / 共 105 万")
      expect(read.rows, "来源行没渲染 —— 本次测量作废").toBe(3)
      expect(read.outside, "这些越出了弹层的底色").toEqual([])
      expect(read.box.left).toBeGreaterThanOrEqual(0)
      expect(read.box.top).toBeGreaterThanOrEqual(0)
      expect(read.box.right, "弹层越出窗口右边").toBeLessThanOrEqual(read.viewport.width)
      expect(read.box.bottom).toBeLessThanOrEqual(read.viewport.height)
      expect(read.background, "弹层底色透明").toMatch(/^rgb\(/)
    } finally {
      await page.close()
    }
  })
}
