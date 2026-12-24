// The samples native tests were given by others lie with them, in codepuppy-desktop/tests/samples. `sources.json` says of each file
// where it was taken from and which bytes it has. No native file reads the released client (`packages/ui-mac`): without it the
// workspace still compiles and tests.
import { existsSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { sha256Hex as sha256 } from "../native-package/release-manifest"
import { lexRust } from "./rules"

const WORKSPACE = "codepuppy-desktop"
const SAMPLES = "tests/samples"
const SOURCES = "sources.json"
const OLD_CLIENT = /(?:^|[/\\"'`])ui-mac(?:$|[/\\"'`])/

type Source = { file: string; repository: string; commit: string; path: string; sha256: string }

/** Every file of the samples, and every Rust, script and module file of the workspace, by its path below it. */
export function readSamples(root: string) {
  const workspace = join(root, WORKSPACE)
  const read = (pattern: string) =>
    existsSync(workspace) ? [...new Bun.Glob(pattern).scanSync({ cwd: workspace, dot: true })].filter((file) => !file.startsWith("target/")) : []
  const bytes = (files: string[]) => new Map(files.map((file) => [file.replaceAll("\\", "/"), readFileSync(join(workspace, file))]))
  return { samples: bytes(read(`${SAMPLES}/**/*`)), code: bytes(read("**/*.{rs,ts,mjs,js}")) }
}

export function sampleProblems({ samples, code }: ReturnType<typeof readSamples>) {
  const problems: string[] = []
  const list = samples.get(`${SAMPLES}/${SOURCES}`)
  const sources: Source[] = list ? JSON.parse(list.toString("utf8")) : []
  const listed = new Map(sources.map((source) => [`${SAMPLES}/${source.file}`, source]))
  if (listed.size !== sources.length) problems.push(`${SAMPLES}/${SOURCES} names a file twice`)
  for (const [file, content] of samples) {
    if (file === `${SAMPLES}/${SOURCES}`) continue
    const source = listed.get(file)
    if (!source) problems.push(`${file} does not say where it is from`)
    else if (!source.repository || !source.path || !/^[0-9a-f]{40}$/.test(source.commit)) problems.push(`${file} names no commit and path it is from`)
    else if (sha256(content) !== source.sha256) problems.push(`${file} is not the file that was taken`)
  }
  for (const file of listed.keys()) if (!samples.has(file)) problems.push(`${file} is listed and not there`)
  for (const [file, content] of code) {
    const text = content.toString("utf8")
    if (!text.includes("ui-mac")) continue
    const said = file.endsWith(".rs")
      ? lexRust(text, file).filter((token) => token.kind === "string").map((token) => token.value)
      : [...text.replace(/^\s*\/\/.*$/gm, "").matchAll(/(["'`])((?:(?!\1).)*)\1/g)].map((found) => found[2]!)
    for (const one of said) if (OLD_CLIENT.test(one)) problems.push(`${file} reads the released client: ${one.trim().slice(0, 120)}`)
  }
  return problems
}

export function checkSamples(root: string) {
  const read = readSamples(root)
  const problems = sampleProblems(read)
  if (problems.length) throw new Error("native samples failed:\n" + problems.join("\n"))
  return { samples: Math.max(0, read.samples.size - 1), files: read.code.size }
}
