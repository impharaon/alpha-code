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

/** 只装几份生产 CSS 与一段与组件同形的 DOM,用真浏览器量布局(happy-dom 没有布局)。 */
async function layoutPage(viewport: { width: number; height: number }, css: readonly string[], body: string) {
  const page = await browser.newPage({ viewport })
  await page.goto(new URL("/packages/ui-mac/src/renderer/styles.css", server.url).href)
  await page.setContent(`<!doctype html><html><head></head><body>${body}</body></html>`)
  for (const file of css) await page.addStyleTag({ url: new URL(`/packages/ui-mac/src/renderer/${file}`, server.url).href })
  return page
}

// #1929(DESIGN-v033-shell-layout-a11y §4.7 / R11):右栏页签的高度链由设计系统 Tabs.fill 接上 ——
// 页签根(Kobalte 的那层 div)撑满右栏,面板撑满页签根,终端的 height: 100% 有了确定的参照,底边跟着右栏走。
test("右栏页签铺满:窗口从 800 放大到 1187 高,终端底边跟着右栏底边", async () => {
  const page = await layoutPage({ width: 900, height: 800 }, ["styles.css", "design-system/components.css", "features/preview/preview.css", "codepuppy-ui/session-rail/terminal/terminal-rail.css"], `
    <div class="pv-rail-root" style="position: fixed; inset: 0">
      <div class="ui-tabs-root fill">
        <div class="ui-tabs" role="tablist"><span role="tab">终端</span></div>
        <div role="tabpanel"><div class="a-term-panel"><div style="flex: 1"></div></div></div>
      </div>
    </div>`)
  try {
    const bottoms = () =>
      page.evaluate(() => ({
        rail: document.querySelector(".pv-rail-root")!.getBoundingClientRect().bottom,
        terminal: document.querySelector(".a-term-panel")!.getBoundingClientRect().bottom,
      }))
    expect(await bottoms()).toEqual({ rail: 800, terminal: 800 })
    await page.setViewportSize({ width: 900, height: 1187 })
    expect(await bottoms()).toEqual({ rail: 1187, terminal: 1187 })
  } finally { await page.close() }
})

// #1926 R19(DESIGN-v033-shell-layout-a11y §4.6 / R10):生图卡直出的 <img> 与渲染器里的图同一条尺寸规则 ——
// 1024 像素的图在 300 像素的方形画框里整张缩进去,不撑开网格、不只露左上角。
test("时间线生图卡:大图整张缩进方形画框(直出图片与渲染器图片同一规则)", async () => {
  const square = "data:image/svg+xml," + encodeURIComponent("<svg xmlns='http://www.w3.org/2000/svg' width='1024' height='1024'><circle cx='512' cy='512' r='500' fill='blue'/></svg>")
  const page = await layoutPage({ width: 800, height: 600 }, ["design-system/components.css", "codepuppy-ui/artifact-workbench/artifact-workbench.css", "codepuppy-ui/session-timeline/cards/cards.css"], `
    <div class="ui-root" style="width: 324px">
      <div class="a-ig-media"><div class="a-ig-pic"><img data-direct src="${square}" alt=""></div></div>
      <div class="a-ig-media"><div class="a-ig-pic"><figure class="a-wb-image"><img data-renderer src="${square}" alt=""></figure></div></div>
    </div>`)
  try {
    await page.waitForFunction(() => [...document.images].every((image) => image.complete && image.naturalWidth > 0))
    const boxes = await page.evaluate(() =>
      [...document.querySelectorAll(".a-ig-media")].map((media) => {
        const frame = media.getBoundingClientRect()
        const image = media.querySelector("img")!.getBoundingClientRect()
        return { frame: Math.round(frame.width), inside: image.left >= frame.left - 0.5 && image.right <= frame.right + 0.5 && image.top >= frame.top - 0.5 && image.bottom <= frame.bottom + 0.5 }
      }),
    )
    expect(boxes).toEqual([{ frame: 300, inside: true }, { frame: 300, inside: true }])
  } finally { await page.close() }
})

// #1927 / #1930(DESIGN-v033-shell-layout-a11y §4.1 / §4.2 / §4.8):外壳高度跟随 #root(不是视口);
// 顶栏标题与左栏同读一个有效宽度 --ui-sidebar-w(收起时为 0),左栏本身也读它。
test("外壳高度跟随 #root;顶栏标题与左栏读同一个有效宽度 --ui-sidebar-w", async () => {
  const page = await layoutPage({ width: 1000, height: 700 }, ["styles.css", "design-system/components.css"], `
    <div id="root" style="height: 500px">
      <div class="ui-root ui-app-shell fr" style="--ui-sidebar-w: 0px">
        <header class="tb"><div class="tb-title">对话</div></header>
        <div class="box"><aside class="cs"></aside><main class="main"></main></div>
      </div>
    </div>`)
  try {
    const measure = () =>
      page.evaluate(() => ({
        shell: document.querySelector(".ui-app-shell")!.getBoundingClientRect().height,
        title: document.querySelector(".tb-title")!.getBoundingClientRect().left,
        sidebar: document.querySelector(".cs")!.getBoundingClientRect().width,
      }))
    expect({ ...(await measure()), sidebar: undefined }).toEqual({ shell: 500, title: 64, sidebar: undefined })
    await page.evaluate(() => (document.querySelector(".ui-app-shell") as HTMLElement).style.setProperty("--ui-sidebar-w", "300px"))
    expect(await measure()).toEqual({ shell: 500, title: 364, sidebar: 300 })
  } finally { await page.close() }
})
