// `#1665`(编排器 2026-11-09):ext 不得残留对 v1 包作用域 `@opencode-ai/` 的引用。
// 为什么必须是一道测试:lane worktree 住在主检出目录里面,模块解析会一路往上找到主检出的 node_modules,那里还装着 v1 的
// `@opencode-ai/plugin|sdk|script` —— 于是 typecheck 与测试会把 v1 的包当真,绿是假的(`bun check --traceResolution` 实测:
// `@opencode-ai/plugin/alpha-cloud-authority` 解析到 `/Users/tide/app/alpha-code/node_modules/@opencode-ai/plugin`)。
// 2.x 的作用域是 `@opencode/`;ext 的生产代码与测试都只能用它。
//
// `#1804`:ext 的生产代码不得以运行期相对路径 import 一个会载入 `packages/schema/src/tool.ts` 的 schema 模块(直接,或经 schema
// 里的相对 import,如 session-message.ts 的 `./tool.js`)。引擎的插件源码装载器会把这条相对路径载成**第二份** tool 模块:
// 它的 Tool.Error 不是 Core 的那个类,只读档的拒绝存成 type "unknown"、丢了 codepuppyUnattendedDenial,无人值守运行记成 ok。
// 同形缺陷三次漏过 PR 门、都在夜间才发现:#1783 network-egress、#1758 secret-mask/mutations/read(#1812 修)、#1776
// plugin-package-invocation(7744bf7e52 修)。照常可用:`import type`、包名 `@opencode/schema/...`、不经 tool.ts 的相对 import
// (codepuppy-protected-files 等)。运行期与否用 Bun 自己的转译器判(`scanImports` 丢掉只作类型用的 import,与引擎装载时一致)。
//
// 原生客户端 U30:引擎宿主(host/)、引擎包入口(engine/)、它们的构建脚本与 ext 自己都是原生候选包的产品输入,旧端是它们的
// 使用者。这个包里的生产代码、用例和测试(含只作类型用的 import)都不读 packages/ui-mac,否则没有旧端的树里打不出引擎,也验不了它。
import { expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, extname, join, resolve, sep } from "node:path"

const V1_SCOPE = "@opencode" + "-ai/"
const SRC = import.meta.dir
const SCHEMA_SRC = resolve(SRC, "../../schema/src")
const ENGINE_TOOL = join(SCHEMA_SRC, "tool.ts")
const isTestFile = (file: string) => /\.(test|cases)\.tsx?$/.test(file)

function runtimeRelativeImports(file: string, source = readFileSync(file, "utf8")) {
  const loader = extname(file) === ".tsx" ? "tsx" : extname(file) === ".ts" ? "ts" : "js"
  return new Bun.Transpiler({ loader })
    .scanImports(source)
    .map((entry) => entry.path)
    .filter((spec) => spec.startsWith("."))
    .map((spec) => {
      const stem = resolve(dirname(file), spec).replace(/\.m?js$/, "")
      const target = [stem + ".ts", stem + ".tsx", join(stem, "index.ts"), stem].find((path) => existsSync(path) && statSync(path).isFile())
      return { spec, target }
    })
}

function loadsEngineTool(file: string, seen = new Set<string>()): boolean {
  if (file === ENGINE_TOOL) return true
  if (seen.has(file)) return false
  seen.add(file)
  return runtimeRelativeImports(file).some(({ target }) => target?.startsWith(SCHEMA_SRC + sep) && loadsEngineTool(target, seen))
}

/** 这个 ext 文件里会让引擎载入第二份 schema tool 模块的相对 import(说明符原样)。 */
function secondEngineToolImports(file: string, source?: string) {
  return runtimeRelativeImports(file, source)
    .filter(({ target }) => target?.startsWith(SCHEMA_SRC + sep) && loadsEngineTool(target))
    .map(({ spec }) => spec)
}

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name)
    if (statSync(path).isDirectory()) return sourceFiles(path)
    return /\.(ts|tsx|js|mjs)$/.test(name) ? [path] : []
  })
}

