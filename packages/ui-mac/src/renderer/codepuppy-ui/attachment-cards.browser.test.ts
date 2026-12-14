import { afterAll, beforeAll, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser, type Page } from "playwright-core"
import { createServer, type ViteDevServer } from "vite"

// 对话里用户发的图片(owner 0.3.5:「用户输入的图片,好像没有按照图片的长宽比,导致图片的头没有显示出来,还有就是点击放大全图被截取」)。
// 挂 test-visual/chat-images.tsx:生产 SessionTimelineView + 生产投影,时间线 / 附件 / 设计系统的生产 CSS,只桩数据。
// happy-dom 没有布局,量不出裁切与遮挡,只能在真浏览器里量:
//   · 「完整、不裁」= 图片元素的显示框与原图同比例(object-fit 无论 cover / contain 都不裁、不留边),且框内各采样点
//     命中的正是这张图(没被祖先的 overflow / 绘制隔离裁掉,也没被别的东西盖住);
//   · 看大图 = 设计系统的对话框,图在窗口里完整显示,竖图按窗口高度放大;Esc、点对话框外都关,焦点回到缩略图。
const HARNESS = [
  resolve(import.meta.dir, "../../../test-visual/pages.vite.config.ts"),
  resolve(import.meta.dir, "../../../test-visual/chat-images.html"),
  resolve(import.meta.dir, "../../../test-visual/chat-images.tsx"),
  resolve(import.meta.dir, "./attachment-cards.tsx"),
  resolve(import.meta.dir, "./attachment-cards.css"),
  resolve(import.meta.dir, "./session-timeline/session-timeline.css"),
  resolve(import.meta.dir, "../design-system/components.css"),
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

async function openScene(images: string, viewport: { width: number; height: number }) {
  const page = await browser.newPage({ viewport, locale: "zh-CN" })
  await page.goto(`${base}chat-images.html?images=${images}`, { waitUntil: "networkidle" })
  await page.waitForFunction(() => (window as unknown as { __harnessReady?: boolean }).__harnessReady === true)
  await page.waitForFunction(() => {
    const shown = [...document.querySelectorAll<HTMLImageElement>(".a-tl-attach-thumbs img")]
    return shown.length > 0 && shown.every((img) => img.complete && img.naturalWidth > 0)
  })
  return page
}

type Shown = { width: number; height: number; naturalWidth: number; naturalHeight: number; visible: boolean; misses: string[]; inViewport: boolean }

/** 页面里量一张图:显示框、原图尺寸、采样点是否都命中它自己、是否整个在窗口里。 */
function measure(page: Page, selector: string, index = 0): Promise<Shown> {
  return page.evaluate(
    ([selector, index]) => {
      const img = document.querySelectorAll<HTMLImageElement>(selector)[index]!
      const r = img.getBoundingClientRect()
      // 四边中点贴边 1%(头与脚的色带就在那里),四角向里 15%(缩略图的圆角本来就裁掉角上几个像素)。
      const samples = [[0.5, 0.01], [0.5, 0.99], [0.01, 0.5], [0.99, 0.5], [0.5, 0.5], [0.15, 0.15], [0.85, 0.15], [0.15, 0.85], [0.85, 0.85]]
      const misses = samples
        .filter(([fx, fy]) => document.elementFromPoint(r.left + r.width * fx!, r.top + r.height * fy!) !== img)
        .map(([fx, fy]) => `${fx},${fy}`)
      return {
        width: r.width,
        height: r.height,
        naturalWidth: img.naturalWidth,
        naturalHeight: img.naturalHeight,
        visible: misses.length === 0,
        misses,
        inViewport: r.left >= 0 && r.top >= 0 && r.right <= window.innerWidth && r.bottom <= window.innerHeight,
      }
    },
    [selector, index] as const,
  )
}

function expectWhole(shown: Shown, what: string) {
  expect(shown.width, `${what}没渲染出来 —— 本次测量作废`).toBeGreaterThan(20)
  const ratio = shown.width / shown.height
  const natural = shown.naturalWidth / shown.naturalHeight
  expect(Math.abs(ratio - natural) / natural, `${what}的显示框 ${shown.width}×${shown.height} 与原图 ${shown.naturalWidth}×${shown.naturalHeight} 不同比例 —— 被裁或被拉伸`).toBeLessThanOrEqual(0.02)
  expect(shown.misses, `${what}有地方看不见(被裁掉或被盖住)`).toEqual([])
}

test("一张竖图:缩略图按原比例完整显示,高不超过 180、宽不超过 240", async () => {
  const page = await openScene("portrait", { width: 1280, height: 800 })
  try {
    const thumb = await measure(page, ".a-tl-attach-thumbs img")
    expectWhole(thumb, "缩略图")
    expect(thumb.width).toBeLessThanOrEqual(240)
    expect(Math.round(thumb.height)).toBe(180)
  } finally {
    await page.close()
  }
})

test("两张图(竖 + 横):每张缩略图都按原比例完整显示,不超过 104 × 104", async () => {
  const page = await openScene("portrait,landscape", { width: 1280, height: 800 })
  try {
    for (const index of [0, 1]) {
      const thumb = await measure(page, ".a-tl-attach-thumbs img", index)
      expectWhole(thumb, `第 ${index + 1} 张缩略图`)
      expect(Math.round(Math.max(thumb.width, thumb.height))).toBe(104)
    }
  } finally {
    await page.close()
  }
})

// 按设计系统对话框的类找,不按 role:Kobalte 0.13 的 Dialog 与 AlertDialog 共用一个被 Object.assign 改写的根,
// 哪个子路径后加载,两者就都渲染成哪个 role(这个场景里是 alertdialog)。
const DIALOG = ".ui-dialog"

/** 点缩略图,等对话框、大图与入场动画都到终态(Kobalte 在打开后的下一拍才开始监听对话框外的点击)。 */
async function openViewer(page: Page) {
  await page.locator(".a-tl-attach-thumbs .a-att-thumb").first().click()
  await page.locator(DIALOG).waitFor()
  await page.waitForFunction((selector) => {
    const img = document.querySelector<HTMLImageElement>(`${selector} img`)
    return !!img && img.complete && img.naturalWidth > 0
  }, DIALOG)
  await page.locator(DIALOG).evaluate(async (node) => {
    await Promise.all(node.getAnimations({ subtree: true }).map((animation) => animation.finished))
    await new Promise((resolve) => setTimeout(resolve, 0))
  })
}

for (const viewport of [{ width: 1280, height: 800 }, { width: 900, height: 600 }]) {
  test(`点缩略图看大图(${viewport.width}×${viewport.height}):对话框里整张图按窗口放大、完整可见;Esc 与点对话框外都关,焦点回到缩略图`, async () => {
    const page = await openScene("portrait", viewport)
    try {
      const thumb = page.locator(".a-tl-attach-thumbs .a-att-thumb").first()
      const dialog = page.locator(DIALOG)
      await openViewer(page)
      const big = await measure(page, `${DIALOG} img`)
      expectWhole(big, "大图")
      expect(big.inViewport, "大图越出窗口").toBe(true)
      // 1000×1500 的竖图比窗口高:按窗口高度放大(以前的浮层最高 360,且被时间线这一行裁掉)。
      expect(big.height, `大图只有 ${big.height}px 高,没按窗口放大`).toBeGreaterThanOrEqual(viewport.height * 0.6)
      expect(await dialog.textContent()).toContain("portrait-1.png")
      const box = (await dialog.boundingBox())!
      expect(box.y >= 0 && box.y + box.height <= viewport.height && box.x >= 0 && box.x + box.width <= viewport.width, `对话框 ${JSON.stringify(box)} 越出窗口`).toBe(true)

      await page.keyboard.press("Escape")
      await dialog.waitFor({ state: "detached" })
      // 焦点在对话框卸掉后的下一拍才回到缩略图:给它最多 2 秒,然后断言。
      await page.waitForFunction(() => document.activeElement?.classList.contains("a-att-thumb"), undefined, { timeout: 2_000 }).catch(() => undefined)
      expect(await thumb.evaluate((node) => document.activeElement === node), "Esc 关闭后焦点没回到缩略图").toBe(true)

      await openViewer(page)
      await page.mouse.click(6, 6)
      await dialog.waitFor({ state: "detached" })
    } finally {
      await page.close()
    }
  })
}

// #1810:一条消息带多张图,靠近时间线顶部的第二张缩略图打开的预览上半截被裁掉(浮层贴在缩略图上方,被时间线的滚动区 /
// 这一行的绘制隔离裁掉),图片只露出底部一截。不管预览以什么形态出现,它里面那张图都要整张可见、整个在窗口里,
// 下方写出文件名与像素。按图片地址找预览里的那张图(不是缩略图本身),不按某个组件的类名。
test("#1810 多张图里靠近顶部的第二张:打开的预览里整张图可见、不被时间线裁掉,名字与像素都在", async () => {
  const page = await openScene("portrait,landscape", { width: 1280, height: 800 })
  try {
    const thumb = page.locator(".a-tl-attach-thumbs .a-att-thumb").nth(1)
    const near = await thumb.evaluate((node) => node.getBoundingClientRect().top - node.closest(".a-tl-scroll")!.getBoundingClientRect().top)
    // 缩略图上方到时间线顶边放不下一张预览(以前的浮层最高 360,加名字一行):正是被裁的那种位置。
    expect(near, "第二张缩略图上方空间够放预览 —— 本次测量作废").toBeLessThan(300)
    await thumb.click()
    const shown = await page.waitForFunction(() => {
      const src = document.querySelectorAll<HTMLImageElement>(".a-tl-attach-thumbs img")[1]!.src
      const big = [...document.querySelectorAll<HTMLImageElement>("img")].find((img) => img.src === src && !img.closest(".a-att-thumb"))
      if (!big?.complete || !big.naturalWidth) return false
      big.dataset.previewImage = ""
      return big.getAnimations({ subtree: true }).length === 0 && (big.closest("[role]")?.getAnimations({ subtree: true }).length ?? 0) === 0
    })
    await shown.dispose()
    const big = await measure(page, "img[data-preview-image]")
    expectWhole(big, "预览里的图")
    expect(big.inViewport, "预览里的图越出窗口").toBe(true)
    // 像素在大图载入后才写出来:给它最多 2 秒。
    const caption = () => page.locator("img[data-preview-image]").evaluate((img) => img.closest("[role]")?.textContent ?? "")
    await page.waitForFunction(() => document.querySelector("img[data-preview-image]")?.closest("[role]")?.textContent?.includes("×"), undefined, { timeout: 2_000 }).catch(() => undefined)
    const text = await caption()
    expect(text).toContain("landscape-2.png")
    expect(text).toContain("1600 × 900")
  } finally {
    await page.close()
  }
}, 20_000)
