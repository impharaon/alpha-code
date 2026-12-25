// 会话三块界面的真组件用例(spec AC-05～AC-09、AC-14):时间线富块、右栏唯一预览、输入框上方的停靠区。
// 用 babel-preset-solid 编译真实组件,在 happy-dom 里挂载,只断言用户看得到、读屏读得到、点得到的结果。
// 独立进程运行(mock.module("solid-js") 会污染同进程其它文件),宿主见 src/renderer/subprocess-cases.test.ts。
//
// 反向验证(实测):把注册表里「内容没变的岛不重挂」的身份比较去掉,或让岛的 hash 带上围栏后面并进来的空行
// (markdown-stream 修复前的样子)⇒「流式追加不重挂」那条转红;坏格式时把原文也收起来 ⇒「坏格式」那条转红;
// 预览历史打开新来源时不截掉前进段 ⇒「三个常驻页签……前后可翻」那条转红;关闭预览时先移页签再切页 ⇒ 同一条转红。
// 流程图排版结果回来时不核对岛是否还活着 ⇒「旧结果晚到也不写回」那条转红。真排版器与 SVG 净化另在真 Chrome 里验过
// (happy-dom 下 DOMPurify 会清空 SVG),见计划 Slice 3B 证明。
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)
const { createComponent, createSignal } = solid
const { render } = solidWeb

Bun.plugin({
  name: "session-preview-surfaces-tests",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

// 预览里只会碰到的 IPC:工作区文件读不到(断言的是预览位置与历史,不是查看器本身)。
;(window as unknown as { api: unknown }).api = {
  workspaceFile: {
    openRead: async () => ({ ok: false, code: "not-found" }),
    readChunk: async () => ({ ok: false, code: "not-found" }),
    closeRead: async () => {},
    openExternal: async () => ({ ok: true }),
    reveal: async () => ({ ok: true }),
    saveCopy: async () => ({ ok: true }),
    stat: async () => [],
  },
  railPreview: {
    open: async () => ({ ok: false, code: "not-found" }),
    close: async () => ({ ok: true }),
    status: async () => ({ ok: false, reason: "x" }),
    onClosed: () => () => {},
    // #1936 / #1964:状态推送与 PPTX 高保真入口(原生载体组件订阅它们)。
    onStatusChanged: () => () => {},
    plan: async () => ({ engine: "native", reason: "runtime-not-ready" }),
    openHighFidelity: async () => ({ ok: false, code: "runtime-not-ready" }),
  },
  nativeView: { place: async () => ({ ok: true }) },
  openLink: () => {},
}

const timeline = await import("../src/renderer/features/timeline/index")
const { fakeEngine, fakeEngineServer, EngineProviders } = await import("./fake-engine.fixture")
const { PermissionWatcher } = await import("../src/renderer/codepuppy-ui/permission-watcher")
const preview = await import("../src/renderer/features/preview/index")
const { modalPresent } = await import("../src/renderer/codepuppy-ui/modal-presence")
const dock = await import("../src/renderer/features/session-dock/index")
const inspector = await import("../src/renderer/services/session-inspector")
type PreviewSource = import("../src/renderer/features/preview/preview-history").PreviewSource

let host: HTMLDivElement
let dispose: (() => void) | undefined
const flush = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms))
const mount = (view: () => unknown) => {
  dispose = render(view as () => Element, host)
}
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, " ").trim() ?? ""
const click = (node: Element | null | undefined) => (node as HTMLElement).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
const byText = (selector: string, label: string) => [...host.querySelectorAll(selector)].find((node) => text(node) === label)
const byLabel = (label: string) => host.querySelector(`[aria-label='${label}']`)
/** #1994:文件页签的工作区文件是 32px 树行(按显示的名字找)。 */
const treeRow = (name: string) => [...host.querySelectorAll<HTMLElement>("[role='tree'] [role='treeitem']")].find((row) => text(row.querySelector(".grow")) === name)
const treeRows = () => [...host.querySelectorAll("[role='tree'] [role='treeitem'] .grow")].map((node) => text(node))
/** 点一下链接,返回事件到达文档时是否已被阻止(= 窗口不会导航);测试自己随后阻止,happy-dom 不真的跳走。 */
const prevented = (anchor: Element | null | undefined) => {
  let seen = false
  const watch = (event: Event) => {
    seen = event.defaultPrevented
    event.preventDefault()
  }
  document.addEventListener("click", watch)
  ;(anchor as HTMLElement).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
  document.removeEventListener("click", watch)
  return seen
}
const anchorOf = (label: string) => [...host.querySelectorAll("a")].find((node) => text(node) === label)
const linkHints = () => [...host.querySelectorAll("[role='status']")].map((node) => text(node))
const OUTSIDE_HINT = "这个链接指向的文件不在当前项目里"

beforeEach(() => {
  host = document.createElement("div")
  document.body.appendChild(host)
})
afterEach(() => {
  dispose?.()
  dispose = undefined
  host.remove()
  document.body.innerHTML = ""
})

const CHART = '```chart\n{"type":"bar","title":"各地区毛利率","labels":["7 月","8 月"],"series":[{"name":"华东","values":[39.6,38.9]}],"unit":"%"}\n```'
const TABLE = '```datatable\n{"columns":[{"key":"region","label":"地区"},{"key":"rev","label":"营收","align":"right"}],"rows":[{"region":"华东","rev":4836},{"region":"西南","rev":1848},{"region":"华南","rev":3112}]}\n```'
const CALLOUT = "```callout warning 9 月退款率升到 3.8%\n集中在**两款新品**。\n```"
const MATH = "```math\n\\Delta m = \\sum_i w_i m_i\n```"
const owner = { workspace: { serverKey: "local", directory: "/p" }, sessionID: "s1", messageID: "m1" }

