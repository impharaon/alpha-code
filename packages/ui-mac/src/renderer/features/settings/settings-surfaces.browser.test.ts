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
