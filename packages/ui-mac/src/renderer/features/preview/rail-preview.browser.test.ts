import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser, type Page } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"
import { ICON_PATHS } from "../../design-system/icon-paths"

// 右栏唯一预览铺满右栏(#1994 design §4.7,冻结稿 #shell-scroll-and-clean-preview,AC-07)。挂 test-visual/rail-preview.tsx:
// 生产右栏(aside + 拖拽热区 + 页签 + 预览正文 + 查看器 + 原生载体)与它们自己导入的 CSS,只桩 IPC。
// 原生视图画在 main 的 WebContentsView 上,DOM 里量不到它 —— 判据是朝 main 去的放置(nativeView.place 的 cssBounds):
// 它必须正好是页签下方的正文区(左缘让出拖拽热区),并跟着窗口高度与右栏宽度走。happy-dom 没有布局,只能在真浏览器里量。
const HARNESS = [
  resolve(import.meta.dir, "../../../../test-visual/pages.vite.config.ts"),
  resolve(import.meta.dir, "../../../../test-visual/rail-preview.html"),
  resolve(import.meta.dir, "../../../../test-visual/rail-preview.tsx"),
  resolve(import.meta.dir, "../../codepuppy-ui/session-rail/files/file-viewer-view.tsx"),
  resolve(import.meta.dir, "../../codepuppy-ui/session-rail/files/file-viewer-view.css"),
  resolve(import.meta.dir, "./preview.css"),
  resolve(import.meta.dir, "../../codepuppy-ui/session-workspace/session-workspace.css"),
]
const GRIP = 6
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

async function openPage(viewport = { width: 1280, height: 800 }) {
  const page = await browser.newPage({ viewport, locale: "zh-CN" })
  await page.goto(`${base}rail-preview.html`, { waitUntil: "networkidle" })
  await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
  return page
}

/** 预览页签的正文区与拖拽热区(当前选中的 tabpanel)。 */
function railBody(page: Page) {
  return page.evaluate(() => {
    const panel = document.querySelector<HTMLElement>(".pv-rail-root [role='tabpanel']")!.getBoundingClientRect()
    const grip = document.querySelector<HTMLElement>(".a-swk-rail-grip")!.getBoundingClientRect()
    return { x: panel.left, y: panel.top, width: panel.width, height: panel.height, gripRight: grip.right }
  })
}

/** 等到最后一次放置认领了右栏预览,且边界不再变(ResizeObserver 合帧后的终值)。 */
async function settledPlacement(page: Page) {
  let last = ""
  for (let i = 0; i < 40; i++) {
    const current = await page.evaluate(() => {
      const placement = (window as unknown as { __placements: Array<{ host: string | null; targetId: string | null; cssBounds: unknown }> }).__placements.at(-1)
      return placement?.host === "railPreview" && placement.targetId ? JSON.stringify(placement.cssBounds) : ""
    })
    if (current && current === last) return JSON.parse(current) as { x: number; y: number; width: number; height: number }
    last = current
    await page.waitForTimeout(50)
  }
  throw new Error("右栏预览没有认领原生视图位置")
}

const NATIVE = ["report.pdf", "page.html", "report.docx", "deck.pptx", "sheet.xlsx"] as const