test("探针先测出已知的坏:一段带 v1 作用域的 import 被认出来", () => {
  expect(`import { tool } from "${V1_SCOPE}plugin"`.includes(V1_SCOPE)).toBe(true)
  expect(sourceFiles(SRC).length).toBeGreaterThan(20)
})

test("packages/ext/src 里没有任何文件引用 @opencode-ai/(v1 作用域)", () => {
  const offenders = sourceFiles(SRC)
    .filter((file) => file !== import.meta.path)
    .filter((file) => readFileSync(file, "utf8").includes(V1_SCOPE))
    .map((file) => file.slice(SRC.length + 1))
  expect(offenders).toEqual([])
})

test.each([
  { form: "#1812 修之前的 secret-mask:运行期 import schema 的 tool", source: `import { Tool } from "../../schema/src/tool"\nexport const fail = (message: string) => new Tool.Error({ message })`, offenders: ["../../schema/src/tool"] },
  { form: "7744bf7e52 修之前的包调用模块:session-message 经 ./tool.js 载入 tool", source: `import { SessionMessage } from "../../schema/src/session-message"\nexport const part = SessionMessage`, offenders: ["../../schema/src/session-message"] },
  { form: "动态 import 同样在运行期载入", source: `export const load = () => import("../../schema/src/tool")`, offenders: ["../../schema/src/tool"] },
  { form: "import type 只作类型用,运行期不载入", source: `import type { Tool } from "../../schema/src/tool"\nexport const id = (error: Tool.Error) => error`, offenders: [] },
  { form: "包名说明符走引擎那一份", source: `import { SessionMessage } from "@opencode/schema/session-message"\nexport const part = SessionMessage`, offenders: [] },
  { form: "不经 tool.ts 的 schema 模块照常相对 import", source: `import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"\nexport const rules = ProtectedFiles`, offenders: [] },
])("探针:$form", ({ source, offenders }) => {
  expect(secondEngineToolImports(join(SRC, "secret-mask.ts"), source)).toEqual(offenders)
})

test("packages/ext/src 的生产代码没有会在引擎里载入第二份 schema tool 模块的相对 import(#1804)", () => {
  const production = sourceFiles(SRC).filter((file) => !isTestFile(file))
  expect(production.length).toBeGreaterThan(20)
  const offenders = production.flatMap((file) => secondEngineToolImports(file).map((spec) => `${file.slice(SRC.length + 1)}: ${spec}`))
  expect(offenders).toEqual([])
})

const EXT = resolve(SRC, "..")
const PARTS = ["src", "host", "engine", "scripts", "resources", "office-page", "test", "test-fixtures"]
const TSGO = join(EXT, "node_modules/.bin/tsgo")
/** 类型检查器对这些文件(含测试与用例)实际读到的每一个文件:经包名、动态 import 或第三个文件转手的都在内。 */
function filesRead(ext: string) {
  const list = Bun.spawnSync([TSGO, "-p", "tsconfig.all.json", "--listFilesOnly"], { cwd: ext })
  const files = list.stdout.toString().split("\n").filter(Boolean)
  if (list.exitCode !== 0 || files.length === 0) throw new Error(`${list.stdout}${list.stderr}`)
  return files
}

