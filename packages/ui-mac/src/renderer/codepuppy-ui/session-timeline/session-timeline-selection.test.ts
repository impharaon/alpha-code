import { afterAll, beforeAll, expect, test } from "bun:test"
import { mkdtemp, realpath, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { chromium, type Browser, type Page } from "playwright-core"
import { build, preview, type PreviewServer } from "vite"
import solid from "vite-plugin-solid"

const directory = await realpath(await mkdtemp(join(tmpdir(), "codepuppy-timeline-selection-")))
const packageRoot = resolve(import.meta.dir, "../../../..")
let server: PreviewServer
let browser: Browser
let baseURL: string

beforeAll(async () => {
  await Bun.write(
    join(directory, "index.html"),
    `<!doctype html><html><head><style>
      body { margin: 0; font: 14px sans-serif; }
      .select-none { -webkit-user-select: none; user-select: none; }
      #root { height: 360px; }
    </style></head><body class="select-none"><div id="root"></div>
    <output id="actions"></output><textarea id="paste" aria-label="Pasted text"></textarea>
    <script type="module" src="${join(packageRoot, "test-component/session-timeline-selection.browser.tsx")}"></script>
    </body></html>`,
  )
  const config = {
    configFile: false as const,
    root: directory,
    envDir: directory,
    logLevel: "warn" as const,
    plugins: [solid({ dev: false })],
    resolve: { alias: { "solid-js": join(packageRoot, "node_modules/solid-js") } },
    build: { outDir: join(directory, "dist") },
    preview: { host: "127.0.0.1", port: 0 },
    worker: { format: "es" as const },
  }
  await build(config)
  server = await preview(config)
  const address = server.httpServer.address()
  if (!address || typeof address === "string") throw new Error("Preview did not bind a TCP port")
  baseURL = `http://127.0.0.1:${address.port}`
  browser = await chromium.launch({
    // I-08 的共享预载把 HOME 换成临时根,Playwright 在 HOME 下的浏览器缓存随之不可见;与 tooltip.browser.test.ts 同样回落到本机 Chrome。
    executablePath:
      process.env.CHROME_PATH ??
      (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : undefined),
    headless: true,
    args: ["--disable-background-networking", "--no-first-run"],
  })
}, 120_000)

afterAll(async () => {
  await browser?.close()
  await server?.close()
  await rm(directory, { recursive: true, force: true })
})

async function openPage() {
  const page = await browser.newPage({ viewport: { width: 1100, height: 700 } })
  page.setDefaultTimeout(10_000)
  page.on("pageerror", (error) => console.error(error.message))
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"])
  await page.route("**/*", (route) =>
    new URL(route.request().url()).hostname === "127.0.0.1" ? route.continue() : route.abort(),
  )
  await page.goto(baseURL)
  await page.locator(".a-tl-ai").last().scrollIntoViewIfNeeded()
  await page.locator(".a-tl-ai pre code").waitFor()
  await page.evaluate(() => document.fonts.ready)
  return page
}

async function expandProcess(page: Page) {
  await page.locator(".a-tl-pf-sum").click()
  await page.locator('[data-codepuppy-process-step="reasoning"]').click()
  await page.locator("[data-codepuppy-tool-card] > .a-tl-pf-step").first().click()
}

// Ranges locate characters only; actual selection is made by mouse down/move/up.
// Walking every text node also covers Shiki code split across several token spans.
async function dragText(page: Page, selector: string, text: string) {
  const element = page.locator(selector).first()
  await element.scrollIntoViewIfNeeded()
  const points = await element.evaluate((element, text) => {
    window.getSelection()?.removeAllRanges()
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT)
    const nodes: Text[] = []
    while (walker.nextNode()) nodes.push(walker.currentNode as Text)
    const start = nodes
      .map((node) => node.data)
      .join("")
      .indexOf(text)
    if (start < 0) throw new Error(`Sample text missing: ${text}`)
    const character = (offset: number) => {
      const index = nodes.findIndex(
        (_, index) => offset < nodes.slice(0, index + 1).reduce((sum, node) => sum + node.length, 0),
      )
      const local = offset - nodes.slice(0, index).reduce((sum, node) => sum + node.length, 0)
      const range = document.createRange()
      range.setStart(nodes[index]!, local)
      range.setEnd(nodes[index]!, local + 1)
      return range.getBoundingClientRect()
    }
    const first = character(start)
    const last = character(start + text.length - 1)
    return {
      start: { x: first.left + 0.1, y: first.top + first.height / 2 },
      end: { x: last.right - 0.1, y: last.top + last.height / 2 },
    }
  }, text)
  await page.mouse.move(points.start.x, points.start.y)
  await page.mouse.down()
  await page.mouse.move(points.end.x, points.end.y, { steps: 20 })
  await page.mouse.up()
  return page.evaluate(() => window.getSelection()?.toString() ?? "")
}