describe("时间线富块", () => {
  test("图表、数据表、提示、公式都在回答里直接可读;行内公式也排好", () => {
    mount(() => timeline.RichMarkdown({ text: ["毛利率 $m = (R - C) / R$。", CHART, TABLE, CALLOUT, MATH].join("\n\n") }))
    expect(host.querySelectorAll("[data-rich-state='ready']").length).toBe(4)
    expect(host.querySelector("svg[role='img']")?.getAttribute("aria-label")).toBe("各地区毛利率")
    expect(host.querySelector("table")).not.toBeNull()
    expect(text(host.querySelector(".ui-callout.warning"))).toBe("9 月退款率升到 3.8%集中在两款新品。")
    expect(host.querySelector(".ui-math-block .katex")).not.toBeNull()
    expect(host.querySelector(".md-block .ui-math[data-math='inline'] .katex")).not.toBeNull()
    // 渲染成功的岛把兜底原文收起来
    expect((host.querySelector("[data-rich-state='ready'] > pre.md-code") as HTMLElement).hidden).toBe(true)
  })

  // #timeline-rich-blocks:图表上方是关键数字(每个系列的最新值 + 比上一个点 ↗/↘ 多少),色块与名字兼作图例;标题栏有图表
  // 图标与「下载数据」,下载的是图背后的那张表。v0.3.4:图上方只有图例,标题栏是流程图图标,没有下载。
  test("图表:关键数字带涨跌,标题栏能下载图背后的数据", () => {
    const exported: Array<{ content: string; name: string }> = []
    const chart = '```chart\n{"type":"bar","title":"各地区毛利率","labels":["7 月","8 月","9 月"],"series":[{"name":"华东","values":[39.6,38.9,38.2]},{"name":"西南","values":[41.8,43.6,45]}],"unit":"%"}\n```'
    mount(() => timeline.RichMarkdown({ text: chart, onExportCsv: (content: string, name: string) => void exported.push({ content, name }) }))
    const kpis = [...host.querySelectorAll(".ui-chart-kpis .ui-kpi")].map((kpi) => ({
      name: text(kpi.querySelector(".k")),
      value: text(kpi.querySelector(".v")),
      change: kpi.querySelector(".dt") ? { dir: kpi.querySelector(".dt")!.classList.contains("up") ? "up" : "down", text: text(kpi.querySelector(".dt")) } : null,
    }))
    expect(kpis).toEqual([
      { name: "华东", value: "38.2%", change: { dir: "down", text: "0.7" } },
      { name: "西南", value: "45%", change: { dir: "up", text: "1.4" } },
    ])
    expect(host.querySelector(".ui-legend"), "关键数字已经是图例,不该再画一份").toBeNull()
    const frame = host.querySelector("figure.ui-diagram")!
    click(frame.querySelector("button[aria-label='下载数据']"))
    expect(exported).toHaveLength(1)
    expect(exported[0]!.name).toBe("各地区毛利率.csv")
    expect(exported[0]!.content.replace(/^\uFEFF/, "").trim().split(/\r?\n/)).toEqual(["项目,华东,西南", "7 月,39.6,41.8", "8 月,38.9,43.6", "9 月,38.2,45"])
  })

  test("坏格式只影响那一块:原文保持可见并说明原因,前后的回答照常显示", async () => {
    mount(() => timeline.RichMarkdown({ text: ["前面一段。", "```chart\n{not json\n```", "```mermaid\n这不是流程图\n```", "后面一段。"].join("\n\n") }))
    const mermaidIsland = host.querySelector("[data-island^='mermaid:']") as HTMLElement
    // 排版是异步的:排好之前原文照常可见
    expect(mermaidIsland.dataset.richState).toBe("pending")
    expect(text(mermaidIsland)).toContain("这不是流程图")
    for (let i = 0; i < 1_200 && mermaidIsland.dataset.richState === "pending"; i++) await flush(25)
    const broken = [...host.querySelectorAll("[data-rich-state='error']")] as HTMLElement[]
    expect(broken.length).toBe(2)
    expect((broken[0]!.querySelector("pre.md-code") as HTMLElement).hidden).toBe(false)
    expect(text(broken[0])).toContain("{not json")
    expect(text(broken[0])).toContain("不是合法的 JSON")
    expect((broken[1]!.querySelector("pre.md-code") as HTMLElement).hidden).toBe(false)
    expect(text(broken[1])).toContain("这不是流程图")
    expect(text(broken[1])).toContain("流程图无法显示")
    expect(text(broken[1])).toContain("流程图语法有误")
    // 排版器不在 body 上留临时节点
    expect(document.querySelector("[id^='dcp-mermaid-'], [id^='cp-mermaid-']")).toBeNull()
    expect(text(host)).toContain("前面一段。")
    expect(text(host)).toContain("后面一段。")
  })

  test("合法流程图排成净化后的 SVG,放进可缩放的图示外框(主题随界面)", async () => {
    const calls: string[] = []
    const renderMermaid = async (source: string, theme: string) => {
      calls.push(`${theme}:${source.trim()}`)
      // 净化本身在真 Chrome 里验(happy-dom 下 DOMPurify 会把 SVG 整个清空),这里给已净化的结果
      return { ok: true as const, svg: '<svg xmlns="http://www.w3.org/2000/svg"><g class="node"><rect width="10" height="10"/><text>开始</text></g></svg>' }
    }
    mount(() => timeline.RichMarkdown({ text: "```mermaid\nflowchart TD\n  A[开始] --> B[结束]\n```", renderMermaid, mermaidTheme: () => "dark" }))
    await flush(10)
    expect(calls).toEqual(["dark:flowchart TD\n  A[开始] --> B[结束]"])
    const ready = host.querySelector("[data-island^='mermaid:'][data-rich-state='ready']") as HTMLElement
    expect(ready).not.toBeNull()
    expect((ready.querySelector("pre.md-code") as HTMLElement).hidden).toBe(true)
    const figure = ready.querySelector("figure.ui-diagram")
    expect(figure?.getAttribute("aria-label")).toBe("流程图")
    const svg = ready.querySelector(".rich-mermaid svg")
    expect(svg).not.toBeNull()
    expect(svg?.querySelector("rect")).not.toBeNull()
    expect(byLabel("放大")).not.toBeNull()
  })

  test("排好之前流程图内容变了:旧结果晚到也不写回,只显示新内容的结果", async () => {
    let release!: () => void
    const gate = new Promise<void>((resolve) => (release = resolve))
    const renderMermaid = async (source: string) => {
      await gate
      return source.includes("结束")
        ? { ok: true as const, svg: '<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"/></svg>' }
        : { ok: false as const, error: "流程图语法有误:第 2 行" }
    }
    const [value, setValue] = createSignal("```mermaid\nflowchart TD\n  A[开始] --> B[结束]\n```")
    mount(() => timeline.RichMarkdown({ get text() { return value() }, renderMermaid }))
    setValue("```mermaid\nflowchart TD\n  A[开始] -->\n```")
    release()
    await flush(10)
    const island = host.querySelector("[data-island^='mermaid:']") as HTMLElement
    expect(island.dataset.richState).toBe("error")
    expect(host.querySelectorAll(".rich-island").length).toBe(1)
    expect(host.querySelector(".rich-mermaid svg")).toBeNull()
    // 旧结果若写回会把原文收起来;这里原文必须仍可见
    expect((island.querySelector("pre.md-code") as HTMLElement).hidden).toBe(false)
    expect(text(island)).toContain("流程图语法有误:第 2 行")
  })

  test("流式追加时内容没变的岛不重挂;岛的内容变了就换成新的一份", () => {
    const [value, setValue] = createSignal(`开头\n\n${CHART}`)
    mount(() => timeline.RichMarkdown({ get text() { return value() }, streaming: true }))
    const island = host.querySelector(".rich-island")
    expect(island).not.toBeNull()
    setValue(`开头\n\n${CHART}\n\n接着写的一段`)
    expect(host.querySelector(".rich-island")).toBe(island)
    expect(text(host)).toContain("接着写的一段")
    setValue(`开头\n\n${CHART.replace("38.9", "41.2")}\n\n接着写的一段`)
    expect(host.querySelectorAll(".rich-island").length).toBe(1)
    expect(host.querySelector(".rich-island")).not.toBe(island)
  })

  test("数据表可排序、可导出 CSV、可展开到预览(快照带来源)", () => {
    const exported: string[] = []
    const expanded: unknown[] = []
    mount(() =>
      timeline.RichMarkdown({
        text: TABLE,
        owner: () => owner,
        onExpand: (snapshot: unknown) => void expanded.push(snapshot),
        onExportCsv: (content: string) => void exported.push(content),
      }),
    )
    const cells = () => [...host.querySelectorAll("tbody tr td:first-child")].map((node) => text(node))
    expect(cells()).toEqual(["华东", "西南", "华南"])
    click(byText("th .ui-th-btn", "营收"))
    expect(cells()).toEqual(["西南", "华南", "华东"])
    expect(host.querySelector("th.is-sorted")?.getAttribute("aria-sort")).toBe("ascending")
    click(byLabel("导出 CSV"))
    expect(exported[0]).toContain("地区,营收")
    click(byLabel("在预览中打开"))
    expect(expanded).toEqual([{ kind: "RichBlockSnapshot", ...owner, blockKey: "b0", contentHash: expect.any(String), markdown: expect.stringContaining('"columns"') }])
  })

  test("没给导出去处的数据表(时间线正文、展开的快照)也有「导出 CSV」,存成本机文件", async () => {
    const downloads: Array<{ name: string; content: string }> = []
    const createURL = URL.createObjectURL
    const revokeURL = URL.revokeObjectURL
    const anchorClick = HTMLAnchorElement.prototype.click
    const blobs = new Map<string, Blob>()
    URL.createObjectURL = (blob: Blob) => {
      const url = `blob:test/${blobs.size}`
      blobs.set(url, blob)
      return url
    }
    URL.revokeObjectURL = () => {}
    let pending: Promise<void> | undefined
    HTMLAnchorElement.prototype.click = function (this: HTMLAnchorElement) {
      const name = this.download
      pending = blobs.get(this.getAttribute("href")!)!.text().then((content) => void downloads.push({ name, content }))
    }
    try {
      mount(() => timeline.RichMarkdown({ text: TABLE }))
      click(byLabel("导出 CSV"))
      await pending
      expect(downloads).toHaveLength(1)
      expect(downloads[0]!.name).toBe("数据表.csv")
      expect(downloads[0]!.content).toContain("地区,营收")
    } finally {
      URL.createObjectURL = createURL
      URL.revokeObjectURL = revokeURL
      HTMLAnchorElement.prototype.click = anchorClick
    }
  })

  test("记住的高度在重新挂载时先占位,读者正在看的位置不跳", () => {
    const heights = timeline.createHeightCache()
    mount(() => timeline.RichMarkdown({ text: CHART, heights, layoutKey: () => "w20" }))
    const island = host.querySelector("[data-island]") as HTMLElement
    const hash = island.dataset.island!.split(":")[1]!
    dispose?.()
    heights.set({ contentHash: hash, layoutKey: "w20" }, 321)
    mount(() => timeline.RichMarkdown({ text: CHART, heights, layoutKey: () => "w20" }))
    expect((host.querySelector("[data-island]") as HTMLElement).style.minHeight).toBe("321px")
  })

  test("[mm:ss] 成为跳转点,点了跳到对应秒数;代码里的不算", () => {
    const seeks: number[] = []
    mount(() => timeline.RichMarkdown({ text: "讲到报价在 [03:12],结论在 [1:02:03]。命令 `[00:10]` 不跳。", onSeekMedia: (seconds: number) => void seeks.push(seconds) }))
    const links = [...host.querySelectorAll("a[data-seek]")]
    expect(links.map((link) => link.getAttribute("aria-label"))).toEqual(["跳到 3:12", "跳到 1:02:03"])
    click(links[0])
    expect(seeks).toEqual([192])
    expect(host.querySelector("code a[data-seek]")).toBeNull()
  })

  test("#1921 正文链接:工作区里的文件交给预览打开;锚点、越界、项目外都不导航,越界的说一句;邮件交给系统,网址交给全局外开", () => {
    const opened: string[] = []
    const sent: string[] = []
    const api = (window as unknown as { api: Record<string, unknown> }).api
    const openLink = api.openLink
    api.openLink = (url: string) => void sent.push(url)
    try {
      mount(() =>
        timeline.RichMarkdown({
          text: "[相对](./docs/a.md) [绝对](/p/out/b%20c.md?x=1#top) [越界](../etc/passwd) [项目外](/etc/hosts) [锚点](#top) [邮件](mailto:hi@example.com) [网址](https://example.com/a)",
          links: { directory: "/p", onOpenWorkspaceFile: (relPath: string) => void opened.push(relPath) },
        }),
      )
      expect(prevented(anchorOf("相对"))).toBe(true)
      expect(prevented(anchorOf("绝对"))).toBe(true)
      expect(opened).toEqual(["docs/a.md", "out/b c.md"])
      expect(linkHints()).toEqual([])
      expect(prevented(anchorOf("越界"))).toBe(true)
      expect(linkHints()).toEqual([OUTSIDE_HINT])
      expect(prevented(anchorOf("项目外"))).toBe(true)
      expect(linkHints()).toEqual([OUTSIDE_HINT])
      expect(prevented(anchorOf("锚点"))).toBe(true)
      expect(prevented(anchorOf("邮件"))).toBe(true)
      expect(sent).toEqual(["mailto:hi@example.com"])
      expect(prevented(anchorOf("网址"))).toBe(false)
      expect(opened).toEqual(["docs/a.md", "out/b c.md"])
    } finally {
      api.openLink = openLink
    }
    // 没给打开去处(没有工作区的地方):照样不让窗口导航,只说一句。
    dispose?.()
    mount(() => timeline.RichMarkdown({ text: "[相对](docs/a.md)" }))
    expect(prevented(anchorOf("相对"))).toBe(true)
    expect(linkHints()).toEqual([OUTSIDE_HINT])
  })

  test("#1921 R1 正文链接:伪造的外开标记不算数、缺 // 的 http: 不当网址;file:// 指向项目里的文件同样在预览打开", () => {
    const opened: string[] = []
    mount(() =>
      timeline.RichMarkdown({
        text: '前言 <a class="external-link" href="docs/a.md">伪装</a> [半截](http:report.md) [文件](file:///p/docs/b.md)',
        links: { directory: "/p", onOpenWorkspaceFile: (relPath: string) => void opened.push(relPath) },
      }),
    )
    const forged = anchorOf("伪装")!
    expect(prevented(forged)).toBe(true)
    // 本处处理了的链接不再留外开标记,全局外开不会再碰它。
    expect(forged.classList.contains("external-link")).toBe(false)
    expect(prevented(anchorOf("半截"))).toBe(true)
    expect(linkHints()).toEqual([OUTSIDE_HINT])
    expect(prevented(anchorOf("文件"))).toBe(true)
    expect(opened).toEqual(["docs/a.md", "docs/b.md"])
  })
})

