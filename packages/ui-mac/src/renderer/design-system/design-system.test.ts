// 设计系统的纯逻辑判据(横切契约、快捷键、表格、图表几何、SchemaForm、代码着色与 diff、媒体时间)与
// 「只有一个 solid-js」。真组件挂载用例在 test-component/design-system.cases.ts(独立进程)。
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { disabledReason, mapStatus, readStatus, settle, STATUSES } from "./contracts"
import { comboFromEvent, findConflict, shortcutKeys } from "./shortcut"
import { initialValues, parseFormSchema, submittedValues, validateForm, type FieldSpec } from "./schema-form"
import { compareCells, nextSort, sortRows, toCsv } from "./rich/table"
import { areaPath, barRects, chartColor, donutArcs, formatValue, linePath, niceScale, valueY } from "./rich/chart-geometry"
import { parseUnifiedDiff, tokenize } from "./rich/code-tokens"
import { clampTime, findTimestamps, formatTime, parseTimestamp } from "./rich/media-time"
import { clampZoom } from "./rich/zoom"

describe("横切契约", () => {
  test("状态闭集恰好七个;闭集外输入判为失败并保留原值", () => {
    expect([...STATUSES]).toEqual(["idle", "pending", "running", "success", "warning", "error", "cancelled"])
    expect(readStatus("running")).toEqual({ status: "running" })
    expect(readStatus("queued")).toEqual({ status: "error", unknown: "queued" })
    expect(readStatus(undefined)).toEqual({ status: "error", unknown: "undefined" })
    expect(mapStatus<"accepted" | "done">("done", { accepted: "pending", done: "success" })).toBe("success")
  })
  test("四态收敛:空值与空集合是 empty,其余是 ready;禁用原因只在有原因时存在", () => {
    expect(settle(null)).toEqual({ phase: "empty" })
    expect(settle([])).toEqual({ phase: "empty" })
    expect(settle("")).toEqual({ phase: "empty" })
    expect(settle([1])).toEqual({ phase: "ready", value: [1] })
    expect(settle(0)).toEqual({ phase: "ready", value: 0 })
    expect(disabledReason(false)).toBeUndefined()
    expect(disabledReason("先登录")).toEqual({ message: "先登录" })
  })
})

describe("快捷键", () => {
  const key = (k: string, mods: Partial<Record<"metaKey" | "ctrlKey" | "altKey" | "shiftKey", boolean>> = {}) => ({ key: k, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...mods })
  test("按键 → 组合写法;只按修饰键时还在等主键", () => {
    expect(comboFromEvent(key("k", { metaKey: true, shiftKey: true }), true)).toBe("Mod+Shift+K")
    expect(comboFromEvent(key("k", { ctrlKey: true }), false)).toBe("Mod+K")
    expect(comboFromEvent(key("Shift", { shiftKey: true }), true)).toBeNull()
  })
  test("#2000 ⌥ 组合录成物理键位:macOS 上 ⌥A 打出 å、⌥E 是死键,录下来是 Alt+A / Alt+E", () => {
    expect(comboFromEvent({ ...key("å", { altKey: true }), code: "KeyA" }, true)).toBe("Alt+A")
    expect(comboFromEvent({ ...key("Dead", { altKey: true }), code: "KeyE" }, true)).toBe("Alt+E")
    expect(comboFromEvent({ ...key("≥", { altKey: true }), code: "Period" }, true)).toBe("Alt+.")
    expect(comboFromEvent({ ...key("Enter", { metaKey: true }), code: "Enter" }, true)).toBe("Mod+Enter")
  })
  test("显示按平台换键帽;冲突返回占用者名称", () => {
    expect(shortcutKeys("Shift+Mod+Enter", true)).toEqual(["⌘", "⇧", "↵"])
    expect(shortcutKeys("Mod+K", false)).toEqual(["Ctrl", "K"])
    expect(findConflict("Mod+K", [{ combo: "Mod+K", label: "命令面板" }])).toBe("命令面板")
    expect(findConflict("Mod+J", [{ combo: "Mod+K", label: "命令面板" }])).toBeUndefined()
  })
})