for (const file of NATIVE) {
  test(`${file}:原生预览正好铺满页签下方的正文区,左缘让出拖拽分隔线,并跟着窗口高度与右栏宽度走`, async () => {
    const page = await openPage()
    try {
      await page.evaluate((name) => (window as unknown as { __openPreview: (relPath: string) => void }).__openPreview(name), file)
      const first = await settledPlacement(page)
      const body = await railBody(page)
      expect(body.height, "右栏正文区应接近整个窗口高度").toBeGreaterThan(700)
      expect(first).toEqual({ x: body.x + GRIP, y: body.y, width: body.width - GRIP, height: body.height })
      expect(first.x, "原生视图不得盖住拖拽分隔线").toBeGreaterThanOrEqual(body.gripRight)

      // 窗口变矮:放置跟着正文区的高度。
      await page.setViewportSize({ width: 1280, height: 640 })
      const shorter = await settledPlacement(page)
      const shorterBody = await railBody(page)
      expect(shorter).toEqual({ x: shorterBody.x + GRIP, y: shorterBody.y, width: shorterBody.width - GRIP, height: shorterBody.height })

      // 键盘把右栏拖宽一格(16px):放置跟着变宽、左缘跟着左移。
      await page.locator(".a-swk-rail-grip").focus()
      await page.keyboard.press("ArrowLeft")
      const wider = await settledPlacement(page)
      expect(wider.width).toBe(shorter.width + 16)
      expect(wider.x).toBe(shorter.x - 16)

      // 网页预览上方不再有「隔离预览 · 无网络访问」条(隔离仍由 main 执行)。
      expect(await page.locator(".pv-rail-root").textContent()).not.toContain("隔离预览")
    } finally {
      await page.close()
    }
  })
}

test("图片:显示区铺满正文区,整张图在里面居中可见", async () => {
  const page = await openPage()
  try {
    await page.evaluate(() => (window as unknown as { __openPreview: (relPath: string) => void }).__openPreview("chart.png"))
    await page.locator(".a-fv-image img").waitFor()
    await page.waitForFunction(() => document.querySelector<HTMLImageElement>(".a-fv-image img")!.complete)
    const box = await page.evaluate(() => {
      const figure = document.querySelector<HTMLElement>(".a-fv-image")!.getBoundingClientRect()
      const image = document.querySelector<HTMLElement>(".a-fv-image img")!.getBoundingClientRect()
      return { figure: { x: figure.left, y: figure.top, width: figure.width, height: figure.height }, image: { x: image.left, y: image.top, right: image.right, bottom: image.bottom, width: image.width } }
    })
    const body = await railBody(page)
    expect(box.figure).toEqual({ x: body.x, y: body.y, width: body.width, height: body.height })
    expect(box.image.width).toBeGreaterThan(0)
    expect(box.image.x).toBeGreaterThanOrEqual(body.x)
    expect(box.image.right).toBeLessThanOrEqual(body.x + body.width)
    expect(box.image.bottom).toBeLessThanOrEqual(body.y + body.height)
    expect(Math.abs(box.image.x - body.x - (body.x + body.width - box.image.right)), "图片应水平居中").toBeLessThanOrEqual(1)
  } finally {
    await page.close()
  }
})

test("预览页签用文件类型标记,不用眼睛:Office / PDF 是品牌标,图片是图片图标", async () => {
  const page = await openPage()
  const tabMark = () =>
    page.evaluate(() => {
      const svg = document.querySelector("[role='tab'][aria-selected='true'] svg")!
      return { brand: svg.classList.contains("brand"), paths: svg.innerHTML }
    })
  try {
    for (const file of ["report.docx", "report.pdf", "deck.pptx", "sheet.xlsx"]) {
      await page.evaluate((name) => (window as unknown as { __openPreview: (relPath: string) => void }).__openPreview(name), file)
      await page.locator("[role='tab'][aria-selected='true']", { hasText: file }).waitFor()
      expect({ file, brand: (await tabMark()).brand }).toEqual({ file, brand: true })
    }
    await page.evaluate(() => (window as unknown as { __openPreview: (relPath: string) => void }).__openPreview("chart.png"))
    await page.locator("[role='tab'][aria-selected='true']", { hasText: "chart.png" }).waitFor()
    const mark = await tabMark()
    // 图标路径经浏览器序列化后再比(自闭合标签会被展开)。
    const serialized = (html: string) =>
      page.evaluate((markup) => {
        const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg")
        svg.innerHTML = markup
        return svg.innerHTML
      }, html)
    expect(mark.brand).toBe(false)
    expect(mark.paths).toBe(await serialized(ICON_PATHS.image))
    expect(mark.paths).not.toBe(await serialized(ICON_PATHS.eye))
  } finally {
    await page.close()
  }
})