const ws = { serverKey: "local", directory: "/p" }
const snapshot = (kind: string, body: string): PreviewSource => ({ kind: "RichBlockSnapshot", workspace: ws, sessionID: "s1", messageID: "m1", blockKey: kind, contentHash: kind, markdown: `\`\`\`${kind}\n${body}\n\`\`\`\n` })

describe("右栏唯一预览", () => {
  // #1994 design §4.7:页签下方直接是正文 —— 没有历史行、文件名行与缩放条;前后切换在页签栏的「⋯」里,只在预览页签激活时出现。
  test("三个常驻页签;打开内容才出现一个预览页签,继续打开就地替换,前后在页签栏「⋯」里翻,关闭后回到文件", async () => {
    const store = preview.createPreviewStore()
    mount(() =>
      preview.SessionRightRail({
        store,
        review: () => "审查正文",
        terminal: () => "终端正文",
        files: { workspace: ws, sessionID: "s1", listDir: async () => [] },
      }),
    )
    const tabs = () => [...host.querySelectorAll("[role='tab']")].map((tab) => text(tab))
    expect(tabs()).toEqual(["审查", "文件", "终端"])
    store.open(snapshot("chart", '{"type":"bar","labels":["a"],"series":[{"name":"x","values":[1]}]}'))
    await flush()
    expect(tabs()).toEqual(["审查", "文件", "终端", "图表"])
    expect(host.querySelector("[role='tabpanel'] svg[role='img']")).not.toBeNull()
    store.open(snapshot("callout", "注意"))
    await flush()
    expect(tabs()).toEqual(["审查", "文件", "终端", "提示"])
    // 正文上方没有历史行、标题行与工具条。
    expect(host.querySelector(".pv-history, .ui-preview .ui-frame-bar, [aria-label='上一个预览']")).toBeNull()
    const press = (node: Element | null | undefined) => {
      node!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      node!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      click(node)
    }
    const menuItems = async () => {
      press(host.querySelector(".ui-tabs-acts [aria-label='文件操作']"))
      await flush(10)
      return [...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")]
    }
    // 菜单向下压在预览正文上:开着时按强模态上报,原生视图(PDF / HTML / Office)让开;关上即撤回。
    expect(modalPresent()).toBe(false)
    let items = await menuItems()
    expect(items.map((item) => text(item))).toEqual(["上一个文件", "下一个文件没有下一个文件"])
    expect(modalPresent()).toBe(true)
    press(items[0])
    await flush(10)
    expect(tabs().at(-1)).toBe("图表")
    expect(modalPresent()).toBe(false)
    store.open(snapshot("math", "x^2"))
    await flush()
    expect(store.history().entries.length).toBe(2)
    items = await menuItems()
    expect(items[1]?.getAttribute("aria-disabled")).toBe("true")
    expect(modalPresent()).toBe(true)
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))
    await flush(10)
    expect(modalPresent()).toBe(false)
    // 开着时切走页签:菜单随页签栏卸掉,上报一并撤回。
    await menuItems()
    expect(modalPresent()).toBe(true)
    store.selectTab("files")
    await flush(10)
    expect(modalPresent()).toBe(false)
    store.selectTab("preview")
    await flush()
    click(byLabel("关闭 公式"))
    await flush()
    expect(tabs()).toEqual(["审查", "文件", "终端"])
    expect(store.tab()).toBe("files")
    // 不在预览页签时页签栏没有「⋯」。
    expect(host.querySelector(".ui-tabs-acts [aria-label='文件操作']")).toBeNull()
  })

  // d906d5e2ab:页签对象若随角标 / 运行点 / 预览标题重建,<For> 会把页签正文卸载重挂;终端正文一挂载就登记运行
  // 发布者,运行点又变 —— 生产里点「终端」即同步死循环。这里不复现循环,只钉「就地更新、正文不重挂」,回退即干净转红。
  test("角标、运行点、预览标题就地更新,当前页签的正文不卸载重挂", async () => {
    const store = preview.createPreviewStore()
    const [reviewCount, setReviewCount] = createSignal<number | undefined>(undefined)
    const [terminalActive, setTerminalActive] = createSignal(false)
    let terminalMounts = 0
    mount(() =>
      preview.SessionRightRail({
        store,
        reviewCount,
        terminalActive,
        review: () => "审查正文",
        terminal: () => {
          terminalMounts++
          return "终端正文"
        },
        files: { workspace: ws, sessionID: "s1", listDir: async () => [] },
      }),
    )
    store.selectTab("terminal")
    await flush()
    // 当前页签的面板(Kobalte 可能同时留着别的面板):跟着选中页签的 aria-controls 找。
    const panel = () => {
      const id = host.querySelector("[role='tab'][aria-selected='true']")?.getAttribute("aria-controls")
      return id ? document.getElementById(id) : null
    }
    const terminalPanel = panel()
    expect(text(terminalPanel)).toBe("终端正文")
    expect(terminalMounts).toBe(1)
    const tab = (label: string) => [...host.querySelectorAll("[role='tab']")].find((node) => text(node).startsWith(label))!
    const badge = () => tab("审查").querySelector(".ui-badge.count")
    const dot = () => tab("终端").querySelector("[aria-label='运行中']")

    setReviewCount(3)
    setTerminalActive(true)
    await flush()
    expect(text(badge())).toBe("3")
    expect(dot()).not.toBeNull()
    setReviewCount(0)
    setTerminalActive(false)
    await flush()
    expect(badge()).toBeNull()
    expect(dot()).toBeNull()
    // 比身份用布尔:元素不等时深比对会打印整棵 happy-dom 树,回退时要快速干净地红。
    expect(panel() === terminalPanel).toBe(true)
    expect(terminalMounts).toBe(1)

    // 预览标题换了(就地替换内容),预览页签本身与它的面板不重建。
    store.open(snapshot("chart", '{"type":"bar","labels":["a"],"series":[{"name":"x","values":[1]}]}'))
    await flush()
    const previewTab = tab("图表")
    const previewPanel = panel()
    store.open(snapshot("callout", "注意"))
    await flush()
    expect(tab("提示") === previewTab).toBe(true)
    expect(panel() === previewPanel).toBe(true)
  })

  test("文件页签:全部 = 工作区逐层浏览,点文件在预览位置打开;本次产出是另一个视图", async () => {
    const store = preview.createPreviewStore()
    const listed: string[] = []
    const listDir = async (sub: string) => {
      listed.push(sub)
      return sub === ""
        ? [
            { name: "README.md", path: "README.md", absolute: "/p/README.md", type: "file" as const, ignored: false },
            { name: "docs", path: "docs", absolute: "/p/docs", type: "directory" as const, ignored: false },
            { name: "node_modules", path: "node_modules", absolute: "/p/node_modules", type: "directory" as const, ignored: true },
          ]
        : [{ name: "a.md", path: "docs/a.md", absolute: "/p/docs/a.md", type: "file" as const, ignored: false }]
    }
    mount(() => preview.FilesPanel({ workspace: ws, sessionID: "s1", listDir, onOpen: store.open }))
    await flush()
    const rows = treeRows
    expect(rows()).toEqual(["docs", "README.md"])
    // #1994 design §4.7:32px 树行,↑ / ↓ 在行间移动焦点(只有焦点所在的行在 Tab 序里),回车打开。
    expect(host.querySelector("[role='tree']")?.classList.contains("ui-filelist")).toBe(true)
    treeRow("docs")!.focus()
    treeRow("docs")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }))
    await flush()
    expect(document.activeElement).toBe(treeRow("README.md")!)
    expect([treeRow("docs")!.tabIndex, treeRow("README.md")!.tabIndex]).toEqual([-1, 0])
    treeRow("README.md")!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }))
    await flush()
    expect(document.activeElement).toBe(treeRow("docs")!)
    click(treeRow("docs"))
    await flush()
    expect(listed).toEqual(["", "docs"])
    expect(rows()).toEqual(["a.md"])
    treeRow("a.md")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))
    expect(store.history().entries).toEqual([{ kind: "WorkspaceFile", workspace: ws, relPath: "docs/a.md" }])
    expect([...host.querySelectorAll("[role='radio'], .ui-seg-item")].map((node) => text(node))).toEqual(["全部", "本次产出"])
  })

  test("#1929 右栏页签铺满高度:页签根由设计系统的 Tabs.fill 撑开,面板是它的直接子元素(终端的 100% 高度有了确定的参照)", async () => {
    const store = preview.createPreviewStore()
    mount(() => preview.SessionRightRail({ store, terminal: () => "终端正文", files: { workspace: ws, sessionID: "s1", listDir: async () => [] } }))
    await flush()
    const tabsRoot = host.querySelector(".pv-rail-root > .ui-tabs-root")
    expect(tabsRoot?.classList.contains("fill")).toBe(true)
    expect(tabsRoot?.querySelector(":scope > [role='tabpanel']")).not.toBeNull()
  })

  test("#1921 展开的富块快照里的链接,在同一个预览位置打开这个工作区的文件", async () => {
    const store = preview.createPreviewStore()
    mount(() => preview.SessionRightRail({ store, terminal: () => "终端正文", files: { workspace: ws, sessionID: "s1", listDir: async () => [] } }))
    store.open({ kind: "RichBlockSnapshot", workspace: ws, sessionID: "s1", messageID: "m1", blockKey: "prose", contentHash: "h", markdown: "明细在 [季度表](data/q3.xlsx)。\n" })
    await flush()
    expect(prevented(anchorOf("季度表"))).toBe(true)
    await flush()
    expect(preview.currentSource(store.history())).toEqual({ kind: "WorkspaceFile", workspace: ws, relPath: "data/q3.xlsx" })
  })

  test("#1938 文件页签随文件变动与导出回执刷新:同一帧的多次变动只重读一次当前目录,列表不闪、已有的行不重建;别处的变动与存到项目外的导出不刷新", async () => {
    const store = preview.createPreviewStore()
    const node = (path: string, type: "file" | "directory" = "file") => ({ name: path.split("/").pop()!, path, absolute: `/p/${path}`, type, ignored: false })
    const tree = new Map<string, ReturnType<typeof node>[]>([["", [node("README.md"), node("docs", "directory")]], ["docs", [node("docs/a.md")]]])
    const listed: string[] = []
    let hold: Promise<void> | undefined
    const listDir = async (sub: string) => {
      listed.push(sub)
      if (hold) await hold
      return tree.get(sub) ?? []
    }
    const listeners = new Set<(path: string) => void>()
    const changes = (listener: (path: string) => void) => {
      listeners.add(listener)
      return () => void listeners.delete(listener)
    }
    const emit = (path: string) => listeners.forEach((listener) => listener(path))
    mount(() => preview.FilesPanel({ workspace: ws, sessionID: "s1", listDir, onOpen: store.open, changes }))
    await flush()
    const rows = treeRows
    const rowOf = treeRow
    const readme = rowOf("README.md")
    expect(rows()).toEqual(["docs", "README.md"])

    tree.set("", [node("README.md"), node("docs", "directory"), node("report.md")])
    let release!: () => void
    hold = new Promise<void>((resolve) => (release = resolve))
    listed.length = 0
    emit("/p/report.md")
    emit("report.md")
    emit("/p/docs/x.md")
    await flush(40)
    expect(listed).toEqual([""])
    expect(host.querySelector("[aria-label='工作区文件']")).not.toBeNull()
    expect(host.querySelector(".ui-skel")).toBeNull()
    hold = undefined
    release()
    await flush(10)
    expect(rows()).toEqual(["docs", "README.md", "report.md"])
    expect(rowOf("README.md")).toBe(readme)

    click(treeRow("docs"))
    await flush()
    listed.length = 0
    emit("/p/other.md")
    emit("/elsewhere/docs/a.md")
    await flush(40)
    expect(listed).toEqual([])
    emit("/p/docs/b.md")
    await flush(40)
    expect(listed).toEqual(["docs"])

    const api = (window as unknown as { api: Record<string, unknown> }).api
    const saved = { ok: true, savedTo: "/p/docs/会话.md", savedInWorkspace: { relPath: "docs/会话.md" } }
    let receipt: unknown = saved
    api.sessionInspector = { exportSession: async () => receipt }
    try {
      listed.length = 0
      await inspector.sessionInspectorService.exportSession({ directory: "/p", sessionID: "s1", format: "markdown" })
      await flush(40)
      expect(listed).toEqual(["docs"])
      listed.length = 0
      receipt = { ok: true, savedTo: "/tmp/会话.md" }
      await inspector.sessionInspectorService.exportSession({ directory: "/p", sessionID: "s1", format: "markdown" })
      receipt = saved
      await inspector.sessionInspectorService.exportSession({ directory: "/q", sessionID: "s1", format: "markdown" })
      await flush(40)
      expect(listed).toEqual([])
    } finally {
      delete api.sessionInspector
    }
  })

  // U10:过去读不出目录时把原始异常原样摆出来,也没有重试 —— 用户只能关掉右栏再开。
  test("U10 文件页签读不出目录:一句话 + 「重试」,不露原始异常;点了重试按钮留在原地转圈,读到了就换成文件列表", async () => {
    const store = preview.createPreviewStore()
    let attempt = 0
    let release: (() => void) | undefined
    const listDir = async () => {
      attempt += 1
      if (attempt === 1) throw new Error("EACCES: permission denied, scandir '/p'")
      await new Promise<void>((resolve) => (release = resolve))
      return [{ name: "README.md", path: "README.md", absolute: "/p/README.md", type: "file" as const, ignored: false }]
    }
    mount(() => preview.FilesPanel({ workspace: ws, sessionID: "s1", listDir, onOpen: store.open }))
    await flush()
    expect(text(host)).toContain("没能读取这个目录")
    expect(text(host)).not.toContain("EACCES")
    const retry = () => [...host.querySelectorAll("button")].find((button) => text(button) === "重试")
    expect(retry(), "读不出目录时要有「重试」").toBeTruthy()
    click(retry())
    await flush()
    expect(attempt).toBe(2)
    expect(retry()?.getAttribute("aria-busy")).toBe("true")
    release!()
    await flush(10)
    expect(retry()).toBeUndefined()
    expect(treeRows()).toEqual(["README.md"])
  })

  // #2000:「本次产出」读不到项目的产出记录时,过去把 main 的原因(英文 / 路径)原样摆出来,也没有重试。
  test("#2000 本次产出读不到产出记录:一句话 + 「重试」,不露原因;点了重试按钮留在原地转圈,读到了就换成清单", async () => {
    const api = (window as unknown as { api: Record<string, any> }).api
    let attempt = 0
    let release: (() => void) | undefined
    api.runArtifacts = {
      projectUsage: async () => {
        attempt += 1
        if (attempt === 1) return { ok: false, reason: "ENOENT: no such file or directory, scandir '/p/.codepuppy/runs'" }
        await new Promise<void>((resolve) => (release = resolve))
        return { ok: true, usage: { totalRecordedBytes: 0, totalDiskBytes: 0, totalArtifacts: 0, limits: { artifactMaxBytes: 1, runMaxBytes: 1, runMaxCount: 1, projectMaxBytes: 100 }, runs: [] } }
      },
    }
    try {
      const store = preview.createPreviewStore()
      mount(() => preview.FilesPanel({ workspace: ws, sessionID: "s1", listDir: async () => [], onOpen: store.open, initialFilter: "produced" }))
      for (let i = 0; i < 10; i++) await flush()
      expect(text(host)).toContain("没能读取这个项目的产出记录")
      expect(text(host)).not.toContain("ENOENT")
      const retry = () => [...host.querySelectorAll("button")].find((button) => text(button) === "重试")
      expect(retry(), "读不到产出记录时要有「重试」").toBeTruthy()
      click(retry())
      await flush()
      expect(attempt).toBe(2)
      expect(retry()?.getAttribute("aria-busy")).toBe("true")
      release!()
      for (let i = 0; i < 10; i++) await flush()
      expect(retry()).toBeUndefined()
      expect(text(host)).not.toContain("没能读取这个项目的产出记录")
      expect(text(host)).toContain("这次对话还没有产出文件")
    } finally {
      delete api.runArtifacts
    }
  })

  test("#1938 R1 文件页签:首次列目录还没回来时来了变动,照样是骨架、不报列不出;重叠的两次刷新先回来一个也不闪骨架", async () => {
    const store = preview.createPreviewStore()
    const node = (path: string) => ({ name: path, path, absolute: `/p/${path}`, type: "file" as const, ignored: false })
    const gates: Array<() => void> = []
    let gated = true
    const listDir = async () => {
      if (gated) await new Promise<void>((resolve) => gates.push(resolve))
      return [node("README.md")]
    }
    const listeners = new Set<(path: string) => void>()
    const changes = (listener: (path: string) => void) => {
      listeners.add(listener)
      return () => void listeners.delete(listener)
    }
    const emit = (path: string) => listeners.forEach((listener) => listener(path))
    mount(() => preview.FilesPanel({ workspace: ws, sessionID: "s1", listDir, onOpen: store.open, changes }))
    await flush()
    const rows = treeRows
    emit("/p/new.md")
    await flush(40)
    expect(text(host)).not.toContain("没能读取这个目录")
    expect(host.querySelector(".ui-skel")).not.toBeNull()
    gated = false
    gates.splice(0).forEach((release) => release())
    await flush(10)
    expect(rows()).toEqual(["README.md"])

    gated = true
    emit("/p/a.md")
    await flush(40)
    emit("/p/b.md")
    await flush(40)
    expect(gates.length).toBe(2)
    gates.shift()!()
    await flush(10)
    expect(host.querySelector(".ui-skel")).toBeNull()
    expect(rows()).toEqual(["README.md"])
    gated = false
    gates.splice(0).forEach((release) => release())
    await flush(10)
    expect(rows()).toEqual(["README.md"])
  })

  test("#1922 #1968 #1971 本次产出:本机写成的文档带检查状态;每个任务都问云清单,云端取不到时本地照列、可重试,不说没有产出", async () => {
    const api = (window as unknown as { api: Record<string, any> }).api
    const B = "b".repeat(64)
    const usage = { totalRecordedBytes: 1, totalDiskBytes: 1, totalArtifacts: 1, limits: { artifactMaxBytes: 1, runMaxBytes: 1, runMaxCount: 1, projectMaxBytes: 100 }, runs: [{ runId: "run-1", artifactCount: 1, recordedBytes: 1, diskBytes: 1, legacyBytes: 0, missingCount: 0, readOnly: false, updatedAt: null, sessionID: "s1" }] }
    const descriptor = { schemaVersion: 1, id: "art_1", name: "报告.md", size: 1, sha256: B }
    api.runArtifacts = {
      projectUsage: async () => ({ ok: true, usage }),
      list: async () => ({ ok: true, entries: [{ descriptor, local: { state: "verified", bytesOnDisk: 1, savedPath: "报告.md", warnings: [] } }], legacyFiles: [] }),
    }
    let cloudCalls = 0
    api.cloud = { artifacts: async () => (++cloudCalls === 1 ? { error: "offline" } : { artifacts: [descriptor, { id: "art_2", name: "兄弟.xlsx", size: 3 }] }) }
    const digests: string[][] = []
    api.workspaceFile.digest = async (_dir: string, paths: string[]) => {
      digests.push(paths)
      return paths.map((path) => (path === "out/deck.pptx" ? { ok: true, sha256: B } : { ok: true, sha256: "c".repeat(64) }))
    }
    const display = { identity: { source: "plugin", origin: "/bundle/ext/server.js", name: "codepuppy_document" }, technicalId: "codepuppy_document", authority: { kind: "codepuppy-bundled", bindingId: "document-tool", evidenceDigest: B }, readable: "codepuppy:document", location: { kind: "local" } }
    const render = { id: "prt_d", sessionID: "s1", messageID: "m", type: "tool", tool: "codepuppy_document", callID: "c1", display, state: { status: "completed", input: { action: "render" }, metadata: { codepuppyDocument: { schemaVersion: 1, outcome: "rendered", artifact: { checkId: "c", kind: "pptx", sourcePath: "/p/out/deck.pptx", sourceSha256: B, artifactPath: "/p/out/deck.pptx", artifactSha256: B } } }, time: { start: 1, end: 2 } } }
    const writeMd = { id: "prt_w", sessionID: "s1", messageID: "m", type: "tool", tool: "write", callID: "c2", display: { identity: { source: "builtin", origin: "", name: "write" }, technicalId: "write", authority: { kind: "not-asserted" }, location: { kind: "local" } }, state: { status: "completed", input: { filePath: "/p/notes.md", content: "x" }, metadata: {}, time: { start: 3, end: 4 } } }
    try {
      const store = preview.createPreviewStore()
      mount(() =>
        preview.FilesPanel({
          workspace: ws,
          sessionID: "s1",
          listDir: async () => [],
          onOpen: store.open,
          initialFilter: "produced",
          local: { messagesOf: async () => [{ info: { id: "m", sessionID: "s1", role: "assistant" } as never, parts: [render, writeMd] as never }], revision: () => "" },
        }),
      )
      for (let i = 0; i < 10; i++) await flush()
      const row = (name: string) => byLabel(name)?.closest(".ui-dir")
      expect(text(row("deck.pptx"))).toContain("已检查")
      expect(text(row("notes.md"))).toContain("未经结构检查")
      expect(digests).toEqual([["notes.md", "out/deck.pptx"]])
      expect(text(row("报告.md"))).toContain("已校验")
      expect(text(host)).toContain("云端产出暂时取不到")
      expect(text(host)).not.toContain("还没有产出文件")
      click(byText("button", "重试"))
      for (let i = 0; i < 10; i++) await flush()
      expect(cloudCalls).toBe(2)
      expect(text(row("兄弟.xlsx"))).toContain("在云端")
      expect(text(row("报告.md"))).toContain("已校验")
      expect(text(host)).not.toContain("云端产出暂时取不到")
      click(byLabel("deck.pptx"))
      expect(store.history().entries.at(-1)).toEqual({ kind: "WorkspaceFile", workspace: ws, relPath: "out/deck.pptx" })
    } finally {
      delete api.runArtifacts
      delete api.cloud
      delete api.workspaceFile.digest
    }
  })

  // #2000:每个任务的标题写它的时间(「今天 15:02 的任务」),不写内部编号;本机 / 云端读不到时只说一句人话,不贴原始报错。
  test("#2000 本次产出:任务标题按时间写、不露编号;读不到时说人话,不贴原始报错", async () => {
    const api = (window as unknown as { api: Record<string, any> }).api
    const today = new Date()
    today.setHours(15, 2, 0, 0)
    const run = (runId: string, updatedAt: string | null) => ({ runId, artifactCount: 0, recordedBytes: 0, diskBytes: 0, legacyBytes: 0, missingCount: 0, readOnly: false, updatedAt, sessionID: "s1" })
    const usage = { totalRecordedBytes: 0, totalDiskBytes: 0, totalArtifacts: 0, limits: { artifactMaxBytes: 1, runMaxBytes: 1, runMaxCount: 1, projectMaxBytes: 100 }, runs: [run("job_7f3a91c2e44d", today.toISOString()), run("job_0b1c2d3e4f5a", null)] }
    api.runArtifacts = {
      projectUsage: async () => ({ ok: true, usage }),
      list: async () => ({ ok: false, reason: "manifest unreadable: ENOENT job_7f3a91c2e44d/artifacts.json" }),
    }
    api.cloud = { artifacts: async () => ({ error: "fetch failed: ECONNRESET" }) }
    try {
      const store = preview.createPreviewStore()
      mount(() =>
        preview.FilesPanel({
          workspace: ws,
          sessionID: "s1",
          listDir: async () => [],
          onOpen: store.open,
          initialFilter: "produced",
          local: { messagesOf: async () => Promise.reject(new Error("EACCES: permission denied, open '/p/.codepuppy/session.json'")), revision: () => "" },
        }),
      )
      for (let i = 0; i < 10; i++) await flush()
      expect([...host.querySelectorAll(".pv-run-h")].map(text)).toEqual(["今天 15:02 的任务", "一次任务"])
      expect(text(host)).toContain("读不到本次对话写成的文件")
      expect(text(host)).toContain("读不到这次任务在本机的产出记录")
      expect(text(host)).toContain("云端产出暂时取不到")
      for (const raw of ["job_", "ENOENT", "ECONNRESET", "EACCES", "manifest", "fetch failed"]) expect(text(host)).not.toContain(raw)
    } finally {
      delete api.runArtifacts
      delete api.cloud
    }
  })

  // #1922 R1:「本次产出」的本机写成 —— 文件变动、同步抖动、摘要通道缺席、换范围。
  const NO_RUNS = { totalRecordedBytes: 0, totalDiskBytes: 0, totalArtifacts: 0, limits: { artifactMaxBytes: 1, runMaxBytes: 1, runMaxCount: 1, projectMaxBytes: 100 }, runs: [] }
  const SHA_B = "b".repeat(64)
  const renderedDeck = () => ({
    id: "prt_d", sessionID: "s1", messageID: "m", type: "tool", tool: "codepuppy_document", callID: "c1",
    display: { identity: { source: "plugin", origin: "/bundle/ext/server.js", name: "codepuppy_document" }, technicalId: "codepuppy_document", authority: { kind: "codepuppy-bundled", bindingId: "document-tool", evidenceDigest: SHA_B }, readable: "codepuppy:document", location: { kind: "local" } },
    state: { status: "completed", input: { action: "render" }, metadata: { codepuppyDocument: { schemaVersion: 1, outcome: "rendered", artifact: { checkId: "c", kind: "pptx", sourcePath: "/p/out/deck.pptx", sourceSha256: SHA_B, artifactPath: "/p/out/deck.pptx", artifactSha256: SHA_B } } }, time: { start: 1, end: 2 } },
  })
  const deckPage = () => [{ info: { id: "m", sessionID: "s1", role: "assistant" } as never, parts: [renderedDeck()] as never }]

  test("#1922 R1 本次产出:文件在外面被改了「已检查」随之作废;同步只是抖动不重读、不闪;修订真变了照常重读,期间清单留着", async () => {
    const api = (window as unknown as { api: Record<string, any> }).api
    api.runArtifacts = { projectUsage: async () => ({ ok: true, usage: NO_RUNS }) }
    let current = SHA_B
    let digestCalls = 0
    api.workspaceFile.digest = async (_dir: string, paths: string[]) => {
      digestCalls++
      return paths.map(() => ({ ok: true, sha256: current }))
    }
    let reads = 0
    let hold: Promise<void> | undefined
    const messagesOf = async () => {
      reads++
      if (hold) await hold
      return deckPage()
    }
    const [tick, setTick] = createSignal(0)
    const [revision, setRevision] = createSignal("r1")
    const listeners = new Set<(path: string) => void>()
    const changes = (listener: (path: string) => void) => {
      listeners.add(listener)
      return () => void listeners.delete(listener)
    }
    const emit = (path: string) => listeners.forEach((listener) => listener(path))
    try {
      const store = preview.createPreviewStore()
      mount(() =>
        preview.FilesPanel({
          workspace: ws,
          sessionID: "s1",
          listDir: async () => [],
          onOpen: store.open,
          initialFilter: "produced",
          local: { messagesOf, revision: () => (tick(), revision()) },
          changes,
        }),
      )
      for (let i = 0; i < 10; i++) await flush()
      const row = () => byLabel("deck.pptx")?.closest(".ui-dir")
      expect(text(row())).toContain("已检查")
      const settled = reads
      setTick(1)
      setTick(2)
      await flush(5)
      expect(reads).toBe(settled)
      expect(host.querySelector(".ui-skel")).toBeNull()

      const digested = digestCalls
      emit("/p/other.md")
      await flush(40)
      expect(digestCalls).toBe(digested)
      current = "c".repeat(64)
      emit("/p/out/deck.pptx")
      for (let i = 0; i < 6; i++) await flush(10)
      expect(digestCalls).toBeGreaterThan(digested)
      expect(text(row())).toContain("未经结构检查")

      let release!: () => void
      hold = new Promise<void>((resolve) => (release = resolve))
      const before = reads
      setRevision("r2")
      await flush(5)
      expect(reads).toBeGreaterThan(before)
      expect(host.querySelector(".ui-skel")).toBeNull()
      expect(row()).not.toBeNull()
      hold = undefined
      release()
      for (let i = 0; i < 6; i++) await flush()
      expect(row()).not.toBeNull()
    } finally {
      delete api.runArtifacts
      delete api.workspaceFile.digest
    }
  })

  test("#1922 R1 本次产出:摘要通道没装上时本机写成的文件照列、算未检查,不报读不到", async () => {
    const api = (window as unknown as { api: Record<string, any> }).api
    api.runArtifacts = { projectUsage: async () => ({ ok: true, usage: NO_RUNS }) }
    delete api.workspaceFile.digest
    try {
      const store = preview.createPreviewStore()
      mount(() =>
        preview.FilesPanel({ workspace: ws, sessionID: "s1", listDir: async () => [], onOpen: store.open, initialFilter: "produced", local: { messagesOf: async () => deckPage(), revision: () => "" } }),
      )
      for (let i = 0; i < 10; i++) await flush()
      expect(text(byLabel("deck.pptx")?.closest(".ui-dir"))).toContain("未经结构检查")
      expect(text(host)).not.toContain("读不到本次对话写成的文件")
    } finally {
      delete api.runArtifacts
    }
  })

  test("#1922 R1 本次产出:换到「项目全部」不再列本次对话本机写成的文件", async () => {
    const api = (window as unknown as { api: Record<string, any> }).api
    api.runArtifacts = { projectUsage: async () => ({ ok: true, usage: NO_RUNS }) }
    api.workspaceFile.digest = async (_dir: string, paths: string[]) => paths.map(() => ({ ok: true, sha256: SHA_B }))
    try {
      const store = preview.createPreviewStore()
      mount(() =>
        preview.FilesPanel({ workspace: ws, sessionID: "s1", listDir: async () => [], onOpen: store.open, initialFilter: "produced", local: { messagesOf: async () => deckPage(), revision: () => "" } }),
      )
      for (let i = 0; i < 10; i++) await flush()
      expect(byLabel("本机写成的文件")).not.toBeNull()
      host.querySelector(".ui-select")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      await flush()
      click([...document.querySelectorAll("[role='option']")].find((option) => text(option).includes("项目全部")))
      for (let i = 0; i < 10; i++) await flush()
      expect(text(host.querySelector(".ui-select"))).toContain("项目全部")
      expect(byLabel("本机写成的文件")).toBeNull()
      expect(text(host)).toContain("这个项目还没有产出文件")
    } finally {
      delete api.runArtifacts
      delete api.workspaceFile.digest
    }
  })

  test("#1967 未落盘的产物点开重下:下载请求带上完整的清单描述符,不退化成只有编号", async () => {
    const api = (window as unknown as { api: Record<string, any> }).api
    const descriptor = { schemaVersion: 1, id: "art_9", name: "季报.xlsx", size: 2048, sha256: "d".repeat(64), contentRef: { kind: "http-stream", url: "/v1/cloud/artifacts/art_9/content", auth: "bearer" } }
    const usage = { totalRecordedBytes: 0, totalDiskBytes: 0, totalArtifacts: 1, limits: { artifactMaxBytes: 1, runMaxBytes: 1, runMaxCount: 1, projectMaxBytes: 100 }, runs: [{ runId: "run-9", artifactCount: 1, recordedBytes: 0, diskBytes: 0, legacyBytes: 0, missingCount: 1, readOnly: false, updatedAt: null, sessionID: "s1" }] }
    const requested: unknown[] = []
    api.runArtifacts = {
      projectUsage: async () => ({ ok: true, usage }),
      list: async () => ({ ok: true, entries: [{ descriptor, local: { state: "missing", warnings: [] } }], legacyFiles: [] }),
      inspect: async () => ({ ok: true, entry: { descriptor, local: { state: "missing", warnings: [] } } }),
    }
    api.cloud = {
      artifacts: async () => ({ artifacts: [] }),
      downloadArtifact: (_directory: string, _runId: string, artifact: unknown) => {
        requested.push(artifact)
        return new Promise(() => {})
      },
      cancelArtifactDownload: async () => ({ ok: true }),
      onArtifactProgress: () => () => {},
    }
    try {
      const store = preview.createPreviewStore()
      mount(() => preview.SessionRightRail({ store, terminal: () => "终端正文", files: { workspace: ws, sessionID: "s1", listDir: async () => [], initialFilter: "produced" } }))
      for (let i = 0; i < 10; i++) await flush()
      click(byLabel("季报.xlsx"))
      for (let i = 0; i < 5; i++) await flush()
      expect(store.history().entries.at(-1)).toEqual({ kind: "RunArtifact", workspace: ws, runId: "run-9", artifactId: "art_9", cloudMeta: descriptor as never })
      click(byText("button", "下载并打开"))
      await flush()
      expect(requested).toEqual([descriptor])
      // 从时间线产物行打开(来源不带云元数据):本地清单里的描述符照样随重下送出。
      dispose?.()
      const fromTimeline = preview.createPreviewStore()
      mount(() => preview.SessionRightRail({ store: fromTimeline, terminal: () => "终端正文", files: { workspace: ws, sessionID: "s1", listDir: async () => [] } }))
      fromTimeline.open({ kind: "RunArtifact", workspace: ws, runId: "run-9", artifactId: "art_9" })
      for (let i = 0; i < 5; i++) await flush()
      click(byText("button", "下载并打开"))
      await flush()
      expect(requested).toEqual([descriptor, descriptor])
    } finally {
      delete api.runArtifacts
      delete api.cloud
    }
  })

  test("云产物下载卡:进度可取消,校验未通过可重试,未校验不会显示成已校验", () => {
    const [phase, setPhase] = createSignal<import("../src/renderer/features/preview/artifact-delivery").DeliveryPhase>({ status: "idle" })
    const calls: string[] = []
    mount(() => preview.DeliveryCard({ get phase() { return phase() }, size: 2048, onStart: () => calls.push("start"), onCancel: () => calls.push("cancel") }))
    click(byText("button", "下载并打开"))
    setPhase({ status: "downloading", bytes: 1024, total: 2048, percent: 50 })
    expect(text(host)).toContain("正在下载")
    click(byText("button", "取消"))
    setPhase({ status: "failed", stage: "verify", message: "文件内容与记录的校验值不一致" })
    expect(text(host.querySelector("[role='alert']"))).toContain("校验未通过")
    click(byText("button", "重试"))
    setPhase({ status: "ready", verification: "unverified" })
    expect(text(host)).toContain("已下载,未校验")
    expect(text(host)).not.toContain("已下载并校验")
    expect(calls).toEqual(["start", "cancel", "start"])
  })

  test("纯云产物点「下载并打开」:请求到达宿主,还没有百分比时显示下载中(进度条不定态);下载到的文件对不上时说人话、不露哈希,重试再取一次", async () => {
    const api = (window as unknown as { api: Record<string, unknown> }).api
    const requests: string[] = []
    let report: ((progress: { runId: string; artifactId: string; bytes: number; total?: number; percent?: number }) => void) | undefined
    let finish: ((result: unknown) => void) | undefined
    api.runArtifacts = { inspect: async () => ({ ok: false, reason: "not-found" }) }
    api.cloud = {
      downloadArtifact: (_directory: string, _runId: string, artifact: { id: string }) => {
        requests.push(artifact.id)
        return new Promise((resolve) => (finish = resolve))
      },
      cancelArtifactDownload: async () => ({ ok: true }),
      onArtifactProgress: (listener: typeof report) => {
        report = listener
        return () => (report = undefined)
      },
    }
    try {
      const store = preview.createPreviewStore()
      mount(() => preview.SessionRightRail({ store, review: () => "审查正文", terminal: () => "终端正文", files: { workspace: ws, sessionID: "s1", listDir: async () => [] } }))
      store.open({ kind: "RunArtifact", workspace: ws, runId: "run-1", artifactId: "art-1", cloudMeta: { id: "art-1", name: "图.png", size: 2048 } })
      await flush()
      click(byText("button", "下载并打开"))
      await flush()
      expect(requests).toEqual(["art-1"])
      expect(text(host)).toContain("正在下载")
      const bar = () => host.querySelector("progress")
      expect(bar() !== null && !bar()!.hasAttribute("value")).toBe(true)
      report?.({ runId: "run-1", artifactId: "art-1", bytes: 1024, total: 2048, percent: 50 })
      await flush()
      expect(bar()?.getAttribute("value")).toBe("50")
      finish?.({ ok: false, error: "sha256-mismatch", detail: `expected sha256 ${"a".repeat(64)}, got ${"b".repeat(64)}` })
      await flush()
      const alert = text(host.querySelector("[role='alert']"))
      expect(alert).toContain("校验未通过")
      expect(alert).toContain("不一致")
      expect(alert).not.toMatch(/sha256|expected|[0-9a-f]{16}/i)
      click(byText("button", "重试"))
      await flush()
      expect(requests).toEqual(["art-1", "art-1"])
      expect(text(host)).toContain("正在下载")
    } finally {
      delete api.runArtifacts
      delete api.cloud
    }
  })

  // 执行反馈 AC-08:生产会话页(SessionWorkspaceShell → SessionRightRail → FilesPanel),同步 store 接假引擎。路由与生产同形:
  // 会话之间切换时会话页留着、按身份换右栏;「新建对话」把整棵会话页卸下。文件页签的选择(筛选、产出范围、目录)经同值身份
  // 更新、同一次写入的两路通知、预览往返、审查与终端往返、新建对话再回来都还在;另一会话各用各的。时间线的本机交付卡与文件
  // 列表打开的是同一个文件(同一条预览历史)。
  test("执行反馈 AC-08 文件筛选、产出范围与目录按会话留在会话页:新建对话卸下再回来、同值身份更新、写入去重、同目标预览、审查与终端往返", async () => {
    const shell = await import("../src/renderer/codepuppy-ui/session-workspace/session-workspace-shell")
    const panelState = await import("../src/renderer/codepuppy-ui/session-workspace/right-panel-state")
    const { TimelineLocalDeliveries } = await import("../src/renderer/codepuppy-ui/session-timeline/cards/tool-cards")
    const { TimelineIntentsContext } = await import("../src/renderer/codepuppy-ui/session-timeline/cards/timeline-intents")
    const { reviewPathOf } = await import("../src/renderer/services/workspace-path")
    const api = (window as unknown as { api: Record<string, any> }).api
    api.runArtifacts = { projectUsage: async () => ({ ok: true, usage: NO_RUNS }) }
    const DIR = "/ac08"
    const node = (path: string, type: "file" | "directory" = "file") => ({ name: path.split("/").pop()!, path, absolute: `${DIR}/${path}`, type, ignored: false })
    let written = false
    const reads: string[] = []
    const listDir = async (_directory: string, sub: string) => {
      reads.push(sub)
      return sub === "" ? [node("docs", "directory"), node("README.md")] : [node("docs/a.md"), ...(written ? [node("docs/b.md")] : [])]
    }
    const engine = fakeEngine()
    const server = fakeEngineServer(engine)
    type Route = { kind: "session"; sessionID: string } | { kind: "newSession" }
    const [route, setRoute] = createSignal<Route>({ kind: "session", sessionID: "ac08-a" })
    const [title, setTitle] = createSignal("任务")
    const [activity, setActivity] = createSignal<"idle" | "running">("idle")
    const sessionID = () => {
      const current = route()
      return current.kind === "session" ? current.sessionID : undefined
    }
    // 每次挂上会话页都是新的预览 store(生产 = CodePuppySessionWorkspace 自建);用例记下当前那一份。
    let store!: ReturnType<typeof preview.createPreviewStore>
    const panel = (name: string) => {
      const element = document.createElement("div")
      element.setAttribute("data-test-panel", name)
      element.textContent = name === "review" ? "审查内容" : "终端内容"
      return element
    }
    const sessionPage = () => {
      store = preview.createPreviewStore()
      const live = {
        current: () => ({ identity: { serverKey: "local", directory: DIR, sessionID: sessionID() ?? "" }, project: DIR, title: title(), activity: activity() }),
        accepts: () => true,
      }
      return createComponent(shell.SessionWorkspaceShell, {
        live,
        preview: store,
        files: { listDir },
        panels: { review: () => panel("review"), terminal: () => panel("terminal") },
        // 时间线的本机交付卡,经会话页时间线同一条入口(session-timeline.tsx 的 openWorkspaceFile:先证明是工作区内的相对路径)。
        timeline: (rail: { openFileViewer: (file: string) => void }) =>
          createComponent(TimelineIntentsContext.Provider, {
            value: {
              openWorkspaceFile: (intent: { path: string }) => {
                const relative = reviewPathOf(intent.path, DIR)
                if (relative !== undefined) rail.openFileViewer(relative)
              },
            },
            get children() {
              return createComponent(TimelineLocalDeliveries, { row: { kind: "localDeliveries", key: "localDeliveries:u1", rev: "1", files: [{ path: `${DIR}/docs/b.md`, name: "b.md" }] } as never })
            },
          }),
      })
    }
    const settle = async (rounds = 10) => {
      for (let i = 0; i < rounds; i++) await flush(2)
    }
    const filesFilter = () => host.querySelector(".pv-files")?.getAttribute("data-files-filter")
    const segment = (label: string) => [...host.querySelectorAll("[role='radio'], .ui-seg-item")].find((item) => text(item) === label)
    try {
      mount(() => {
        // 路由分支(生产 renderer/index.tsx 的 Switch):只在「是不是会话页」变化时挂上 / 卸下会话页。
        const onSession = solid.createMemo(() => route().kind === "session")
        return createComponent(EngineProviders, {
          server,
          get children() {
            return (() => (onSession() ? sessionPage() : null)) as never
          },
        })
      })
      for (let i = 0; i < 6_000 && engine.connections() < 1; i++) await flush(5)
      panelState.setRightPanelOpen(true)
      store.selectTab("files")
      await settle()
      expect(treeRows()).toEqual(["docs", "README.md"])
      click(treeRow("docs"))
      await settle()
      expect(treeRows()).toEqual(["a.md"])
      const tree = host.querySelector("[role='tree']")

      // 忙闲与改标题:同一会话的新快照对象,文件页签不重挂、目录不回根。
      setTitle("改过的标题")
      setActivity("running")
      await flush()
      setActivity("idle")
      await settle()
      expect(treeRows()).toEqual(["a.md"])
      expect(host.querySelector("[role='tree']") === tree).toBe(true)

      // 同一次写入的两路通知(本机保存、引擎的文件变动):重读当前目录,新文件只出现一次,仍在原目录。
      written = true
      const before = reads.length
      window.dispatchEvent(new CustomEvent("codepuppy:workspace-file-saved", { detail: { directory: DIR, relPath: "docs/b.md" } }))
      await settle(20)
      const afterSave = reads.length
      engine.push({ type: "filesystem.changed", location: { directory: DIR }, data: { file: "docs/b.md", event: "add" } })
      await settle(20)
      // 两路通知各自让当前目录重读了一次,列表里 b.md 仍只有一行。
      expect(reads.slice(before, afterSave)).toEqual(["docs"])
      expect(reads.slice(afterSave)).toEqual(["docs"])
      expect(treeRows()).toEqual(["a.md", "b.md"])

      // 从列表打开 b.md,再点时间线卡上的 b.md:同一个预览目标,预览历史仍只有一条。
      click(treeRow("b.md"))
      await settle()
      expect(store.tab()).toBe("preview")
      expect(store.history().entries).toEqual([{ kind: "WorkspaceFile", workspace: { serverKey: "local", directory: DIR }, relPath: "docs/b.md" }])
      click([...host.querySelectorAll("[data-codepuppy-timeline-row='localDeliveries'] button")].find((button) => text(button) === "b.md"))
      await settle()
      expect(store.history().entries).toEqual([{ kind: "WorkspaceFile", workspace: { serverKey: "local", directory: DIR }, relPath: "docs/b.md" }])
      expect(host.querySelector("[data-preview-source='WorkspaceFile']")).not.toBeNull()

      // 回到审查、终端,都还能用;再回文件仍在原目录。
      store.selectTab("review")
      await settle()
      expect(text(host.querySelector("[data-test-panel='review']"))).toBe("审查内容")
      store.selectTab("terminal")
      await settle()
      expect(text(host.querySelector("[data-test-panel='terminal']"))).toBe("终端内容")
      store.selectTab("files")
      await settle()
      expect(treeRows()).toEqual(["a.md", "b.md"])

      // 本次产出 + 项目全部。
      click(segment("本次产出"))
      await settle()
      host.querySelector(".ui-select")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      await flush()
      click([...document.querySelectorAll("[role='option']")].find((option) => text(option).includes("项目全部")))
      await settle()
      expect(text(host.querySelector(".ui-select"))).toContain("项目全部")

      // 新建对话:整棵会话页卸下。
      setRoute({ kind: "newSession" })
      await settle()
      expect(host.querySelector("[data-codepuppy-session-workspace]")).toBeNull()

      // 进入 B:各用各的,默认视图。
      setRoute({ kind: "session", sessionID: "ac08-b" })
      await settle()
      store.selectTab("files")
      await settle()
      expect(filesFilter()).toBe("all")
      expect(treeRows()).toEqual(["docs", "README.md"])

      // 切回 A(会话页留着、右栏按身份换):筛选、范围与目录都回来。
      setRoute({ kind: "session", sessionID: "ac08-a" })
      await settle()
      store.selectTab("files")
      await settle()
      expect(filesFilter()).toBe("produced")
      expect(text(host.querySelector(".ui-select"))).toContain("项目全部")
      click(segment("全部"))
      await settle()
      expect(treeRows()).toEqual(["a.md", "b.md"])

      // B 仍是它自己的默认视图。
      setRoute({ kind: "session", sessionID: "ac08-b" })
      await settle()
      store.selectTab("files")
      await settle()
      expect(filesFilter()).toBe("all")
      expect(treeRows()).toEqual(["docs", "README.md"])
    } finally {
      panelState.setRightPanelOpen(false)
      delete api.runArtifacts
    }
  })
})