describe("DataTable 纯逻辑", () => {
  test("排序循环:升 → 降 → 取消;换列从升序开始", () => {
    expect(nextSort(undefined, "a")).toEqual({ key: "a", dir: "asc" })
    expect(nextSort({ key: "a", dir: "asc" }, "a")).toEqual({ key: "a", dir: "desc" })
    expect(nextSort({ key: "a", dir: "desc" }, "a")).toBeUndefined()
    expect(nextSort({ key: "a", dir: "desc" }, "b")).toEqual({ key: "b", dir: "asc" })
  })
  test("数字按数值、文字按中文自然序;空值两个方向都在最后;稳定", () => {
    const rows = [{ n: 10, s: "文件10" }, { n: null, s: "" }, { n: 9, s: "文件9" }, { n: 10, s: "b" }]
    expect(sortRows(rows, { key: "n", dir: "asc" }).map((r) => r.n)).toEqual([9, 10, 10, null])
    expect(sortRows(rows, { key: "n", dir: "desc" }).map((r) => r.n)).toEqual([10, 10, 9, null])
    expect(sortRows(rows, { key: "n", dir: "desc" }).map((r) => r.s).slice(0, 2)).toEqual(["文件10", "b"])
    const byText = sortRows(rows, { key: "s", dir: "asc" }).map((r) => r.s)
    expect(byText.indexOf("文件9")).toBeLessThan(byText.indexOf("文件10")) // 自然序:9 在 10 前
    expect(byText.at(-1)).toBe("")
    expect(compareCells(2, 10)).toBeLessThan(0)
    expect(rows[0]!.n).toBe(10) // 原数组不变
  })
  test("CSV:引号、逗号、换行加引号;公式开头加单引号防执行;数字原样", () => {
    const csv = toCsv(
      [{ key: "a", label: "名称" }, { key: "b", label: "值" }],
      [{ a: 'say "hi", ok', b: 1.5 }, { a: "=SUM(A1)", b: null }, { a: "两行\n文字", b: -3 }],
    )
    expect(csv).toBe('名称,值\r\n"say ""hi"", ok",1.5\r\n\'=SUM(A1),\r\n"两行\n文字",-3')
  })
})

describe("图表几何", () => {
  test("刻度取 1/2/2.5/5 × 10^n,上界覆盖最大值", () => {
    expect(niceScale(0, 87)).toEqual({ min: 0, max: 100, step: 25, ticks: [0, 25, 50, 75, 100] })
    expect(niceScale(0, 0).max).toBeGreaterThan(0)
    expect(niceScale(0, 1234).max).toBeGreaterThanOrEqual(1234)
  })
  test("小于 1 的量级不被取整成 0(R1:niceScale(0.001) 曾得上界 0)", () => {
    const scale = niceScale(0, 0.001)
    expect(scale).toEqual({ min: 0, max: 0.001, step: 0.00025, ticks: [0, 0.00025, 0.0005, 0.00075, 0.001] })
    expect(formatValue(0.00025)).toBe("0.00025")
  })
  test("有负值时范围跨过 0,柱从零基线向下,面积回到零基线(R1:负值曾被夹成 0)", () => {
    const scale = niceScale(-5, 10)
    expect(scale.min).toBeLessThanOrEqual(-5)
    expect(scale.max).toBeGreaterThanOrEqual(10)
    expect(scale.ticks).toContain(0)
    const plot = { x: 0, y: 0, width: 300, height: 150 }
    const zero = valueY(plot, 0, scale.min, scale.max)
    const [neg, nil, pos] = barRects(plot, [[-5, 0, 10]], scale.min, scale.max)
    expect(neg!.y).toBe(zero)
    expect(neg!.height).toBeGreaterThan(0)
    expect(nil!.height).toBe(0)
    expect(pos!.y + pos!.height).toBe(zero)
    expect(pos!.height / neg!.height).toBeCloseTo(2)
    expect(valueY(plot, -5, scale.min, scale.max)).toBeGreaterThan(zero)
    expect(areaPath(plot, [-5, 0, 10], scale.min, scale.max)).toContain(`${Math.round(zero * 100) / 100} Z`)
  })
  test("颜色只引用六个图表令牌并循环", () => {
    expect([0, 5, 6].map(chartColor)).toEqual(["var(--a-chart-1)", "var(--a-chart-6)", "var(--a-chart-1)"])
  })
  test("柱高与值成正比;折线点数等于类目数;环形零值无扇区、单项画整环", () => {
    const plot = { x: 0, y: 0, width: 100, height: 100 }
    const rects = barRects(plot, [[50, 100]], 0, 100)
    expect(rects.map((r) => r.height)).toEqual([50, 100])
    expect(linePath(plot, [1, 2, 3], 0, 3).split(" L").length).toBe(3)
    const arcs = donutArcs([1, 0, 3], 50, 50, 40, 25)
    expect(arcs.map((a) => a.share)).toEqual([0.25, 0, 0.75])
    expect(arcs[1]!.path).toBe("")
    expect(donutArcs([5], 50, 50, 40, 25)[0]!.path.match(/M/g)?.length).toBe(2)
    expect(donutArcs([0, 0], 50, 50, 40, 25)).toEqual([])
  })
})

