// #1964 / #1977 / 231 页(design §4.12)—— Office 版式宿主页:构建期 worker 改写、图表能力同版自检、
// 图表落定判定,以及在真 Chromium 里跑**真构建产物**的端到端判据(带图表与字符引用项目符号的真 PPTX)。

import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { chromium, type Browser } from "playwright-core"
import {
  assertPptxChartsPinned,
  buildOfficePreview,
  patchPptxWorker,
  withChartStyles,
} from "../../scripts/build-office-preview"
import { OFFICE_PREVIEW_ASSETS, OFFICE_PREVIEW_CSP, OFFICE_PREVIEW_DOCUMENT_PATH, OFFICE_PREVIEW_PREFIX } from "../shared/office-preview"

const PACKAGE_ROOT = path.resolve(import.meta.dir, "../..")
const REAL_WORKER = path.join(PACKAGE_ROOT, "node_modules/@file-viewer/pptx/dist/worker/pptx.worker.js")

/** 只取出项目符号函数来跑:与 worker 里那一段同形的最小源,改写后求值。 */
function bulletOf(source: string): (font: string, char: string) => string {
  return new Function(`${source};return bullet`)() as (font: string, char: string) => string
}
const BULLET = 'function bullet(e,t){switch(t){case"\\xA7":return"&#9632;";default:return"&#"+t.charCodeAt(0)+";"}}'

describe("#1977 pptx.worker.js 的 L1 构建期改写", () => {
  test("真 worker:锚点恰好命中一次,改写只发生在那一处", () => {
    const original = fs.readFileSync(REAL_WORKER, "utf8")
    const patched = patchPptxWorker(original)
    expect(patched).not.toBe(original)
    expect(patched.match(/return"&#"\+[A-Za-z_$][\w$]*\.charCodeAt\(0\)\+";"/g)).toBeNull()
    expect(patched.match(/\.codePointAt\(0\)\+";"/g)).toHaveLength(1)
    // 改写之外逐字节相同:前缀一致,后缀一致。
    const head = original.indexOf('return"&#"+')
    expect(patched.slice(0, head)).toBe(original.slice(0, head))
    const tail = original.slice(original.indexOf('.charCodeAt(0)+";"', head) + '.charCodeAt(0)+";"'.length)
    expect(patched.endsWith(tail)).toBe(true)
  })

  test("改写后的项目符号把字符引用与预定义实体解码后再取码点", () => {
    const bullet = bulletOf(patchPptxWorker(BULLET))
    expect(bullet("Arial", "&#x2022;")).toBe("&#8226;")
    expect(bullet("Arial", "&#X2022;")).toBe("&#8226;")
    expect(bullet("Arial", "&#8226;")).toBe("&#8226;")
    expect(bullet("Arial", "•")).toBe("&#8226;")
    expect(bullet("Arial", "&amp;")).toBe("&#38;")
    expect(bullet("Arial", "&gt;")).toBe("&#62;")
    expect(bullet("Arial", "&#x1F600;")).toBe("&#128512;")
    // 坏引用不编造字符:原样保留,于是取到的是 `&`(与改写前同一结局,不更坏)。
    expect(bullet("Arial", "&#xD800;")).toBe("&#38;")
    // 已知的特例分支不受影响。
    expect(bullet("Arial", "\xA7")).toBe("&#9632;")
  })

  test("改写前的同一函数就是 #1977 的缺陷(判据能失败)", () => {
    expect(bulletOf(BULLET)("Arial", "&#x2022;")).toBe("&#38;")
  })

  test("锚点零处或多处都让构建失败", () => {
    expect(() => patchPptxWorker("function bullet(e,t){return t}")).toThrow(/命中 0 处/)
    expect(() => patchPptxWorker(`${BULLET};${BULLET.replace("bullet", "other")}`)).toThrow(/命中 2 处/)
  })
})

