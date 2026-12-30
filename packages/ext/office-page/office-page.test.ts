// #1964 / #1977 / 231 页(design §4.12)—— Office 版式宿主页:构建期 worker 改写、图表能力同版自检、
// 图表样式表写进宿主页、图表落定判定。真 Chromium 跑真构建产物的端到端判据在 office-page.scenario.test.ts
// (它要本机装 Chrome 并现场打包,不进 PR 门的 integration 层)。

import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as path from "node:path"
import { assertPptxChartsPinned, OFFICE_WORKERS, patchPptxWorker, withChartStyles } from "../scripts/build-office-page"

const PACKAGE_ROOT = path.resolve(import.meta.dir, "..")
const REAL_WORKER = path.join(PACKAGE_ROOT, "node_modules/@file-viewer/pptx/dist/worker/pptx.worker.js")

/** 只取出项目符号函数来跑:与 worker 里那一段同形的最小源,改写后求值。 */
function bulletOf(source: string): (font: string, char: string) => string {
  return new Function(`${source};return bullet`)() as (font: string, char: string) => string
}
const BULLET = 'function bullet(e,t){switch(t){case"\\xA7":return"&#9632;";default:return"&#"+t.charCodeAt(0)+";"}}'

describe("pptx.worker.js 的 L1 构建期改写", () => {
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

  test("改写前的同一函数就是项目符号显示成 & 的缺陷(判据能失败)", () => {
    expect(bulletOf(BULLET)("Arial", "&#x2022;")).toBe("&#38;")
  })

  test("锚点零处或多处都让构建失败", () => {
    expect(() => patchPptxWorker("function bullet(e,t){return t}")).toThrow(/命中 0 处/)
    expect(() => patchPptxWorker(`${BULLET};${BULLET.replace("bullet", "other")}`)).toThrow(/命中 2 处/)
  })
})

describe("随包带的 worker", () => {
  test("每一份都是完整的:不再去找旁边没有随包的文件", () => {
    const asks = (from: string) => new Bun.Transpiler({ loader: "js" }).scanImports(fs.readFileSync(path.join(PACKAGE_ROOT, "node_modules", from), "utf8")).map((found) => found.path)
    for (const [from, to] of OFFICE_WORKERS) expect(asks(from), to).toEqual([])
    // 同一个包里还有一份同名的,只搬它就起不了(判据能失败)。
    expect(asks("@file-viewer/renderer-spreadsheet/dist/spreadsheet/worker/sheetjs/sheet.worker.js")).toEqual(["./parser.js"])
  })
})

describe("图表能力与 pptx 渲染库同版", () => {
  test("版本不等即构建失败;已装的两份相等", () => {
    expect(() => assertPptxChartsPinned("3.0.0", "3.3.7")).toThrow(/版本不等/)
    expect(() => assertPptxChartsPinned("3.0.0", "3.0.0")).not.toThrow()
    const version = (name: string) =>
      (JSON.parse(fs.readFileSync(path.join(PACKAGE_ROOT, "node_modules", name, "package.json"), "utf8")) as { version: string }).version
    expect(version("@file-viewer/capability-pptx-charts")).toBe(version("@file-viewer/pptx"))
  })
})

describe("图表样式表写进宿主页副本", () => {
  test("锚点 </head> 恰好一处时写在它之前;零处或多处构建失败", () => {
    const html = withChartStyles("<html><head><title>x</title></head><body></body></html>", ".bb path{fill:none}")
    expect(html).toContain('<style data-codepuppy-chart-styles>.bb path{fill:none}</style>')
    expect(html.indexOf("data-codepuppy-chart-styles")).toBeLessThan(html.indexOf("</head>"))
    expect(() => withChartStyles("<html><body></body></html>", "")).toThrow(/出现 0 次/)
    expect(() => withChartStyles("</head></head>", "")).toThrow(/出现 2 次/)
    expect(() => withChartStyles("<head></head>", "a{}</style><script>")).toThrow(/<\/style/)
  })
})