describe("输入框上方的停靠区", () => {
  const request = (id: string) => ({
    id,
    sessionID: "s1",
    fingerprint: "f",
    subject: { kind: "agent" as const, id: "build" },
    action: "bash",
    resources: ["pip install python-docx==1.1.2"],
    scope: { kind: "session" as const, sessionID: "s1" },
    expiresAt: null,
    save: ["pip install *"],
  })

  test("普通审批停靠在输入框上方、不拦住阅读;只有明确同意的事项才弹阻断式对话框", async () => {
    const decided: string[] = []
    const [consent, setConsent] = createSignal<unknown>()
    mount(() =>
      dock.SessionDock({
        approvals: [request("p1"), request("p2")],
        onApprovalDecide: (r: { id: string }, decision: string) => void decided.push(`${r.id}:${decision}`),
        get consent() {
          return consent() as never
        },
      }),
    )
    const cards = [...host.querySelectorAll(".ui-approval")]
    expect(cards.length).toBe(2)
    expect(text(cards[0])).toContain("运行这条命令?")
    expect(text(cards[0])).toContain("1 / 2")
    expect(text(cards[0])).toContain("pip install python-docx==1.1.2")
    expect(document.querySelector("[role='alertdialog'], [role='dialog']")).toBeNull()
    // #1994:三键 拒绝 / 允许一次 / 始终允许(联网与工具同名同义)。
    expect([...cards[0]!.querySelectorAll(".ui-approval-f button")].map((b) => text(b))).toEqual(["拒绝", "允许一次", "始终允许"])
    click([...cards[0]!.querySelectorAll("button")].find((b) => text(b) === "允许一次"))
    click([...cards[1]!.querySelectorAll("button")].find((b) => text(b) === "始终允许"))
    await flush()
    expect(decided).toEqual(["p1:allow_once", "p2:allow_always"])
    setConsent({ title: "允许上传这些文件?", items: [{ label: "季度经营数据.xlsx", risk: "mid" }], onAllow: () => {}, onDeny: () => {} })
    await flush()
    expect(document.querySelector("[role='alertdialog']")).not.toBeNull()
  })

  test("子会话发起的审批卡标出来源;本会话的不标", () => {
    mount(() =>
      dock.SessionDock({
        approvals: [{ ...request("p1"), sessionID: "ses_child" }, request("p2")],
        sourceOf: (sessionID: string) => (sessionID === "ses_child" ? "子会话 · 整理测试" : undefined),
      }),
    )
    const cards = [...host.querySelectorAll(".ui-approval")]
    expect(text(cards[0])).toContain("子会话 · 整理测试")
    expect(text(cards[1])).not.toContain("子会话")
  })

  // U08:只要求「在浏览器完成」的连接器提问:过去「完成」发 `{}` 被引擎拒(external 字段必须确认),
  // 点下去没有任何反应;也没有进行中 / 失败的样子。
  test("U08 在浏览器完成的提问:「完成」确认那一项,在原位转圈;没交回去就说出来、按钮还在可再点", async () => {
    const replies: unknown[] = []
    let fail = true
    let release!: () => void
    mount(() =>
      dock.SessionDock({
        elicitations: [{ id: "e2", sessionID: "s1", server: "Linear", title: "授权 Linear", fields: [{ key: "elicitation", type: "external", url: "https://linear.app/oauth" }] }],
        onElicitationReply: (_r: unknown, reply: unknown) => {
          replies.push(reply)
          return new Promise<void>((resolve, reject) => (release = () => (fail ? reject(new Error("form gone")) : resolve())))
        },
      }),
    )
    const done = () => [...host.querySelectorAll("button")].find((button) => text(button) === "完成") as HTMLButtonElement | undefined
    click(done())
    await flush()
    expect(replies).toEqual([{ action: "accept", content: { elicitation: true } }])
    expect(done()!.classList.contains("is-loading")).toBe(true)
    release()
    await flush()
    expect(text(host)).toContain("没能交回去，请再试一次。")
    expect(done()!.classList.contains("is-loading")).toBe(false)
    fail = false
    click(done())
    await flush()
    release()
    await flush()
    expect(replies).toHaveLength(2)
    expect(text(host)).not.toContain("没能交回去")
  })

  test("连接器提问用表单作答(含多选);排队的后续输入经行尾「⋯」立即发送、移除", async () => {
    const replies: unknown[] = []
    const queued: string[] = []
    mount(() =>
      dock.SessionDock({
        elicitations: [
          {
            id: "e1",
            sessionID: "s1",
            server: "GitHub",
            title: "选择要关联的标签",
            fields: [{ key: "labels", type: "multiselect", title: "标签", required: true, options: [{ value: "bug", label: "缺陷" }, { value: "ui", label: "界面" }] }],
          },
        ],
        onElicitationReply: async (_r: unknown, reply: unknown) => void replies.push(reply),
        queued: [{ id: "q1", text: "再查一下华南", attachments: [], delivery: "queue", created: 1 }],
        onQueuedAction: (id: string, action: string) => void queued.push(`${action}:${id}`),
      }),
    )
    expect(text(host)).toContain("由「GitHub」发起")
    const boxes = [...host.querySelectorAll("input[type='checkbox']")] as HTMLInputElement[]
    click(boxes[1])
    boxes[1]!.dispatchEvent(new Event("change", { bubbles: true }))
    host.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }))
    await flush()
    expect(replies).toEqual([{ action: "accept", content: { labels: ["ui"] } }])
    expect(text(host.querySelector(".ui-queue"))).toContain("再查一下华南")
    // Kobalte 菜单在指针按下时打开、指针抬起时选中;happy-dom 里关掉的菜单带 data-closed 留在 DOM 里。
    const press = (node: Element | null | undefined) => {
      node!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      node!.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
      click(node)
    }
    const choose = async (label: string) => {
      press(byLabel("排队消息操作"))
      await flush(10)
      press([...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")].find((item) => text(item) === label))
      await flush(10)
    }
    await choose("立即发送")
    await choose("移除")
    expect(queued).toEqual(["send-now:q1", "remove:q1"])
  })
})