describe("#1964 图表能力与 pptx 渲染库同版", () => {
  test("版本不等即构建失败;已装的两份相等", () => {
    expect(() => assertPptxChartsPinned("3.0.0", "3.3.7")).toThrow(/版本不等/)
    expect(() => assertPptxChartsPinned("3.0.0", "3.0.0")).not.toThrow()
    const version = (name: string) =>
      (JSON.parse(fs.readFileSync(path.join(PACKAGE_ROOT, "node_modules", name, "package.json"), "utf8")) as { version: string }).version
    expect(version("@file-viewer/capability-pptx-charts")).toBe(version("@file-viewer/pptx"))
  })
})

describe("#1964 图表样式表写进宿主页副本", () => {
  test("锚点 </head> 恰好一处时写在它之前;零处或多处构建失败", () => {
    const html = withChartStyles("<html><head><title>x</title></head><body></body></html>", ".bb path{fill:none}")
    expect(html).toContain('<style data-codepuppy-chart-styles>.bb path{fill:none}</style>')
    expect(html.indexOf("data-codepuppy-chart-styles")).toBeLessThan(html.indexOf("</head>"))
    expect(() => withChartStyles("<html><body></body></html>", "")).toThrow(/出现 0 次/)
    expect(() => withChartStyles("</head></head>", "")).toThrow(/出现 2 次/)
    expect(() => withChartStyles("<head></head>", "a{}</style><script>")).toThrow(/<\/style/)
  })
})

describe("#1964 图表落定判定(含 Shadow DOM)", () => {
  let chartsOutcome: typeof import("./charts").chartsOutcome
  let UNRENDERED_CHART: string
  beforeAll(async () => {
    GlobalRegistrator.register()
    ;({ chartsOutcome, UNRENDERED_CHART } = await import("./charts"))
  })
  afterAll(() => GlobalRegistrator.unregister())

  const placeholder = (id: string, inner = "") => `<div id="${id}" class="block content">${inner}</div>`

  test("全部画出 ⇒ settled,无缺失", () => {
    const root = document.createElement("div")
    root.innerHTML = placeholder("chart1", "<svg></svg>") + placeholder("chart2", "<div><svg></svg></div>")
    expect(chartsOutcome(root, false)).toEqual({ charts: "settled", missing: [] })
  })

  test("缺能力的占位算落定,能力名进 missing", () => {
    const root = document.createElement("div")
    root.innerHTML =
      placeholder("chart1", "<svg></svg>") +
      '<div id="chart2" class="block content" data-file-viewer-missing-capability="pptx-charts"></div>'
    expect(chartsOutcome(root, false)).toEqual({ charts: "settled", missing: ["pptx-charts"] })
  })

  test("还有空占位:未完成时 pending;渲染库报完成后算画不出来", () => {
    const root = document.createElement("div")
    root.innerHTML = placeholder("chart1", "<svg></svg>") + placeholder("chart2")
    expect(chartsOutcome(root, false)).toEqual({ charts: "pending", missing: [] })
    expect(chartsOutcome(root, true)).toEqual({ charts: "settled", missing: [UNRENDERED_CHART] })
  })

  test("Shadow DOM 里的占位与标记同样被看到", () => {
    const root = document.createElement("div")
    const host = document.createElement("section")
    root.append(host)
    const shadow = host.attachShadow({ mode: "open" })
    shadow.innerHTML = '<div id="chart9" class="block content" data-file-viewer-missing-capability="pptx-charts"></div>'
    expect(chartsOutcome(root, true)).toEqual({ charts: "settled", missing: ["pptx-charts"] })
    shadow.innerHTML = placeholder("chart9")
    expect(chartsOutcome(root, false).charts).toBe("pending")
  })

  test("非图表元素不算占位", () => {
    const root = document.createElement("div")
    root.innerHTML = '<div id="chartless" class="block"></div><div class="block content"></div>'
    expect(chartsOutcome(root, true)).toEqual({ charts: "settled", missing: [] })
  })
})