const shortcut = process.platform === "darwin" ? "Meta" : "Control"
const samples = [
  ["用户正文", ".a-tl-bubble", "复制这一小段文字"],
  ["助手正文", ".a-tl-ai p", "保留标点、空格"],
  ["代码", ".a-tl-ai pre code", 'copied = "alpha β"'],
  ["展开的思考", ".a-tl-pf-think", "核对生成样本的字段"],
  ["展开的工具输出", ".a-tc-term", "工具输出：alpha β"],
] as const

test.each(samples)(
  "AC1 鼠标局部选中并复制%s，逐字等于原文",
  async (label, selector, text) => {
    const page = await openPage()
    try {
      if (label === "展开的思考" || label === "展开的工具输出") await expandProcess(page)
      expect(await dragText(page, selector, text)).toBe(text)
      await page.keyboard.press(`${shortcut}+c`)
      await page.locator("#paste").focus()
      await page.keyboard.press(`${shortcut}+v`)
      expect(await page.locator("#paste").inputValue()).toBe(text)
      console.log(`AC1 ${label}: selection = copied = ${JSON.stringify(text)}`)
    } finally {
      await page.context().close()
    }
  },
  120_000,
)

test("AC2 选中文字后，折叠展开、文件/产物、复制/编辑及滚动仍可用，控制节点不被选中", async () => {
  const page = await openPage()
  try {
    expect(await dragText(page, ".a-tl-bubble", "复制这一小段文字")).toBe("复制这一小段文字")
    const process = page.locator(".a-tl-pf-sum")
    await process.click()
    expect(await process.getAttribute("aria-expanded")).toBe("true")
    const reasoning = page.locator('[data-codepuppy-process-step="reasoning"]')
    await reasoning.click()
    expect(await reasoning.getAttribute("aria-expanded")).toBe("true")
    await reasoning.click()
    expect(await reasoning.getAttribute("aria-expanded")).toBe("false")
    const tool = page.locator("[data-codepuppy-tool-card] > .a-tl-pf-step").first()
    await tool.click()
    expect(await tool.getAttribute("aria-expanded")).toBe("true")
    await tool.click()
    expect(await tool.getAttribute("aria-expanded")).toBe("false")
    await tool.click()
    const summary = page.locator(".a-tc-dev summary").first()
    const text = await summary.textContent()
    expect(await dragText(page, ".a-tc-dev summary", text!)).toBe("")
    const initiallyOpen = await summary.evaluate((element) => (element.parentElement as HTMLDetailsElement).open)
    await summary.click()
    expect(await summary.evaluate((element) => (element.parentElement as HTMLDetailsElement).open)).toBe(!initiallyOpen)
    await summary.click()
    expect(await summary.evaluate((element) => (element.parentElement as HTMLDetailsElement).open)).toBe(initiallyOpen)
    await page.locator("[data-codepuppy-tool-card] > .a-tl-pf-step").nth(1).click()
    await page.locator("[data-codepuppy-open-in-panel]").click()
    expect(await page.locator("#actions").textContent()).toBe("file:selection-sample.txt")
    await page.locator("button.a-media-row").click()
    expect(await page.locator("#actions").textContent()).toBe("artifact:image/png")
    await page.getByRole("button", { name: "复制消息", exact: true }).click()
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      "用户正文：复制这一小段文字，不包括后面的内容。",
    )
    await page.getByRole("button", { name: "编辑重发", exact: true }).click()
    expect(await page.locator("#actions").textContent()).toBe("edit:用户正文：复制这一小段文字，不包括后面的内容。")
    expect(
      await page
        .locator(".a-tl-root button, .a-tl-root summary")
        .evaluateAll((elements) => elements.every((element) => getComputedStyle(element).userSelect === "none")),
    ).toBe(true)
    expect(await page.locator("body").evaluate((element) => getComputedStyle(element).userSelect)).toBe("none")
    const scroller = page.locator(".a-tl-scroll")
    await scroller.evaluate((element) => (element.scrollTop = element.scrollHeight))
    const before = await scroller.evaluate((element) => element.scrollTop)
    expect(before).toBeGreaterThan(0)
    await scroller.hover()
    await page.mouse.wheel(0, -200)
    await page.waitForFunction((before) => document.querySelector(".a-tl-scroll")!.scrollTop < before, before)
    await process.click()
    expect(await process.getAttribute("aria-expanded")).toBe("false")
    console.log("AC2: process/reasoning/tool/summary, file/artifact, copy/edit, wheel scroll PASS")
  } finally {
    await page.context().close()
  }
}, 120_000)

