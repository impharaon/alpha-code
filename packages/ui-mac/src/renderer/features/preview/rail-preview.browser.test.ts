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
  // 0.3.7:启动这一屏。
  resolve(import.meta.dir, "../../design-system/components.css"),
  resolve(import.meta.dir, "../../design-system/spatial/startup.tsx"),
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
    // The real PNG fixture supplies browser-decoded pixels; native files keep their host save path.
    await page.evaluate(() => {
      const received: Array<{ action: string; dataUrl: string; source: string }> = []
      const native: string[][] = []
      Object.assign(window, { __imageActions: received, __nativeImageSaves: native })
      window.api.workspaceFile.saveCopy = async (directory, path) => { native.push([directory, path]); return { ok: true } }
      window.api.imageAction = async (action, dataUrl) => {
        received.push({ action, dataUrl, source: document.querySelector<HTMLImageElement>(".a-fv-image img, .pv-image")!.src })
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
    await page.evaluate(() => {
      const received = (window as unknown as { __imageActions: Array<{ dataUrl: `data:${string}` }>; __openInlinePreview: (url: `data:${string}`) => void })
      received.__openInlinePreview(received.__imageActions[0]!.dataUrl)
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
    const actions = await page.evaluate(() => (window as unknown as { __imageActions: Array<{ action: string; dataUrl: string; source: string }> }).__imageActions)
    expect(actions.map(item => item.action)).toEqual(["copy", "save", "save"])
    expect(actions.map(item => item.source.split(":")[0])).toEqual(["blob", "data", "blob"])
    expect(actions.every(item => item.dataUrl.startsWith("data:image/png;base64,"))).toBe(true)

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
    const blur = () => page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur())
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
