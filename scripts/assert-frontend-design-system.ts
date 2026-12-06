#!/usr/bin/env bun
// 前端设计系统机械门(ADR-056 §3 模块图 / ADR-057 决定 4)。本地门 [6/14] 位调用;不进 CI_STEPS。
//
// 判什么(packages/ui-mac/src/renderer 下的生产源码;测试与 cases 文件不判):
//   TSX(TypeScript 编译器 AST,不用正则扫源码):
//     intrinsic-control  小写 <button>/<input>/<select>/<textarea>/<svg>
//     role-spoof         小写标签上 role="checkbox|switch|tab|tablist|menu|dialog"(绕过组件库的同义写法)
//     html-title         小写 HTML 标签的 title=(原生提示;组件的 title prop 与 SVG 的 <title> 节点不算)
//     color-literal      内联 style 里的颜色字面量(小写标签与组件标签都查)
//     token-redeclare    内联 style 里声明 --a-*
//     import-direction   四层单向依赖:design-system → stores+services → features → shell
//     dynamic-import     新五层里不可静态解析的 import(expr)
//     page-root-portal   带 data-top-level-page 的页面根有 <Portal> 祖先(隔着 Show、渲染函数也算):页面根渲染在
//                        外壳主区宿主里,不经 Portal 挪到别处(#1908)
//   CSS(声明级解析):
//     color-literal      hex / rgb / hsl / oklch 等颜色函数 / 命名色(令牌名、transparent、currentColor 等语义值除外;
//                        var(--x, 回退) 的回退值照常检查)
//     token-redeclare    design-system/tokens.css 之外声明 --a-*
//     token-duplicate    tokens.css 同一个规则块里重复声明同一令牌,或值为空
//     page-root-position 页面根被定位成 fixed / absolute(#1908):规则的选择器列表(按最外层逗号切开)里任一个
//                        选择器的主体复合选择器(最后一个组合符之后那段)含 [data-top-level-page 或以 -page 结尾的类;
//                        :not(…) 与引号里的内容不算。页面根留在外壳主区的文档流里,尺寸由外壳的网格给
//   文件:
//     test-runtime-file  生产 renderer 里的 *-test-runtime.*
//   引擎连接(ADR-056 决定 2,DESIGN-v033-core-reliability §4.3):
//     engine-client-owner  调用 createEngineClient / streamEngineEvents 的地方不是它们唯一的属主
//                          (stores/engine-server.tsx 构造客户端、stores/engine-sync.tsx 订事件流);全部区域零容忍
//
// 怎么判:design-system/ 与 stores|services|features|shell/ 五个新目录零容忍(design-system 内部可以用原生元素
// 实现组件,但不得用原生 title、不得写颜色字面量、不得向上导入);renderer 其余存量路径按
// scripts/frontend-design-ratchet.tsv 双向棘轮 —— 实测多于登记即红(新增违规),实测少于登记也红(修好了就把
// 登记降下来),新目录不得登记。没有 --update:登记簿只能由人手写的 diff 改。
//
// 用法:bun scripts/assert-frontend-design-system.ts            判定,0 = 全绿,1 = 有违规或登记簿坏了
//       bun scripts/assert-frontend-design-system.ts --report   按登记簿格式打印存量实测(只读,不写文件)
import ts from "typescript"
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs"
import { dirname, join, posix, relative, resolve, sep } from "node:path"

export const RENDERER = "packages/ui-mac/src/renderer"
export const TOKEN_SOURCE = `${RENDERER}/design-system/tokens.css`
export const RATCHET_FILE = "scripts/frontend-design-ratchet.tsv"
const UI_MAC_SRC = "packages/ui-mac/src"

export const RULES = [
  "intrinsic-control",
  "role-spoof",
  "html-title",
  "color-literal",
  "token-redeclare",
  "token-duplicate",
  "import-direction",
  "dynamic-import",
  "test-runtime-file",
  "engine-client-owner",
  "page-root-position",
  "page-root-portal",
] as const
export type Rule = (typeof RULES)[number]
export type Violation = { path: string; rule: Rule; line: number; detail: string }
export type Zone = "design-system" | "strict" | "legacy"