describe("SchemaForm 纯逻辑", () => {
  const schema = {
    type: "object",
    properties: {
      name: { type: "string", title: "名称", minLength: 2, maxLength: 5 },
      mail: { type: "string", format: "email" },
      site: { type: "string", format: "uri" },
      day: { type: "string", format: "date" },
      count: { type: "integer", minimum: 1, maximum: 9, default: 3 },
      ratio: { type: "number" },
      on: { type: "boolean", default: true },
      tier: { type: "string", enum: ["a", "b"], enumNames: ["甲", "乙"] },
      size: { oneOf: [{ const: "s", title: "小" }, { const: "l", title: "大" }] },
    },
    required: ["name", "tier"],
  }
  const parsed = parseFormSchema(schema)
  const fields = parsed.ok ? parsed.fields : ([] as FieldSpec[])
  test("解析字段种类、标题、必填与选项标签", () => {
    expect(parsed.ok).toBe(true)
    expect(fields.map((f) => `${f.key}:${f.kind}${f.required ? "!" : ""}`)).toEqual(["name:string!", "mail:string", "site:string", "day:string", "count:number", "ratio:number", "on:boolean", "tier:enum!", "size:enum"])
    expect((fields[7] as Extract<FieldSpec, { kind: "enum" }>).options).toEqual([{ value: "a", label: "甲" }, { value: "b", label: "乙" }])
    expect((fields[8] as Extract<FieldSpec, { kind: "enum" }>).options.map((o) => o.label)).toEqual(["小", "大"])
    expect(initialValues(fields)).toMatchObject({ count: 3, on: true, name: undefined })
  })
  test("逐字段校验:必填、长度、格式、整数与范围、选项;可选字段留空不报", () => {
    const errors = validateForm(fields, { name: "a", mail: "nope", site: "not a url", day: "2026/1/1", count: 2.5, ratio: Number.NaN, tier: "c" })
    expect(errors).toEqual({ name: "至少 2 个字符", mail: "不是有效的邮箱地址", site: "不是有效的网址", day: "日期格式为 YYYY-MM-DD", count: "需要整数", ratio: "需要数字", tier: "请选择列表中的一项" })
    expect(validateForm(fields, {})).toEqual({ name: "必填", tier: "必填" })
    expect(validateForm(fields, { name: "ok", tier: "a", count: 10 })).toEqual({ count: "不能大于 9" })
    expect(validateForm(fields, { name: "ok", tier: "a", mail: "a@b.co", site: "https://x.dev", day: "2026-12-04" })).toEqual({})
  })
  test("提交只带有值的字段;不支持的定义直接说明原因", () => {
    expect(submittedValues(fields, { name: "ok", tier: "a", mail: "", on: false })).toEqual({ name: "ok", tier: "a", on: false })
    expect(parseFormSchema({ type: "object", properties: { nested: { type: "object" } } })).toEqual({ ok: false, error: expect.stringContaining("不受支持") })
    expect(parseFormSchema({ type: "object", properties: { list: { type: "array" } } })).toEqual({ ok: false, error: expect.stringContaining("没有给出可选值") })
    expect(parseFormSchema({ type: "array" }).ok).toBe(false)
  })
})