// ── 执行反馈 AC-07(SPEC-desktop-execution-feedback):两次空回答随各自回合、按钮可命中、宽内容在块内横滚 ──
type Box = { top: number; bottom: number; left: number; right: number }

async function openA4(width: number) {
  const page = await browser.newPage({ viewport: { width, height: 700 } })
  page.setDefaultTimeout(10_000)
  page.on("pageerror", (error) => console.error(error.message))
  await page.route("**/*", (route) =>
    new URL(route.request().url()).hostname === "127.0.0.1" ? route.continue() : route.abort(),
  )
  await page.goto(`${baseURL}/?sample=a4`)
  await page.locator("[data-codepuppy-timeline-row='empty-turn']").nth(1).waitFor()
  // Markdown 引擎按窗口挂卸,首屏还会贴底:反复把早先成功轮滚进视口,直到代码块与表格真的渲染出来。
  await page.waitForFunction(
    () => {
      document.querySelector(".a-tl-ai")?.scrollIntoView({ block: "start" })
      return !!document.querySelector(".a-tl-ai pre code") && !!document.querySelector(".a-tl-ai table")
    },
    undefined,
    { polling: 200, timeout: 60_000 },
  )
  await page.evaluate(() => document.fonts.ready)
  return page
}

// 两次空回答与各自的用户气泡(「hi」「请再试一次」)在视口里的位置,同一次读取。
async function turnGeometry(page: Page) {
  return page.evaluate(() => {
    const box = (element: Element): Box => {
      const rect = element.getBoundingClientRect()
      return { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right }
    }
    const bubbles = [...document.querySelectorAll(".a-tl-bubble")]
    const bubble = (text: string) => box(bubbles.find((element) => element.textContent?.trim() === text)!)
    const rows = [...document.querySelectorAll("[data-codepuppy-timeline-row='empty-turn']")].map(box)
    return { hi: bubble("hi"), retry: bubble("请再试一次"), rows }
  })
}

function expectOwnTurns(geometry: Awaited<ReturnType<typeof turnGeometry>>) {
  const [first, second] = geometry.rows
  expect(geometry.rows).toHaveLength(2)
  expect(first!.top).toBeGreaterThanOrEqual(geometry.hi.bottom - 0.5)
  expect(first!.bottom).toBeLessThanOrEqual(geometry.retry.top + 0.5)
  expect(second!.top).toBeGreaterThanOrEqual(geometry.retry.bottom - 0.5)
  expect(first!.bottom).toBeLessThanOrEqual(second!.top + 0.5)
}

// 按钮中心点命中的就是按钮本身(不被覆盖、不关指针)。
async function buttonHit(page: Page, index: number) {
  const button = page.locator("[data-codepuppy-timeline-row='empty-turn'] button").nth(index)
  await button.scrollIntoViewIfNeeded()
  return button.evaluate((element) => {
    const rect = element.getBoundingClientRect()
    const hit = document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)
    return { hit: !!hit && (hit === element || element.contains(hit)), x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
  })
}

test("AC-07 两次空回答随各自回合移动:滚动、折叠步骤、改栏宽后各归其轮,按钮中心可命中", async () => {
  const page = await openA4(1100)
  try {
    expectOwnTurns(await turnGeometry(page))
    const scroller = page.locator(".a-tl-scroll")
    // 回合与提示同步移动:提示与所属气泡的相对距离不随滚动、折叠改变。
    const offset = async () => {
      const geometry = await turnGeometry(page)
      return [Math.round(geometry.rows[0]!.top - geometry.hi.bottom), Math.round(geometry.rows[1]!.top - geometry.retry.bottom)]
    }
    const before = await offset()
    for (const top of [120, 100_000, 0]) {
      await scroller.evaluate((element, top) => (element.scrollTop = top), top)
      expectOwnTurns(await turnGeometry(page))
      expect(await offset()).toEqual(before)
    }
    await page.locator(".a-tl-pf-sum").first().click()
    await page.locator(".a-tl-pf-sum").first().click()
    expectOwnTurns(await turnGeometry(page))
    expect(await offset()).toEqual(before)
    for (const index of [0, 1]) expect((await buttonHit(page, index)).hit).toBe(true)
    await page.setViewportSize({ width: 560, height: 700 })
    expectOwnTurns(await turnGeometry(page))
    for (const index of [0, 1]) expect((await buttonHit(page, index)).hit).toBe(true)
    console.log("AC-07 empty turns: own-turn geometry at scroll 0/120/end, fold toggle, 1100→560px; button centre hit PASS")
  } finally {
    await page.context().close()
  }
}, 120_000)