// #668:设置里的「自动批准权限」由窗口唯一的审批面(PermissionWatcher)消费 —— 真同步 store + 真收据账本,引擎在 fetch 后面。
// 反向验证(实测):watcher 去掉自动回复那段 ⇒ 第一条转红;判定不再排除工作区外目录 ⇒ 第一条转红(它被自动放行)。
describe("设置「自动批准权限」(#668)", () => {
  type Raw = { id: string; sessionID: string; action: string; resources: string[]; save?: string[]; metadata?: Record<string, unknown> }
  const raw = (id: string, extra: Partial<Raw> = {}): Raw => ({ id, sessionID: "s1", action: "shell", resources: ["ls"], save: ["ls *"], ...extra })

  async function mountWatcher(autoApprove: boolean, requests: Raw[], sessions: unknown[] = []) {
    let engine: ReturnType<typeof fakeEngine>
    engine = fakeEngine([
      ["GET", /^\/api\/session\/([^/]+)\/permission\/([^/]+)$/, (_, m) => {
        const found = (engine.state.permissions as Raw[]).find((item) => item.id === m[2])
        return found ? Response.json({ data: found }) : Response.json({ _tag: "PermissionNotFoundError", requestID: m[2], message: "gone" }, { status: 404 })
      }],
      ["POST", /^\/api\/session\/([^/]+)\/permission\/([^/]+)\/reply$/, (call, m) => {
        engine.state.permissions = (engine.state.permissions as Raw[]).filter((item) => item.id !== m[2])
        engine.push({ type: "permission.replied", location: { directory: "/p" }, data: { sessionID: m[1], requestID: m[2], reply: call.body.decision } })
        return new Response(null, { status: 204 })
      }],
    ])
    engine.state.permissions = requests
    engine.state.sessions = sessions
    Object.assign((window as unknown as { api: Record<string, unknown> }).api, { auth: { getState: () => new Promise(() => {}), subscribe: () => () => {} } })
    const server = fakeEngineServer(engine)
    mount(() =>
      createComponent(EngineProviders, {
        server,
        get children() {
          return createComponent(PermissionWatcher, { directory: () => "/p", autoApprove: () => autoApprove })
        },
      }),
    )
    const replies = () => engine.calls.filter((call) => call.method === "POST" && call.path.endsWith("/reply")).map((call) => `${call.path.split("/")[5]}:${call.body.decision}`)
    return { engine, replies }
  }

  const waitFor = async (check: () => boolean) => {
    for (let i = 0; i < 6_000 && !check(); i++) await flush(5)
    expect(check()).toBe(true)
  }
  const dialogDecisions = () => document.querySelectorAll("[data-permission-decision]").length

  test("开:普通审批直接「允许一次」不弹卡;工作区外目录与安装仍弹卡,不替用户回复", async () => {
    const { replies } = await mountWatcher(true, [
      raw("per_a"),
      raw("per_b", { action: "external_directory", resources: ["/outside/*"], save: ["/outside/*"] }),
      raw("per_c", { action: "codepuppy_hub_install", resources: ["*"], save: [], metadata: { policy: { askedBy: "ruleset", install: { name: "x", source: "catalog" } } } }),
    ])
    await waitFor(() => replies().includes("per_a:once"))
    await waitFor(() => dialogDecisions() > 0)
    await flush(20)
    expect(replies()).toEqual(["per_a:once"])
  })

  test("关(默认):每个请求都弹卡,零自动回复", async () => {
    const { replies } = await mountWatcher(false, [raw("per_a")])
    await waitFor(() => dialogDecisions() > 0)
    await flush(20)
    expect(replies()).toEqual([])
  })

  // DESIGN-v033-plugins-preview-office §4.1:子会话发起的审批,卡头标出来源(子会话 + 标题);本会话发起的不标。
  test("子会话发起的审批在卡头写明「子会话 · 标题」;根会话发起的不写", async () => {
    const sessions = [
      { id: "s1", projectID: "prj_1", location: { directory: "/p" }, title: "主对话", time: { created: 1, updated: 1 } },
      { id: "ses_child", projectID: "prj_1", parentID: "s1", location: { directory: "/p" }, title: "整理测试", time: { created: 2, updated: 2 } },
    ]
    await mountWatcher(false, [raw("per_child", { sessionID: "ses_child" })], sessions)
    await waitFor(() => document.querySelector("[data-codepuppy-permission-panel] .ui-approval-h")?.textContent?.includes("子会话 · 整理测试") === true)
    document.body.replaceChildren()
    await mountWatcher(false, [raw("per_root")], sessions)
    await waitFor(() => dialogDecisions() > 0)
    expect(document.querySelector("[data-codepuppy-permission-panel] .ui-approval-h")?.textContent).not.toContain("子会话")
  })
})
