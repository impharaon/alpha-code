// #1964 / #1977(design §4.12)—— Office 版式宿主页的端到端判据:现场打包**真构建产物**,在真 Chromium 里
// 用生产 CSP 装载一份带图表与字符引用项目符号的真 PPTX。需要本机 Chrome(或 CHROMIUM_PATH),故在 scenario 层。
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { BlobReader, Uint8ArrayReader, Uint8ArrayWriter, ZipReader, ZipWriter } from "@zip.js/zip.js"
import { chromium, type Browser } from "playwright-core"
import { buildOfficePage } from "../scripts/build-office-page"
import { OFFICE_PREVIEW_ASSETS, OFFICE_PREVIEW_DOCUMENT_PATH, OFFICE_PREVIEW_PREFIX, officePreviewCsp } from "./wire"

const fixture = () =>
  new Uint8Array(
    Buffer.from(fs.readFileSync(path.join(import.meta.dir, "fixtures/chart-deck.pptx.b64"), "utf8").replace(/\s+/g, ""), "base64"),
  )

/** 仓里那份真工作簿,多带一个用不到的条目,凑到渲染库改用 worker 的大小(1 MB)。 */
async function largeWorkbook() {
  const source = new ZipReader(new BlobReader(Bun.file(path.join(import.meta.dir, "../test-fixtures/office-excel/cache-original.xlsx"))))
  const written = new ZipWriter(new Uint8ArrayWriter())
  for (const entry of await source.getEntries())
    if (!entry.directory) await written.add(entry.filename, new Uint8ArrayReader(await entry.getData!(new Uint8ArrayWriter())))
  // 大小写在条目开头,和 Excel 写的一样:渲染库读不了「不压缩、大小写在数据后面」的条目,这里要看的不是那个。
  await written.add("padding.bin", new Uint8ArrayReader(new Uint8Array(1024 * 1024)), { level: 0, dataDescriptor: false })
  return written.close()
}

describe("真宿主页(构建产物 + 生产 CSP):图表画出来,项目符号不再是 &", () => {
  let outDir: string
  /** 页面此刻取到的文档,与它向这里要过的每个地址。 */
  let opened: Uint8Array
  /** 表格的 worker 是一份能装载、却什么都不做的空脚本。 */
  let isSilent = false
  const asked: string[] = []
  let browser: Browser
  let server: ReturnType<typeof Bun.serve>
  beforeAll(async () => {
    outDir = await buildOfficePage(fs.mkdtempSync(path.join(os.tmpdir(), "office-page-build-")))
    opened = fixture()
    server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(request) {
        const rel = decodeURIComponent(new URL(request.url).pathname).replace(/^\/+/, "")
        asked.push(rel)
        const headers = { "Content-Security-Policy": officePreviewCsp("codepuppy-preview"), "X-Content-Type-Options": "nosniff" }
        if (rel === OFFICE_PREVIEW_DOCUMENT_PATH)
          return new Response(opened as BodyInit, { headers: { ...headers, "Content-Type": "application/octet-stream" } })
        const name = rel.startsWith(`${OFFICE_PREVIEW_PREFIX}/`) ? rel.slice(OFFICE_PREVIEW_PREFIX.length + 1) : ""
        const mime = OFFICE_PREVIEW_ASSETS[name]
        if (!mime) return new Response(null, { status: 403 })
        if (isSilent && name === "sheet.worker.js") return new Response("", { headers: { ...headers, "Content-Type": mime } })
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

  /** 打开 1 MB 以上的那份工作簿:页面的结局、画到表面上的字,与渲染库和宿主页说过的「没用成 worker」。 */
  async function openLarge() {
    opened = await largeWorkbook()
    expect(opened.byteLength).toBeGreaterThan(1024 * 1024)
    const page = await browser.newPage({ viewport: { width: 1280, height: 900 } })
    const fellBack: string[] = []
    page.on("console", (message) => {
      if (message.text().startsWith("[file-viewer]")) fellBack.push(message.text())
    })
    // 单元格只画在画布上,没有对应的元素:记下画过的每个字。
    await page.addInitScript(() => {
      const drawn: string[] = ((window as unknown as { drawn: string[] }).drawn = [])
      const fillText = CanvasRenderingContext2D.prototype.fillText
      CanvasRenderingContext2D.prototype.fillText = function (text, ...place) {
        drawn.push(text)
        return fillText.call(this, text, ...place)
      }
    })
    asked.length = 0
    try {
      await page.goto(new URL(`${OFFICE_PREVIEW_PREFIX}/host.html?kind=xlsx`, server.url).href)
      const outcome = await page.evaluate(() => (window as unknown as { __codepuppyOfficeSettled: Promise<unknown> }).__codepuppyOfficeSettled)
      // 表格把画推到下一帧。等不到就照样往下走,由下面的比对说出表面上有什么。
      await page.waitForFunction((cells) => cells.every((cell) => (window as unknown as { drawn: string[] }).drawn.includes(cell)), CELLS, { timeout: 5_000 }).catch(() => {})
      return { outcome, fellBack, drawn: await page.evaluate(() => (window as unknown as { drawn: string[] }).drawn) }
    } finally {
      await page.close()
    }
  }
  /** 那份工作簿第一张表最前面几格。空表面上一格也没有。 */
  const CELLS = ["Region", "Sales", "West", "200", "North", "199"]
  const RENDERED = { status: "rendered", subtype: "xlsx", detail: "workbook", charts: "settled", missing: [] }

  test("1 MB 起的工作簿在自己的 worker 里解析,不退回页面里,单元格画了出来", async () => {
    const { outcome, fellBack, drawn } = await openLarge()
    expect(outcome).toEqual(RENDERED)
    expect(drawn).toEqual(expect.arrayContaining(CELLS))
    expect(asked).toContain(`${OFFICE_PREVIEW_PREFIX}/sheet.worker.js`)
    expect(fellBack).toEqual([])
  }, 60_000)

  test("表格的 worker 一声不响时改在页面里解析,单元格照样画出来,只画一张表", async () => {
    isSilent = true
    try {
      const { outcome, fellBack, drawn } = await openLarge()
      expect(outcome).toEqual(RENDERED)
      expect(drawn).toEqual(expect.arrayContaining(CELLS))
      expect(asked.filter((address) => address === `${OFFICE_PREVIEW_PREFIX}/sheet.worker.js`)).toHaveLength(1)
      expect(fellBack).toEqual(["[file-viewer] sheet.worker.js 没有回答,改在页面里解析。"])
    } finally {
      isSilent = false
    }
  }, 60_000)
})
