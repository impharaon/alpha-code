// #1964 / #1977(design §4.12)—— Office 版式宿主页的端到端判据:现场打包**真构建产物**,在真 Chromium 里
// 用生产 CSP 装载一份带图表与字符引用项目符号的真 PPTX。需要本机 Chrome(或 CHROMIUM_PATH),故在 scenario 层。
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { chromium, type Browser } from "playwright-core"
import { buildOfficePreview } from "../../scripts/build-office-preview"
import { OFFICE_PREVIEW_ASSETS, OFFICE_PREVIEW_CSP, OFFICE_PREVIEW_DOCUMENT_PATH, OFFICE_PREVIEW_PREFIX } from "../shared/office-preview"

const PACKAGE_ROOT = path.resolve(import.meta.dir, "../..")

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