const STRICT_LAYERS = new Set(["stores", "services", "features", "shell"])
const INTRINSIC_CONTROLS = new Set(["button", "input", "select", "textarea", "svg"])
const SPOOF_ROLES = new Set(["checkbox", "switch", "tab", "tablist", "menu", "dialog"])
// SVG 内部元素不是 HTML,其 title 属性不产生原生提示;iframe 的 title 是可访问名称而不是提示。
const NON_HTML_TITLE = new Set(["svg", "g", "path", "circle", "rect", "line", "polyline", "polygon", "ellipse", "text", "tspan", "use", "symbol", "defs", "iframe"])

/** 每条规则在三个区域的处置。 */
const POLICY: Record<Rule, Record<Zone, "forbid" | "ratchet" | "allow">> = {
  "intrinsic-control": { "design-system": "allow", strict: "forbid", legacy: "ratchet" },
  "role-spoof": { "design-system": "allow", strict: "forbid", legacy: "ratchet" },
  "html-title": { "design-system": "forbid", strict: "forbid", legacy: "ratchet" },
  "color-literal": { "design-system": "forbid", strict: "forbid", legacy: "ratchet" },
  "token-redeclare": { "design-system": "forbid", strict: "forbid", legacy: "ratchet" },
  "token-duplicate": { "design-system": "forbid", strict: "forbid", legacy: "forbid" },
  "import-direction": { "design-system": "forbid", strict: "forbid", legacy: "allow" },
  "dynamic-import": { "design-system": "forbid", strict: "forbid", legacy: "allow" },
  "test-runtime-file": { "design-system": "forbid", strict: "forbid", legacy: "ratchet" },
  "engine-client-owner": { "design-system": "forbid", strict: "forbid", legacy: "forbid" },
  "page-root-position": { "design-system": "forbid", strict: "forbid", legacy: "forbid" },
  "page-root-portal": { "design-system": "forbid", strict: "forbid", legacy: "forbid" },
}

/** 每服务器一个原生客户端、一条事件流:这两个函数在渲染端生产代码里各只有一个调用点(只减不增)。 */
const ENGINE_CONNECTION_OWNERS: Record<string, string> = {
  createEngineClient: `${RENDERER}/stores/engine-server.tsx`,
  streamEngineEvents: `${RENDERER}/stores/engine-sync.tsx`,
}

export function zoneOf(path: string): Zone {
  const inner = path.startsWith(`${RENDERER}/`) ? path.slice(RENDERER.length + 1) : path
  const first = inner.split("/")[0] ?? ""
  if (first === "design-system") return "design-system"
  return STRICT_LAYERS.has(first) && inner.includes("/") ? "strict" : "legacy"
}

export function policyOf(path: string, rule: Rule): "forbid" | "ratchet" | "allow" {
  return POLICY[rule][zoneOf(path)]
}

export function isTestFile(path: string): boolean {
  return /\.(test|cases|spec)\.[cm]?[jt]sx?$/.test(path) || path.includes("/test-component/") || path.includes("/__tests__/")
}

// ───────────────────────────── 颜色字面量 ─────────────────────────────

