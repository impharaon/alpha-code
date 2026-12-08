import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// 会话页停靠区的版式。挂的是 test-visual/pages.tsx 的 session-crowded 场景:生产 SessionDock + CodePuppyComposerRuntime
// 装在会话页同一套外壳类名里 + 生产 CSS,只桩数据与 IPC。happy-dom 没有几何,只能在真浏览器里量。
const HARNESS = [
  resolve(import.meta.dir, "../../../../test-visual/pages.vite.config.ts"),
  resolve(import.meta.dir, "../../../../test-visual/pages.tsx"),
  resolve(import.meta.dir, "session-workspace.css"),
]
let browser: Browser
let server: ViteDevServer
let base: string

beforeAll(async () => {
  // 场景与外壳源码:写成字面路径,改它们时 affected-tests 会选中本文件。
  for (const file of HARNESS) if (!existsSync(file)) throw new Error(`场景文件不在:${file}`)
  server = await createServer({
    configFile: HARNESS[0],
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

// U09:过去停靠区不封顶 —— 排队消息、子助手卡一多,整块把输入框连同发送键推出窗口底边,用户够不着。
for (const size of [{ width: 1280, height: 640 }, { width: 1024, height: 560 }]) {
  test(`U09 ${size.width}×${size.height} 待处理卡片堆满:输入框与发送键整块在窗口里,卡片在自己那一块里滚,时间线还留着`, async () => {
    const page = await browser.newPage({ viewport: size, locale: "zh-CN" })
    try {
      await page.goto(`${base}pages.html?scene=session-crowded&queued=16`, { waitUntil: "networkidle" })
      await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
      await page.locator('section[aria-label="排队的输入"]').waitFor()
      await page.locator(".a-comp-send").waitFor()
      const box = await page.evaluate(() => {
        const rect = (selector: string) => document.querySelector(selector)!.getBoundingClientRect()
        const pending = document.querySelector<HTMLElement>("[data-codepuppy-session-pending]")!
        return {
          viewport: window.innerHeight,
          composer: rect(".a-comp"),
          send: rect(".a-comp-send"),
          timeline: rect("[data-codepuppy-session-timeline-host]"),
          main: rect(".a-swk-main"),
          pending: { scroll: pending.scrollHeight, client: pending.clientHeight },
        }
      })
      // 前提:卡片连同输入框的自然高度放不进会话区 —— 否则本次测量作废。
      expect(box.pending.scroll + box.composer.height, "卡片不够多,本次测量作废").toBeGreaterThan(box.main.height)
      expect(box.send.bottom, `发送键下沿 ${box.send.bottom} 超出窗口 ${box.viewport}`).toBeLessThanOrEqual(box.viewport)
      expect(box.composer.bottom).toBeLessThanOrEqual(box.main.bottom)
      expect(box.composer.top).toBeGreaterThanOrEqual(box.main.top)
      expect(box.pending.client, "待处理那一块应封顶并自己滚").toBeLessThan(box.pending.scroll)
      expect(box.timeline.height, "时间线被挤没了").toBeGreaterThanOrEqual(box.main.height * 0.29)
      // 滚到底,最后一条排队消息够得着。
      await page.locator("[data-codepuppy-session-pending]").evaluate((element) => element.scrollTo({ top: element.scrollHeight }))
      const last = await page.getByText("第 16 条排队的后续输入", { exact: false }).boundingBox()
      const region = await page.locator("[data-codepuppy-session-pending]").boundingBox()
      expect(last && region && last.y >= region.y && last.y + last.height <= region.y + region.height + 0.5).toBe(true)
    } finally {
      await page.close()
    }
  })
}

test("U09 只有一两条排队消息时停靠区不滚、不留空:输入框紧跟在卡片下面", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}pages.html?scene=session-crowded&queued=2`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.locator('section[aria-label="排队的输入"]').waitFor()
    const box = await page.evaluate(() => {
      const pending = document.querySelector<HTMLElement>("[data-codepuppy-session-pending]")!
      return {
        scroll: pending.scrollHeight,
        client: pending.clientHeight,
        gap: document.querySelector(".a-comp")!.getBoundingClientRect().top - pending.getBoundingClientRect().bottom,
      }
    })
    expect(box.scroll - box.client, "两条排队消息不该出滚动条").toBeLessThanOrEqual(1)
    expect(box.gap).toBeCloseTo(10, 0)
  } finally {
    await page.close()
  }
})
