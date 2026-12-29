// Writes ../assets/han-order.txt, the order the engine's own runtime has Han characters in, and tree-order.json, the paths
// `package_validator/tree_order.rs` is held against. The kernel sorts the tree of a package with `localeCompare` before it takes
// the digest, so both sides have to agree on every name. Run from the repository root with the bun of this repository, and
// again only when that is another one:
//   bun codepuppy-desktop/crates/codepuppy-extensions/testdata/generate-tree-order.ts
import { join } from "node:path"

const compare = (a: string, b: string) => a.localeCompare(b)
const range = (first: number, last: number) => Array.from({ length: last - first + 1 }, (_, at) => String.fromCodePoint(first + at))

// The unified ideographs, and the twelve that stand among the compatibility ones.
const han = [...range(0x4e00, 0x9fff), ..."﨎﨏﨑﨓﨔﨟﨡﨣﨤﨧﨨﨩"].sort(compare)
const runs: [first: number, more: number][] = []
for (const character of han) {
  const point = character.codePointAt(0)!
  const last = runs.at(-1)
  if (last && last[0] + last[1] + 1 === point) last[1]++
  else runs.push([point, 0])
}
const lines = [""]
for (const [first, more] of runs) {
  const run = first.toString(16) + (more ? "+" + more : "")
  if (lines.at(-1)!.length + run.length > 118) lines.push("")
  lines[lines.length - 1] += (lines.at(-1) ? " " : "") + run
}

// Always the same ones: a generator with a fixed start in place of `Math.random`.
let state = 20261228
const below = (limit: number) => {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0
  return Math.floor((state / 2 ** 32) * limit)
}
const one = <T>(of: ArrayLike<T>) => of[below(of.length)]!
const words = ["说明", "示例", "使用指南", "安装", "第一章", "第二章", "第十章", "参考", "模板", "写作", "技能", "数据", "旧", "新", "一", "二", "中文"]
const marks = [..."_-–—,、;:!?.。·'‘’\"“”()[]{}〈〉《》「」『』【】〔〕@*\\&#%`^+<=>|~$ ，；：！？．（）［］｛｝＿－＋＝　"]
const plain = [..."abzABZ0129", ..."ａｂＡＢ０１"]
const part = () => {
  const kind = below(10)
  return kind < 4 ? one(words) : kind < 6 ? one(han) : kind < 8 ? one(marks) : one(plain)
}
const paths = new Set<string>()
while (paths.size < 1500) {
  const name = Array.from({ length: 1 + below(4) }, part).join("")
  paths.add(below(3) ? name + ".md" : name + "/" + part())
}
const sorted = [...paths].sort(compare)
const equal = sorted.findIndex((path, at) => at > 0 && compare(sorted[at - 1]!, path) === 0)
if (equal > 0) throw Error("two paths without an order: " + sorted[equal - 1] + " and " + sorted[equal])

const runtime = `bun ${Bun.version}, ICU ${process.versions.icu}, Unicode ${process.versions.unicode}`
await Bun.write(join(import.meta.dir, "../assets/han-order.txt"), lines.join("\n") + "\n")
await Bun.write(join(import.meta.dir, "tree-order.json"), JSON.stringify({ runtime, sorted }, null, 1) + "\n")
console.log(`${runtime}: ${han.length} Han characters in ${runs.length} runs, ${sorted.length} paths`)
