import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// #timeline-rich-blocks 图表块在真浏览器里的版式:挂 test-visual/pages.tsx 的 rich-chart 场景(生产 RichMarkdown + 生产 CSS,
// 放在对话主区的 720px 宽度里)。四个系列的关键数字排成一行、都在图表外框内、数字读得全、在图的上方;标题栏有「下载数据」。
// v0.3.4:图上方只有一行图例,没有关键数字与下载;图缩在 SVG 默认的 300px 宽里。
const HARNESS = [resolve(import.meta.dir, "../../../../test-visual/pages.vite.config.ts"), resolve(import.meta.dir, "../../../../test-visual/pages.tsx")]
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

test("图表关键数字:四格一行、在外框内、读得全、在图上方;标题栏有下载数据", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}pages.html?scene=rich-chart`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.locator(".ui-chart-kpis .ui-kpi").nth(3).waitFor()
    const read = await page.evaluate(() => {
      const box = (el: Element | null) => {
        const r = el!.getBoundingClientRect()
        return { top: r.top, bottom: r.bottom, left: r.left, right: r.right }
      }
      const frame = document.querySelector("figure.ui-diagram")!
      return {
        frame: box(frame),
        svg: box(frame.querySelector("svg.ui-chart")),
        download: !!frame.querySelector(".ui-frame-bar button[aria-label='下载数据']"),
        kpis: [...frame.querySelectorAll(".ui-chart-kpis .ui-kpi")].map((kpi) => ({
          box: box(kpi),
          value: kpi.querySelector(".v")!.textContent,
          clipped: (kpi.querySelector(".v") as HTMLElement).scrollWidth > (kpi as HTMLElement).clientWidth,
          arrow: kpi.querySelector(".dt svg") ? box(kpi.querySelector(".dt svg")) : null,
          swatch: getComputedStyle(kpi.querySelector(".sw")!).backgroundColor,
        })),
      }
    })
    expect(read.download).toBe(true)
    expect(read.kpis.map((kpi) => kpi.value)).toEqual(["38.2%", "40.6%", "39.9%", "45%"])
    const top = read.kpis[0]!.box.top
    for (const kpi of read.kpis) {
      expect(kpi.box.top, "关键数字没排成一行").toBeCloseTo(top, 0)
      expect(kpi.box.left).toBeGreaterThanOrEqual(read.frame.left)
      expect(kpi.box.right).toBeLessThanOrEqual(read.frame.right)
      expect(kpi.box.bottom, "关键数字没在图上方").toBeLessThanOrEqual(read.svg.top)
      expect(kpi.clipped, `${kpi.value} 读不全`).toBe(false)
      expect(kpi.arrow, "涨跌箭头没画出来").not.toBeNull()
      expect(kpi.swatch, "色块没有颜色").not.toBe("rgba(0, 0, 0, 0)")
    }
    expect(new Set(read.kpis.map((kpi) => kpi.swatch)).size, "四个系列的色块应各不相同").toBe(4)
    // 图铺满外框宽度(减去内边距),不是缩在 SVG 的默认 300px 里。
    expect(read.svg.right - read.svg.left, "图没有铺满外框").toBeGreaterThan((read.frame.right - read.frame.left) * 0.9)
  } finally {
    await page.close()
  }
}, 120_000)

// #timeline-rich-blocks「本轮产出」:回合下面一排文件卡,高 36、横排可换行;长名字在卡内省略、增删行数仍看得见;同名文件
// 写出路径分得开。场景 turn-files = 生产 SessionTimelineView + 生产 CSS。v0.3.4:是一条折叠的「本回合改动」汇总条。
test("本轮产出:文件卡横排、长名字卡内省略且增删数可见、同名文件写出路径", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}pages.html?scene=turn-files`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.locator(".turn-files .ui-filepill").nth(3).waitFor()
    const read = await page.evaluate(() => {
      const box = (el: Element | null) => {
        const r = el!.getBoundingClientRect()
        return { top: r.top, bottom: r.bottom, left: r.left, right: r.right, height: r.height, width: r.width }
      }
      const row = document.querySelector(".turn-files")!
      return {
        title: document.querySelector(".turn-files-h")?.textContent,
        row: box(row),
        pills: [...row.querySelectorAll(".ui-filepill")].map((pill) => {
          const name = pill.querySelector(".ellipsis") as HTMLElement
          const stat = pill.querySelector(".a-tc-stat")
          return { name: name.textContent, clipped: name.scrollWidth > name.clientWidth, box: box(pill), stat: stat ? box(stat) : null }
        }),
      }
    })
    expect(read.title).toBe("本轮产出")
    expect(read.pills.map((pill) => pill.name)).toEqual(["CHANGELOG.md", "2026-q4-quarterly-business-review-with-regional-breakdown-final.md", "src/pages/index.ts", "src/config/index.ts"])
    for (const pill of read.pills) {
      expect(pill.box.height, `${pill.name}:卡高不对`).toBeCloseTo(36, 0)
      expect(pill.box.right, `${pill.name}:卡出了这一排`).toBeLessThanOrEqual(read.row.right + 0.5)
      expect(pill.stat!.right, `${pill.name}:增删数被挤出卡外`).toBeLessThanOrEqual(pill.box.right)
      expect(pill.stat!.width, `${pill.name}:增删数没显示`).toBeGreaterThan(0)
    }
    const long = read.pills[1]!
    expect(long.clipped, "长名字没有省略").toBe(true)
    expect(long.box.width).toBeLessThanOrEqual(280.5)
    expect(read.pills[0]!.box.top, "第一张卡与第二张卡没排在一行").toBeCloseTo(read.pills[1]!.box.top, 0)
  } finally {
    await page.close()
  }
}, 120_000)