const NAMED_COLORS = new Set(
  (
    "aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown burlywood cadetblue " +
    "chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey " +
    "darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen darkslateblue darkslategray " +
    "darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen " +
    "fuchsia gainsboro ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki lavender " +
    "lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray lightgreen lightgrey " +
    "lightpink lightsalmon lightseagreen lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen " +
    "magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen " +
    "mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy oldlace olive olivedrab orange " +
    "orangered orchid palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple " +
    "rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue slateblue slategray " +
    "slategrey snow springgreen steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen"
  ).split(" "),
)
// 这些属性的取值是名字(字体、动画名、网格区名),与颜色同名也不是颜色。
const NAME_VALUED_PROPS = new Set(["font", "font-family", "animation", "animation-name", "transition", "transition-property", "will-change", "content", "grid-area", "grid-template-areas", "counter-reset", "counter-increment", "quotes", "view-transition-name"])
// color-mix() 只是用令牌调色,本身不是字面量;它的参数照常逐个检查。
const COLOR_FUNCTION = /(?<![\w-])(rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(/i
const HEX = /#[0-9a-f]{3,8}(?![\w-])/i

/** 声明值里的颜色字面量(找到返回那一段,没有返回 undefined)。 */
export function colorLiteralIn(property: string, value: string): string | undefined {
  const stripped = value.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/g, '""').replace(/url\([^)]*\)/gi, "url()")
  const hex = HEX.exec(stripped)
  if (hex) return hex[0]
  const fn = COLOR_FUNCTION.exec(stripped)
  if (fn) return `${fn[1]}()`
  if (NAME_VALUED_PROPS.has(property.toLowerCase())) return undefined
  const named = unwrapVars(stripped).match(/[a-z][a-z-]*/gi)?.find((word) => NAMED_COLORS.has(word.toLowerCase()))
  return named
}

/**
 * 把每个 var(--名, 回退) 换成它的回退值(嵌套 var 递归展开):令牌名本身合法,回退值照常查颜色。
 * 括号按层数配对,不用 [^)]* 一刀切(那样 var(--a-text, red) 的 red 会被整段删掉)。
 */
export function unwrapVars(value: string): string {
  const open = /var\(/i.exec(value)
  if (!open) return value
  const start = open.index + open[0].length
  let depth = 1
  let comma = -1
  let end = start
  for (; end < value.length && depth > 0; end++) {
    const ch = value[end]
    if (ch === "(") depth++
    else if (ch === ")") depth--
    else if (ch === "," && depth === 1 && comma < 0) comma = end
  }
  const close = depth === 0 ? end - 1 : value.length
  const fallback = comma < 0 ? "" : value.slice(comma + 1, close)
  return `${value.slice(0, open.index)} ${unwrapVars(fallback)} ${unwrapVars(value.slice(Math.min(close + 1, value.length)))}`
}

// ───────────────────────────── CSS ─────────────────────────────

export type CssDeclaration = { property: string; value: string; line: number; block: number; selector: string }

/** 最小 CSS 声明解析:去注释,按 { } ; 切出声明(含 @media 等嵌套块),记录所在规则块编号、选择器(空白合并)与行号。 */
export function parseCssDeclarations(css: string): CssDeclaration[] {
  const text = css.replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, " "))
  const out: CssDeclaration[] = []
  const stack: number[] = []
  const selectors: string[] = []
  let blockCount = 0
  let start = 0
  let quote: string | undefined
  let paren = 0
  const lineAt = (offset: number) => text.slice(0, offset).split("\n").length
  const flush = (end: number) => {
    const raw = text.slice(start, end)
    const colon = raw.indexOf(":")
    if (stack.length > 0 && colon > 0) {
      const property = raw.slice(0, colon).trim()
      if (/^-{0,2}[a-zA-Z][\w-]*$/.test(property)) {
        const lead = raw.length - raw.trimStart().length
        out.push({ property, value: raw.slice(colon + 1).trim(), line: lineAt(start + lead), block: stack[stack.length - 1]!, selector: selectors[selectors.length - 1]! })
      }
    }
  }
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!
    if (quote) {
      if (ch === "\\") i++
      else if (ch === quote) quote = undefined
      continue
    }
    if (ch === '"' || ch === "'") quote = ch
    else if (ch === "(") paren++
    else if (ch === ")") paren = Math.max(0, paren - 1)
    else if (paren > 0) continue
    else if (ch === "{") {
      stack.push(++blockCount)
      selectors.push(text.slice(start, i).replace(/\s+/g, " ").trim())
      start = i + 1
    } else if (ch === ";") {
      flush(i)
      start = i + 1
    } else if (ch === "}") {
      flush(i)
      stack.pop()
      selectors.pop()
      start = i + 1
    }
  }
  return out
}

// ───────────────────────────── 页面根 ─────────────────────────────

