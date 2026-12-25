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
  // 0.3.7:代码视图、Markdown 阅读排版与启动这一屏。
  resolve(import.meta.dir, "./markdown-prose.tsx"),
  resolve(import.meta.dir, "../../design-system/components.css"),
  resolve(import.meta.dir, "../../design-system/rich/code.tsx"),
  resolve(import.meta.dir, "../../design-system/rich/prose.tsx"),
  resolve(import.meta.dir, "../../design-system/spatial/startup.tsx"),
  resolve(import.meta.dir, "../../design-system/rich/code-tokens.ts"),
  resolve(import.meta.dir, "../../design-system/primitives/tabs.tsx"),
  resolve(import.meta.dir, "./session-right-rail.tsx"),
  resolve(import.meta.dir, "../../codepuppy-ui/session-workspace/session-workspace.css"),
  // `?scene=terminal`:终端页签的外框、输出宿主与真终端视图。
  resolve(import.meta.dir, "../../codepuppy-ui/session-rail/terminal/terminal-rail.css"),
  resolve(import.meta.dir, "../../codepuppy-ui/session-rail/terminal/terminal-rail-panel.tsx"),
  resolve(import.meta.dir, "../../stores/terminal-channel.tsx"),
  resolve(import.meta.dir, "../../services/terminal-renderer.ts"),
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

