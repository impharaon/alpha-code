// The Rust half of G6 and G7: a behavioural gate only counts while its test target is registered, none of its tests is
// skipped or compiled conditionally, and what it must prove is reachable from a test that runs. A step inside a test
// may be conditional (a symlink check on Unix), but then it proves nothing here.
import { posix } from "node:path"
import { lexRust, type RustToken } from "./rules"
import { lineOf, parseItems } from "./rust-items"

export type GateTest = {
  name: string
  /** Every name the test reaches through the functions, constants and methods of its file. */
  words: Set<string>
  /** Paths as written, such as `ZeroPerRun::UiSyncNetwork`, and `count(ZeroPerRun::UiSyncNetwork` for a call on one. */
  paths: Set<string>
  strings: Set<string>
}
type Attribute = { from: number; to: number; words: string[]; inner: boolean }
type TestEntry = { name?: string; path?: string; test?: boolean; harness?: boolean; "required-features"?: string[] }

function isConditional(words: string[]) {
  return words[0] === "cfg" || words[0] === "cfg_attr"
}

/** Every attribute of the file, on items, statements and the file itself. */
function attributesOf(tokens: RustToken[]) {
  const found: Attribute[] = []
  for (let idx = 0; idx < tokens.length; idx += 1) {
    if (tokens[idx]!.kind !== "punct" || tokens[idx]!.value !== "#") continue
    const inner = tokens[idx + 1]?.value === "!"
    const open = inner ? idx + 2 : idx + 1
    if (tokens[open]?.value !== "[") continue
    const words: string[] = []
    let to = open
    for (let depth = 0; to < tokens.length; to += 1) {
      if (tokens[to]!.value === "[") depth += 1
      if (tokens[to]!.value === "]" && (depth -= 1) === 0) break
      if (tokens[to]!.kind === "ident") words.push(tokens[to]!.value)
    }
    found.push({ from: idx, to: to + 1, words, inner })
  }
  return found
}

/** Where the statement, block or field that starts at `from` ends. */
function endOfAnnotated(tokens: RustToken[], from: number) {
  for (let idx = from, depth = 0; idx < tokens.length; idx += 1) {
    const { kind, value } = tokens[idx]!
    if (kind !== "punct") continue
    if (["(", "[", "{"].includes(value)) depth += 1
    if ([")", "]", "}"].includes(value) && (depth -= 1) < 0) return idx
    if (depth === 0 && (value === ";" || value === "," || (value === "}" && tokens[from]!.value === "{"))) return idx + 1
  }
  return tokens.length
}

/** Reads the test target `name` of the crate in `dir`, whose file is `file`. */
export function readGateTests(files: Map<string, string>, dir: string, name: string, file: string) {
  const problems: Array<{ location: string; message: string }> = []
  const manifest = dir + "/Cargo.toml"
  const entries = ((Bun.TOML.parse(files.get(manifest) ?? "") as { test?: TestEntry[] }).test ?? []).filter(entry => entry.name === name)
  const entry = entries[0]
  const line = (needle: string) => {
    const raw = files.get(manifest) ?? ""
    return manifest + ":" + lineOf(raw, Math.max(0, raw.indexOf(needle)))
  }
  if (!entry) problems.push({ location: manifest, message: "the test target " + name + " is not registered" })
  else if (posix.normalize(posix.join(dir, entry.path ?? "")) !== file) {
    problems.push({ location: line(name), message: "the test target " + name + " does not run " + file })
  } else if (entry.test === false || entry.harness === false || entry["required-features"]?.length) {
    problems.push({ location: line(name), message: "the test target " + name + " is not run by default" })
  }
  const raw = files.get(file)
  if (raw === undefined) return { tests: [] as GateTest[], problems: [...problems, { location: file, message: "the test file is missing" }] }

  const tokens = lexRust(raw, file)
  const at = (tok?: RustToken) => file + ":" + lineOf(raw, tok?.offset)
  const conditional = (words: string[], tok?: RustToken) =>
    problems.push({ location: at(tok), message: "a gate test may not be compiled conditionally (" + words.join(" ") + ")" })
  /** Token ranges inside test bodies that not every build compiles. */
  const sometimes = new Map<number, number>()
  for (const attribute of attributesOf(tokens)) {
    if (attribute.words.includes("ignore")) problems.push({ location: at(tokens[attribute.from]), message: "a gate test may not be #[ignore]d" })
    else if (!isConditional(attribute.words)) continue
    else if (attribute.inner) conditional(attribute.words, tokens[attribute.from])
    else sometimes.set(attribute.from, endOfAnnotated(tokens, attribute.to))
  }

  const spans = new Map<string, Array<[number, number]>>()
  const roots: Array<{ name: string; span: [number, number] }> = []
  const queue: Array<[number, number]> = [[0, tokens.length]]
  for (const [from, to] of queue) {
    for (const item of parseItems(tokens, file, from, to)) {
      const words = item.attrs.map(attr => attr.filter(tok => tok.kind === "ident").map(tok => tok.value)).find(isConditional)
      if (words && !words.includes("ignore")) conditional(words, tokens[item.head])
      if ((item.kind === "impl" || item.kind === "mod") && item.body) queue.push([item.body[0] + 1, item.body[1]])
      if (!item.name || !["fn", "const", "static", "macro"].includes(item.kind)) continue
      const span: [number, number] = [item.head, item.end]
      spans.set(item.name, [...(spans.get(item.name) ?? []), span])
      if (item.kind === "fn" && item.attrs.some(attr => attr.length === 1 && attr[0]!.value === "test")) roots.push({ name: item.name, span })
    }
  }
  if (!roots.length) problems.push({ location: file, message: "the file has no test" })
  const tests = roots.map(({ name: test, span }): GateTest => {
    const found: GateTest = { name: test, words: new Set(), paths: new Set(), strings: new Set() }
    const reached = [span]
    for (const [from, to] of reached) {
      for (let idx = from; idx < to; idx += 1) {
        if (sometimes.has(idx)) idx = sometimes.get(idx)!
        const tok = tokens[idx]
        if (!tok || idx >= to) break
        if (tok.kind === "string") found.strings.add(tok.value)
        if (tok.kind !== "ident") continue
        if (tokens[idx - 1]?.value !== "::") {
          let path = tok.value
          for (let step = idx + 1; tokens[step]?.value === "::" && tokens[step + 1]?.kind === "ident"; step += 2) path += "::" + tokens[step + 1]!.value
          found.paths.add(path)
          if (tokens[idx - 1]?.value === "(" && tokens[idx - 2]?.kind === "ident") found.paths.add(tokens[idx - 2]!.value + "(" + path)
        }
        if (found.words.has(tok.value)) continue
        found.words.add(tok.value)
        reached.push(...(spans.get(tok.value) ?? []).filter(next => !reached.includes(next)))
      }
    }
    return found
  })
  return { tests, problems }
}