/** 去掉注释之后,哪些字符串把 `ui-mac` 当路径的一段或包名用(`join(…, "ui-mac")`、`require`、`import`)。说明文字不是路径。 */
const oldClientPaths = (file: string, source = readFileSync(file, "utf8")) =>
  [...new Bun.Transpiler({ loader: file.endsWith(".tsx") ? "tsx" : "ts" }).transformSync(source).matchAll(/(["'`])((?:\\.|(?!\1).)*)\1/g)]
    .map(([, , text]) => text!)
    .filter((text) => /^[^\s[\]]*$/.test(text) && /(?:^|[\\/])ui-mac(?:$|[\\/])/.test(text))

/** packages/ext 里每一处读到旧端的地方。 */
function oldClientReads(ext: string) {
  const own = PARTS.map((part) => join(ext, part)).filter((dir) => existsSync(dir)).flatMap(sourceFiles)
  const outside = realpathSync(resolve(ext, "..")) + sep
  return [
    ...filesRead(ext).map((file) => realpathSync(file)).filter((file) => file.startsWith(outside + "ui-mac" + sep)).map((file) => `读到 ${file.slice(outside.length)}`),
    // 声明文件(`.d.ts`)里没有会运行的代码,它读到什么由类型检查器列出。
    ...own.filter((file) => file !== import.meta.path && !file.endsWith(".d.ts")).flatMap((file) => oldClientPaths(file).map((text) => `${file.slice(ext.length + 1)}: ${text}`)),
  ]
}

test("packages/ext 的生产代码、用例和测试都不读旧端 packages/ui-mac", () => {
  expect(filesRead(EXT).some((file) => file.endsWith(join("host", "main", "sidecar.ts")))).toBe(true)
  expect(filesRead(EXT).some((file) => file.endsWith(".test.ts"))).toBe(true)
  expect(oldClientReads(EXT)).toEqual([])
}, 120_000)

test("探针:直接、类型、动态、经第三个文件转手、经包名、拼路径和 require 读旧端,各自被点名", () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "ext-imports-")))
  const put = (file: string, text: string) => {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), text)
  }
  const ext = join(root, "packages/ext")
  const read = (file: string, text: string) => {
    put(`packages/ext/${file}`, text)
    const found = oldClientReads(ext)
    rmSync(join(ext, file))
    return found
  }
  try {
    put("packages/ui-mac/package.json", JSON.stringify({ name: "ui-mac", exports: { "./hub": "./src/hub.ts" } }))
    put("packages/ui-mac/src/hub.ts", "export type Hub = 1\nexport const hub = 1\n")
    put("packages/kernel/index.ts", `export * from "../ui-mac/src/hub"\n`)
    put("packages/ext/tsconfig.all.json", JSON.stringify({ compilerOptions: { target: "ESNext", module: "ESNext", moduleResolution: "bundler", noEmit: true, types: [], allowJs: true }, include: PARTS }))
    put("packages/ext/src/own.ts", "// ../../ui-mac/src/hub 是出处\nexport const own = '[packages/ui-mac/src/hub.ts] what the window shows'\n")
    mkdirSync(join(ext, "node_modules"), { recursive: true })
    symlinkSync(join(root, "packages/ui-mac"), join(ext, "node_modules/ui-mac"))
    expect(oldClientReads(ext)).toEqual([])
    const hub = "读到 ui-mac/src/hub.ts"
    expect(read("host/a.ts", `import { hub } from "../../ui-mac/src/hub"\nexport const a = hub\n`)).toEqual([hub, "host/a.ts: ../../ui-mac/src/hub"])
    expect(read("src/a.test.ts", `import type { Hub } from "../../ui-mac/src/hub"\nexport const a: Hub = 1\n`)).toEqual([hub])
    expect(read("src/a.cases.ts", `export const a = () => import("../../ui-mac/src/hub")\n`)).toEqual([hub, "src/a.cases.ts: ../../ui-mac/src/hub"])
    expect(read("engine/a.d.ts", `import type { Hub } from "../../ui-mac/src/hub"\nexport const a: Hub\n`)).toEqual([hub])
    expect(read("src/b.ts", `export { hub } from "../../kernel/index"\n`)).toEqual([hub])
    expect(read("src/c.ts", `import { hub } from "ui-mac/hub"\nexport const c = hub\n`)).toEqual([hub, "src/c.ts: ui-mac/hub"])
    expect(read("scripts/d.ts", `export const d = join(root, "packages", "ui-mac", "resources")\ndeclare const root: string, join: (...parts: string[]) => string\n`)).toEqual(["scripts/d.ts: ui-mac"])
    expect(read("scripts/e.mjs", `module.exports = require("../../ui-mac/src/hub")\n`)).toContain("scripts/e.mjs: ../../ui-mac/src/hub")
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
}, 120_000)