/** 按最外层逗号切开选择器列表(括号、方括号与引号里的逗号不算)。 */
export function splitSelectorList(selector: string): string[] {
  const parts: string[] = []
  let depth = 0
  let quote: string | undefined
  let start = 0
  for (let i = 0; i < selector.length; i++) {
    const ch = selector[i]!
    if (quote) {
      if (ch === "\\") i++
      else if (ch === quote) quote = undefined
    } else if (ch === '"' || ch === "'") quote = ch
    else if (ch === "(" || ch === "[") depth++
    else if (ch === ")" || ch === "]") depth = Math.max(0, depth - 1)
    else if (ch === "," && depth === 0) {
      parts.push(selector.slice(start, i).trim())
      start = i + 1
    }
  }
  parts.push(selector.slice(start).trim())
  return parts.filter(Boolean)
}

/** 一个选择器的主体复合选择器:最外层最后一个组合符(空白、>、+、~)之后那段 —— 规则真正落到的元素。 */
export function subjectCompound(selector: string): string {
  let depth = 0
  let quote: string | undefined
  let from = 0
  for (let i = 0; i < selector.length; i++) {
    const ch = selector[i]!
    if (quote) {
      if (ch === "\\") i++
      else if (ch === quote) quote = undefined
    } else if (ch === '"' || ch === "'") quote = ch
    else if (ch === "(" || ch === "[") depth++
    else if (ch === ")" || ch === "]") depth = Math.max(0, depth - 1)
    else if (depth === 0 && (ch === " " || ch === ">" || ch === "+" || ch === "~")) from = i + 1
  }
  return selector.slice(from).trim()
}

