import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// DESIGN-v033-shell-layout-a11y §4.10(#1940):定制中心「本机文件」行的目录小字。挂的是 test-visual/pages.tsx 的 hub-native
// 场景(生产页面外框 + 生产 CSS + 生产 Tooltip);截断与横滚只有真浏览器量得出来。
const HARNESS = [resolve(import.meta.dir, "../../../test-visual/pages.vite.config.ts"), resolve(import.meta.dir, "../../../test-visual/pages.tsx"), resolve(import.meta.dir, "./extension-hub.tsx")]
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

for (const width of [1280, 900]) {
  test(`#1940 本机技能卡(视口 ${width}):长目录先截断、不超过标题行 45%,名称至少留一半;卡片不伸进邻卡,页面没有横向滚动`, async () => {
    const page = await browser.newPage({ viewport: { width, height: 800 }, locale: "zh-CN" })
    try {
      await page.goto(`${base}pages.html?scene=hub-native`, { waitUntil: "networkidle" })
      await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
      await page.locator("[data-native-directory]").first().waitFor()
      await page.evaluate(() => document.fonts.ready)
      const layout = await page.evaluate(() => {
        const scroll = document.querySelector<HTMLElement>(".codepuppy-ext-scroll")!
        const rows = [...document.querySelectorAll<HTMLElement>(".codepuppy-ext-kit")].map((kit) => {
          const title = kit.querySelector<HTMLElement>(".codepuppy-ext-kit-ttl")!
          const name = title.querySelector<HTMLElement>("[data-native-name]")!
          const tag = title.querySelector<HTMLElement>("[data-native-directory]")!
          return {
            entry: kit.dataset.nativeEntry!,
            titleWidth: title.clientWidth,
            titleOverflow: title.scrollWidth - title.clientWidth,
            nameWidth: name.getBoundingClientRect().width,
            nameNatural: name.scrollWidth,
            tagWidth: tag.getBoundingClientRect().width,
            tagTruncated: tag.scrollWidth > tag.clientWidth,
            tagEllipsis: getComputedStyle(tag).textOverflow,
          }
        })
        return { scrollOverflow: scroll.scrollWidth - scroll.clientWidth, rows }
      })
      expect(layout.rows.map((row) => row.entry)).toEqual(["review-pr", "notify-on-finish", "generate-release-notes-from-merged-pull-requests", "release-notes"])
      expect(layout.scrollOverflow, "定制中心出现了横向滚动").toBeLessThanOrEqual(0)
      for (const row of layout.rows) {
        expect(row.titleOverflow, `「${row.entry}」的标题行伸出了卡片`).toBeLessThanOrEqual(0)
        expect(row.tagWidth, `「${row.entry}」的目录小字超过标题行的 45%`).toBeLessThanOrEqual(row.titleWidth * 0.45 + 0.5)
        expect(row.nameWidth, `「${row.entry}」的名称被目录挤得不到一半`).toBeGreaterThanOrEqual(Math.min(row.nameNatural, row.titleWidth * 0.5) - 0.5)
      }
      const long = layout.rows.filter((row) => row.entry === "review-pr" || row.entry.startsWith("generate-"))
      expect(long.map((row) => [row.tagTruncated, row.tagEllipsis])).toEqual([[true, "ellipsis"], [true, "ellipsis"]])
      const short = layout.rows.find((row) => row.entry === "notify-on-finish")!
      expect({ tagTruncated: short.tagTruncated, nameTruncated: short.nameWidth < short.nameNatural - 0.5 }).toEqual({ tagTruncated: false, nameTruncated: false })
    } finally {
      await page.close()
    }
  })
}