test("AC-07 鼠标或键盘点「修改后再试」:焦点回到输入框,草稿与历史不变", async () => {
  const page = await openA4(1100)
  try {
    const composer = page.locator("#composer")
    const history = () => page.locator(".a-tl-bubble").allTextContents()
    const original = await history()
    // R1 审计 #6:行内用设计系统的次级小按钮与图标(不是手画的控件),文案原样。
    const parts = await page.locator("[data-codepuppy-timeline-row='empty-turn']").first().evaluate((row) => ({
      button: (row.querySelector("button")?.className ?? "").split(" "),
      icon: (row.querySelector("svg")?.getAttribute("class") ?? "").split(" "),
      text: row.textContent,
    }))
    expect(parts.button).toEqual(expect.arrayContaining(["ui-btn", "ui-btn--secondary", "ui-btn--xs", "a-tl-int-continue"]))
    expect(parts.icon).toEqual(expect.arrayContaining(["ic", "a-tl-empty-icon"]))
    expect(parts.text).toBe("模型没有返回内容可能未通过内容安全审核，也可能是模型或网络异常修改后再试")
    const point = await buttonHit(page, 0)
    await page.mouse.click(point.x, point.y)
    expect(await page.evaluate(() => document.activeElement?.id)).toBe("composer")
    expect(await composer.inputValue()).toBe("未发送的草稿")
    await page.locator("[data-codepuppy-timeline-row='empty-turn'] button").nth(1).focus()
    await page.keyboard.press("Enter")
    expect(await page.evaluate(() => document.activeElement?.id)).toBe("composer")
    expect(await composer.inputValue()).toBe("未发送的草稿")
    expect(await history()).toEqual(original)
    expect(await page.locator("[data-codepuppy-timeline-row='empty-turn']").count()).toBe(2)
    console.log("AC-07 retry focus: mouse + Enter → composer, draft and history unchanged PASS")
  } finally {
    await page.context().close()
  }
}, 120_000)

test.each([1100, 560])(
  "AC-07 宽代码与表格在各自块内横滚到右端,时间线正文整体不横移(视口 %ipx)",
  async (width) => {
    const page = await openA4(width)
    try {
      await page.locator(".a-tl-ai table").evaluate((element) => element.scrollIntoView({ block: "center" }))
      const result = await page.evaluate(() => {
        const scroller = document.querySelector<HTMLElement>(".a-tl-scroll")!
        const pre = document.querySelector<HTMLElement>(".a-tl-ai pre")!
        const table = document.querySelector<HTMLElement>(".a-tl-ai table")!
        const scrollBox = table.scrollWidth > table.clientWidth ? table : (table.parentElement as HTMLElement)
        pre.scrollLeft = pre.scrollWidth
        scrollBox.scrollLeft = scrollBox.scrollWidth
        const view = scroller.getBoundingClientRect()
        const cells = [...table.querySelectorAll("td")]
        const lastCell = cells[cells.length - 1]!.getBoundingClientRect()
        const tableBox = scrollBox.getBoundingClientRect()
        const after = [...document.querySelectorAll(".a-tl-ai p")].find((element) => element.textContent?.includes("后续正文"))!
        const afterBox = after.getBoundingClientRect()
        return {
          timelineOverflow: scroller.scrollWidth - scroller.clientWidth,
          preOverflow: pre.scrollWidth - pre.clientWidth,
          preAtEnd: Math.abs(pre.scrollLeft + pre.clientWidth - pre.scrollWidth) <= 1,
          tableOverflow: scrollBox.scrollWidth - scrollBox.clientWidth,
          lastCellVisible: lastCell.right <= tableBox.right + 1 && lastCell.left >= tableBox.left - 1,
          afterInside: afterBox.left >= view.left - 1 && afterBox.right <= view.right + 1,
        }
      })
      expect(result.timelineOverflow).toBeLessThanOrEqual(0)
      expect(result.preOverflow).toBeGreaterThan(0)
      expect(result.preAtEnd).toBe(true)
      // 宽栏里表格能靠换行放下;窄栏放不下时由表格自己横滚,时间线不动。
      if (width <= 560) expect(result.tableOverflow).toBeGreaterThan(0)
      expect(result.lastCellVisible).toBe(true)
      expect(result.afterInside).toBe(true)
      console.log(`AC-07 wide content @${width}px: ${JSON.stringify(result)}`)
    } finally {
      await page.context().close()
    }
  },
  120_000,
)
