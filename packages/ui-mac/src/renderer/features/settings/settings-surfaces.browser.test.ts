import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// 设置页原语的版式(#2000 S2–S5 与模型页的选择框/禁用原因):挂 test-visual/settings-surfaces.tsx,生产组件 + 生产 CSS,
// 在真浏览器里量 —— happy-dom 没有布局,量不出节间距、转圈颜色、锁落在卡内还是卡外。
const HARNESS = [
  resolve(import.meta.dir, "../../../../test-visual/pages.vite.config.ts"),
  resolve(import.meta.dir, "../../../../test-visual/settings-surfaces.html"),
  resolve(import.meta.dir, "../../../../test-visual/settings-surfaces.tsx"),
]
let browser: Browser
let server: ViteDevServer
let base: string

beforeAll(async () => {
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

async function openScene(scene: string, viewport = { width: 900, height: 900 }) {
  const page = await browser.newPage({ viewport, locale: "zh-CN" })
  await page.goto(`${base}settings-surfaces.html?scene=${scene}`, { waitUntil: "networkidle" })
  await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
  return page
}

test("分组卡:节与节之间间距一致(有标题 24px、接续卡 12px),第一节贴顶;留白正文有内边距", async () => {
  const page = await openScene("primitives")
  try {
    const box = await page.evaluate(() => {
      const sections = [...document.querySelectorAll<HTMLElement>("[data-scene] > section")]
      const gaps = sections.slice(1).map((section, index) => Math.round(section.getBoundingClientRect().top - sections[index]!.getBoundingClientRect().bottom))
      const scene = document.querySelector<HTMLElement>("[data-scene]")!
      const first = Math.round(sections[0]!.getBoundingClientRect().top - scene.getBoundingClientRect().top - parseFloat(getComputedStyle(scene).paddingTop))
      const card = document.querySelector<HTMLElement>("[data-padded-child]")!.parentElement!.getBoundingClientRect()
      const child = document.querySelector<HTMLElement>("[data-padded-child]")!.getBoundingClientRect()
      return { first, gaps, inset: { top: Math.round(child.top - card.top), left: Math.round(child.left - card.left) } }
    })
    expect(box).toEqual({ first: 0, gaps: [24, 12, 24], inset: { top: 15, left: 17 } })
  } finally {
    await page.close()
  }
})

test("忙碌按钮:转圈用按钮自己的文字色,按钮不变淡、字让位", async () => {
  const page = await openScene("primitives")
  try {
    const busy = await page.evaluate(() =>
      ["primary", "secondary", "ghost"].map((variant) => {
        const button = document.querySelector<HTMLElement>(`[data-busy="${variant}"]`)!
        const style = getComputedStyle(button)
        const spinner = getComputedStyle(button, "::after")
        return {
          variant,
          spinner: spinner.borderTopColor === style.color && spinner.borderRightColor === style.color,
          opacity: style.opacity,
          textHidden: style.webkitTextFillColor === "rgba(0, 0, 0, 0)",
        }
      }),
    )
    expect(busy).toEqual([
      { variant: "primary", spinner: true, opacity: "1", textHidden: true },
      { variant: "secondary", spinner: true, opacity: "1", textHidden: true },
      { variant: "ghost", spinner: true, opacity: "1", textHidden: true },
    ])
    // 主按钮与次按钮的文字色不同 ⇒ 两个转圈颜色不同(以前都是主按钮的白,次按钮上看不见)。
    const colors = await page.evaluate(() => ["primary", "secondary"].map((variant) => getComputedStyle(document.querySelector(`[data-busy="${variant}"]`)!, "::after").borderTopColor))
    expect(colors[0]).not.toBe(colors[1])
  } finally {
    await page.close()
  }
})

test("只画进度条的额度表没有标题行;禁用原因的锁在控件前、落在卡内;拉宽的选择框文字靠左", async () => {
  const page = await openScene("primitives")
  try {
    const box = await page.evaluate(() => {
      const meter = document.querySelector<HTMLElement>("[role='meter'][aria-label='下载进度']")!
      const locked = document.querySelector<HTMLElement>("[data-locked]")!
      const lock = locked.closest(".ui-disabled-reason")!.querySelector<HTMLElement>(".why")!.getBoundingClientRect()
      const card = locked.closest(".sg")!.getBoundingClientRect()
      const trigger = document.querySelector<HTMLElement>("[data-select-host] .ui-select")!
      const value = trigger.querySelector<HTMLElement>(".grow")!
      const range = document.createRange()
      range.selectNodeContents(value)
      const text = range.getBoundingClientRect()
      return {
        header: meter.querySelector(".ui-meter-h") !== null,
        valuetext: meter.getAttribute("aria-valuetext"),
        lockBeforeControl: lock.right <= locked.getBoundingClientRect().left,
        lockInCard: lock.left >= card.left && lock.right <= card.right,
        textOffset: Math.round(text.left - value.getBoundingClientRect().left),
      }
    })
    expect(box).toEqual({ header: false, valuetext: "41%", lockBeforeControl: true, lockInCard: true, textOffset: 0 })
  } finally {
    await page.close()
  }
})

// #1994 冻结稿 #perm-settings:「一页看全,滚到底能操作最后一项」。页头吸顶(范围与搜索在上面),每个工具一行 40px、
// 只有一个选择框;没有 ↺、没有状态点。UX-04:从首页进(没有打开项目)照样列出工具,读写全局。
test("工具与网络:页头吸顶,滚到底仍在顶上;紧凑行一行一个选择框;没有项目也能管全局", async () => {
  for (const project of ["1", "0"]) {
    const page = await openScene(`tools-network&project=${project}`, { width: 1000, height: 640 })
    try {
      await page.waitForSelector("[data-tools-row='builtin::read_mcp_resource']")
      const box = await page.evaluate(() => {
        const rows = [...document.querySelectorAll<HTMLElement>("[data-tools-row]")]
        const scroller = document.querySelector<HTMLElement>(".page")!
        scroller.scrollTop = scroller.scrollHeight
        const header = document.querySelector<HTMLElement>(".page-h")!.getBoundingClientRect()
        const last = rows.at(-1)!.getBoundingClientRect()
        return {
          rows: rows.length,
          selects: rows.every((row) => row.querySelectorAll(".ui-select").length === 1),
          heights: [...new Set(rows.map((row) => Math.round(row.querySelector<HTMLElement>(".sr-row")!.getBoundingClientRect().height)))],
          undo: document.body.textContent!.includes("↺"),
          headerAtTop: Math.round(header.top - scroller.getBoundingClientRect().top),
          search: document.querySelector(".page-h input[type='search']") !== null,
          lastBelowHeader: last.top >= header.bottom - 1,
          names: rows.slice(0, 3).map((row) => row.querySelector(".t")!.textContent),
          calls: (window as unknown as { __toolPolicyCalls: Array<{ directory: string; scope?: unknown }> }).__toolPolicyCalls[0],
        }
      })
      expect(box).toEqual({
        rows: 17,
        selects: true,
        heights: [40],
        undo: false,
        headerAtTop: 0,
        search: true,
        lastBelowHeader: true,
        names: ["读取文件", "写入文件", "编辑文件"],
        calls: project === "1" ? { directory: "/Users/me/codepuppy" } : { directory: "/Users/me/Code Puppy", scope: { kind: "user" } },
      })
    } finally {
      await page.close()
    }
  }
})

// #2000 样张 #settings-account-usage:余额卡里两条额度并排;花费图的刻度字完整落在图里、在网格线左边(以前左侧固定 44,
// 「1,000,000」这类刻度被裁掉或压进图里),图例行尾是合计,与图例同一行、靠右。
test("账户与用量:只有 7 天额度一条,在余额卡里占满一行;刻度字不出图、不压网格;合计在图例行尾", async () => {
  const page = await openScene("account", { width: 1000, height: 1100 })
  try {
    await page.waitForSelector(".ui-chart text.axis")
    const box = await page.evaluate(() => {
      const meters = [...document.querySelectorAll<HTMLElement>(".cp-account__wallet [role='meter']")].map((meter) => meter.getBoundingClientRect())
      const row = document.querySelector<HTMLElement>(".cp-account__meters")!.getBoundingClientRect()
      const svg = document.querySelector<SVGSVGElement>(".ui-chart")!
      const svgBox = svg.getBoundingClientRect()
      const gridLeft = svg.querySelector("line.grid")!.getBoundingClientRect().left
      const ticks = [...svg.querySelectorAll<SVGTextElement>("text.axis")].map((node) => ({ text: node.textContent, box: node.getBoundingClientRect() }))
      const legend = document.querySelector<HTMLElement>(".ui-chart-fig .ui-legend")!
      const total = legend.querySelector<HTMLElement>(".cp-account__total")!.getBoundingClientRect()
      const first = legend.querySelector<HTMLElement>("span")!.getBoundingClientRect()
      return {
        meters: meters.length,
        // I-24:5 小时额度不再显示,7 天额度一条占满额度行(左右各留 16px 内边距)。
        fullRow: meters.length === 1 && Math.round(meters[0]!.left - row.left) === 16 && Math.round(row.right - meters[0]!.right) === 16,
        ticks: ticks.map((tick) => tick.text),
        ticksInside: ticks.every((tick) => tick.box.left >= svgBox.left),
        ticksClearOfGrid: ticks.every((tick) => tick.box.right <= gridLeft - 4),
        totalSameRow: Math.abs(total.top - first.top) < 2,
        totalRight: Math.round(legend.getBoundingClientRect().right - total.right),
      }
    })
    expect(box).toEqual({
      meters: 1,
      fullRow: true,
      ticks: ["¥0", "¥5,000", "¥1 万", "¥1.5 万"],
      ticksInside: true,
      ticksClearOfGrid: true,
      totalSameRow: true,
      totalRight: 0,
    })
  } finally {
    await page.close()
  }
})

// #2000 分段占用条(上下文弹层、本机存储):段宽按占比、依次取图表色;竖排图例数字一列右对齐,横排图例四类一行、各占一列。
test("分段占用条:段宽按占比、颜色各不相同;竖排图例数字右对齐成一列;横排图例四类在一行", async () => {
  const page = await openScene("primitives", { width: 900, height: 1400 })
  try {
    const box = await page.evaluate(() => {
      const rows = document.querySelector<HTMLElement>("[data-stacked='rows']")!
      const bar = rows.querySelector<HTMLElement>(".ui-meter-bar")!
      const barWidth = bar.getBoundingClientRect().width
      const segments = [...bar.querySelectorAll<HTMLElement>("i")]
      const values = [...rows.querySelectorAll<HTMLElement>(".ui-legend b")].map((node) => Math.round(node.getBoundingClientRect().right))
      const columns = document.querySelector<HTMLElement>("[data-stacked='columns']")!
      const labels = [...columns.querySelectorAll<HTMLElement>(".ui-legend > span")].map((node) => node.getBoundingClientRect())
      // 样张 #settings-memory-storage:横排图例每列「色块 名字 数」在同一行(数不另起一行)。
      const inline = [...columns.querySelectorAll<HTMLElement>(".ui-legend > span")].every((span) => {
        const value = span.querySelector<HTMLElement>("b")
        return !!value && Math.abs(value.getBoundingClientRect().top - span.getBoundingClientRect().top) < 4
      })
      return {
        ratios: segments.map((segment) => Math.round((segment.getBoundingClientRect().width / barWidth) * 100)),
        colors: new Set(segments.map((segment) => getComputedStyle(segment).backgroundColor)).size,
        valuesRightAligned: new Set(values).size === 1 && values[0] === Math.round(rows.getBoundingClientRect().right),
        oneRow: labels.every((label) => Math.abs(label.top - labels[0]!.top) < 1),
        ascending: labels.every((label, index) => index === 0 || label.left > labels[index - 1]!.right),
        inline,
      }
    })
    // 段与段之间有 2px 缝,所以按整数百分比看:9% / 2% / 33%。
    expect(box).toEqual({ ratios: [9, 2, 33], colors: 3, valuesRightAligned: true, oneRow: true, ascending: true, inline: true })
  } finally {
    await page.close()
  }
})
