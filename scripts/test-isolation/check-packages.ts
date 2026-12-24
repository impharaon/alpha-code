#!/usr/bin/env bun
// I-08(ADR-047 `test-isolation-default`):凡是测试会装载引擎全局目录(packages/util/src/global*.ts)的包,`bun test` 必须先装隔离预载。
// bun 只读当前包目录的 bunfig.toml,少一份就少一个包,而且照样全绿 —— 2026-12-24 packages/server 的附件测试就这样把两份文件写进了
// 开发机的 ~/.local/share/opencode/blobs。所以这里不看名单,从每个测试文件沿 import 走,走得到全局目录的包都要有。
// 只看 import(含字面量的动态 import);测试再起的子进程继承测试进程的环境,跟着它隔离。
import { readFileSync } from "node:fs"
import { dirname, join, relative, resolve } from "node:path"

const root = resolve(process.argv[2] ?? join(import.meta.dir, "../.."))
const TARGETS = ["packages/util/src/global.ts", "packages/util/src/global-roots.ts"].map((file) => join(root, file))
/** Each moves HOME and the XDG folders before any test module loads; the second is upstream's own. */
const PRELOADS = ["scripts/test-isolation/preload.ts", "packages/core/test/preload.ts"].map((file) => join(root, file))
/** 上游自带 bunfig 的包:加那一行就是多接管一个上游文件,要 owner 同意(ADR-047)。没有一道门跑它们的测试;拿到同意就删掉这一项。 */
const WAITING = ["packages/cli", "packages/tui"]

const listed = Bun.spawnSync(["git", "ls-files", "-co", "--exclude-standard", "--", "packages"], { cwd: root }).stdout.toString().split("\n")
const manifests = new Set(listed.filter((file) => file.endsWith("/package.json")).map(dirname))
const packageOf = (file: string) => { let dir = dirname(file); while (dir !== "." && !manifests.has(dir)) dir = dirname(dir); return dir }

const transpiler = new Bun.Transpiler({ loader: "tsx" })
const known = new Map<string, string[]>()
function imports(file: string) {
  const seen = known.get(file)
  if (seen) return seen
  const found: string[] = []
  known.set(file, found)
  if (!/\.[cm]?[jt]sx?$/.test(file)) return found
  let source = ""
  try { source = readFileSync(file, "utf8") } catch { return found }
  let paths: string[]
  try { paths = transpiler.scanImports(source).map((item) => item.path) } catch { paths = [...source.matchAll(/(?:from|import)\s*\(?\s*["']([^"']+)["']/g)].map((match) => match[1]!) }
  for (const path of paths.filter((path) => /^[.#@]/.test(path))) {
    try {
      const target = Bun.resolveSync(path, dirname(file))
      if (target.startsWith(join(root, "packages/")) && !target.includes("/node_modules/")) found.push(target)
    } catch {} // An import that does not resolve fails its own test; it is not this check's subject.
  }
  return found
}
function reaches(test: string) {
  const seen = new Set([test])
  for (const queue = [test]; queue.length; )
    for (const next of imports(queue.pop()!)) {
      if (TARGETS.includes(next)) return true
      if (!seen.has(next)) queue.push(next), seen.add(next)
    }
  return false
}
function isolated(directory: string) {
  try {
    const first = (Bun.TOML.parse(readFileSync(join(root, directory, "bunfig.toml"), "utf8")) as { test?: { preload?: string | string[] } }).test?.preload
    const path = Array.isArray(first) ? first[0] : first
    return path !== undefined && PRELOADS.includes(resolve(root, directory, path))
  } catch { return false }
}

const reaching = new Map<string, string>()
for (const test of listed.filter((file) => /\.(test|spec)\.[cm]?[jt]sx?$/.test(file))) {
  const directory = packageOf(test)
  if (!reaching.has(directory) && reaches(join(root, test))) reaching.set(directory, test)
}
const missing = [...reaching].filter(([directory]) => !isolated(directory) && !WAITING.includes(directory))
const settled = WAITING.filter((directory) => !reaching.has(directory) || isolated(directory))
for (const [directory, test] of missing) console.error(`✗ ${directory}: ${test} loads the engine's data folder, and ${directory}/bunfig.toml does not preload scripts/test-isolation/preload.ts first — bun test there writes into the real ~/.local/share/opencode`)
for (const directory of settled) console.error(`✗ ${directory} no longer waits: remove it from WAITING in ${relative(root, import.meta.path)}`)
if (reaching.size === 0) console.error("✗ no test reaches the engine's data folder: this check no longer sees what it is for")
if (missing.length || settled.length || reaching.size === 0) process.exit(1)
console.log(`test isolation: ${reaching.size - WAITING.length} packages load the engine's data folder in their tests, all behind the preload; waiting for the owner: ${WAITING.join(", ")}`)