describe("SchemaForm 多选(MCP Elicitation 的 type: array)", () => {
  const parsed = parseFormSchema({
    type: "object",
    properties: {
      labels: { type: "array", title: "标签", items: { type: "string", enum: ["bug", "p0", "frontend"] }, minItems: 1, maxItems: 2, default: ["bug"] },
      teams: { type: "array", items: { anyOf: [{ const: "fe", title: "前端" }, { const: "be", title: "后端" }] } },
    },
    required: ["labels"],
  })
  const fields = parsed.ok ? parsed.fields : ([] as FieldSpec[])
  test("items.enum 与 items.anyOf 都解析成多选;默认值是数组", () => {
    expect(fields.map((f) => f.kind)).toEqual(["multiselect", "multiselect"])
    expect((fields[0] as Extract<FieldSpec, { kind: "multiselect" }>).minItems).toBe(1)
    expect((fields[1] as Extract<FieldSpec, { kind: "multiselect" }>).options).toEqual([{ value: "fe", label: "前端" }, { value: "be", label: "后端" }])
    expect(initialValues(fields)).toEqual({ labels: ["bug"], teams: [] })
  })
  test("必填、最少 / 最多项与列表外的值逐条报;可选多选留空不报、不提交", () => {
    expect(validateForm(fields, { labels: [], teams: [] })).toEqual({ labels: "必填" })
    expect(validateForm(fields, { labels: ["bug", "p0", "frontend"] })).toEqual({ labels: "最多选 2 项" })
    expect(validateForm(fields, { labels: ["nope"] })).toEqual({ labels: "包含列表之外的选项" })
    expect(validateForm(fields, { labels: ["p0"], teams: [] })).toEqual({})
    expect(submittedValues(fields, { labels: ["p0", "bug"], teams: [] })).toEqual({ labels: ["p0", "bug"] })
    const min2 = parseFormSchema({ type: "object", properties: { x: { type: "array", items: { enum: ["a", "b"] }, minItems: 2 } } })
    expect(validateForm(min2.ok ? min2.fields : [], { x: ["a"] })).toEqual({ x: "至少选 2 项" })
  })
})

describe("代码着色与 diff", () => {
  test("关键字、字符串、数字、注释、函数名各归其类;多行注释跨行", () => {
    const [line1, line2, line3] = tokenize('const n = 42 // 答案\nfoo("x") /* a\nb */ return', "ts")
    expect(line1!.filter((t) => t.cls).map((t) => `${t.cls}:${t.text}`)).toEqual(["k:const", "n:42", "c:// 答案"])
    expect(line2!.filter((t) => t.cls).map((t) => `${t.cls}:${t.text}`)).toEqual(["f:foo", 's:"x"', "c:/* a"])
    expect(line3!.filter((t) => t.cls).map((t) => `${t.cls}:${t.text}`)).toEqual(["c:b */", "k:return"])
    expect(tokenize("# note", "python")[0]).toEqual([{ text: "# note", cls: "c" }])
    expect(tokenize("a#b", "ts")[0]!.some((t) => t.cls === "c")).toBe(false)
  })
  test("统一 diff:行号随段头推进,增删计数,文件头略过", () => {
    const diff = ["diff --git a/x b/x", "--- a/x", "+++ b/x", "@@ -10,3 +10,4 @@ fn", " keep", "-old", "+new", "+more", " tail"].join("\n")
    const parsed = parseUnifiedDiff(diff)
    expect([parsed.added, parsed.removed]).toEqual([2, 1])
    expect(parsed.lines.map((l) => `${l.kind}:${l.oldNo ?? ""}/${l.newNo ?? ""}`)).toEqual(["hunk:/", "ctx:10/10", "del:11/", "add:/11", "add:/12", "ctx:12/13"])
  })
})

describe("媒体时间", () => {
  test("显示、解析与文字里的 [mm:ss] 跳转点", () => {
    expect([formatTime(65), formatTime(3723), formatTime(-4), formatTime(Number.NaN)]).toEqual(["1:05", "1:02:03", "0:00", "0:00"])
    expect([parseTimestamp("[03:12]"), parseTimestamp("1:02:03"), parseTimestamp("3:75"), parseTimestamp("1:60:00"), parseTimestamp("x")]).toEqual([192, 3723, null, null, null])
    expect(findTimestamps("开场 [00:05] 报价在 [12:30],结论 [1:02:03];[9:99] 不算").map((h) => h.seconds)).toEqual([5, 750, 3723])
    expect([clampTime(-3, 10), clampTime(30, 10), clampTime(30, Number.NaN)]).toEqual([0, 10, 30])
  })
  test("缩放夹在 50%～300%,步长 25%", () => {
    expect([clampZoom(0.1), clampZoom(1.1), clampZoom(9)]).toEqual([0.5, 1, 3])
  })
})

describe("只有一个 solid-js", () => {
  test("ui-mac 与每个无头依赖解析到同一份 solid-js", () => {
    const uiMac = join(import.meta.dir, "../../..")
    const own = require.resolve("solid-js/package.json", { paths: [uiMac] })
    for (const dep of ["@kobalte/core", "@corvu/drawer", "solid-sonner", "@tanstack/solid-virtual"]) {
      const depDir = dirname(require.resolve(`${dep}/package.json`, { paths: [uiMac] }))
      expect(require.resolve("solid-js/package.json", { paths: [depDir] }), dep).toBe(own)
    }
  })
})