describe("图表落定判定(含 Shadow DOM)", () => {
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

// #1926(DESIGN-v033-shell-layout-a11y §4.6):宿主页的缩放入口 `__codepuppyOfficeZoom` 背后的控制器。
// 百分比模式先停自动适配:PPTX 查看器的 setZoom 按「当时的」fitScale 换算,而 fitScale 要到它自己那一帧 resize() 才更新,
// 所以栏宽变化后宿主排两帧再对同一值调 setZoom;DOCX 适合宽度用 CSS zoom(参与布局),百分比时把它置 1 交给页面缩放因子。
describe("#1926 宿主页缩放控制器", () => {
  let createOfficeZoom: typeof import("./zoom").createOfficeZoom
  let PptxViewer: typeof import("@file-viewer/pptx").PptxViewer
  let nextFrame = 0
  let queue: Array<{ id: number; run: () => void }> = []
  const cancelled = new Set<number>()
  let originalRaf: typeof window.requestAnimationFrame
  let originalCancel: typeof window.cancelAnimationFrame
  beforeAll(async () => {
    GlobalRegistrator.register()
    originalRaf = window.requestAnimationFrame
    originalCancel = window.cancelAnimationFrame
    // 帧由用例手动推进:一帧 = 把当时排着的回调各跑一次(回调里新排的留到下一帧)。
    window.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      const id = ++nextFrame
      queue.push({ id, run: () => cb(0) })
      return id
    }) as typeof window.requestAnimationFrame
    window.cancelAnimationFrame = ((id: number) => void cancelled.add(id)) as typeof window.cancelAnimationFrame
    ;({ createOfficeZoom } = await import("./zoom"))
    ;({ PptxViewer } = await import("@file-viewer/pptx"))
  })
  afterAll(() => {
    window.requestAnimationFrame = originalRaf
    window.cancelAnimationFrame = originalCancel
    GlobalRegistrator.unregister()
  })
  const runFrames = (count = 4) => {
    for (let i = 0; i < count; i++) {
      const due = queue
      queue = []
      for (const frame of due) if (!cancelled.has(frame.id)) frame.run()
    }
  }

  /** 真 PptxViewer(只建实例、不开 worker):缩放换算与 resize() 都是查看器自己的代码。幻灯片默认宽 960。 */
  function pptx(initialWidth: number, slideWidth = 960) {
    const target = document.createElement("div")
    document.body.append(target)
    let width = initialWidth
    Object.defineProperty(target, "clientWidth", { get: () => width, configurable: true })
    const viewer = new (PptxViewer as unknown as new (b: ArrayBuffer, t: HTMLElement, o: object) => import("@file-viewer/pptx").PptxViewer)(
      new ArrayBuffer(0),
      target,
      { fitMode: "contain", zoomPercent: 100 },
    )
    const internal = viewer as unknown as { slideSize: { width: number; height: number }; scheduleResize(): void }
    internal.slideSize = { width: slideWidth, height: (slideWidth * 9) / 16 }
    internal.scheduleResize()
    runFrames()
    /** 栏宽变化:查看器自己的 ResizeObserver 先排一帧 resize(),宿主的观察者随后收到同一次变化。 */
    const resizeTo = (next: number, host?: { resized(): void }) => {
      width = next
      internal.scheduleResize()
      host?.resized()
    }
    return { target, viewer, resizeTo }
  }

  test("pptx:选中的百分比在栏宽 833 → 384 → 833 之间始终是所选值(±1)", () => {
    const { target, viewer, resizeTo } = pptx(833)
    const zoom = createOfficeZoom({ subtype: "pptx", root: target, viewer })
    expect(zoom.apply({ kind: "percent", value: 100 })).toBe(true)
    runFrames()
    expect(viewer.zoomPercent).toBe(100)
    resizeTo(384, zoom)
    runFrames()
    expect(Math.abs(viewer.zoomPercent - 100)).toBeLessThanOrEqual(1)
    resizeTo(833, zoom)
    runFrames()
    expect(Math.abs(viewer.zoomPercent - 100)).toBeLessThanOrEqual(1)
  })

  test("对照:若在观察者回调里同步调 setZoom,用的是旧 fitScale,100% 会停在别的值(判据测得出这个坏)", () => {
    const { viewer, resizeTo } = pptx(833)
    void viewer.setZoom(100)
    runFrames()
    resizeTo(384, { resized: () => void viewer.setZoom(100) })
    runFrames()
    expect(Math.abs(viewer.zoomPercent - 100)).toBeGreaterThan(1)
  })

  test("pptx:回到适合宽度后跟随栏宽(384 → 40%,833 → 87%)", () => {
    const { target, viewer, resizeTo } = pptx(833)
    const zoom = createOfficeZoom({ subtype: "pptx", root: target, viewer })
    zoom.apply({ kind: "percent", value: 200 })
    runFrames()
    expect(zoom.apply({ kind: "fit-width" })).toBe(true)
    runFrames()
    expect(viewer.zoomPercent).toBe(87)
    resizeTo(384, zoom)
    runFrames()
    expect(viewer.zoomPercent).toBe(40)
  })

  // R1 审计(Codex + Gemini):查看器的 setZoom 先把入参夹到 [25, 300]、再把换算出的用户缩放夹到 600,两头都会漂。
  /** 实际画出来的缩放(查看器 resize() 写进 scaleBox 的宽度换算回来),不只看它自报的 zoomPercent。 */
  const renderedWidth = (viewer: unknown) => Number.parseFloat((viewer as { scaleBox: HTMLElement }).scaleBox.style.width)

  test("pptx:1920 宽的幻灯片在 400px 栏里回到适合宽度,再拖到 833px 仍正好铺满(不按入参下限 25% 换算成 120% 而溢出)", () => {
    const { target, viewer, resizeTo } = pptx(400, 1920)
    const zoom = createOfficeZoom({ subtype: "pptx", root: target, viewer })
    zoom.apply({ kind: "percent", value: 100 })
    runFrames()
    expect(zoom.apply({ kind: "fit-width" })).toBe(true)
    runFrames()
    resizeTo(833, zoom)
    runFrames()
    expect(viewer.zoomPercent).toBe(Math.round((833 / 1920) * 100))
    expect(renderedWidth(viewer)).toBeLessThanOrEqual(833)
  })

  test("pptx:200% 在 1280 宽的幻灯片上 833 → 384 → 833 始终是 200%(不被用户缩放上限 600 夹成 180%)", () => {
    const { target, viewer, resizeTo } = pptx(833, 1280)
    const zoom = createOfficeZoom({ subtype: "pptx", root: target, viewer })
    zoom.apply({ kind: "percent", value: 200 })
    runFrames()
    expect(viewer.zoomPercent).toBe(200)
    resizeTo(384, zoom)
    runFrames()
    expect(viewer.zoomPercent).toBe(200)
    // 查看器自己按 Math.ceil(幻灯片宽 × 缩放) 写宽,浮点会多出 1px;180% 时是 2304。
    expect(Math.abs(renderedWidth(viewer) - 2560)).toBeLessThanOrEqual(1)
    resizeTo(833, zoom)
    runFrames()
    expect(viewer.zoomPercent).toBe(200)
  })

  test("docx:适合宽度按可用宽缩页(不放大);百分比把这层缩放置 1,改宽也不再适配;回到适合宽度重新算", () => {
    const root = document.createElement("div")
    const page = document.createElement("section")
    page.style.width = "794px"
    root.append(page)
    document.body.append(root)
    let available = 397
    const zoom = createOfficeZoom({ subtype: "docx", root, viewportWidth: () => available })
    expect(zoom.apply({ kind: "fit-width" })).toBe(true)
    expect(root.style.zoom).toBe("0.5")
    available = 1200
    zoom.resized()
    expect(root.style.zoom).toBe("1")
    expect(zoom.apply({ kind: "percent", value: 150 })).toBe(true)
    available = 397
    zoom.resized()
    expect(root.style.zoom).toBe("1")
    zoom.apply({ kind: "fit-width" })
    expect(root.style.zoom).toBe("0.5")
  })

  test("xlsx 接受模式(画布不缩放,由页面缩放因子负责);认不出的形状不接受", () => {
    const root = document.createElement("div")
    const zoom = createOfficeZoom({ subtype: "xlsx", root })
    expect(zoom.apply({ kind: "percent", value: 150 })).toBe(true)
    expect(zoom.apply({ kind: "fit-width" })).toBe(true)
    expect(zoom.apply({ kind: "percent", value: 133 } as never)).toBe(false)
    expect(zoom.apply(null as never)).toBe(false)
  })
})