// ---- 真 Chromium + 真构建产物 ----

const fixture = () =>
  new Uint8Array(
    Buffer.from(fs.readFileSync(path.join(import.meta.dir, "fixtures/chart-deck.pptx.b64"), "utf8").replace(/\s+/g, ""), "base64"),
  )

describe("真宿主页(构建产物 + 生产 CSP):图表画出来,项目符号不再是 &", () => {
  let outDir: string
  let browser: Browser
  let server: ReturnType<typeof Bun.serve>
  beforeAll(async () => {
    outDir = await buildOfficePreview(PACKAGE_ROOT, fs.mkdtempSync(path.join(os.tmpdir(), "office-preview-build-")))
    const document = fixture()
    server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(request) {
        const rel = decodeURIComponent(new URL(request.url).pathname).replace(/^\/+/, "")
        const headers = { "Content-Security-Policy": OFFICE_PREVIEW_CSP, "X-Content-Type-Options": "nosniff" }
        if (rel === OFFICE_PREVIEW_DOCUMENT_PATH)
          return new Response(document, { headers: { ...headers, "Content-Type": "application/octet-stream" } })
        const name = rel.startsWith(`${OFFICE_PREVIEW_PREFIX}/`) ? rel.slice(OFFICE_PREVIEW_PREFIX.length + 1) : ""
        const mime = OFFICE_PREVIEW_ASSETS[name]
        if (!mime) return new Response(null, { status: 403 })
        return new Response(Bun.file(path.join(outDir, name)), { headers: { ...headers, "Content-Type": mime } })
      },
    })
    browser = await chromium.launch({
      executablePath:
        process.env.CHROMIUM_PATH ??
        (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : undefined),
    })
  }, 120_000)
  afterAll(async () => {
    await browser?.close()
    server?.stop(true)
    if (outDir) fs.rmSync(outDir, { recursive: true, force: true })
  })

  test("宿主页的 settled Promise 带回结局;两张图表都画成 SVG;项目符号是 •", async () => {
    const page = await browser.newPage({ viewport: { width: 1280, height: 900 } })
    const violations: string[] = []
    page.on("console", (message) => {
      if (/Content Security Policy/i.test(message.text())) violations.push(message.text())
    })
    try {
      await page.goto(new URL(`${OFFICE_PREVIEW_PREFIX}/host.html?kind=pptx`, server.url).href)
      const outcome = await page.evaluate(() => (window as unknown as { __codepuppyOfficeSettled: Promise<unknown> }).__codepuppyOfficeSettled)
      expect(outcome).toEqual({ status: "rendered", subtype: "pptx", detail: "3 slide(s)", charts: "settled", missing: [] })
      const charts = await page.evaluate(() =>
        [...document.querySelectorAll('div.block.content[id^="chart"]')].map((element) => ({
          svg: element.querySelector("svg") !== null,
          missing: element.getAttribute("data-file-viewer-missing-capability"),
        })),
      )
      expect(charts).toEqual([
        { svg: true, missing: null },
        { svg: true, missing: null },
      ])
      // billboard 只画 SVG,`fill:none` 在它自己的样式表里:不带样式表时折线被填成黑色多边形。
      const lineFills = await page.evaluate(() =>
        [...document.querySelectorAll("path.bb-line")].map((element) => getComputedStyle(element).fill),
      )
      expect(lineFills.length).toBeGreaterThan(0)
      expect(new Set(lineFills)).toEqual(new Set(["none"]))
      const bullet = await page.evaluate(() => {
        const text = [...document.querySelectorAll("*")].find(
          (element) => element.children.length === 0 && element.textContent?.trim() === "BULLET-ONE",
        )
        const paragraph = text?.closest("div, p, li")?.parentElement
        return paragraph?.textContent ?? null
      })
      expect(bullet).toContain("•")
      expect(bullet).not.toContain("&")
      expect(violations).toEqual([])
    } finally {
      await page.close()
    }
  }, 60_000)
})