async function openPage(viewport = { width: 1280, height: 800 }, query = "") {
  const page = await browser.newPage({ viewport, locale: "zh-CN" })
  await page.goto(`${base}rail-preview.html${query}`, { waitUntil: "networkidle" })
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

/**
 * 等到最后一次放置认领了右栏预览,且边界不再变(ResizeObserver 合帧后的终值)。
 * 给了 `before`(上一步的终值)就先等边界离开它:动作刚发出、新放置还没到时,旧值连读两次也是「不再变」,
 * 机器忙时会把动作前的边界当成结果(nightly 2026-12-13 实测:拖宽后读回的仍是拖宽前的宽度)。
 */
async function settledPlacement(page: Page, before?: { x: number; y: number; width: number; height: number }) {
  const previous = before ? JSON.stringify(before) : undefined
  let last = ""
  for (let i = 0; i < 400; i++) {
    const current = await page.evaluate(() => {
      const placement = (window as unknown as { __placements: Array<{ host: string | null; targetId: string | null; cssBounds: unknown }> }).__placements.at(-1)
      return placement?.host === "railPreview" && placement.targetId ? JSON.stringify(placement.cssBounds) : ""
    })
    if (current && current === last && current !== previous) return JSON.parse(current) as { x: number; y: number; width: number; height: number }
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
      const shorter = await settledPlacement(page, first)
      const shorterBody = await railBody(page)
      expect(shorter).toEqual({ x: shorterBody.x + GRIP, y: shorterBody.y, width: shorterBody.width - GRIP, height: shorterBody.height })

      // 键盘把右栏拖宽一格(16px):放置跟着变宽、左缘跟着左移。
      await page.locator(".a-swk-rail-grip").focus()
      await page.keyboard.press("ArrowLeft")
      const wider = await settledPlacement(page, shorter)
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
    // The real PNG fixture supplies browser-decoded pixels; native files keep their host save path.
    await page.evaluate(() => {
      const received: Array<{ action: string; png: number[]; source: string }> = []
      const native: string[][] = []
      Object.assign(window, { __imageActions: received, __nativeImageSaves: native })
      window.api.workspaceFile.saveCopy = async (directory, path) => { native.push([directory, path]); return { ok: true } }
      window.api.imageAction = async (action, png) => {
        if (!(png instanceof Uint8Array)) throw new Error("image IPC requires PNG bytes")
        received.push({ action, png: [...png], source: document.querySelector<HTMLImageElement>(".a-fv-image img, .pv-image")!.src })
        return true
      }
    })
    const action = async (label: string) => {
      await page.getByRole("button", { name: "文件操作", exact: true }).click()
      await page.getByRole("menuitem", { name: label, exact: true }).click()
    }
    await action("复制图片")
    await page.waitForFunction(() => (window as unknown as { __imageActions: unknown[] }).__imageActions.length === 1)
    await action("保存到…")
    expect(await page.evaluate(() => (window as unknown as { __nativeImageSaves: string[][] }).__nativeImageSaves)).toEqual([["/Users/me/orbit-web", "chart.png"]])
    expect(await page.evaluate(() => (window as unknown as { __imageActions: unknown[] }).__imageActions.length)).toBe(1)
    await page.evaluate(async () => {
      const received = (window as unknown as { __imageActions: Array<{ png: number[] }>; __openInlinePreview: (url: `data:${string}`) => void })
      const url = await new Promise<`data:${string}`>((resolve) => {
        const reader = new FileReader()
        reader.onload = () => resolve(reader.result as `data:${string}`)
        reader.readAsDataURL(new Blob([new Uint8Array(received.__imageActions[0]!.png)], { type: "image/png" }))
      })
      received.__openInlinePreview(url)
    })
    await page.locator(".pv-image").waitFor()
    await action("保存到…")
    await page.waitForFunction(() => (window as unknown as { __imageActions: unknown[] }).__imageActions.length === 2)
    await page.evaluate(async () => {
      const img = document.querySelector<HTMLImageElement>(".pv-image")!
      img.src = URL.createObjectURL(await (await fetch(img.src)).blob())
    })
    await action("保存到…")
    await page.waitForFunction(() => (window as unknown as { __imageActions: unknown[] }).__imageActions.length === 3)
    const actions = await page.evaluate(() => (window as unknown as { __imageActions: Array<{ action: string; png: number[]; source: string }> }).__imageActions)
    expect(actions.map(item => item.action)).toEqual(["copy", "save", "save"])
    expect(actions.map(item => item.source.split(":")[0])).toEqual(["blob", "data", "blob"])
    for (const item of actions) {
      expect(item.png.length).toBeGreaterThan(8)
      expect(item.png.slice(0, 8)).toEqual([137, 80, 78, 71, 13, 10, 26, 10])
    }
    // A null canvas result still reaches the existing failure notice without invoking IPC.
    await page.evaluate(() => { HTMLCanvasElement.prototype.toBlob = (callback) => callback(null) })
    await action("保存到…")
    await page.getByText("图片操作未完成，请重试", { exact: true }).waitFor()
    expect(await page.evaluate(() => (window as unknown as { __imageActions: unknown[] }).__imageActions.length)).toBe(3)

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

// owner 0.3.5 实机:「终端打开，中间怎么又一个白条，看不懂怎么回事」—— 黑色输出区半高处横着一条白 / 灰线,上面是提示符,下面全黑。
// 终端是一整块:点进去之后,画面铺满输出区(到脚条为止),输出区里除了文字没有别的亮线。用真 Ghostty 画布量,happy-dom 没有布局与画面。
test("终端:点进去后画布铺满输出区,提示符下面是一整块深底,没有横线", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}rail-preview.html?scene=terminal`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.getByRole("tab", { name: /终端/ }).click()
    const canvas = page.locator("[data-codepuppy-terminal-output] canvas")
    await canvas.waitFor()
    await canvas.click({ position: { x: 40, y: 10 } })
    // 尺寸变化 100ms 合并、画布下一帧重画:等它停下来。
    const gap = () =>
      page.evaluate(() => {
        const output = document.querySelector("[data-codepuppy-terminal-output]")!
        return output.getBoundingClientRect().bottom - output.querySelector("canvas")!.getBoundingClientRect().bottom
      })
    await reached(page, gap, (short) => short < 20)
    await page.waitForTimeout(600)
    const box = await page.evaluate(() => {
      const rect = (el: Element) => {
        const r = el.getBoundingClientRect()
        return { top: r.top, bottom: r.bottom, left: r.left, right: r.right }
      }
      const output = document.querySelector("[data-codepuppy-terminal-output]")!
      return { output: rect(output), canvas: rect(output.querySelector("canvas")!), focused: output.contains(document.activeElement) }
    })
    expect(box.focused, "没点进终端 —— 本次测量作废").toBe(true)
    expect(box.output.bottom - box.output.top, "输出区太矮 —— 本次测量作废").toBeGreaterThan(500)
    // 画布按整行取高,最多比输出区短一行(不到 20px)。
    expect(box.output.bottom - box.canvas.bottom, `终端只画到 ${Math.round(box.canvas.bottom)},输出区到 ${Math.round(box.output.bottom)}`).toBeLessThan(20)
    // 提示符两行以下到输出区底边:逐行取最亮的像素,不该有比深底亮得多的一行。
    const clip = { x: box.output.left + 1, y: box.canvas.top + 60, width: box.output.right - box.output.left - 2, height: box.output.bottom - box.canvas.top - 61 }
    const shot = (await page.screenshot({ clip })).toString("base64")
    const rows = await page.evaluate(async (src) => {
      const image = new Image()
      image.src = `data:image/png;base64,${src}`
      await image.decode()
      const canvas = document.createElement("canvas")
      canvas.width = image.width
      canvas.height = image.height
      const context = canvas.getContext("2d")!
      context.drawImage(image, 0, 0)
      const { data } = context.getImageData(0, 0, image.width, image.height)
      const bright: Array<{ y: number; max: number }> = []
      for (let y = 0; y < image.height; y++) {
        let max = 0
        for (let x = 0; x < image.width; x++) {
          const i = (y * image.width + x) * 4
          max = Math.max(max, 0.2126 * data[i]! + 0.7152 * data[i + 1]! + 0.0722 * data[i + 2]!)
        }
        if (max > 60) bright.push({ y, max: Math.round(max) })
      }
      return { height: image.height, bright }
    }, shot)
    expect(rows.height, "量的这一块太小 —— 本次测量作废").toBeGreaterThan(300)
    expect(rows.bright, "输出区里有亮线").toEqual([])
  } finally {
    await page.close()
  }
})

// 终端在接收键盘时要看得出来(光标在没焦点时也照样闪,不能当焦点标志):终端外框换成焦点色,四边都在框里;
// 焦点离开就恢复。不再画被裁掉三边、只剩一条横线的那圈。
test("终端:有键盘焦点时外框换成焦点色,焦点离开就恢复;输出区里没有横线", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await page.goto(`${base}rail-preview.html?scene=terminal`, { waitUntil: "networkidle" })
    await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
    await page.getByRole("tab", { name: /终端/ }).click()
    const canvas = page.locator("[data-codepuppy-terminal-output] canvas")
    await canvas.waitFor()
    const frame = () =>
      page.evaluate(() => {
        const stage = document.querySelector<HTMLElement>(".a-term-stage")!
        const probe = document.createElement("span")
        probe.style.color = "var(--a-ring)"
        stage.append(probe)
        const ring = getComputedStyle(probe).color
        probe.remove()
        const style = getComputedStyle(stage)
        const output = document.querySelector("[data-codepuppy-terminal-output]")!
        const focused = output.contains(document.activeElement)
        return { ring, sides: [style.borderTopColor, style.borderRightColor, style.borderBottomColor, style.borderLeftColor], focused }
      })
    // 打开终端页签时焦点就交给终端;先把焦点拿走,量没焦点的样子。
    // 点进终端后,终端会稍晚再要一次焦点;机器忙时那一次落在拿走之后,量到的就还是有焦点。所以拿走后等它不再回来。
    const blur = () =>
      page.evaluate(async () => {
        const output = document.querySelector("[data-codepuppy-terminal-output]")!
        for (let quiet = 0; quiet < 4; ) {
          const held = output.contains(document.activeElement)
          if (held) (document.activeElement as HTMLElement).blur()
          quiet = held ? 0 : quiet + 1
          await new Promise((resolve) => setTimeout(resolve, 25))
        }
      })
    await blur()
    const before = await frame()
    expect(before.focused).toBe(false)
    expect(new Set(before.sides).size, "外框四边同色").toBe(1)
    expect(before.sides[0], "没焦点时不是焦点色").not.toBe(before.ring)

    await canvas.click({ position: { x: 40, y: 10 } })
    const focused = await frame()
    expect(focused.focused, "没点进终端 —— 本次测量作废").toBe(true)
    expect(focused.sides, "有焦点时外框四边都是焦点色").toEqual([focused.ring, focused.ring, focused.ring, focused.ring])
    const shadow = await page.evaluate(() => getComputedStyle(document.activeElement!).boxShadow)
    expect(shadow, "终端本身不套那圈会被裁成横线的阴影").toBe("none")

    await blur()
    const after = await frame()
    expect(after.focused).toBe(false)
    expect(after.sides).toEqual(before.sides)
  } finally {
    await page.close()
  }
})

type TerminalHarness = { __ptySizes: Array<{ cols: number; rows: number }>; __ptyInput: string[] }

/**
 * 等到 `done` 认可读到的值,最多 30 秒:机器忙时拖拽、重算列数、重画各要多久说不准,后面固定的停顿只留给收尾。
 * 到时仍不认可就往下走,由断言报。
 */
async function reached<T>(page: Page, read: () => Promise<T>, done: (value: T) => boolean) {
  for (const end = Date.now() + 30_000; !done(await read()) && Date.now() < end; ) await page.waitForTimeout(50)
}

/** 打开终端页签,等真画布出来、首个尺寸交给 PTY 并合并稳定。 */
async function openTerminal(page: Page) {
  await page.goto(`${base}rail-preview.html?scene=terminal`, { waitUntil: "networkidle" })
  await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
  await page.getByRole("tab", { name: /终端/ }).click()
  await page.locator("[data-codepuppy-terminal-output] canvas").waitFor()
  await reached(page, () => lastPtySize(page), (size) => (size?.cols ?? 0) > 10)
  await page.waitForTimeout(600)
}

const lastPtySize = (page: Page) => page.evaluate(() => (window as unknown as TerminalHarness).__ptySizes.at(-1))
const railWidth = (page: Page) => page.evaluate(() => document.querySelector<HTMLElement>(".a-swk-rail-host")!.getBoundingClientRect().width)
/** 一列多宽:画布宽 ÷ 列数(14px 等宽字约 8.4px)。 */
const cellWidth = (page: Page, cols: number) => page.evaluate((cols) => document.querySelector("[data-codepuppy-terminal-output] canvas")!.getBoundingClientRect().width / cols, cols)

/** 画布上提示符那一行(第一行)里最亮像素的亮度:画出来是浅色字;黑屏时整行都是深底(约 10)。 */
async function promptBrightness(page: Page) {
  const rect = await page.evaluate(() => {
    const canvas = document.querySelector("[data-codepuppy-terminal-output] canvas")
    const r = canvas?.getBoundingClientRect()
    return r && r.width > 0 && r.height > 0 ? { x: r.left, y: r.top, width: Math.min(r.width, 360), height: 18 } : undefined
  })
  if (!rect) return 0
  const shot = (await page.screenshot({ clip: rect })).toString("base64")
  return page.evaluate(async (src) => {
    const image = new Image()
    image.src = `data:image/png;base64,${src}`
    await image.decode()
    const canvas = document.createElement("canvas")
    canvas.width = image.width
    canvas.height = image.height
    const context = canvas.getContext("2d")!
    context.drawImage(image, 0, 0)
    const { data } = context.getImageData(0, 0, image.width, image.height)
    let max = 0
    for (let i = 0; i < data.length; i += 4) max = Math.max(max, 0.2126 * data[i]! + 0.7152 * data[i + 1]! + 0.0722 * data[i + 2]!)
    return Math.round(max)
  }, shot)
}

// INT-desktop I-16:终端面板改宽后,终端里的列数(stty size)停在原来的值,内容不重排。
// 右栏拖窄 / 拖宽(键盘一步 16px)后,终端按新宽度重算列数并把新尺寸交给 PTY;行数不变。
// (场景里右栏上限是 900 − 480 = 420px,默认宽已贴近上限,所以先拖窄再拖回。)
test("I-16 终端:右栏改窄、改宽后列数跟着变,新尺寸交给 PTY", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openTerminal(page)
    const before = await lastPtySize(page)
    expect(before && before.cols > 10, "首个尺寸没交给 PTY —— 本次测量作废").toBe(true)
    const cell = await cellWidth(page, before!.cols)
    const wide = await railWidth(page)
    await page.locator(".a-swk-rail-grip").focus()
    for (let i = 0; i < 4; i++) await page.keyboard.press("ArrowRight")
    const narrowed = async () => ({ px: wide - (await railWidth(page)), cols: before!.cols - (await lastPtySize(page))!.cols })
    await reached(page, narrowed, ({ px, cols }) => px >= 48 && cols >= Math.floor(px / cell) - 1)
    await page.waitForTimeout(600)
    const shrunk = wide - (await railWidth(page))
    expect(shrunk, "右栏没变窄 —— 本次测量作废").toBeGreaterThanOrEqual(48)
    const narrower = await lastPtySize(page)
    expect(before!.cols - narrower!.cols, `右栏窄了 ${shrunk}px(约 ${Math.floor(shrunk / cell)} 列),列数 ${before!.cols} → ${narrower!.cols}`).toBeGreaterThanOrEqual(Math.floor(shrunk / cell) - 1)
    expect(narrower!.rows).toBe(before!.rows)
    for (let i = 0; i < 4; i++) await page.keyboard.press("ArrowLeft")
    await reached(page, () => lastPtySize(page), (size) => size!.cols === before!.cols)
    await page.waitForTimeout(600)
    expect(await lastPtySize(page), "拖回原宽后列数没回到原来的值").toEqual(before)
  } finally {
    await page.close()
  }
})

// INT-desktop I-17:从「审查」切回「终端」时黑屏,而且敲键没反应(要切换对话再回来才恢复)。
// 右栏切到别的页签时终端正文被卸下(视图元素搬走),切回来:画面还在(提示符可见)、键盘直接打进终端;
// 不在终端页签时改了右栏宽度,切回来按新宽度重算列数(隐藏期间量不出尺寸,不交 0 × 0)。
test("I-17 终端:切到别的页签再切回来,画面还在、键盘直接能输入;隐藏期间改的宽度切回来生效", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  try {
    await openTerminal(page)
    expect(await promptBrightness(page), "第一次打开终端就没画出提示符 —— 本次测量作废").toBeGreaterThan(100)
    const before = await lastPtySize(page)
    const cell = await cellWidth(page, before!.cols)
    const wide = await railWidth(page)

    await page.getByRole("tab", { name: /文件/ }).click()
    await page.locator("[data-codepuppy-terminal-output] canvas").waitFor({ state: "detached" })
    await page.locator(".a-swk-rail-grip").focus()
    for (let i = 0; i < 4; i++) await page.keyboard.press("ArrowRight")
    await reached(page, () => railWidth(page), (width) => wide - width >= 48)
    await page.waitForTimeout(300)
    const shrunk = wide - (await railWidth(page))
    expect(shrunk, "右栏没变窄 —— 本次测量作废").toBeGreaterThanOrEqual(48)

    await page.getByRole("tab", { name: /终端/ }).click()
    await page.locator("[data-codepuppy-terminal-output] canvas").waitFor()
    await reached(page, () => promptBrightness(page), (light) => light > 100)
    await reached(page, () => lastPtySize(page), (size) => before!.cols - size!.cols >= Math.floor(shrunk / cell) - 1)
    await page.waitForTimeout(600)
    expect(await promptBrightness(page), "切回终端后黑屏(提示符不见了)").toBeGreaterThan(100)
    const sizes = await page.evaluate(() => (window as unknown as TerminalHarness).__ptySizes)
    expect(sizes.every((size) => size.cols > 2 && size.rows > 1), `交给 PTY 的尺寸里有隐藏时量出的空尺寸:${JSON.stringify(sizes)}`).toBe(true)
    expect(before!.cols - sizes.at(-1)!.cols, `隐藏期间右栏窄了 ${shrunk}px,切回来列数 ${before!.cols} → ${sizes.at(-1)!.cols}`).toBeGreaterThanOrEqual(Math.floor(shrunk / cell) - 1)

    await page.keyboard.type("ls")
    expect(await page.evaluate(() => (window as unknown as TerminalHarness).__ptyInput.join("")), "切回终端后键入没进终端").toBe("ls")
  } finally {
    await page.close()
  }
})

// ───────────────────────── 0.3.7 #file-preview-code:代码文件 ─────────────────────────

async function openText(page: Page, relPath: string, ready: string) {
  await page.evaluate((name) => (window as unknown as { __openPreview: (relPath: string) => void }).__openPreview(name), relPath)
  await page.locator(ready).first().waitFor()
}

test("代码:行号等宽、不可选、横滚时停在左侧;语法着色;右上角浮着复制;正文上方没有工具行", async () => {
  const page = await openPage()
  try {
    await openText(page, "src/entitlement.ts", ".ui-code.view .src .l")
    const body = await railBody(page)
    const box = await page.evaluate(() => {
      const scroller = document.querySelector<HTMLElement>(".code-scroll")!
      const gutter = document.querySelector<HTMLElement>(".ui-code.view .gutter")!
      const style = getComputedStyle(gutter)
      const copy = document.querySelector<HTMLElement>(".pv-float button")!
      return {
        scroller: scroller.getBoundingClientRect().toJSON(),
        wide: scroller.scrollWidth > scroller.clientWidth,
        userSelect: style.userSelect,
        numeric: style.fontVariantNumeric,
        mono: getComputedStyle(document.querySelector(".ui-code.view .src")!).fontFamily,
        lines: document.querySelectorAll(".ui-code.view .gutter span").length,
        keyword: getComputedStyle(document.querySelector(".ui-code.view .src .k")!).color !== getComputedStyle(document.querySelector(".ui-code.view .src .l")!).color,
        copy: { label: copy.getAttribute("aria-label"), rect: copy.getBoundingClientRect().toJSON() },
      }
    })
    expect(box.scroller.top, "代码区上方不得多一行工具条").toBe(body.y)
    expect(box.scroller.height).toBeCloseTo(body.height, 0)
    expect(box.lines).toBe(52)
    expect(box.wide, "超宽的那一行撑出横向滚动").toBe(true)
    expect(box.userSelect).toBe("none")
    expect(box.numeric).toContain("tabular-nums")
    expect(box.mono).toMatch(/Mono|monospace|Menlo/)
    expect(box.keyword, "关键字有语法色").toBe(true)
    expect(box.copy.label).toBe("复制")
    expect(box.copy.rect.top - box.scroller.top).toBeLessThan(16)
    expect(box.scroller.right - box.copy.rect.right).toBeLessThan(32)

    // 横滚:行号列贴着左缘不动,代码向左走。
    // 横滚不重算行窗口:行节点一个都不增删。
    const before = await page.evaluate(() => {
      const mutations: number[] = []
      new MutationObserver((records) => mutations.push(records.length)).observe(document.querySelector(".ui-code.view")!, { childList: true, subtree: true })
      Object.assign(window, { __lineMutations: mutations })
      return document.querySelector(".ui-code.view .src .l")!.getBoundingClientRect().left
    })
    await page.evaluate(() => (document.querySelector<HTMLElement>(".code-scroll")!.scrollLeft = 300))
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))))
    const after = await page.evaluate(() => ({
      gutter: document.querySelector(".ui-code.view .gutter")!.getBoundingClientRect().left,
      scroller: document.querySelector(".code-scroll")!.getBoundingClientRect().left,
      code: document.querySelector(".ui-code.view .src .l")!.getBoundingClientRect().left,
      mutations: (window as unknown as { __lineMutations: number[] }).__lineMutations.length,
    }))
    expect(after.gutter).toBe(after.scroller)
    expect(after.code).toBeLessThan(before - 200)
    expect(after.mutations, "横滚时行节点不变").toBe(0)

    // 复制整份原文,按钮说「已复制」。
    await page.evaluate(() => {
      const copied: string[] = []
      Object.assign(window, { __copied: copied })
      Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text: string) => void copied.push(text) } })
    })
    await page.locator(".pv-float button").click()
    await page.locator(".pv-float button[aria-label='已复制']").waitFor()
    const copied = await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied)
    expect(copied).toHaveLength(1)
    expect(copied[0]!.split("\n")).toHaveLength(52)
    expect(copied[0]).toContain("ENTITLEMENT_MATRIX")
  } finally {
    await page.close()
  }
})

test("代码:6000 行的文件只挂视口附近的行,滚到底能看到最后一行", async () => {
  const page = await openPage()
  try {
    await openText(page, "src/big.ts", ".ui-code.view .src .l")
    const first = await page.evaluate(() => ({
      mounted: document.querySelectorAll(".ui-code.view .src .l").length,
      height: document.querySelector<HTMLElement>(".code-scroll")!.scrollHeight,
      gutter: document.querySelector<HTMLElement>(".ui-code.view .gutter")!.getBoundingClientRect().width,
      code: document.querySelector<HTMLElement>(".ui-code.view .src .l")!.getBoundingClientRect().left,
    }))
    expect(first.mounted, "不该一次挂上全部 6000 行").toBeLessThan(300)
    expect(first.height).toBeGreaterThanOrEqual(6000 * 20)
    await page.evaluate(() => {
      const scroller = document.querySelector<HTMLElement>(".code-scroll")!
      scroller.scrollTop = scroller.scrollHeight
    })
    await page.waitForFunction(() => [...document.querySelectorAll(".ui-code.view .gutter span")].some((span) => span.textContent === "6000"))
    const last = await page.evaluate(() => {
      const scroller = document.querySelector<HTMLElement>(".code-scroll")!.getBoundingClientRect()
      const line = [...document.querySelectorAll<HTMLElement>(".ui-code.view .src .l")].find((node) => node.textContent === "export const value6000 = 6000 // line 6000")!
      const gutter = [...document.querySelectorAll<HTMLElement>(".ui-code.view .gutter span")].find((span) => span.textContent === "6000")!
      const rect = line.getBoundingClientRect()
      return {
        visible: rect.top >= scroller.top && rect.bottom <= scroller.bottom,
        aligned: Math.abs(gutter.getBoundingClientRect().top - rect.top),
        mounted: document.querySelectorAll(".ui-code.view .src .l").length,
        gutter: document.querySelector<HTMLElement>(".ui-code.view .gutter")!.getBoundingClientRect().width,
        code: rect.left,
      }
    })
    expect(last.visible, "最后一行在视口里").toBe(true)
    expect(last.aligned, "行号与代码行对齐").toBeLessThan(1)
    expect(last.mounted).toBeLessThan(300)
    // 多一位数字约 7px;只容亚像素的取整差。
    expect(Math.abs(last.gutter - first.gutter), "滚过第 1000 行时行号列不变宽").toBeLessThan(0.5)
    expect(Math.abs(last.code - first.code), "代码不横移").toBeLessThan(0.5)

    // 换一份文件:回到左上角,不停在上一份的滚动位置。
    await openText(page, "src/entitlement.ts", ".ui-code.view .src .l")
    await page.waitForFunction(() => document.querySelectorAll(".ui-code.view .gutter span").length === 52)
    expect(await page.evaluate(() => document.querySelector<HTMLElement>(".code-scroll")!.scrollTop)).toBe(0)
  } finally {
    await page.close()
  }
})

// ───────────────────────── 0.3.7 #file-preview-md:Markdown ─────────────────────────

test("Markdown:默认阅读排版(标题、表格、提示块、带复制的代码块、相对图片);远程图不发请求;链接交系统打开", async () => {
  const page = await openPage()
  const remote: string[] = []
  page.on("request", (request) => {
    if (new URL(request.url()).hostname.endsWith(".example")) remote.push(request.url())
  })
  try {
    await openText(page, "docs/季度复盘.md", ".ui-prose h1")
    await page.waitForFunction(() => document.querySelector<HTMLImageElement>("img[data-workspace-image]")?.complete === true)
    const body = await railBody(page)
    const doc = await page.evaluate(() => {
      const prose = document.querySelector<HTMLElement>(".ui-prose")!
      const image = document.querySelector<HTMLImageElement>("img[data-workspace-image]")!
      const viewer = document.querySelector<HTMLElement>(".a-fv-body")!
      return {
        viewerTop: viewer.getBoundingClientRect().top,
        h1: prose.querySelector("h1")!.textContent,
        h2: [...prose.querySelectorAll("h2")].map((node) => node.textContent),
        headers: [...prose.querySelectorAll("table th")].map((node) => node.textContent),
        numeric: getComputedStyle(prose.querySelector("table")!).fontVariantNumeric,
        align: [...prose.querySelectorAll("thead th, tbody tr:first-child td")].map((cell) => getComputedStyle(cell).textAlign),
        callout: prose.querySelector(".ui-callout")?.textContent ?? null,
        code: { lang: prose.querySelector(".ui-code .ui-code-h")!.textContent, copy: prose.querySelector(".ui-code .ui-code-h button")?.getAttribute("aria-label") },
        image: { path: image.dataset.workspaceImage, scheme: image.src.split(":")[0], width: image.naturalWidth, caption: prose.querySelector("figure figcaption")!.textContent },
        remoteImages: [...prose.querySelectorAll("img")].filter((img) => !img.src.startsWith("blob:")).length,
        blocked: [...prose.querySelectorAll(".img-off")].map((node) => ({ text: node.textContent, inFigure: !!node.closest("figure") })),
        figures: prose.querySelectorAll("figure").length,
      }
    })
    expect(doc.viewerTop, "正文上方不得多一行工具条").toBe(body.y)
    expect(doc.h1).toBe("季度复盘：价格带与渠道")
    expect(doc.h2).toEqual(["各价格带销量", "怎么复现"])
    expect(doc.headers).toEqual(["价格带", "销量（万件）", "占比"])
    expect(doc.numeric).toContain("tabular-nums")
    expect(doc.align, "数字列按 GFM 的 ---: 右对齐").toEqual(["left", "right", "right", "left", "right", "right"])
    expect(doc.callout).toContain("西南门店数据截至 9 月 28 日")
    expect(doc.callout).not.toContain("[!NOTE]")
    expect(doc.code).toEqual({ lang: "sql", copy: "复制代码" })
    expect(doc.image).toEqual({ path: "docs/assets/price-bands.png", scheme: "blob", width: expect.any(Number), caption: "价格带分布docs/assets/price-bands.png" })
    expect(doc.image.width).toBeGreaterThan(0)
    expect(doc.remoteImages, "没有指向网络的 <img>").toBe(0)
    expect(doc.blocked, "没加载的图只留一枚说明,不画空图框、不重复图注").toEqual([{ text: "图片已阻止：追踪像素", inFigure: false }])
    expect(doc.figures).toBe(1)
    expect(remote, "远程图片不发任何请求").toEqual([])

    // 链接不让窗口导航,交给系统打开。
    const url = page.url()
    await page.locator(".ui-prose a", { hasText: "数据看板" }).click()
    expect(page.url()).toBe(url)
    expect(await page.evaluate(() => (window as unknown as { __links: string[] }).__links)).toEqual(["https://example.com/board"])
  } finally {
    await page.close()
  }
})

test("Markdown:「预览 | 源码」在页签栏「⋯」旁边,切到源码是代码视图;换文件时图片的对象 URL 被释放", async () => {
  const page = await openPage()
  try {
    await page.evaluate(() => {
      const revoked: string[] = []
      const original = URL.revokeObjectURL.bind(URL)
      Object.assign(window, { __revoked: revoked })
      URL.revokeObjectURL = (url: string) => {
        revoked.push(url)
        original(url)
      }
    })
    await openText(page, "docs/季度复盘.md", "img[data-workspace-image]")
    const blob = await page.evaluate(() => document.querySelector<HTMLImageElement>("img[data-workspace-image]")!.src)
    const bar = await page.evaluate(() => {
      const group = document.querySelector<HTMLElement>(".pv-rail-root .ui-tabs-acts .ui-seg")!
      const tablist = document.querySelector<HTMLElement>(".pv-rail-root [role='tablist']")!.getBoundingClientRect()
      const more = document.querySelector<HTMLElement>(".pv-rail-root [aria-label='文件操作']")!.getBoundingClientRect()
      const rect = group.getBoundingClientRect()
      return {
        label: group.getAttribute("aria-label"),
        items: [...group.querySelectorAll(".ui-seg-item")].map((node) => [node.textContent, node.getAttribute("aria-pressed")]),
        sameRow: rect.top >= tablist.top - 1 && rect.bottom <= tablist.bottom + 1,
        leftOfMore: rect.right <= more.left,
      }
    })
    expect(bar.label).toBe("显示模式")
    expect(bar.items).toEqual([["预览", "true"], ["源码", "false"]])
    expect(bar.sameRow, "分段控件与页签同一行").toBe(true)
    expect(bar.leftOfMore).toBe(true)

    await page.locator(".ui-tabs-acts .ui-seg-item", { hasText: "源码" }).click()
    await page.locator(".ui-code.view .src .l").first().waitFor()
    const source = await page.evaluate(() => ({
      first: document.querySelector(".ui-code.view .src .l")!.textContent,
      heading: getComputedStyle(document.querySelector(".ui-code.view .src .l .k")!).color !== getComputedStyle(document.querySelector(".ui-code.view .src .l:nth-child(3)")!).color,
      prose: document.querySelector(".ui-prose"),
      checked: document.querySelector(".pv-rail-root .ui-seg-item[aria-pressed='true']")!.textContent,
    }))
    expect(source).toEqual({ first: "# 季度复盘：价格带与渠道", heading: true, prose: null, checked: "源码" })
    // 切走预览:那张图的对象 URL 在卸载时释放。
    expect(await page.evaluate(() => (window as unknown as { __revoked: string[] }).__revoked)).toContain(blob)

    await page.locator(".ui-tabs-acts .ui-seg-item", { hasText: "预览" }).click()
    await page.locator("img[data-workspace-image]").waitFor()
    const again = await page.evaluate(() => document.querySelector<HTMLImageElement>("img[data-workspace-image]")!.src)
    await openText(page, "src/entitlement.ts", ".ui-code.view .src .l")
    expect(await page.evaluate(() => (window as unknown as { __revoked: string[] }).__revoked)).toContain(again)
    // 代码文件没有两种模式:分段控件不出现。
    expect(await page.locator(".pv-rail-root .ui-tabs-acts .ui-seg").count()).toBe(0)
  } finally {
    await page.close()
  }
})

// 0.3.9 实机:右栏拖到 324px,打开对话里生成的 sample.md,页签栏在「终端」与「预览 | 源码」之间只剩一小段选中标记,文件名整个看不见。
// 会话右栏(四个页签,生产 SessionRightRail;场景与生产入口同一样式顺序)按右栏宽度量:页签依次排开、不越过「预览 | 源码」,
// × /「预览 | 源码」/「⋯」都在栏里且点得到;预览页签的类型图标是它自己的(不是 × 里那个);常驻页签的文字、次序、
// 改动数角标与运行点都在;560px 宽栏观感(页签间距、常驻页签图标、分段控件内边距)不变。
type RailState = { count?: number; running?: boolean }
async function railAt(width: number, relPath: string, ready: string, state: RailState = {}) {
  const page = await openPage(undefined, `?review=1${state.count ? `&count=${state.count}` : ""}${state.running ? "&running=1" : ""}`)
  await page.evaluate((w) => {
    // 场景外框放宽,右栏的上限(工作区 − 480px)不卡住 560px。
    document.querySelector<HTMLElement>(".a-swk-root")!.style.width = "1200px"
    document.querySelector<HTMLElement>(".a-swk-rail-host")!.style.width = `${w}px`
  }, width)
  await openText(page, relPath, ready)
  return page
}

const railTabBar = (page: Page) =>
  page.evaluate(() => {
    const rail = document.querySelector<HTMLElement>(".a-swk-rail-host")!.getBoundingClientRect()
    const tablist = document.querySelector<HTMLElement>(".pv-rail-root [role='tablist']")!
    const strip = tablist.getBoundingClientRect()
    const tabs = [...tablist.querySelectorAll<HTMLElement>(".ui-tab")]
    const preview = tablist.querySelector<HTMLElement>(".ui-tab[data-key='preview']")!
    const label = preview.querySelector<HTMLElement>(".ellipsis")!
    const seg = document.querySelector<HTMLElement>(".pv-rail-root .ui-tabs-acts .ui-seg")!.getBoundingClientRect()
    const more = document.querySelector<HTMLElement>(".pv-rail-root [aria-label='文件操作']")!.getBoundingClientRect()
    // 在页签栏的可见区里(页签栏 overflow: hidden,越出的部分看不见)。
    const shown = (node: Element | null) => {
      const box = node?.getBoundingClientRect()
      return !!box && box.width > 0 && box.left >= strip.left - 0.5 && box.right <= strip.right + 0.5
    }
    const residents = tabs.filter((tab) => tab !== preview)
    const badge = tablist.querySelector<HTMLElement>(".ui-tab[data-key='review'] > .ui-badge.count")
    return {
      railWidth: rail.width,
      tabs: tabs.map((tab) => tab.querySelector(".ellipsis")!.textContent),
      selected: preview.getAttribute("aria-selected"),
      labelWhole: label.scrollWidth <= label.clientWidth && shown(label),
      labelWidth: shown(label) ? label.clientWidth : 0,
      truncated: label.scrollWidth > label.clientWidth,
      markShown: shown(preview.querySelector(":scope > svg")),
      closeShown: shown(preview.querySelector(":scope > .x")),
      badge: badge && shown(badge) ? badge.textContent : null,
      running: shown(tablist.querySelector(".ui-tab[data-key='terminal'] > .ui-status")),
      // 页签依次排开,互不压住;最后一个页签不越过分段控件,分段控件在「⋯」左边,「⋯」在右栏里。
      inOrder: tabs.every((tab, i) => i === 0 || tab.getBoundingClientRect().left >= tabs[i - 1]!.getBoundingClientRect().right - 0.5),
      tabsRight: Math.max(strip.right, ...tabs.map((tab) => tab.getBoundingClientRect().right)),
      segLeft: seg.left,
      segRight: seg.right,
      moreLeft: more.left,
      moreRight: more.right,
      railRight: rail.right,
      resident: residents.map((tab) => {
        const text = tab.querySelector<HTMLElement>(".ellipsis")!
        return text.scrollWidth <= text.clientWidth && shown(text)
      }),
      wide: {
        gap: getComputedStyle(tablist).columnGap,
        residentIcons: residents.map((tab) => shown(tab.querySelector(":scope > svg"))),
        segPadding: getComputedStyle(document.querySelector(".pv-rail-root .ui-tabs-acts .ui-seg-item")!).padding,
      },
    }
  })

function expectBarReachable(bar: Awaited<ReturnType<typeof railTabBar>>, width: number) {
  expect(bar.railWidth).toBe(width)
  expect(bar.selected).toBe("true")
  expect(bar.markShown, "文件类型图标看得见").toBe(true)
  expect(bar.closeShown, "× 看得见").toBe(true)
  expect(bar.inOrder, "页签互不压住").toBe(true)
  expect(bar.tabsRight, "页签不越过分段控件").toBeLessThanOrEqual(bar.segLeft)
  expect(bar.segRight).toBeLessThanOrEqual(bar.moreLeft)
  expect(bar.moreRight).toBeLessThanOrEqual(bar.railRight)
  expect(bar.resident, "审查 / 文件 / 终端整段显示").toEqual([true, true, true])
}

/** 真点:Playwright 点之前核对落点就是这个元素(被别的元素盖住会失败)。最后点 × 关掉预览。 */
async function clickThroughBar(page: Page, ready: string) {
  await page.locator(".pv-rail-root .ui-tabs-acts .ui-seg-item", { hasText: "源码" }).click()
  await page.locator(".ui-code.view .src .l").first().waitFor()
  await page.locator(".pv-rail-root .ui-tabs-acts .ui-seg-item", { hasText: "预览" }).click()
  await page.locator(ready).first().waitFor()
  await page.locator(".pv-rail-root [aria-label='文件操作']").click()
  await page.getByRole("menu").waitFor()
  await page.keyboard.press("Escape")
  await page.getByRole("menu").waitFor({ state: "detached" })
  await page.locator(".pv-rail-root .ui-tab[data-key='preview'] > .x").click()
  await page.locator(".pv-rail-root .ui-tab[data-key='preview']").waitFor({ state: "detached" })
}

for (const width of [320, 400]) {
  test(`窄右栏(${width}px,四个页签):长文件名的预览页签省略标题、露出开头与类型图标,不压到「预览 | 源码」与「⋯」上;× 按完整文件名点得到;常驻页签文字不省略`, async () => {
    const name = "2026 年第三季度各渠道价格带复盘与下季度门店扩张计划.md"
    const page = await railAt(width, `docs/${name}`, ".ui-prose h1")
    try {
      const bar = await railTabBar(page)
      expectBarReachable(bar, width)
      expect(bar.tabs).toEqual(["审查", "文件", "终端", name])
      expect(bar.truncated, "长文件名在页签里省略").toBe(true)
      expect(bar.labelWidth, "省略后仍露出文件名的开头").toBeGreaterThan(0)
      await page.getByRole("tab", { name }).waitFor()
      await page.getByRole("button", { name: `关闭 ${name}` }).click()
      await page.locator(".pv-rail-root .ui-tab[data-key='preview']").waitFor({ state: "detached" })
    } finally {
      await page.close()
    }
  })
}

for (const width of [320, 324, 400, 560]) {
  test(`右栏 ${width}px(四个页签):短文件名整段可见带类型图标;「预览 | 源码」、「⋯」与 × 都点得到,互不压住`, async () => {
    const name = "季度复盘.md"
    const page = await railAt(width, `docs/${name}`, "img[data-workspace-image]")
    try {
      const bar = await railTabBar(page)
      expectBarReachable(bar, width)
      expect(bar.tabs, "常驻页签的文字与次序不变").toEqual(["审查", "文件", "终端", name])
      expect(bar.labelWhole, "短文件名整段显示,不省略、不被遮住").toBe(true)
      if (width === 560) expect(bar.wide, "宽栏观感不变").toEqual({ gap: "16px", residentIcons: [true, true, true], segPadding: "0px 8px" })
      await clickThroughBar(page, "img[data-workspace-image]")
    } finally {
      await page.close()
    }
  })
}

// 对话里生成文件后「审查」带改动数角标、开着终端时「终端」带运行点:这两样占的宽度算进去。
// 360–400px(含默认 400px)sample.md 整段可见;320/324px 放不下整段(要把已有的间距与内边距都挤掉),仍露出文件名开头,其余同样都在、点得到。
for (const width of [320, 324, 360, 380, 399, 400]) {
  test(`右栏 ${width}px,审查有角标、终端在运行:sample.md ${width >= 360 ? "整段可见" : "露出开头"},角标、运行点、类型图标与 × 都在,都点得到`, async () => {
    const page = await railAt(width, "sample.md", ".ui-prose h1", { count: 1, running: true })
    try {
      const bar = await railTabBar(page)
      expectBarReachable(bar, width)
      expect(bar.tabs).toEqual(["审查", "文件", "终端", "sample.md"])
      expect(bar.badge, "审查页签的改动数角标").toBe("1")
      expect(bar.running, "终端页签的运行点").toBe(true)
      expect(bar.wide.gap, "默认 400px 留在间距 8px 的一档,399px 起才收到 4px").toBe(width === 400 ? "8px" : "4px")
      if (width >= 360) expect(bar.labelWhole, "sample.md 整段显示").toBe(true)
      else expect(bar.labelWidth, "露出文件名开头(至少「sam」)").toBeGreaterThanOrEqual(24)
      await clickThroughBar(page, ".ui-prose h1")
    } finally {
      await page.close()
    }
  })
}

// ───────────────────────── 0.3.7 #startup-screen:启动这一屏 ─────────────────────────

async function startupPage(scene: "startup" | "startup-failed") {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: "zh-CN" })
  await page.goto(`${base}rail-preview.html?scene=${scene}`, { waitUntil: "networkidle" })
  await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
  await page.waitForFunction(() => document.querySelector<HTMLImageElement>(".ui-startup img")?.complete === true)
  return page
}

const startupGeometry = (page: Page) =>
  page.evaluate(() => {
    const screen = document.querySelector<HTMLElement>(".ui-startup")!
    const image = screen.querySelector<HTMLImageElement>(".mark img")!
    const ring = getComputedStyle(screen.querySelector(".mark")!, "::before")
    const probe = document.createElement("span")
    probe.style.background = "var(--a-bg-chrome)"
    screen.append(probe)
    const chrome = getComputedStyle(probe).backgroundColor
    probe.remove()
    const rect = image.getBoundingClientRect()
    const biggest = Math.max(...[...screen.querySelectorAll<HTMLElement>("*")].filter((node) => !node.classList.contains("tb")).map((node) => node.getBoundingClientRect().width))
    return {
      screen: screen.getBoundingClientRect().toJSON(),
      image: { width: rect.width, height: rect.height, natural: image.naturalWidth > 0, centerX: rect.left + rect.width / 2 },
      ring: { inset: ring.inset, animation: ring.animationName },
      background: getComputedStyle(screen).backgroundColor,
      chrome,
      images: screen.querySelectorAll("img").length,
      biggest,
      topbar: screen.querySelector<HTMLElement>(".tb")!.getBoundingClientRect().height,
    }
  })

test("启动页:整窗一屏、外框灰底,44×44 品牌图外一圈呼吸环,下面一句「正在启动工作台…」,没有放大的图", async () => {
  const page = await startupPage("startup")
  try {
    const box = await startupGeometry(page)
    expect(box.screen).toMatchObject({ x: 0, y: 0, width: 1280, height: 800 })
    expect(box.background).toBe(box.chrome)
    expect(box.image).toMatchObject({ width: 44, height: 44, natural: true })
    expect(Math.abs(box.image.centerX - 640)).toBeLessThanOrEqual(1)
    expect(box.ring).toEqual({ inset: "-8px", animation: "ui-breathe" })
    expect(box.images).toBe(1)
    expect(box.biggest, "屏里没有比呼吸环大的块").toBeLessThan(200)
    expect(box.topbar).toBe(44)
    expect(await page.locator(".ui-startup .lbl").textContent()).toBe("正在启动工作台…")
    expect(await page.locator(".ui-startup button").count()).toBe(0)
    // 减少动态:呼吸环静止。
    await page.emulateMedia({ reducedMotion: "reduce" })
    expect((await startupGeometry(page)).ring.animation).toBe("none")
  } finally {
    await page.close()
  }
})

test("启动失败:同一屏换成标题与恢复按钮(主按钮在右),品牌图仍是 44×44", async () => {
  const page = await startupPage("startup-failed")
  try {
    const box = await startupGeometry(page)
    expect(box.image).toMatchObject({ width: 44, height: 44 })
    expect(box.ring.animation).toBe("none")
    expect(await page.locator(".ui-startup").getAttribute("role")).toBe("alert")
    expect(await page.locator(".ui-startup .title").textContent()).toBe("本地引擎未能启动")
    expect(await page.locator(".ui-startup .lbl").count()).toBe(0)
    const buttons = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>(".ui-startup .acts button")].map((node) => ({ text: node.textContent, primary: node.classList.contains("ui-btn--primary"), left: node.getBoundingClientRect().left })),
    )
    expect(buttons.map((button) => [button.text, button.primary])).toEqual([["换到 Ubuntu（WSL）", false], ["重新启动", true]])
    expect(buttons[0]!.left).toBeLessThan(buttons[1]!.left)
  } finally {
    await page.close()
  }
})
