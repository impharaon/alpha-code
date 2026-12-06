// 前端设计系统门(scripts/assert-frontend-design-system.ts)的行为判据。每条规则都先证明它认得出已知的坏,
// 再证明合法写法不误报;最后在真仓上跑同一份扫描与对账,并证明对账本身会因多一处 / 少一处而变红。
import { describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import {
  RATCHET_FILE,
  RENDERER,
  TOKEN_SOURCE,
  checkCss,
  checkTsx,
  colorLiteralIn,
  unwrapVars,
  importViolation,
  judge,
  parseCssDeclarations,
  parseRatchet,
  scanRepo,
  zoneOf,
  type Violation,
} from "../../../../../scripts/assert-frontend-design-system"

const REPO = resolve(import.meta.dir, "../../../../..")
const FEATURE = `${RENDERER}/features/chat/view.tsx`
const LEGACY = `${RENDERER}/codepuppy-ui/legacy.tsx`
const DS = `${RENDERER}/design-system/widget.tsx`
const rules = (list: ReadonlyArray<Violation>) => list.map((v) => v.rule).sort()
const tsx = (source: string, path = FEATURE) => checkTsx(path, source).violations

describe("区域划分", () => {
  test("五个新目录与存量路径", () => {
    expect(zoneOf(`${RENDERER}/design-system/x.tsx`)).toBe("design-system")
    expect(zoneOf(`${RENDERER}/shell/app.tsx`)).toBe("strict")
    expect(zoneOf(`${RENDERER}/features/chat/view.tsx`)).toBe("strict")
    expect(zoneOf(`${RENDERER}/stores/session.ts`)).toBe("strict")
    expect(zoneOf(`${RENDERER}/services/account.ts`)).toBe("strict")
    // 根目录下同名文件不是那一层
    expect(zoneOf(`${RENDERER}/shell.tsx`)).toBe("legacy")
    expect(zoneOf(`${RENDERER}/codepuppy-ui/x.tsx`)).toBe("legacy")
  })
})

describe("TSX:原生控件、冒充 role、原生 title", () => {
  test("已知的坏:原生 button / input / select / textarea / svg", () => {
    const found = tsx(`export const A = () => <div><button>x</button><input /><select /><textarea /><svg /></div>`)
    expect(found.filter((v) => v.rule === "intrinsic-control").map((v) => v.detail)).toEqual(["<button>", "<input>", "<select>", "<textarea>", "<svg>"])
  })
  test("合法:组件与成员标签不算", () => {
    expect(tsx(`export const A = () => <><Button>x</Button><Icon name="x" /><KSwitch.Input /><Foo.Bar /></>`)).toEqual([])
  })
  test("已知的坏:小写标签上的 role=checkbox/switch/tab/tablist/menu/dialog,含表达式字符串", () => {
    const found = tsx(`export const A = () => <><div role="switch" /><span role={"tab"} /><ul role={\`menu\`} /><div role="dialog" /></>`)
    expect(found.map((v) => v.detail)).toEqual(['<div role="switch">', '<span role="tab">', '<ul role="menu">', '<div role="dialog">'])
  })
  test("合法:其他 role 与组件上的 role", () => {
    expect(tsx(`export const A = () => <><div role="group" /><section role="region" /><Switch role="switch" /></>`)).toEqual([])
  })
  test("已知的坏:小写 HTML 标签的 title", () => {
    const found = tsx(`export const A = () => <><span title="说明">x</span><td title={name} /></>`)
    expect(found.map((v) => v.detail)).toEqual(["<span title>", "<td title>"])
  })
  test("合法:组件 title prop、SVG 的 <title> 节点、iframe 的可访问名称", () => {
    const found = tsx(`export const A = () => <><Dialog title="确认" /><SettingRow title="主题" /><svg><title>图</title><rect title="x" /></svg><iframe title="预览" /></>`)
    expect(rules(found)).toEqual(["intrinsic-control"]) // 只有 <svg> 本身
  })
  test("内联 style:颜色字面量与 --a-* 重声明", () => {
    const found = tsx(`export const A = () => <><div style={{ color: "#fff", background: "var(--a-surface)" }} /><i style={{ "--a-text": "1" }} /><b style="color: red" /></>`)
    expect(found.map((v) => `${v.rule} ${v.detail}`)).toEqual(["color-literal style color: #fff", "token-redeclare --a-text", "color-literal style color: red"])
    expect(tsx(`export const A = () => <div style={{ fontFamily: "Black Ops", color: "currentColor", width: \`\${w}px\` }} />`)).toEqual([])
  })
  test("R1:组件标签上的 style 同样检查(<Button style> 会原样落到 DOM)", () => {
    const found = tsx(`export const A = () => <><Button style={{ color: "#ff0000", "--a-text": "#fff" }} /><Foo.Bar style="background: red" /><Button style={{ color: "var(--a-text)" }} /></>`)
    expect(found.map((v) => `${v.rule} ${v.detail}`)).toEqual(["color-literal style color: #ff0000", "token-redeclare --a-text", "color-literal style --a-text: #fff", "color-literal style background: red"])
  })
  test("导入收集:静态、再导出、类型导入与动态 import(含非字面量)", () => {
    const { imports } = checkTsx(FEATURE, `import a from "./a"\nimport type { B } from "../b"\nexport * from "./c"\nconst d = import("./d")\nconst e = import(\`./\${name}\`)`)
    expect(imports.map((ref) => ref.specifier)).toEqual(["./a", "../b", "./c", "./d", undefined])
  })
})

describe("每服务器单客户端单事件流(DESIGN-v033-core-reliability §4.3)", () => {
  const OWNERS = { client: `${RENDERER}/stores/engine-server.tsx`, stream: `${RENDERER}/stores/engine-sync.tsx` }
  test("已知的坏:存量与新目录里自建引擎客户端或自订事件流", () => {
    expect(rules(tsx(`const c = createEngineClient(conn, {})`, LEGACY))).toEqual(["engine-client-owner"])
    expect(rules(tsx(`void streamEngineEvents(api, emit, { signal })`, `${RENDERER}/sidebar/use-projects.ts`))).toEqual(["engine-client-owner"])
    expect(rules(tsx(`const c = services.createEngineClient(conn)`, FEATURE))).toEqual(["engine-client-owner"])
    expect(rules(tsx(`void streamEngineEvents(api, emit, { signal })`, OWNERS.client))).toEqual(["engine-client-owner"])
    expect(judge(tsx(`const c = createEngineClient(conn, {})`, LEGACY), [])).toHaveLength(1)
  })
  test("合法:两个属主各自的那一处、类型引用与定义本身", () => {
    expect(tsx(`const client = createEngineClient(conn, input.client)`, OWNERS.client)).toEqual([])
    expect(tsx(`await streamEngineEvents(api, apply, { signal })`, OWNERS.stream)).toEqual([])
    expect(tsx(`export type EngineClient = ReturnType<typeof createEngineClient>\nexport function createEngineClient(conn) {}`, `${RENDERER}/services/engine-client.ts`)).toEqual([])
  })
})

describe("CSS:颜色字面量与令牌唯一声明源", () => {
  test("已知的坏:hex、颜色函数、命名色、var() 回退里的字面量", () => {
    for (const [property, value] of [
      ["color", "#fff"],
      ["background", "rgba(0, 0, 0, 0.1)"],
      ["border-color", "oklch(0.7 0.1 200)"],
      ["color", "red"],
      ["color", "var(--a-text, #000)"],
      ["background", "color-mix(in srgb, tomato 20%, transparent)"],
    ] as const) {
      expect(colorLiteralIn(property, value), `${property}: ${value}`).toBeDefined()
    }
  })
  test("R1:var() 的回退值照常检查(含嵌套),令牌名本身不算", () => {
    expect(colorLiteralIn("color", "var(--a-text, red)")).toBe("red")
    expect(colorLiteralIn("color", "var(--a-text, #ff0000)")).toBe("#ff0000")
    expect(colorLiteralIn("color", "var(--a-text, var(--a-ink, tomato))")).toBe("tomato")
    expect(colorLiteralIn("border", "1px solid var(--a-border, var(--a-divider))")).toBeUndefined()
    expect(colorLiteralIn("color", "var(--a-red)")).toBeUndefined()
    expect(unwrapVars("var(--a, calc(1px + 2px)) solid")).toContain("solid")
    expect(tsx(`export const A = () => <div style={{ color: "var(--a-text, red)" }} />`).map((v) => v.detail)).toEqual(["style color: red"])
    expect(checkCss(`${RENDERER}/features/x.css`, `.a { color: var(--a-text, red); }`).map((v) => v.rule)).toEqual(["color-literal"])
  })
  test("合法:令牌、语义值、名字型属性、字符串与 url 片段、用令牌调色", () => {
    for (const [property, value] of [
      ["color", "var(--a-text)"],
      ["background", "transparent"],
      ["border-color", "currentColor"],
      ["color", "inherit"],
      ["font-family", '"Red Hat Text", sans-serif'],
      ["animation", "tomato 1s linear"],
      ["background", "url(#red)"],
      ["background", "color-mix(in oklch, var(--a-primary) 20%, transparent)"],
      ["box-shadow", "inset 0 0 0 1px var(--a-border)"],
    ] as const) {
      expect(colorLiteralIn(property, value), `${property}: ${value}`).toBeUndefined()
    }
  })
  test("声明解析:注释、@media 嵌套、字符串里的分号与括号", () => {
    const found = checkCss(`${RENDERER}/codepuppy-ui/x.css`, `/* color: #fff */\n@media (min-width: 1px) {\n  .a { content: "a;b{"; color: #123; }\n}\n.b { background: url(data:x;y) }`)
    expect(found.map((v) => `${v.line} ${v.detail}`)).toEqual(["3 color: #123"])
  })
  test("已知的坏:令牌源之外声明 --a-*", () => {
    const found = checkCss(`${RENDERER}/design-system/components.css`, `.x { --a-text: var(--a-ink); --kv-cols: 3; }`)
    expect(found.map((v) => `${v.rule} ${v.detail}`)).toEqual(["token-redeclare --a-text"])
  })
  test("令牌源:同一规则块重复与空值即红;不同块(主题层)同名合法;字面量本来就该在这里", () => {
    const found = checkCss(TOKEN_SOURCE, `:root { --a-x: #fff; --a-y: ; --a-x: #000; }\n.ui-root { --a-x: #111; }\n@media (prefers-color-scheme: dark) { :root { --a-x: #222; } }`)
    expect(found.map((v) => v.detail)).toEqual(["--a-y 的值为空", "--a-x 在同一规则块第 1 行已声明"])
  })
})

describe("页面根留在外壳主区的文档流里", () => {
  const LEGACY_CSS = `${RENDERER}/extensions/hub.css`
  const positioned = (css: string, path = LEGACY_CSS) => checkCss(path, css).filter((v) => v.rule === "page-root-position")
  const portaled = (source: string) => tsx(source, LEGACY).filter((v) => v.rule === "page-root-portal")

  test("每条声明带上所在规则的选择器(去注释;@media 里取内层规则)", () => {
    const decls = parseCssDeclarations(`/* .x { */ .a, .b > .c { color: var(--a-text); }\n@media (min-width: 1px) {\n  .d { top: 0 }\n}`)
    expect(decls.map((decl) => `${decl.selector} | ${decl.property}`)).toEqual([".a, .b > .c | color", ".d | top"])
  })

  test("已知的坏:页面根(data-top-level-page、codepuppy-page、以 -page 结尾的类)被定位成 fixed / absolute", () => {
    for (const css of [
      ".codepuppy-ext-page { position: fixed }",
      ":where(.codepuppy-auto-page) { position: absolute }",
      ".x, .codepuppy-ext-page { position: fixed }",
      "html body[data-codepuppy-sidebar] .codepuppy-page { position: fixed; inset: 0 }",
      '[data-top-level-page="hub"] { position: fixed }',
      ".codepuppy-settings-page { position: fixed !important }",
      "@media (min-width: 1px) { .codepuppy-auto-page { position: absolute } }",
      // 伪元素在 :is() 里面:这条规则仍然落在页面根上(主体不是伪元素)。
      ":is(.codepuppy-page, ::before) { position: fixed }",
      ".x, .codepuppy-page::before, .codepuppy-ext-page { position: fixed }",
    ]) {
      expect(positioned(css).length, css).toBe(1)
    }
  })

  test("合法:共享类、页面里的子元素、非脱离文档流的定位、主区宿主的复位、:not() 与字符串里的页面类", () => {
    for (const css of [
      ".a-ui .ui-popover { position: absolute }",
      ".codepuppy-ext-page .codepuppy-ext-menu { position: absolute }",
      ".codepuppy-ext-page > .x { position: fixed }",
      ".codepuppy-ext-page { position: relative }",
      '.ui-feature-host[data-feature="extensions"] > .codepuppy-page { position: static }',
      ".x:not(.codepuppy-page) { position: absolute }",
      '.a[title="a, .codepuppy-page"] { position: fixed }',
      // 主体是伪元素:定位的是页面里画出来的那一层,不是页面根。
      ".codepuppy-ext-page::before { position: absolute }",
      "[data-top-level-page]:after { position: absolute }",
    ]) {
      expect(positioned(css), css).toEqual([])
    }
  })

  test("三个区一律禁止,不进登记簿", () => {
    for (const path of [LEGACY_CSS, `${RENDERER}/features/hub/page.css`, `${RENDERER}/design-system/page.css`]) {
      const errors = judge(positioned(".codepuppy-page { position: fixed }", path), [])
      expect(errors, path).toHaveLength(1)
      expect(errors[0]).toContain(`${path}:1 [page-root-position]`)
    }
    expect(parseRatchet(`${LEGACY_CSS}\tpage-root-position\t1`).errors).toHaveLength(1)
    expect(parseRatchet(`${LEGACY}\tpage-root-portal\t1`).errors).toHaveLength(1)
  })

  test("已知的坏:带 data-top-level-page 的元素有 <Portal> 祖先(隔着 Show、渲染函数、深层元素也算)", () => {
    expect(portaled(`export const A = () => <Show when={x()}><Portal mount={host}><div class="a-ui codepuppy-page" data-top-level-page="hub" /></Portal></Show>`)).toHaveLength(1)
    expect(portaled(`export const A = () => <Portal><Show when={x()}>{(v) => <section><div data-top-level-page="automation">x</div></section>}</Show></Portal>`)).toHaveLength(1)
    expect(portaled(`export const A = () => <Web.Portal><main data-top-level-page="x" /></Web.Portal>`)).toHaveLength(1)
    expect(judge(portaled(`export const A = () => <Portal><div data-top-level-page="hub" /></Portal>`), [])).toHaveLength(1)
  })

  test("合法:页面根直接渲染;Portal 里只有弹层", () => {
    expect(portaled(`export const A = () => <><div data-top-level-page="hub" /><Portal><div class="menu" /></Portal></>`)).toEqual([])
    expect(portaled(`export const A = () => <Portal />`)).toEqual([])
  })
})

describe("模块图:四层单向", () => {
  const r = (path: string) => `${RENDERER}/${path}`
  test("已知的坏", () => {
    expect(importViolation(r("design-system/a.tsx"), r("codepuppy-ui/b.tsx"))).toBeDefined()
    expect(importViolation(r("design-system/a.tsx"), "packages/ui-mac/src/preload/types.ts")).toBeDefined()
    expect(importViolation(r("design-system/a.tsx"), r("stores/s.ts"))).toBeDefined()
    expect(importViolation(r("services/a.ts"), r("stores/s.ts"))).toBeDefined()
    expect(importViolation(r("stores/a.ts"), r("features/chat/index.ts"))).toBeDefined()
    expect(importViolation(r("features/chat/a.tsx"), r("shell/app.tsx"))).toBeDefined()
    expect(importViolation(r("features/chat/a.tsx"), r("features/settings/rows.tsx"))).toBeDefined()
    expect(importViolation(r("shell/app.tsx"), r("features/settings/rows.tsx"))).toBeDefined()
  })
  test("合法", () => {
    expect(importViolation(r("design-system/a.tsx"), "packages/ui-mac/src/shared/rich-block-manifest.ts")).toBeUndefined()
    expect(importViolation(r("design-system/a.tsx"), r("design-system/b.tsx"))).toBeUndefined()
    expect(importViolation(r("stores/a.ts"), r("services/s.ts"))).toBeUndefined()
    expect(importViolation(r("features/chat/a.tsx"), r("features/chat/b.tsx"))).toBeUndefined()
    expect(importViolation(r("features/chat/a.tsx"), r("features/settings/index.ts"))).toBeUndefined()
    expect(importViolation(r("shell/app.tsx"), r("features/settings/index.tsx"))).toBeUndefined()
    expect(importViolation(r("codepuppy-ui/x.tsx"), r("shell/app.tsx"))).toBeUndefined()
  })
})

describe("扫描:在临时仓上端到端", () => {
  test("新目录零容忍,存量与测试文件不进零容忍判定", () => {
    const root = mkdtempSync(join(tmpdir(), "ds-gate-"))
    const write = (path: string, text: string) => {
      mkdirSync(dirname(join(root, path)), { recursive: true })
      writeFileSync(join(root, path), text)
    }
    write(`${RENDERER}/features/chat/view.tsx`, `import x from "../settings/rows"\nconst m = import(\`./\${n}\`)\nexport const V = () => <button title="x">x</button>`)
    write(`${RENDERER}/features/settings/rows.tsx`, `export default 1`)
    write(`${RENDERER}/design-system/x-test-runtime.tsx`, `export {}`)
    write(`${RENDERER}/design-system/a.css`, `.a { color: #fff }`)
    write(`${RENDERER}/codepuppy-ui/old.tsx`, `export const O = () => <button>x</button>`)
    write(`${RENDERER}/features/chat/view.test.tsx`, `export const T = () => <button>x</button>`)
    const found = scanRepo(root)
    const strict = judge(found, [])
    expect(found.filter((v) => v.path.endsWith(".test.tsx"))).toEqual([])
    expect(found.map((v) => `${v.path.replace(`${RENDERER}/`, "")} ${v.rule}`).sort()).toEqual([
      "codepuppy-ui/old.tsx intrinsic-control",
      "design-system/a.css color-literal",
      "design-system/x-test-runtime.tsx test-runtime-file",
      "features/chat/view.tsx dynamic-import",
      "features/chat/view.tsx html-title",
      "features/chat/view.tsx import-direction",
      "features/chat/view.tsx intrinsic-control",
    ])
    // 未登记的存量违规同样是错;登记之后才放行
    expect(strict.some((e) => e.includes("codepuppy-ui/old.tsx") && e.includes("新增违规"))).toBe(true)
    const legacyRow = parseRatchet(`${RENDERER}/codepuppy-ui/old.tsx\tintrinsic-control\t1`)
    expect(judge(found, legacyRow.rows).some((e) => e.includes("old.tsx"))).toBe(false)
  })
})

describe("登记簿:格式与双向对账", () => {
  const legacy = (count: number): Violation[] => Array.from({ length: count }, (_, i) => ({ path: LEGACY, rule: "intrinsic-control", line: i + 1, detail: "<button>" }))
  test("格式错误、未知规则、零条数、重复、新目录登记一律拒绝", () => {
    const { errors } = parseRatchet(
      [`${LEGACY}\tintrinsic-control`, `${LEGACY}\tno-such-rule\t1`, `${LEGACY}\thtml-title\t0`, `${LEGACY}\tintrinsic-control\t2`, `${LEGACY}\tintrinsic-control\t2`, `${DS}\thtml-title\t1`, `${FEATURE}\tintrinsic-control\t1`, `other/x.tsx\thtml-title\t1`].join("\n"),
    )
    expect(errors.length).toBe(7)
  })
  test("相等 ⇒ 绿;多一处 ⇒ 新增违规;少一处 ⇒ 要求下调;登记了但实测为零 ⇒ 要求删行", () => {
    const rows = parseRatchet(`${LEGACY}\tintrinsic-control\t2`).rows
    expect(judge(legacy(2), rows)).toEqual([])
    expect(judge(legacy(3), rows)[0]).toContain("新增违规")
    expect(judge(legacy(1), rows)[0]).toContain("降到 1")
    expect(judge([], rows)[0]).toContain("删掉")
  })
  test("零容忍区的违规不看登记簿", () => {
    expect(judge([{ path: FEATURE, rule: "intrinsic-control", line: 3, detail: "<button>" }], [])).toEqual([`${FEATURE}:3 [intrinsic-control] <button>`])
  })
})

describe("真仓", () => {
  const violations = scanRepo(REPO)
  const parsed = parseRatchet(readFileSync(join(REPO, RATCHET_FILE), "utf8"))
  test("新五层零违规,存量与登记簿逐格相等(0 未登记、0 过期)", () => {
    expect(parsed.errors).toEqual([])
    expect(judge(violations, parsed.rows)).toEqual([])
    expect(violations.filter((v) => zoneOf(v.path) !== "legacy")).toEqual([])
  })
  test("同一份对账在真仓上测得出已知的坏:多一处、少一处都红", () => {
    const first = parsed.rows[0]!
    const extra: Violation = { path: first.path, rule: first.rule, line: 1, detail: "注入" }
    expect(judge([...violations, extra], parsed.rows).length).toBe(1)
    const index = violations.findIndex((v) => v.path === first.path && v.rule === first.rule)
    expect(judge(violations.filter((_, i) => i !== index), parsed.rows).length).toBe(1)
    expect(judge([...violations, { path: DS, rule: "html-title", line: 1, detail: "<span title>" }], parsed.rows).length).toBe(1)
  })
})