describe("附件标签(#1958 R1)", () => {
  const css = readFileSync(join(import.meta.dir, "components.css"), "utf8")
  const rule = (selector: string) =>
    [...css.matchAll(/(^|\n)([^{}\n]+)\{([^}]*)\}/g)].filter((m) => m[2]!.trim() === selector).map((m) => m[3]!).join(";")

  test("可点的标签主体不叫 .main(会被 .ui-root .main 的纵向排布吃掉);「旧版本」与叉号不换行、不被挤压", () => {
    expect(css).not.toMatch(/\.ui-chip \.main\b/)
    expect(rule(".ui-chip .chip-main")).toContain("display: inline-flex")
    expect(rule(".ui-chip .sz")).toContain("flex: none")
    expect(rule(".ui-chip .sz")).toContain("white-space: nowrap")
    expect(rule(".ui-chip .x")).toContain("flex: none")
  })
})

describe("V2 运行权限色(#1550 一档一色)", () => {
  const css = readFileSync(join(import.meta.dir, "tokens.css"), "utf8")
  const v2 = css.slice(css.indexOf("\n.ui-root {"))
  const samples = readFileSync(join(import.meta.dir, "../../../../../docs/design/2026-12-04-ux-v2-samples/tokens.css"), "utf8")
  const blocks = (source: string) =>
    [...source.matchAll(/\{([^{}]*--a-perm-allow:[^{}]*)\}/g)].map((m) => {
      const read = (name: string) => m[1].match(new RegExp(`${name}:\\s*(#[0-9a-fA-F]{6})`))?.[1]?.toLowerCase()
      return {
        tiers: ["--a-perm-readonly", "--a-perm-ask", "--a-perm-allow", "--a-perm-unsandboxed"].map(read),
        amber: [read("--a-warning"), read("--a-warning-on-subtle")],
      }
    })

  test("浅色、深色、跟随系统三块:四档各一色,「全部批准」不是琥珀色", () => {
    for (const source of [v2, samples]) {
      const found = blocks(source)
      expect(found.length).toBe(source === v2 ? 3 : 2)
      for (const { tiers, amber } of found) {
        expect(tiers.every(Boolean)).toBe(true)
        expect(new Set(tiers).size).toBe(4)
        for (const color of amber) expect(tiers).not.toContain(color)
      }
    }
  })
})

// #1994 design §4.7:从外壳到真实滚动体的高度链。规则回退(例如 .cs-body 回到 overflow: hidden,它会压过 .ui-scroll-y)
// 时这里先红:侧栏 / 设置 / 抽屉里条目多了就再也滚不到底。
describe("外壳有界滚动与无顶栏预览(#1994 AC-07)", () => {
  const css = readFileSync(join(import.meta.dir, "components.css"), "utf8")
  const rule = (selector: string) =>
    [...css.matchAll(/(^|\n)([^{}\n]+)\{([^}]*)\}/g)].filter((m) => m[2]!.trim() === selector).map((m) => m[3]!).join(";")

  test("侧栏内容体、设置页面体、抽屉正文各自纵向滚动;中间的 flex 宿主可收缩", () => {
    for (const selector of [".ui-root .cs-body", ".ui-root .page", ".ui-sheet-b"]) {
      expect(rule(selector), selector).toContain("min-height: 0")
      expect(rule(selector), selector).toContain("overflow-y: auto")
      expect(rule(selector), selector).not.toMatch(/(^|;)\s*overflow: hidden/)
    }
    expect(rule(".ui-root .main")).toContain("min-height: 0")
    expect(rule(".ui-root .cs")).toContain("min-height: 0")
  })

  test("文件页签 32px 紧凑行与右侧等宽字节列;预览正文不画外框,状态条只在有状态时出现", () => {
    expect(rule(".ui-filelist .ui-tree-row")).toContain("height: 32px")
    expect(rule(".ui-filelist .ui-tree-row .meta")).toContain("font-variant-numeric: tabular-nums")
    expect(rule(".ui-frame.ui-preview")).toContain("border: 0")
    expect(rule(".ui-tabs-h > .ui-tabs")).toContain("flex: 1")
    expect(rule(".ui-tabs-acts")).toContain("flex: none")
  })

  test("排队消息:每行一个「⋯」,没有悬停才出现的图标组", () => {
    expect(css).not.toMatch(/\.ui-queue-i \.hov\b/)
    expect(rule(".ui-queue-i .menu-t")).toContain("flex: none")
  })
})