/** 去掉引号里的内容与 :not(…)(按括号配对):它们不说明这条规则落在哪个元素上。 */
function withoutNegationsAndStrings(compound: string): string {
  let text = compound.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/g, '""')
  for (let at = text.search(/:not\(/i); at >= 0; at = text.search(/:not\(/i)) {
    let depth = 0
    let end = at + 4
    for (; end < text.length; end++) {
      if (text[end] === "(") depth++
      else if (text[end] === ")" && --depth === 0) break
    }
    text = text.slice(0, at) + text.slice(end + 1)
  }
  return text
}

const PAGE_ROOT_MARKER = /\[\s*data-top-level-page(?![\w-])|\.[\w-]*-page(?![\w-])/
const OUT_OF_FLOW = /^(fixed|absolute)(\s*!important)?$/i

// 主体是伪元素(::before 之类)时,定位的是页面里画出来的那一层,不是页面根本身。
const PSEUDO_ELEMENT = /::|:(before|after|first-line|first-letter)(?![\w-])/i

/** 只留最外层:括号与方括号里的内容去掉(:is(…, ::before) 里的伪元素不让整个主体变成伪元素)。 */
function outerLevel(compound: string): string {
  let depth = 0
  let text = ""
  for (const ch of compound) {
    if (ch === "(" || ch === "[") {
      if (depth === 0) text += ch
      depth++
    } else if (ch === ")" || ch === "]") {
      depth = Math.max(0, depth - 1)
      if (depth === 0) text += ch
    } else if (depth === 0) text += ch
  }
  return text
}

/** 规则落到的元素里有没有页面根(data-top-level-page,或以 -page 结尾的类)。主体本身是伪元素才不算。 */
export function targetsPageRoot(selector: string): boolean {
  return splitSelectorList(selector).some((one) => {
    const subject = withoutNegationsAndStrings(subjectCompound(one))
    return PAGE_ROOT_MARKER.test(subject) && !PSEUDO_ELEMENT.test(outerLevel(subject))
  })
}

export function checkCss(path: string, css: string): Violation[] {
  const violations: Violation[] = []
  const isTokenSource = path === TOKEN_SOURCE
  const seen = new Map<string, number>()
  for (const decl of parseCssDeclarations(css)) {
    if (decl.property.startsWith("--a-")) {
      if (!isTokenSource) violations.push({ path, rule: "token-redeclare", line: decl.line, detail: decl.property })
      else {
        const key = `${decl.block}\u0000${decl.property}`
        if (seen.has(key)) violations.push({ path, rule: "token-duplicate", line: decl.line, detail: `${decl.property} 在同一规则块第 ${seen.get(key)} 行已声明` })
        else seen.set(key, decl.line)
        if (decl.value === "") violations.push({ path, rule: "token-duplicate", line: decl.line, detail: `${decl.property} 的值为空` })
        continue
      }
    }
    if (isTokenSource) continue
    if (decl.property.toLowerCase() === "position" && OUT_OF_FLOW.test(decl.value) && targetsPageRoot(decl.selector))
      violations.push({ path, rule: "page-root-position", line: decl.line, detail: `${decl.selector} { position: ${decl.value} }` })
    const literal = colorLiteralIn(decl.property, decl.value)
    if (literal) violations.push({ path, rule: "color-literal", line: decl.line, detail: `${decl.property}: ${literal}` })
  }
  return violations
}

// ───────────────────────────── TSX ─────────────────────────────

function stringValue(node: ts.Node | undefined): string | undefined {
  if (!node) return undefined
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) return node.text
  if (ts.isJsxExpression(node)) return stringValue(node.expression)
  return undefined
}

function propertyName(name: ts.PropertyName): string | undefined {
  if (ts.isIdentifier(name) || ts.isStringLiteral(name) || ts.isNoSubstitutionTemplateLiteral(name)) return name.text
  return undefined
}

/** camelCase 的 style 键转成 CSS 属性名(颜色判据按属性名免检字体等)。 */
const cssProperty = (key: string) => (key.startsWith("--") ? key : key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`))

export type ImportRef = { specifier: string | undefined; line: number }

export function checkTsx(path: string, source: string): { violations: Violation[]; imports: ImportRef[] } {
  const kind = path.endsWith(".tsx") ? ts.ScriptKind.TSX : path.endsWith(".jsx") ? ts.ScriptKind.JSX : ts.ScriptKind.TS
  const sf = ts.createSourceFile(path, source, ts.ScriptTarget.Latest, true, kind)
  const violations: Violation[] = []
  const imports: ImportRef[] = []
  const line = (node: ts.Node) => sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1
  const styleChecks = (node: ts.Node, at: number) => {
    const text = stringValue(node)
    if (text !== undefined) {
      for (const decl of parseCssDeclarations(`x{${text}}`)) {
        if (decl.property.startsWith("--a-")) violations.push({ path, rule: "token-redeclare", line: at, detail: decl.property })
        const literal = colorLiteralIn(decl.property, decl.value)
        if (literal) violations.push({ path, rule: "color-literal", line: at, detail: `style ${decl.property}: ${literal}` })
      }
      return
    }
    const object = ts.isJsxExpression(node) && node.expression && ts.isObjectLiteralExpression(node.expression) ? node.expression : undefined
    for (const prop of object?.properties ?? []) {
      if (!ts.isPropertyAssignment(prop)) continue
      const key = propertyName(prop.name)
      if (!key) continue
      const property = cssProperty(key)
      if (property.startsWith("--a-")) violations.push({ path, rule: "token-redeclare", line: line(prop), detail: property })
      const value = stringValue(prop.initializer)
      const literal = value === undefined ? undefined : colorLiteralIn(property, value)
      if (literal) violations.push({ path, rule: "color-literal", line: line(prop), detail: `style ${property}: ${literal}` })
    }
  }
  const visitElement = (tag: ts.JsxTagNameExpression, attributes: ts.JsxAttributes) => {
    // style 对所有标签都查:组件(<Button style>)会把它原样转给 DOM,与小写标签同样落成内联样式。
    for (const attr of attributes.properties) {
      if (ts.isJsxAttribute(attr) && attr.name.getText(sf) === "style" && attr.initializer) styleChecks(attr.initializer, line(attr))
    }
    if (!ts.isIdentifier(tag) || !/^[a-z]/.test(tag.text)) return
    const name = tag.text
    if (INTRINSIC_CONTROLS.has(name)) violations.push({ path, rule: "intrinsic-control", line: line(tag), detail: `<${name}>` })
    for (const attr of attributes.properties) {
      if (!ts.isJsxAttribute(attr)) continue
      const attrName = attr.name.getText(sf)
      if (attrName === "role") {
        const role = stringValue(attr.initializer)
        if (role && SPOOF_ROLES.has(role)) violations.push({ path, rule: "role-spoof", line: line(attr), detail: `<${name} role="${role}">` })
      } else if (attrName === "title" && !NON_HTML_TITLE.has(name)) {
        violations.push({ path, rule: "html-title", line: line(attr), detail: `<${name} title>` })
      }
    }
  }
  const isPortal = (tag: ts.JsxTagNameExpression) =>
    (ts.isIdentifier(tag) && tag.text === "Portal") || (ts.isPropertyAccessExpression(tag) && tag.name.text === "Portal")
  const visit = (node: ts.Node, inPortal = false) => {
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      visitElement(node.tagName, node.attributes)
      const pageRoot = node.attributes.properties.some((attr) => ts.isJsxAttribute(attr) && attr.name.getText(sf) === "data-top-level-page")
      if (inPortal && pageRoot) violations.push({ path, rule: "page-root-portal", line: line(node), detail: `<${node.tagName.getText(sf)} data-top-level-page> 在 <Portal> 里` })
    }
    if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier && ts.isStringLiteral(node.moduleSpecifier)) {
      imports.push({ specifier: node.moduleSpecifier.text, line: line(node) })
    }
    if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
      imports.push({ specifier: stringValue(node.arguments[0]), line: line(node) })
    }
    if (ts.isCallExpression(node)) {
      const callee = ts.isIdentifier(node.expression) ? node.expression.text : ts.isPropertyAccessExpression(node.expression) ? node.expression.name.text : undefined
      const owner = callee !== undefined && Object.hasOwn(ENGINE_CONNECTION_OWNERS, callee) ? ENGINE_CONNECTION_OWNERS[callee] : undefined
      if (owner !== undefined && owner !== path) violations.push({ path, rule: "engine-client-owner", line: line(node), detail: `${callee}() 只由 ${owner.slice(RENDERER.length + 1)} 调用` })
    }
    const childInPortal = inPortal || (ts.isJsxElement(node) && isPortal(node.openingElement.tagName))
    ts.forEachChild(node, (child) => visit(child, childInPortal))
  }
  visit(sf)
  return { violations, imports }
}

// ───────────────────────────── 模块图 ─────────────────────────────

type Layer = { kind: "design-system" | "stores" | "services" | "features" | "shell" | "renderer" | "preload" | "main" | "shared" | "external"; feature?: string; rest?: string }

/** repo 相对路径(posix)所在的层。 */
export function layerOf(path: string): Layer {
  if (path.startsWith(`${RENDERER}/`)) {
    const [first = "", second, ...rest] = path.slice(RENDERER.length + 1).split("/")
    if (first === "design-system") return { kind: "design-system" }
    if (first === "features" && second !== undefined) return { kind: "features", feature: second, rest: rest.join("/") }
    if (STRICT_LAYERS.has(first) && second !== undefined) return { kind: first as "stores" | "services" | "shell" }
    return { kind: "renderer" }
  }
  if (path.startsWith(`${UI_MAC_SRC}/preload/`)) return { kind: "preload" }
  if (path.startsWith(`${UI_MAC_SRC}/main/`)) return { kind: "main" }
  if (path.startsWith(`${UI_MAC_SRC}/shared/`)) return { kind: "shared" }
  return { kind: "external" }
}

/** 一条导入是否违反四层单向图;违反时返回原因。from / to 都是 repo 相对路径。 */
export function importViolation(from: string, to: string): string | undefined {
  const source = layerOf(from)
  const target = layerOf(to)
  // feature 只有一个公开入口:任何来自该 feature 之外的导入都只能落在 features/<名>/index.*(或目录本身)。
  const deepFeature = target.kind === "features" && target.rest !== "" && !/^index\.[cm]?[jt]sx?$/.test(target.rest ?? "")
  if (deepFeature && (source.kind === "shell" || (source.kind === "features" && source.feature !== target.feature))) {
    return `跨 feature 只能经 features/${target.feature} 的公开入口`
  }
  switch (source.kind) {
    case "design-system":
      if (["stores", "services", "features", "shell", "renderer", "preload", "main"].includes(target.kind)) return `设计系统不得导入 ${target.kind}`
      return undefined
    case "services":
      if (["stores", "features", "shell"].includes(target.kind)) return `services 不得导入 ${target.kind}`
      return undefined
    case "stores":
      if (["features", "shell"].includes(target.kind)) return `stores 不得导入 ${target.kind}`
      return undefined
    case "features":
      if (target.kind === "shell") return "features 不得导入 shell"
      return undefined
    default:
      return undefined
  }
}

// ───────────────────────────── 扫描与判定 ─────────────────────────────

const SOURCE_EXT = /\.(tsx?|jsx?)$/
const posixPath = (path: string) => path.split(sep).join(posix.sep)

function walk(dir: string, out: string[]) {
  for (const name of readdirSync(dir)) {
    if (name === "node_modules" || name.startsWith(".")) continue
    const full = join(dir, name)
    if (statSync(full).isDirectory()) walk(full, out)
    else out.push(full)
  }
}

/** 解析相对导入到 repo 相对路径(补扩展名与 index);裸模块名返回 undefined。 */
function resolveImport(root: string, from: string, specifier: string): string | undefined {
  if (!specifier.startsWith(".")) return undefined
  const base = resolve(root, dirname(from), specifier)
  const candidates = [base, ...[".ts", ".tsx", ".js", ".jsx", ".css"].map((ext) => base + ext), ...["index.ts", "index.tsx"].map((name) => join(base, name))]
  const hit = candidates.find((candidate) => existsSync(candidate) && statSync(candidate).isFile()) ?? base
  return posixPath(relative(root, hit))
}

export function scanRepo(root: string): Violation[] {
  const files: string[] = []
  walk(join(root, RENDERER), files)
  const violations: Violation[] = []
  for (const full of files) {
    const path = posixPath(relative(root, full))
    if (isTestFile(path)) continue
    if (/-test-runtime\.[cm]?[jt]sx?$/.test(path)) violations.push({ path, rule: "test-runtime-file", line: 1, detail: "测试运行时不得留在生产 renderer" })
    if (path.endsWith(".css")) violations.push(...checkCss(path, readFileSync(full, "utf8")))
    else if (SOURCE_EXT.test(path) && !path.endsWith(".d.ts")) {
      const result = checkTsx(path, readFileSync(full, "utf8"))
      violations.push(...result.violations)
      for (const ref of result.imports) {
        if (ref.specifier === undefined) {
          violations.push({ path, rule: "dynamic-import", line: ref.line, detail: "import() 的路径不是字面量" })
          continue
        }
        const target = resolveImport(root, path, ref.specifier)
        const reason = target === undefined ? undefined : importViolation(path, target)
        if (reason) violations.push({ path, rule: "import-direction", line: ref.line, detail: `${ref.specifier}:${reason}` })
      }
    }
  }
  return violations.filter((v) => policyOf(v.path, v.rule) !== "allow")
}

export type RatchetRow = { path: string; rule: Rule; count: number; line: number }

export function parseRatchet(text: string): { rows: RatchetRow[]; errors: string[] } {
  const rows: RatchetRow[] = []
  const errors: string[] = []
  const seen = new Set<string>()
  text.split("\n").forEach((raw, index) => {
    const line = index + 1
    if (raw.trim() === "" || raw.startsWith("#")) return
    const [path, rule, count, ...extra] = raw.split("\t")
    if (!path || !rule || !count || extra.length > 0) return errors.push(`登记簿第 ${line} 行格式应为 path<TAB>rule<TAB>count`)
    if (!(RULES as readonly string[]).includes(rule)) return errors.push(`登记簿第 ${line} 行规则未知:${rule}`)
    if (!/^[1-9]\d*$/.test(count)) return errors.push(`登记簿第 ${line} 行条数必须是正整数:${count}`)
    if (!path.startsWith(`${RENDERER}/`)) return errors.push(`登记簿第 ${line} 行不在 renderer 下:${path}`)
    if (policyOf(path, rule as Rule) !== "ratchet") return errors.push(`登记簿第 ${line} 行:${zoneOf(path)} 区的 ${rule} 不允许登记(新目录零容忍)`)
    const key = `${path}\t${rule}`
    if (seen.has(key)) return errors.push(`登记簿第 ${line} 行重复:${path} ${rule}`)
    seen.add(key)
    rows.push({ path, rule: rule as Rule, count: Number(count), line })
  })
  return { rows, errors }
}

/** 实测与登记簿对账:零容忍区的每条违规、存量区多出来与少下去的每一格都是一条错误。 */
export function judge(violations: ReadonlyArray<Violation>, rows: ReadonlyArray<RatchetRow>): string[] {
  const errors: string[] = []
  const counts = new Map<string, Violation[]>()
  for (const v of violations) {
    if (policyOf(v.path, v.rule) === "forbid") {
      errors.push(`${v.path}:${v.line} [${v.rule}] ${v.detail}`)
      continue
    }
    const key = `${v.path}\t${v.rule}`
    counts.set(key, [...(counts.get(key) ?? []), v])
  }
  const registered = new Map(rows.map((row) => [`${row.path}\t${row.rule}`, row]))
  for (const [key, list] of counts) {
    const row = registered.get(key)
    const allowed = row?.count ?? 0
    if (list.length > allowed) {
      const sample = list.slice(0, 3).map((v) => `:${v.line} ${v.detail}`).join(";")
      errors.push(`${list[0]!.path} [${list[0]!.rule}] 实测 ${list.length},登记 ${allowed} —— 新增违规(${sample})`)
    } else if (list.length < allowed) {
      errors.push(`${list[0]!.path} [${list[0]!.rule}] 实测 ${list.length},登记 ${allowed} —— 已修好,请把登记簿第 ${row!.line} 行降到 ${list.length}`)
    }
  }
  for (const [key, row] of registered) {
    if (!counts.has(key)) errors.push(`${row.path} [${row.rule}] 实测 0,登记 ${row.count} —— 请删掉登记簿第 ${row.line} 行`)
  }
  return errors
}

/** 存量实测,按登记簿格式(path<TAB>rule<TAB>count)排序输出。 */
export function report(violations: ReadonlyArray<Violation>): string {
  const counts = new Map<string, number>()
  for (const v of violations) if (policyOf(v.path, v.rule) === "ratchet") counts.set(`${v.path}\t${v.rule}`, (counts.get(`${v.path}\t${v.rule}`) ?? 0) + 1)
  return [...counts].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([key, count]) => `${key}\t${count}`).join("\n")
}

if (import.meta.main) {
  const root = resolve(import.meta.dir, "..")
  const violations = scanRepo(root)
  if (process.argv.includes("--report")) {
    console.log(report(violations))
    process.exit(0)
  }
  const ratchetPath = join(root, RATCHET_FILE)
  if (!existsSync(ratchetPath)) {
    console.log(`    ✗ 登记簿缺失:${RATCHET_FILE}`)
    process.exit(1)
  }
  const parsed = parseRatchet(readFileSync(ratchetPath, "utf8"))
  const errors = [...parsed.errors, ...judge(violations, parsed.rows)]
  if (errors.length > 0) {
    for (const error of errors) console.log(`    ✗ ${error}`)
    console.log(`    ✗ 前端设计系统门:${errors.length} 处不符(规则与处置见 ${posix.basename(import.meta.path)} 文件头)`)
    process.exit(1)
  }
  const total = parsed.rows.reduce((sum, row) => sum + row.count, 0)
  console.log(`    ✓ 前端设计系统门:新五层零违规;存量 ${parsed.rows.length} 格共 ${total} 处与登记簿逐格相等`)
}
