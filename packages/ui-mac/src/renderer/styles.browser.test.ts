import { afterAll, beforeAll, expect, test } from "bun:test"
import { resolve, sep } from "node:path"
import { chromium, type Browser } from "playwright-core"

// [#1930](DESIGN-v033-shell-layout-a11y §4.1):渲染器入口的文档根由 styles.css 的 reset 定尺寸 —— body 不带浏览器默认
// 外边距、外壳刚好铺满视口、整页不出滚动条;页面语言是简体中文(读屏与断词按中文走)。
// 用真浏览器量:happy-dom 没有布局,量不出「默认 8px 外边距把外壳顶出视口」。index.tsx 换成空脚本,只看 HTML 与 CSS。
const repo = resolve(import.meta.dir, "../../../..")
const entry = "/packages/ui-mac/src/renderer/index.html"
let browser: Browser
let server: ReturnType<typeof Bun.serve>
beforeAll(async () => {
  server = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(request) {
    const path = resolve(repo, "." + new URL(request.url).pathname)
    if (!path.startsWith(repo + sep)) return new Response(null, { status: 404 })
    const file = Bun.file(path)
    return await file.exists() ? new Response(file) : new Response(null, { status: 404 })
  } })
  browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH ??
    (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : undefined) })
}, 60_000)
afterAll(async () => { await browser?.close(); server?.stop(true) })

for (const viewport of [{ width: 1280, height: 800 }, { width: 720, height: 480 }]) {
  test(`外壳在 ${viewport.width}×${viewport.height} 的窗口里刚好铺满,不出滚动条;页面语言是简体中文`, async () => {
    const page = await browser.newPage({ viewport })
    try {
      await page.route("**/index.tsx", (route) => route.fulfill({ status: 200, contentType: "text/javascript", body: "" }))
      await page.goto(new URL(entry, server.url).href)
      await page.addStyleTag({ url: new URL("/packages/ui-mac/src/renderer/styles.css", server.url).href })
      await page.addStyleTag({ url: new URL("/packages/ui-mac/src/renderer/design-system/components.css", server.url).href })
      await page.evaluate(() => {
        const shell = document.createElement("div")
        shell.className = "ui-root ui-app-shell fr"
        document.getElementById("root")!.append(shell)
      })
      const box = await page.evaluate(() => {
        const root = document.scrollingElement ?? document.documentElement
        const shell = document.querySelector(".ui-app-shell")!.getBoundingClientRect()
        return {
          lang: document.documentElement.lang,
          bodyMargin: getComputedStyle(document.body).margin,
          scrollHeight: root.scrollHeight,
          scrollWidth: root.scrollWidth,
          innerHeight: window.innerHeight,
          innerWidth: window.innerWidth,
          shell: { top: shell.top, left: shell.left, width: shell.width, height: shell.height },
        }
      })
      expect(box.lang).toBe("zh-Hans")
      expect(box.bodyMargin).toBe("0px")
      expect(box.scrollHeight).toBe(box.innerHeight)
      expect(box.scrollWidth).toBe(box.innerWidth)
      expect(box.shell).toEqual({ top: 0, left: 0, width: viewport.width, height: viewport.height })
    } finally { await page.close() }
  })
}
