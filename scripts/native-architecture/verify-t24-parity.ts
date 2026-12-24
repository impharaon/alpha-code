// T24 + EP-14: what the published desktop offers, and what stands for it in the native one (AC-17, AC-18).
//
// `t24-parity-manifest.json` holds the claims. This file proves them on the files of this checkout: every
// denominator (surfaces, IPC names, menus, shortcuts, operating-system callbacks, authorities) is read from
// its live source, every native symbol from Rust code without its comments and tests, and a claim never
// ranks above what its tests can show. `check.ts` runs it in the gate. A shallow clone has nothing to compare an
// old commit with: there the manifest is held to the files alone. A full one that lacks such a commit fails.
//
//   bun scripts/native-architecture/verify-t24-parity.ts [--json]
import { execFileSync } from "node:child_process"
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import { isDeepStrictEqual } from "node:util"
import { SHORTCUTS } from "../../packages/ui-mac/src/renderer/features/settings/keybinds"
import { codepuppyDesktopMenu } from "../../packages/ui-mac/src/shared/desktop-menu-policy"
import { FRONTEND_SURFACE_MANIFEST } from "../../packages/ui-mac/src/shared/frontend-surface-manifest"
import {
  AUTHORITIES,
  type Binding,
  CALLBACKS,
  COMMANDS as COMMAND_BINDINGS,
  COMPONENTS,
  CORRECTIONS,
  ENGINE_SIDE,
  IPC,
  type Reason,
  SURFACES,
  UPSTREAM,
} from "./t24-bindings"
import manifestJson from "./t24-parity-manifest.json"
import { hasCommit as commitIn } from "./upstream-inventory"

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..")
const NATIVE = "codepuppy-desktop"
const REGISTRY = "docs/architecture/codepuppy-authority-registry.json"
const BASELINE = "scripts/native-architecture/baseline/architecture.json"
const READINESS_FOLDER = "docs/verification/2026-12-22-c6-t24-t25-t26-readiness"
const READINESS = `${READINESS_FOLDER}/readiness-report.json`
/** The commit whose readiness report split the authorities and said what EP-14 corrects. Later reports replace it. */
const REPORTED_AT = "939bd1ecc0d04e5f42c2b8a9c4b4ed92c54cbe9f"
const COMMANDS = `${NATIVE}/crates/codepuppy-ui/src/commands.rs`
const LEVELS = ["②", "③", "④", "⑤", "⑥", "⑦"] as const
const STATUSES = ["verified", "partial-with-gap", "justified-not-applicable"] as const
/** What a test that drives an engine started from this checkout names (`tests/support/candidate.rs`). */
const REPOSITORY_ENGINE = "Machine::new"
/** One built package. Two of the same source are two: what one showed or measured says nothing of the other. */
type Package = { sourceCommit?: unknown; bundleSha256?: unknown; platform?: unknown }
/**
 * What runs against a built candidate, by the very test (`file::name`): the level that shows (`evidenceLevels` of the report), and the
 * evidence it leaves. A claim of ⑥ or ⑦ has to cite one of them. Another test beside it runs on no candidate.
 */
const CANDIDATE_RUNS: Record<
  string,
  { level: Level; evidence: string; of: (facts: any) => { passed: boolean; on: Package | undefined } }
> = {
  [`${NATIVE}/tests/scenarios/candidate_core_journey.rs::one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one`]:
    {
      level: "⑥",
      evidence: `${READINESS_FOLDER}/t22-evidence.json`,
      of: (facts) => ({ passed: facts.status === "passed", on: facts.candidate }),
    },
  // G10 judges every run of the report.
  [`${NATIVE}/tests/scenarios/candidate_runtime_benchmarks.rs::a_run_measures_every_duration_and_counts_every_invariant_as_zero`]:
    {
      level: "⑥",
      evidence: `${READINESS_FOLDER}/t25-benchmarks.json`,
      of: (facts) => ({ passed: facts.raw?.length > 0, on: facts.candidate }),
    },
  // The program asks the detached candidate for this file and is one run as a whole.
  "scripts/native-package/verify-candidate.ts::codepuppy-identity.md": {
    level: "⑦",
    evidence: "docs/verification/2026-12-22-t09-t23-candidate-g10/g10-evidence.json",
    of: ({ platforms }) => ({
      passed: /^verified-/.test(platforms?.["macOS-arm64"]?.status ?? ""),
      on: platforms?.["macOS-arm64"]?.candidate,
    }),
  },
}

/** The capabilities S4-2 names, by family. Each needs an entry of its own, whatever IPC names it covers. */
export const IPC_FAMILIES = {
  "account/cloud/wallet": ["account", "cloud", "wallet"],
  "models/BYOK/custom-providers": ["models", "byok", "custom-providers"],
  "session/turn/elicitation/archive": ["session", "turn", "elicitation", "archive"],
  "permissions/tier/fence/egress/cua": ["permissions", "tier", "fence", "egress", "cua"],
  "workspace/files/diff/terminal/memory": ["workspace", "files", "diff", "terminal", "memory"],
  "preview/office/raster/web-surface": ["preview", "office", "raster", "web-surface"],
  "extensions/hub-install/local-import/connectors/lsp/skill-consent": [
    "extensions",
    "hub-install",
    "local-import",
    "connectors",
    "lsp",
    "skill-consent",
  ],
  "automations/runner": ["automations", "runner"],
  "settings/wipe/feedback/cli": ["settings", "wipe", "feedback", "cli"],
} as const

/** The callbacks S4-2 names. The live registrations of the published main process come on top. */
export const SYSTEM_CALLBACKS = [
  "deep-link",
  "single-instance",
  "cli-installer",
  "feedback-report",
  "data-wipe",
  "sleep-wake",
  "shutdown-drain",
] as const

/** The upstream component groups S4-2 names, in its order. */
export const UPSTREAM_GROUPS = [
  "rune-ui-primitives",
  "agent-turn-orchestration",
  "model-protocol-streaming",
  "engine-model-registration",
  "builtin-tool-execution",
  "generic-mcp-runtime",
  "plugin-api-execution",
  "session-history-persistence",
  "engine-config-interpretation",
  "engine-server-event-stream",
  "rust-ai-sdk-candidate",
] as const

/** The Rust components the approved plan lists for T24. Each belongs to exactly one group. */
export const PLAN_COMPONENTS = [
  "rune-kit",
  "opencode-ui",
  "opencode-pickers",
  "session-view",
  "opencode-code-view",
  "terminal",
  "opencode-feature-composer-input",
  "opencode-kit",
  "opencode-runtime",
  "opencode-servers",
  "ai",
] as const

type Level = (typeof LEVELS)[number]
type Proof = {
  nativeOwnerCrate: string
  nativeSourceFiles: string[]
  requiredSymbols: string[]
  verificationTests: string[]
  evidenceLevel: string
  status: string
  gap?: string
  justification?: string
  /** Names the native sources must not have: a gap that was closed since has to leave the manifest. */
  absentInNative?: string[]
}
/** `none` says that nothing native stands for the entry; what it cites is then the nearest code there is. */
type Entry = Proof & { id: string; nativeCounterpart?: "none" }
type IpcEntry = Entry & {
  family: string
  channels: string[]
  /** What nobody does here. */
  unservedChannels?: string[]
  /** What only bridges a page and its process, which are one here; `justification` says so. */
  inProcessChannels?: string[]
  legacySourceFiles?: string[]
}
type CommandEntry = Entry & { legacyIds: string[]; nativeCommands: string[] }
type SystemEntry = Entry & { legacyEvents: string[] }
type Citation = { file: string; contains: string[] }
/** `at` names the commit whose file said so; without it the file of this checkout has to. */
type Fact = { file: string; at?: string; pointer: string; equals: unknown }
type UpstreamGroup = Entry & {
  component: string
  planComponents: string[]
  consumers: Citation[]
  probes: Citation[]
  facts: Fact[]
  hold: string
}
type Authority = {
  id: string
  class: "previously-gapped" | "previously-static" | "other"
  proofSide: "native" | "engine-ts"
  evidenceLevel: string
  closedBy?: string[]
  closure?: string
  gap?: string
  nativeSourceFiles?: string[]
  requiredSymbols?: string[]
  verificationTests?: string[]
}
type Correction = { id: string; corrects: Fact[]; correction: string; requires: Citation[]; authorities: string[] }

/** What the manifest file has to hold. JSON gives no literal types, so the checks below read it as this. */
export type T24Manifest = {
  schemaVersion: number
  surfaces: Entry[]
  ipc: IpcEntry[]
  commands: CommandEntry[]
  systemCallbacks: SystemEntry[]
  upstreamGroups: UpstreamGroup[]
  authorities: Authority[]
  ep14Corrections: Correction[]
}

export const T24_MANIFEST = manifestJson as unknown as T24Manifest

// ── the files of the checkout ────────────────────────────────────────────────────────────────

const once = <K, V>(make: (key: K) => V) => {
  const made = new Map<K, V>()
  return (key: K): V => {
    if (!made.has(key)) made.set(key, make(key))
    return made.get(key)!
  }
}
const isFile = once((file: string) => {
  const path = join(ROOT, file)
  return !file.includes("..") && existsSync(path) && statSync(path).isFile()
})
const text = once((file: string) => readFileSync(join(ROOT, file), "utf8"))
const json = once((file: string): any => JSON.parse(text(file)))

function filesBelow(directory: string, extension: string): string[] {
  return readdirSync(join(ROOT, directory), { withFileTypes: true }).flatMap((entry) => {
    const path = `${directory}/${entry.name}`
    if (entry.isDirectory()) return ["target", "node_modules"].includes(entry.name) ? [] : filesBelow(path, extension)
    return entry.name.endsWith(extension) ? [path] : []
  })
}

/**
 * `source` without comments, every other byte where it was. With `blankStrings` the contents of literals are
 * blanked too, which leaves only brackets that are code. Rust nests block comments and has lifetimes and raw
 * strings; TypeScript has two more kinds of quotes.
 */
function withoutComments(source: string, language: "rust" | "ts", blankStrings = false): string {
  const out: string[] = []
  const blank = (part: string) => part.replace(/[^\n]/g, " ")
  let at = 0
  while (at < source.length) {
    const rest = source.slice(at, at + 2)
    if (rest === "//") {
      const end = source.indexOf("\n", at)
      const part = source.slice(at, end < 0 ? source.length : end)
      out.push(blank(part))
      at += part.length
      continue
    }
    if (rest === "/*") {
      let depth = 1
      let end = at + 2
      while (end < source.length && depth > 0) {
        const two = source.slice(end, end + 2)
        if (two === "*/") depth--
        else if (two === "/*" && language === "rust") depth++
        end += two === "*/" || (two === "/*" && language === "rust") ? 2 : 1
      }
      out.push(blank(source.slice(at, end)))
      at = end
      continue
    }
    const raw =
      language === "rust" && !/\w/.test(source[at - 1] ?? "") ? /^b?r(#*)"/.exec(source.slice(at, at + 24)) : null
    if (raw) {
      const close = source.indexOf(`"${raw[1]}`, at + raw[0].length)
      const end = close < 0 ? source.length : close + 1 + raw[1]!.length
      const part = source.slice(at, end)
      out.push(blankStrings ? blank(part) : part)
      at = end
      continue
    }
    const char = source[at]!
    // A lifetime has no closing quote right behind its first character; a character literal has.
    const lifetime = language === "rust" && char === "'" && !/^'(\\.[^']*|[^\\'])'/u.test(source.slice(at, at + 14))
    if (char === '"' || ((char === "'" || (char === "`" && language === "ts")) && !lifetime)) {
      let end = at + 1
      while (end < source.length && source[end] !== char) end += source[end] === "\\" ? 2 : 1
      const part = source.slice(at, end + 1)
      out.push(blankStrings ? blank(part) : part)
      at = end + 1
      continue
    }
    out.push(char)
    at++
  }
  return out.join("")
}

/** The product code of a Rust file: no comments, and no item that only a test build has. */
const scriptCode = once((file: string) => withoutComments(text(file), "ts"))
const productCode = once((file: string) => {
  let code = withoutComments(text(file), "rust")
  const shape = withoutComments(text(file), "rust", true)
  for (const found of [...shape.matchAll(/#\[cfg\((?:test|all\(test\b[^\]]*)\)\]/g)]) {
    let end = found.index + found[0].length
    let depth = 0
    let body = false
    for (; end < shape.length; end++) {
      const char = shape[end]!
      if (char === "{" && depth === 0) body = true
      if ("([{".includes(char)) depth++
      if (")]}".includes(char)) depth--
      if (depth === 0 && ((char === "}" && body) || char === ";")) break
    }
    code = code.slice(0, found.index) + code.slice(found.index, end + 1).replace(/[^\n]/g, " ") + code.slice(end + 1)
  }
  return code
})

const IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_]*$/
/** An identifier counts as a whole word, everything else (a wire name, a path, a call) as it is written. */
const names = (code: string, symbol: string) =>
  IDENTIFIER.test(symbol) ? new RegExp(`\\b${symbol}\\b`).test(code) : code.includes(symbol)
/** Whether the product code of a Rust file has `symbol`. The mutations ask the same again and again. */
const has = (file: string, symbol: string) => holders(symbol).get(file)
const holders = once((symbol: string) => ({ get: once((file: string) => names(productCode(file), symbol)) }))

const isTestSource = (file: string) => /(^|\/)tests?(\/|\.rs$)|test_support\.rs$|\.(test|cases)\.tsx?$/.test(file)
const nativeProductFiles = once((_: "all") =>
  ["apps", "crates", "features"]
    .flatMap((part) => filesBelow(`${NATIVE}/${part}`, ".rs"))
    .filter((file) => !isTestSource(file)),
)

/** The workspace members: package name → directory. */
const crates = once(
  (_: "all") =>
    new Map(
      ["apps", "crates", "features"].flatMap((part) =>
        readdirSync(join(ROOT, NATIVE, part)).flatMap((name) => {
          const manifest = `${NATIVE}/${part}/${name}/Cargo.toml`
          const found = isFile(manifest) ? /^\[package\][^[]*?^name\s*=\s*"([^"]+)"/ms.exec(text(manifest)) : null
          return found ? [[found[1]!, `${NATIVE}/${part}/${name}`] as const] : []
        }),
      ),
    ),
)

// ── tests ────────────────────────────────────────────────────────────────────────────────────

type TestProof = { ceiling: Level } | { error: string }

/** `ofTrait`: a method somebody else calls, such as the host on a port or the compiler on a guard that is dropped. */
type TestFn = {
  name: string
  owner: string
  ofTrait: boolean
  module: string
  code: string
  /** Its body with its literals, which name what a page shows, and without its own name, which is only a claim. */
  says: string
}

/** What a `use` brings in, one name at a time: `a::{b, c::*}` is `a::b` and `a::c::*`. */
function imported(tree: string): string[] {
  const parts: string[] = []
  let depth = 0
  let part = ""
  for (const char of tree + ",") {
    if (char === "," && depth === 0) {
      const open = part.indexOf("{")
      const inner = open < 0 ? [part] : imported(part.slice(open + 1, part.lastIndexOf("}")))
      parts.push(
        ...inner.map((name) => (open < 0 ? name : part.slice(0, open) + name).replace(/\s+as\s.*/s, "").trim()),
      )
      part = ""
      continue
    }
    if (char === "{") depth++
    if (char === "}") depth--
    part += char
  }
  return parts.filter(Boolean)
}

/** The functions of a Rust file that only tests run, each with its type and module, and what every module imports. */
const testCode = once((file: string) => {
  const code = withoutComments(text(file), "rust", true)
  const says = withoutComments(text(file), "rust")
  const product = isTestSource(file) ? "" : productCode(file)
  const items = [...code.matchAll(/\b(mod|impl|fn)\b([^;{}]*)\{/g)].map((found) => {
    let end = found.index + found[0].length
    for (let depth = 1; end < code.length && depth > 0; end++)
      depth += code[end] === "{" ? 1 : code[end] === "}" ? -1 : 0
    return { kind: found[1]!, head: found[2]!, start: found.index, end }
  })
  const around = (at: number, kind: string) =>
    items.filter((item) => item.kind === kind && item.start < at && at < item.end)
  const moduleAt = (at: number) =>
    around(at, "mod")
      .map((item) => item.head.trim())
      .join("::")
  const typeOf = (head: string) => {
    let plain = head
    while (/<[^<>]*>/.test(plain)) plain = plain.replace(/(?<!-)<[^<>]*>/g, "")
    return /(\w+)\s*(?:where\b.*)?$/s.exec(plain.split(/\bfor\b/).at(-1)!)?.[1] ?? ""
  }
  const functions = items.flatMap((item): TestFn[] => {
    if (item.kind !== "fn" || product.slice(item.start, item.start + 2) === "fn") return []
    const owner = around(item.start, "impl").at(-1)
    const name = /\w+/.exec(item.head)?.[0] ?? ""
    return [
      {
        name,
        owner: owner ? typeOf(owner.head) : "",
        ofTrait: / for /.test(owner?.head ?? ""),
        module: moduleAt(item.start),
        code: code.slice(item.start, item.end),
        says: says.slice(code.indexOf("{", item.start), item.end),
      },
    ]
  })
  const imports = [...code.matchAll(/\buse\s+([^;]+);/g)].flatMap((found) =>
    imported(found[1]!).map((path) => ({ module: moduleAt(found.index), path })),
  )
  // The modules of `tests/support`, by the name a test binary gives them.
  const support = new Map(
    [...text(file).matchAll(/#\[path = "\.\.\/support\/(\w+\.rs)"\]\s*mod (\w+);/g)].map((found) => [
      found[2]!,
      `${NATIVE}/tests/support/${found[1]}`,
    ]),
  )
  return { functions, imports, support }
})

/**
 * Everything the test `name` of `file` runs that is test code: its own body and, name by name as Rust finds them, the helpers it
 * calls there and in `tests/support`. Two helpers of one name are told apart by what the module of the caller imports, for `World` of
 * one support file starts the Production host and that of another does not. A name nobody finds is left out, which can only lower a level.
 */
function reachedBy(file: string, name: string): TestFn[] {
  const { support } = testCode(file)
  const seen = new Set<TestFn>()
  const types = new Map<string, { file: string; module: string }>()
  const methods = new Set<string>()
  const lookUp = (at: { file: string; module: string }, wanted: string): { file: string; module: string } | null => {
    const { functions, imports } = testCode(at.file)
    if (functions.some((fn) => fn.module === at.module && (fn.owner || fn.name) === wanted)) return at
    for (const { path } of imports.filter((entry) => entry.module === at.module)) {
      const parts = path.replace(/^crate::/, "").split("::")
      const last = parts.pop()!
      if (last !== wanted && last !== "*") continue
      if (parts[0] === "super") {
        // `tests/chats.rs` is a module of `tests.rs`.
        const above = at.module ? at.file : at.file.replace(/\/tests\/\w+\.rs$/, "/tests.rs")
        const found =
          (at.module || (above !== at.file && isFile(above))) &&
          lookUp({ file: above, module: at.module.split("::").slice(0, -1).join("::") }, wanted)
        if (found) return found
      }
      const target = parts.length === 1 ? support.get(parts[0]!) : undefined
      if (target && testCode(target).functions.some((fn) => !fn.module && (fn.owner || fn.name) === wanted))
        return { file: target, module: "" }
    }
    return null
  }
  const visit = (at: { file: string; module: string }, wanted: (fn: TestFn) => boolean) => {
    for (const fn of testCode(at.file).functions) {
      if (fn.module !== at.module || !wanted(fn) || seen.has(fn)) continue
      seen.add(fn)
      const here = fn.owner ? fn.code.replace(/\bSelf\b/g, fn.owner) : fn.code
      for (const [, called] of here.matchAll(/\.(\w+)\s*\(/g)) methods.add(called!)
      for (const [, type, called] of here.matchAll(/\b([A-Z]\w*)(?:::(\w+))?/g)) {
        const home = lookUp(at, type!)
        if (!home) continue
        types.set(`${home.file} ${home.module} ${type}`, home)
        if (called) visit(home, (other) => other.owner === type && other.name === called)
      }
      for (const [, path, called] of here.matchAll(/(?<![.\w])((?:\w+::)*)([a-z_]\w*)\s*\(/g)) {
        const from = support.get(path!.replace(/^crate::/, "").replace(/::$/, ""))
        const home = from ? { file: from, module: "" } : lookUp(at, called!)
        if (home) visit(home, (other) => !other.owner && other.name === called)
      }
    }
  }
  visit(
    { file, module: testCode(file).functions.find((fn) => fn.name === name)?.module ?? "" },
    (fn) => fn.name === name,
  )
  // A method belongs to a type that was met on the way; a method can lead to another type.
  for (let before = -1; before !== seen.size; ) {
    before = seen.size
    for (const [key, home] of [...types])
      visit(home, (fn) => fn.owner === key.split(" ")[2] && (fn.ofTrait || methods.has(fn.name)))
  }
  return [...seen]
}

/** The host as the application starts it. `compose` alone, or another profile, is a host over a test's own environment. */
const PRODUCTION = /\bCompositionProfile::Production\b|\bproduction_host\(/
const WINDOW = /\bWindowShell\b|\.open_window\(/
/** A host, a file, a process, a thread or a connection. A test that touches none of them proves rules in memory. */
const REAL_PART =
  /\bDesktopHost\b|\bcompose\w*\(|\bfs::|\b(?:Temp)?(?:Root|Dir)::|\bCommand::new\(|\bProcessSpec::|\bManagedChild::|\bthread::|\b(?:Tcp|Unix)(?:Listener|Stream)\b/

/** The highest level a test can show, by where it stands and what it drives (`evidenceLevels` of the report). */
const testProof = once((test: string): TestProof => {
  const split = test.indexOf("::")
  const [file, name] = split < 0 ? [test, ""] : [test.slice(0, split), test.slice(split + 2)]
  if (!name) return { error: `${test} names no test` }
  if (!isFile(file)) return { error: `test file ${file} does not exist` }
  if (/\.tsx?$/.test(file)) {
    return scriptCode(file).includes(name) ? { ceiling: "②" } : { error: `test ${name} is not in ${file}` }
  }
  const code = withoutComments(text(file), "rust")
  const found = new RegExp(`((?:#\\[[^\\]]*\\]\\s*)+)(?:pub(?:\\([^)]*\\))?\\s+)?fn\\s+${name}\\s*\\(`).exec(code)
  if (!found || !/#\[test\]/.test(found[1]!)) return { error: `test ${name} is not in ${file}` }
  if (/#\[ignore/.test(found[1]!)) return { error: `test ${name} in ${file} is ignored` }
  if (file.startsWith(`${NATIVE}/tests/contracts/`) || file.startsWith(`${NATIVE}/features/`)) return { ceiling: "②" }
  const reached = reachedBy(file, name)
    .map((fn) => fn.code)
    .join("\n")
  if (PRODUCTION.test(reached) && WINDOW.test(reached))
    return { ceiling: reached.includes(REPOSITORY_ENGINE) ? "⑤" : "④" }
  return { ceiling: WINDOW.test(reached) || REAL_PART.test(reached) ? "③" : "②" }
})

/** What the test `file::name` says of what it drives: the bodies it runs, or the whole of a TypeScript file, which has no reader here. */
const saidByTest = once((test: string): string => {
  const [file, name] = [test.slice(0, test.indexOf("::")), test.slice(test.indexOf("::") + 2)]
  if (/\.tsx?$/.test(file)) return scriptCode(file)
  return reachedBy(file, name)
    .map((fn) => fn.says)
    .join("\n")
})

/** Whether `test` says `word`. The rows and their mutations ask the same again and again. */
export const says = (test: string, word: string) => wordsOf(test)(word)
const wordsOf = once((test: string) => once((word: string) => names(saidByTest(test), word)))

const rank = (level: string) => LEVELS.indexOf(level as Level)

const git = (...args: string[]) =>
  execFileSync("git", args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "ignore"] })
const hasCommit = once((revision: string) => commitIn(ROOT, revision))
const isShallow = once((_: "clone") => git("rev-parse", "--is-shallow-repository").trim() === "true")

/** The folders a candidate is built from. */
const PRODUCT = [NATIVE, "packages"] as const
/** The id of the tree at `path` of a commit, or null where that commit has no such folder. */
const treeOf = once((object: string) => {
  try {
    return git("rev-parse", "--verify", object).trim()
  } catch {
    return null
  }
})
const measured = once((_: "report"): any => json(READINESS).candidate)

/**
 * The candidate the readiness report measured, and whether its product sources are still those of this commit. The ids of the two trees
 * say so in every clone: a pull request is squashed, which leaves the commit of the candidate behind and its trees as they are. The
 * product goes on after a candidate, which is no error: the claims stay those of that candidate, and whoever reads the summary sees
 * that it is not the product of today.
 */
const candidate = once((_: "report") => {
  const current = PRODUCT.every((path) => measured("report")?.productTrees?.[path] === treeOf(`HEAD:${path}`))
  return {
    sourceCommit: String(measured("report")?.sourceCommit),
    bundleSha256: String(measured("report")?.bundleSha256),
    current,
    /** What the runs of the package say of the code of this checkout. Of a package built from it they say nothing. */
    codeEvidence: current ? "reused: the product trees are equal" : "none: the product trees differ",
  }
})

/** What is wrong with the candidate the report names. Where its commit is at hand, the trees are held to it. */
function candidateErrors(said: any): string[] {
  const { sourceCommit, productTrees, bundleSha256 } = said ?? {}
  const malformed = [
    ["sourceCommit", sourceCommit],
    ...PRODUCT.map((path) => [`productTrees["${path}"]`, productTrees?.[path]]),
  ].filter(([, id]) => typeof id !== "string" || !/^[0-9a-f]{40}$/.test(id))
  const errors = malformed.map(([name, id]) => `candidate.${name} of ${READINESS} is ${id}, which is no git id`)
  if (typeof bundleSha256 !== "string" || !/^[0-9a-f]{64}$/.test(bundleSha256))
    errors.push(`candidate.bundleSha256 of ${READINESS} is ${bundleSha256}, which is no digest of a package`)
  if (errors.length) return errors
  return [
    ...packageErrors(said),
    ...(hasCommit(sourceCommit) ? PRODUCT : [])
      .filter((path) => productTrees[path] !== treeOf(`${sourceCommit}:${path}`))
      .map(
        (path) =>
          `candidate.productTrees["${path}"] is ${productTrees[path]}, and that of ${sourceCommit} is ${treeOf(`${sourceCommit}:${path}`)}`,
      ),
  ]
}

/** That everything run on a candidate was run on the package `said`, and that the report repeats its numbers as they were measured. */
export function packageErrors(said: Package, read: (file: string) => any = json): string[] {
  const errors: string[] = []
  const platforms = new Set<unknown>()
  for (const { evidence, of } of Object.values(CANDIDATE_RUNS)) {
    const { on } = of(read(evidence))
    platforms.add(on?.platform)
    for (const name of ["sourceCommit", "bundleSha256"] as const)
      if (on?.[name] !== said[name])
        errors.push(`${evidence} is of the ${name} ${on?.[name]}, and ${READINESS} speaks of ${said[name]}`)
  }
  if (platforms.size !== 1) errors.push(`the runs of the candidate are of ${[...platforms].join(" and ")}`)

  const { benchmarks } = read(READINESS)
  const matrix = read(`${READINESS_FOLDER}/${benchmarks.file}`)
  const p50 = (times: Record<string, any>) =>
    Object.fromEntries(
      Object.entries(times).map(([name, time]) => [
        name,
        typeof time === "string" ? time : Math.round(time.p50 * 10) / 10,
      ]),
    )
  const repeated: unknown[] = matrix.cells.map((cell: any) => ({
    population: cell.population,
    start: cell.start,
    runs: cell.runs,
    failures: cell.failures,
    timeouts: cell.timeouts,
    p50Ms: p50(cell.durationsMs),
    loopbackObservedP50Ms: p50(cell.loopbackObservedMs),
    invariantsAllZero: Object.values(cell.zeroPerRun)
      .flat()
      .every((count) => count === 0),
  }))
  if (benchmarks.cells.length !== repeated.length || benchmarks.runs !== matrix.raw.length)
    errors.push(`${READINESS} has other cells or runs than ${benchmarks.file}`)
  for (const [at, cell] of repeated.entries())
    if (!isDeepStrictEqual(cell, benchmarks.cells[at]))
      errors.push(`benchmarks.cells/${at} of ${READINESS} is not what ${benchmarks.file} measured`)
  return errors
}

type History = { shallow: boolean; has: (commit: string) => boolean; landed: (change: string) => boolean }

/**
 * What this verifier compares with the history and cannot find there. A shallow clone has no history, and the manifest is then held to
 * the files alone. A full one has it, and without one of these the comparison would be left out and nobody would know. The commit of
 * the candidate is none of them: it never lands, and its trees stand for it (`candidateErrors`).
 */
export function missingHistory(
  history: History = { shallow: isShallow("clone"), has: hasCommit, landed: (change) => batch(change) !== null },
): string[] {
  if (history.shallow) return []
  return [
    ...(history.has(REPORTED_AT)
      ? []
      : [`commit ${REPORTED_AT}, whose readiness report classes the authorities, is not in this full repository`]),
    ...(history.landed("#2058")
      ? []
      : ["the commit of #2058, which the credits of a batch are checked on, is not in this full repository"]),
  ]
}

/** The level `test` showed on the package `said`, or null: it runs on none, it failed, or it ran on another one. */
export function shownOnCandidate(test: string, said: Package, read: (file: string) => any = json): Level | null {
  const run = CANDIDATE_RUNS[test]
  if (!run || !isFile(run.evidence)) return null
  const { passed, on } = run.of(read(run.evidence))
  const same = on?.sourceCommit === said.sourceCommit && on?.bundleSha256 === said.bundleSha256
  return passed && same ? run.level : null
}

const jsonAt = once((object: string): any => JSON.parse(git("show", object)))

/** What the pull request `change` added to each native file, or null where this checkout has no such commit. */
const batch = once((change: string): Map<string, string> | null => {
  const commits = git("log", "--format=%H %s", "--fixed-strings", "--grep", `(${change})`, "HEAD").split("\n")
  const commit = commits.find((line) => line.endsWith(`(${change})`))?.split(" ")[0]
  if (!commit) return null
  const added = new Map<string, string>()
  for (const part of git("show", "--format=", "--unified=0", commit, "--", NATIVE)
    .split(/^diff --git /m)
    .slice(1)) {
    const file = /^\+\+\+ b\/(.+)$/m.exec(part)?.[1]
    if (file)
      added.set(
        file,
        part
          .split("\n")
          .filter((line) => /^\+(?!\+\+ )/.test(line))
          .join("\n"),
      )
  }
  return added
})

// ── the denominators, from their live sources ────────────────────────────────────────────────

/** Every IPC name the preload scripts of the published desktop hand to a page. */
export const legacyChannels = once((_: "live"): string[] => {
  const found = new Set<string>()
  for (const file of filesBelow("packages/ui-mac/src/preload", ".ts")) {
    if (isTestSource(file)) continue
    const code = withoutComments(text(file), "ts")
    for (const call of code.matchAll(
      /\b(?:invoke|send|sendSync|on|subscribe|once)\(\s*["'`]([a-zA-Z0-9:._-]+)["'`]/g,
    )) {
      found.add(call[1]!)
    }
    if (/\bSTARTUP_TIMELINE_CHANNEL\b/.test(code)) found.add("STARTUP_TIMELINE_CHANNEL")
  }
  return [...found].sort()
})

/** Every entry of the published menus and shortcuts, and the entries `menu.ts` adds itself, by their label. */
export const legacyCommands = once((_: "live"): string[] => {
  const found = new Set<string>()
  for (const platform of ["macos", "windows"] as const) {
    for (const menu of codepuppyDesktopMenu(platform)) {
      if (menu.role) found.add(`role:${menu.role}`)
      for (const entry of menu.items ?? []) {
        if (entry.type !== "item") continue
        found.add(entry.command ?? entry.action ?? (entry.role ? `role:${entry.role}` : String(entry.href)))
      }
    }
  }
  for (const shortcut of SHORTCUTS) found.add(shortcut.id)
  const added = withoutComments(text("packages/ui-mac/src/main/menu.ts"), "ts")
  for (const label of added.matchAll(/label:\s*"([^"]+)"[^{}]*?click:/g)) found.add(`label:${label[1]}`)
  return [...found].sort()
})

/** What the operating system calls the published main process for. */
export const legacyEvents = once((_: "live"): string[] => {
  const found = new Set<string>()
  for (const file of filesBelow("packages/ui-mac/src/main", ".ts")) {
    if (isTestSource(file) || /\.harness\.ts$/.test(file)) continue
    const code = withoutComments(text(file), "ts")
    for (const event of code.matchAll(/\bapp\.on\(\s*"([a-z-]+)"/g)) found.add(`app:${event[1]}`)
    for (const event of code.matchAll(/\bpowerMonitor\.on\(\s*"([a-z-]+)"/g)) found.add(`power:${event[1]}`)
    if (/\bsetAsDefaultProtocolClient\(/.test(code)) found.add("app:setAsDefaultProtocolClient")
    if (/\brequestSingleInstanceLock\(/.test(code)) found.add("app:requestSingleInstanceLock")
    if (/\bsetLoginItemSettings\(/.test(code)) found.add("app:setLoginItemSettings")
    if (/\bnew Notification\(/.test(code)) found.add("notification")
    if (/\bautoUpdater\.checkForUpdates\(/.test(code)) found.add("autoUpdater")
  }
  return [...found].sort()
})

/** The closed command set of the native desktop: variant → id and default chord, as `commands.rs` states them. */
export const nativeCommands = once((_: "live"): Map<string, { id: string; chord: string }> => {
  const code = productCode(COMMANDS)
  const block = (start: string) => {
    const from = code.indexOf(start)
    if (from < 0) throw new Error(`${COMMANDS} has no \`${start}\``)
    const end = code.indexOf("\n    }", from)
    return code.slice(from, end)
  }
  const ids = [...block("fn id_str").matchAll(/Self::(\w+)\s*=>\s*"([^"]*)"/g)].map(
    (arm) => [arm[1]!, arm[2]!] as const,
  )
  const chords = new Map(
    [...block("fn default_keybind").matchAll(/((?:\|?\s*Self::\w+\s*)+)=>\s*"([^"]*)"/g)].flatMap((arm) =>
      [...arm[1]!.matchAll(/Self::(\w+)/g)].map((variant) => [variant[1]!, arm[2]!] as const),
    ),
  )
  return new Map(ids.map(([variant, id]) => [variant, { id, chord: chords.get(variant) ?? "" }]))
})

const activeAuthorities = once((_: "live"): any[] => json(REGISTRY).entries.filter((entry: any) => !entry.retired))

/**
 * The groups the readiness report left: 20 with a gap, 59 with a static proof only, 9 with a native one. Null in a clone without
 * the commit of that report, which only a shallow one may be (`missingHistory`).
 */
export const authorityClasses = once((_: "report") =>
  hasCommit(REPORTED_AT)
    ? new Map<string, Authority["class"]>(
        jsonAt(`${REPORTED_AT}:${READINESS}`).authorities.map((row: any) => [
          row.id,
          row.gaps.length ? "previously-gapped" : row.level === "②" ? "previously-static" : "other",
        ]),
      )
    : null,
)

// ── the checks ───────────────────────────────────────────────────────────────────────────────

type Report = (message: string) => void

const blank = (value: unknown) => typeof value !== "string" || value.trim().length === 0
const list = (value: unknown): string[] => (Array.isArray(value) ? value : [])

function pointer(document: any, path: string): unknown {
  return path
    .split("/")
    .slice(1)
    .reduce<any>((value, key) => {
      if (value === undefined || value === null) return undefined
      const name = key.replaceAll("~1", "/").replaceAll("~0", "~")
      // `[id=…]` picks the row of an array by its id, so that a reordered report still reads the same.
      const row = /^\[id=(.+)\]$/.exec(name)
      return row && Array.isArray(value) ? value.find((item) => item?.id === row[1]) : value[name]
    }, document)
}

function checkFact(fact: Fact, report: Report): void {
  if (!isFile(fact.file)) return report(`cites ${fact.file}, which does not exist`)
  if (fact.at && !hasCommit(fact.at)) {
    if (!isShallow("clone")) report(`cites ${fact.file} at ${fact.at}, and this repository has no such commit`)
    return
  }
  const found = pointer(fact.at ? jsonAt(`${fact.at}:${fact.file}`) : json(fact.file), fact.pointer)
  if (JSON.stringify(found) !== JSON.stringify(fact.equals)) {
    report(
      `expects ${fact.file}#${fact.pointer} to be ${JSON.stringify(fact.equals)} and it is ${JSON.stringify(found)}`,
    )
  }
}

function checkCitation({ file, contains }: Citation, report: Report): void {
  if (!isFile(file)) return report(`cites ${file}, which does not exist`)
  if (list(contains).length === 0) return report(`cites ${file} without saying what it holds`)
  const code = file.endsWith(".rs") ? productCode(file) : /\.tsx?$/.test(file) ? scriptCode(file) : text(file)
  for (const symbol of contains) if (!names(code, symbol)) report(`does not find \`${symbol}\` in ${file}`)
}

/** The native files, symbols and tests of a claim, and that its level is one the tests can show. */
function checkNative(proof: Partial<Proof> & { evidenceLevel: string }, report: Report): void {
  const files = list(proof.nativeSourceFiles)
  const symbols = list(proof.requiredSymbols)
  const tests = list(proof.verificationTests)
  if (files.length === 0) report("names no native source file")
  if (symbols.length === 0) report("names no native symbol")
  if (tests.length === 0) report("names no test")
  const found = new Set<string>()
  for (const file of files) {
    if (!isFile(file)) report(`names native source file ${file}, which does not exist`)
    else if (!file.startsWith(`${NATIVE}/`) || !file.endsWith(".rs") || isTestSource(file))
      report(`names ${file}, which is no product source of the native desktop`)
    else {
      const here = symbols.filter((symbol) => has(file, symbol))
      here.forEach((symbol) => found.add(symbol))
      if (here.length === 0) report(`finds none of its symbols in ${file}`)
    }
  }
  for (const symbol of symbols)
    if (!found.has(symbol)) report(`does not find native symbol \`${symbol}\` in ${files.join(", ")}`)
  let ceiling = -1
  for (const test of tests) {
    const result = testProof(test)
    if ("error" in result) report(`has a broken test reference: ${result.error}`)
    else {
      const shown = shownOnCandidate(test, candidate("report"))
      ceiling = Math.max(ceiling, rank(result.ceiling), shown ? rank(shown) : -1)
    }
  }
  if (rank(proof.evidenceLevel) < 0)
    return report(`has evidence level ${proof.evidenceLevel}, which is none of ${LEVELS.join("")}`)
  if (ceiling >= 0 && rank(proof.evidenceLevel) > ceiling)
    report(`claims ${proof.evidenceLevel}, and its tests show no more than ${LEVELS[ceiling]}`)
}

function checkEntry(entry: Entry, report: Report): void {
  checkNative(entry, report)
  const home = crates("all").get(entry.nativeOwnerCrate)
  if (!home) report(`names owner crate ${entry.nativeOwnerCrate}, which is no member of the native workspace`)
  else if (!list(entry.nativeSourceFiles).some((file) => file.startsWith(`${home}/`)))
    report(`names no source file of its owner crate ${entry.nativeOwnerCrate}`)
  if (!(STATUSES as readonly string[]).includes(entry.status)) report(`has status ${entry.status}`)
  if (entry.status === "partial-with-gap" && blank(entry.gap)) report("is partial and does not say what is missing")
  if (entry.status === "justified-not-applicable" && blank(entry.justification))
    report("does not apply and does not say why")
  if (entry.status === "verified" && !blank(entry.gap)) report("is verified and still states a gap")
  if (entry.nativeCounterpart === "none") {
    if (entry.status !== "partial-with-gap" || entry.evidenceLevel !== "②")
      report("has no native counterpart and claims more than a gap at ②")
    if (list(entry.absentInNative).length === 0) report("has no native counterpart and names nothing that is absent")
  }
  for (const symbol of list(entry.absentInNative)) {
    const file = nativeProductFiles("all").find((file) => has(file, symbol))
    if (file) report(`says the native desktop has no \`${symbol}\`, and ${file} has it`)
  }
}

/** A word that stands where a reason will be. */
const PLACEHOLDER =
  /\b(?:tbd|tbc|todo|fixme|wip|xxx|n\/?a|placeholder|lorem)\b|待定|待补|待办|待填|待写|稍后补|后续补|同上/i

/** That every reason of a row is one, and about the row: it says the word this row is about. */
function checkReasons(row: Partial<Record<Reason, string>>, says: Binding["says"], report: Report): void {
  for (const field of ["gap", "justification", "closure", "hold", "correction"] as const) {
    const reason = row[field]
    if (blank(reason)) continue
    const word = says?.[field]
    if (PLACEHOLDER.test(reason!)) report(`has \`${reason}\` as its ${field}, which is a placeholder and no reason`)
    else if (!word) report(`gives a ${field}, and its binding does not say what that is about`)
    else if (!reason!.includes(word)) report(`gives a ${field} that does not speak of ${word}: ${reason}`)
  }
}

const definition = once(
  (symbol: string) => new RegExp(`\\b(?:fn|struct|enum|trait|const|static|type|mod)\\s+${symbol}\\b`),
)
/** The product files that define `symbol`; none for a variant, a wire name or what a library gives. */
const definers = once((symbol: string): string[] =>
  IDENTIFIER.test(symbol) ? nativeProductFiles("all").filter((file) => definition(symbol).test(productCode(file))) : [],
)

/** That a row stands for what its id says: its action, the crate that owns it, the tests that drive it and its reasons. */
function checkBinding(
  row: Partial<Entry>,
  binding: Binding | undefined,
  crate: string | undefined,
  report: Report,
): void {
  if (!binding) return report("has no binding")
  const { action, seen } = binding
  checkReasons(row, binding.says, report)
  const absent = list(row.absentInNative)
  for (const name of binding.absent ?? [])
    if (!absent.includes(name)) report(`does not say that \`${name}\` is absent, which is what would close its gap`)
  for (const name of absent)
    if (!binding.absent?.includes(name)) report(`says that \`${name}\` is absent, which is nothing of its own`)
  if (row.nativeCounterpart === "none") {
    if (!absent.includes(action)) report(`does not say that \`${action}\` is absent, which is what would do it`)
  } else {
    if (!list(row.requiredSymbols).includes(action)) report(`does not name \`${action}\`, which is what does it`)
    const home = crates("all").get(crate ?? "")
    const defined = definers(action)
    const own = list(row.nativeSourceFiles).filter((file) => home && file.startsWith(`${home}/`))
    if (!own.some((file) => (defined.length ? defined.includes(file) : isFile(file) && has(file, action))))
      report(
        `has \`${action}\` done by ${crate}, and no file it cites there ${defined.length ? `defines it (${defined.join(", ")} does)` : "has it"}`,
      )
  }
  for (const test of list(row.verificationTests)) {
    if ("error" in testProof(test)) continue
    if (![action, ...seen].some((word) => says(test, word)))
      report(`cites ${test}, which says none of ${[action, ...seen].join(", ")}`)
  }
}

/** That the live names of a row are those of its id, and that no other row of the section has a claim to one. */
function checkPublished(
  id: string,
  claimed: string[],
  bindings: Record<string, Binding>,
  field: "published" | "native",
  report: Report,
): void {
  const owns = (row: string, name: string) => {
    const binding = bindings[row]!
    return binding[field] ? binding[field].test(name) : name === row
  }
  if (!bindings[id]) return
  for (const name of claimed) {
    const owners = Object.keys(bindings).filter((row) => owns(row, name))
    if (!owners.includes(id)) report(`claims ${name}, which belongs to ${owners.join(", ") || "no row"}`)
    else if (owners.length > 1) report(`claims ${name}, and so may ${owners.filter((row) => row !== id).join(", ")}`)
  }
}

/** `claimed` holds everything in `live` once and nothing else. */
function checkCover(what: string, live: readonly string[], claimed: string[], errors: string[]): void {
  const seen = new Set<string>()
  for (const id of claimed) {
    if (seen.has(id)) errors.push(`${what} ${id} is mapped more than once`)
    seen.add(id)
    if (!live.includes(id)) errors.push(`${what} ${id} is mapped and does not exist in its live source`)
  }
  for (const id of live) if (!seen.has(id)) errors.push(`${what} ${id} has no mapping`)
}

function checkEntries<T extends Entry>(
  section: string,
  entries: T[],
  bindings: Record<string, Binding>,
  errors: string[],
  more?: (entry: T, report: Report) => void,
): void {
  const seen = new Set<string>()
  for (const entry of entries) {
    const report: Report = (message) => errors.push(`${section} ${entry.id} ${message}`)
    if (seen.has(entry.id)) report("is there twice")
    seen.add(entry.id)
    checkEntry(entry, report)
    checkBinding(entry, bindings[entry.id], entry.nativeOwnerCrate, report)
    more?.(entry, report)
  }
}

function checkUpstream(groups: UpstreamGroup[], errors: string[]): void {
  checkCover(
    "upstream group",
    UPSTREAM_GROUPS,
    groups.map((group) => group.id),
    errors,
  )
  checkCover(
    "upstream component of the plan",
    PLAN_COMPONENTS,
    groups.flatMap((group) => list(group.planComponents)),
    errors,
  )
  checkEntries("upstream group", groups, UPSTREAM, errors, (group, report) => {
    if (blank(group.component)) report("does not name its upstream component")
    if (blank(group.hold)) report("does not say what holds or replaces it")
    if (list(group.consumers).length === 0) report("cites no consumer")
    if (list(group.probes).length + list(group.facts).length === 0) report("cites no probe or recorded fact")
    for (const citation of [...group.consumers, ...group.probes]) checkCitation(citation, report)
    for (const fact of group.facts) checkFact(fact, report)
    checkEvidenceOf(group, report)
  })
}

/** What the group stands for, where it is used and what probed it are about its own components. */
function checkEvidenceOf(group: UpstreamGroup, report: Report): void {
  const own = UPSTREAM[group.id as keyof typeof UPSTREAM]
  if (!own) return
  if (!blank(group.component) && !group.component.includes(own.component))
    report(`calls its component ${group.component}, and it is ${own.component}`)
  for (const [what, place, files] of [
    ["consumer", own.consumers, group.consumers.map(({ file }) => file)],
    ["probe", own.probes, group.probes.map(({ file }) => file)],
    ["recorded fact", own.facts, group.facts.map(({ file, pointer }) => `${file}#${pointer}`)],
  ] as const)
    for (const file of files)
      if (!place.test(file)) report(`cites ${file} as its ${what}, which is about another component`)

  // Each component is there by its own manifest or pin, and no manifest of another group's component is.
  const shown = (file: string, name: string) =>
    group.probes.some((probe) => probe.file === file && probe.contains.includes(name)) ||
    group.facts.some((fact) => fact.file === file && fact.pointer === name)
  for (const [component, { group: home, file, names: name }] of Object.entries(COMPONENTS)) {
    const claimed = list(group.planComponents).includes(component)
    if (claimed && home !== group.id) report(`holds ${component}, which belongs to ${home}`)
    else if (claimed && !shown(file, name)) report(`holds ${component} and does not cite ${name} of ${file}`)
    else if (home !== group.id && shown(file, name))
      report(`cites ${name}, the source of ${component}, which belongs to ${home}`)
  }
}

/** Where the plan's components are upstream and what the policy makes of them, against which the bindings themselves are held. */
const componentErrors = once((_: "live"): string[] => {
  const policy = json(BASELINE)
  return Object.entries(COMPONENTS)
    .flatMap(([component, { file, names: path }]) => {
      if (!file.endsWith("upstream-rust-inventory.json"))
        return pointer(json(file), path) ? [] : [`${component} has no ${path} in ${file}`]
      const found = json(file).manifests.find((manifest: any) => manifest.path === path)?.package
      if (found !== component && found !== `opencode-${component}`)
        return [`${component} is not the package of ${path} but ${found}`]
      const engineOnly = path.startsWith("packages/ai-rs/")
      return policy[engineOnly ? "engine_process_only" : "forbidden_ui_closure"].includes(found)
        ? []
        : [
            `${component} is not kept out of the desktop by ${engineOnly ? "engine_process_only" : "forbidden_ui_closure"}`,
          ]
    })
    .map((message) => `upstream component ${message}`)
})

/** Nothing of the upstream desktop is linked into the native one, and none of its names is on a page. */
const upstreamLeaks = once((_: "live"): string[] => {
  const policy = json(BASELINE)
  const found: string[] = []
  const linked = [...text(`${NATIVE}/Cargo.lock`).matchAll(/^name = "([^"]+)"/gm)].map((name) => name[1]!)
  for (const name of linked) {
    if (/^opencode/.test(name) || (PLAN_COMPONENTS.includes(name as never) && name !== "rune-kit")) {
      found.push(`upstream desktop crate ${name} is linked into ${NATIVE}/Cargo.lock`)
    }
  }
  const pages = nativeProductFiles("all").filter((file) => /\/(crates\/codepuppy-ui|features)\//.test(file))
  for (const file of pages) {
    for (const literal of productCode(file).matchAll(/"((?:[^"\\]|\\.)*)"/g)) {
      const brand = policy.brand_banned_literals.find((name: string) => names(literal[1]!, name))
      if (brand) found.push(`upstream name ${brand} is in a text of ${file}`)
    }
  }
  return found
})

/** Whether the pull request `change` added `name` to `file`: its definition, or the word where it is no name of an item. */
const brings = once((change: string) =>
  once((file: string) => {
    const added = batch(change)?.get(file) ?? ""
    return once((name: string) =>
      IDENTIFIER.test(name) && definers(name).length ? definition(name).test(added) : names(added, name),
    )
  }),
)
/** The pull requests of batches 1 to 3B. */
const BATCHES = ["#2058", "#2060", "#2062", "#2063"]

/** `corrected` are the authorities an EP-14 correction is about. */
function checkAuthorities(rows: Authority[], corrected: Set<string>, errors: string[]): void {
  const active = activeAuthorities("live")
  const ids = active.map((entry) => entry.id)
  checkCover(
    "active authority",
    ids,
    rows.map((row) => row.id),
    errors,
  )
  const { writers } = json(BASELINE)
  const { codepuppyBindings, engineExtensionBindings } = json(BASELINE).authority
  const roles = new Map<string, string>(
    [codepuppyBindings, engineExtensionBindings].flatMap((bindings) =>
      Object.entries<string[]>(bindings).flatMap(([role, ids]) => ids.map((id) => [id, role] as const)),
    ),
  )
  const bound = [codepuppyBindings, engineExtensionBindings].flatMap((bindings) =>
    Object.values(bindings).flat(),
  ) as string[]
  checkCover("authority binding", ids, bound, errors)
  const classes = authorityClasses("report")
  for (const row of rows) {
    const report: Report = (message) => errors.push(`authority ${row.id} ${message}`)
    const entry = active.find((entry) => entry.id === row.id)
    if (!entry) continue
    if (classes && classes.get(row.id) !== row.class)
      report(`is classed ${row.class} and the readiness report makes it ${classes.get(row.id)}`)
    // The proof the registry itself names, on the engine's side.
    if (!isFile(entry.mechanism.file)) report(`has its mechanism in ${entry.mechanism.file}, which does not exist`)
    if (list(entry.tests).length === 0) report("has no registered test")
    for (const test of entry.tests) {
      const result = testProof(`${test.file}::${test.name}`)
      if ("error" in result) report(`has a broken registered proof: ${result.error}`)
    }
    const binding = AUTHORITIES[row.id]
    if (row.proofSide === "native") {
      checkNative(row, report)
      checkBinding(row, binding, binding?.crate ?? writers[roles.get(row.id) ?? ""], report)
    } else if (row.proofSide !== "engine-ts") report(`has proof side ${row.proofSide}`)
    else {
      if (row.evidenceLevel !== "②")
        report(`claims ${row.evidenceLevel} for the native desktop with TypeScript proofs only`)
      if (blank(row.gap)) report("has no native proof and does not say what is open")
      if (row.nativeSourceFiles || row.requiredSymbols || row.verificationTests)
        report("cites native proofs and is not on the native side")
      checkReasons(row, binding?.says ?? { gap: ENGINE_SIDE }, report)
      if (row.gap?.includes(ENGINE_SIDE) && !/^packages\/[^/]+\/src\//.test(entry.mechanism.file))
        report(`says that ${entry.mechanism.file} runs in the engine, which is no source of a package`)
    }
    if (row.class === "previously-gapped") {
      if (blank(row.closure)) report("had a gap and does not say what became of it")
      if (list(row.closedBy).length === 0 && blank(row.gap))
        report("names neither the change that closed its gap nor what is left of it")
    }
    // Every file of the row with the names it is cited for.
    const cited: [string, string[]][] = [
      ...list(row.nativeSourceFiles).map((file): [string, string[]] => [file, list(row.requiredSymbols)]),
      ...list(row.verificationTests).map((test): [string, string[]] => [test.split("::")[0]!, [test.split("::")[1]!]]),
    ]
    if (list(row.closedBy).length && row.class !== "previously-gapped" && !corrected.has(row.id))
      report(`credits ${row.closedBy!.join(", ")}, and had no gap to close`)
    // What a batch brought is credited to it: a symbol or a test of the row that it added.
    if (row.class === "previously-gapped" && row.proofSide === "native")
      for (const change of BATCHES) {
        const brought = cited.flatMap(([file, wanted]) => wanted.filter(brings(change)(file)))
        if (brought.length && !list(row.closedBy).includes(change))
          report(`does not credit ${change}, which added ${brought[0]}`)
      }
    for (const change of list(row.closedBy)) {
      if (!BATCHES.includes(change)) {
        report(`credits ${change}, which is no batch of 1 to 3B`)
        continue
      }
      if (!batch(change)) {
        if (!isShallow("clone")) report(`credits ${change}, and this checkout has no such commit`)
      } else if (!cited.some(([file, wanted]) => wanted.some(brings(change)(file))))
        report(`credits ${change}, which added none of its symbols or tests`)
    }
  }
}

function checkCorrections(corrections: Correction[], authorities: Authority[], errors: string[]): void {
  checkCover(
    "EP-14 correction",
    ["execution-fence-scope", "execution-host-is-bundled", "tool-policy-partitions", "unattended-run-permissions"],
    corrections.map((correction) => correction.id),
    errors,
  )
  for (const correction of corrections) {
    const report: Report = (message) => errors.push(`EP-14 correction ${correction.id} ${message}`)
    if (blank(correction.correction)) report("does not say what is corrected")
    if (list(correction.requires).length === 0) report("cites no source")
    const binding = CORRECTIONS[correction.id]
    checkReasons(correction, { correction: binding?.says }, report)
    if (binding && !correction.requires.some(({ contains }) => contains.some((name) => names(name, binding.action))))
      report(`cites no source for \`${binding.action}\`, which is what it is about`)
    for (const { pointer: at } of correction.corrects) {
      const id = /\[id=(.+?)\]/.exec(at)?.[1]
      if (id && !correction.authorities.includes(id))
        report(`corrects what was said of ${id}, and is about ${correction.authorities.join(", ")}`)
      if (binding && !binding.corrects.test(at)) report(`corrects ${at}, which is not what it is about`)
    }
    for (const fact of correction.corrects) checkFact(fact, report)
    for (const citation of correction.requires) checkCitation(citation, report)
    for (const id of correction.authorities) {
      if (!authorities.some((row) => row.id === id && row.proofSide === "native"))
        report(`is about ${id}, which has no native proof`)
    }
  }
}

const count = (values: string[]) =>
  Object.fromEntries(
    [...new Set(values)].sort().map((value) => [value, values.filter((other) => other === value).length]),
  )

/**
 * Checks `manifest`, and the candidate `said` to have shown its highest levels, against this checkout. `errors` names every surface,
 * entry point, component or authority that is missing, broken or claimed too high; it is empty exactly when both hold.
 */
export function verifyT24Parity(manifestOverride?: T24Manifest, said: unknown = measured("report")) {
  const manifest = manifestOverride ?? T24_MANIFEST
  const errors: string[] = []
  if (manifest.schemaVersion !== 1) errors.push(`manifest has schema version ${manifest.schemaVersion}`)
  errors.push(...missingHistory(), ...candidateErrors(said))

  checkCover(
    "surface",
    FRONTEND_SURFACE_MANIFEST.map((surface) => surface.id),
    manifest.surfaces.map((entry) => entry.id),
    errors,
  )
  checkEntries("surface", manifest.surfaces, SURFACES, errors)

  const families = Object.entries(IPC_FAMILIES).flatMap(([family, names]) =>
    names.map((name) => [`ipc.${name}`, family] as const),
  )
  checkCover(
    "IPC capability",
    families.map(([id]) => id),
    manifest.ipc.map((entry) => entry.id),
    errors,
  )
  checkCover(
    "IPC channel",
    legacyChannels("live"),
    manifest.ipc.flatMap((entry) => list(entry.channels)),
    errors,
  )
  checkEntries("IPC capability", manifest.ipc, IPC, errors, (entry, report) => {
    checkPublished(entry.id, [...list(entry.channels), ...list(entry.legacySourceFiles)], IPC, "published", report)
    if (new Map<string, string>(families).get(entry.id) !== entry.family) report(`is in family ${entry.family}`)
    const unserved = list(entry.unservedChannels)
    for (const channel of unserved)
      if (!entry.channels.includes(channel)) report(`leaves ${channel} unserved, which is not among its channels`)
    if (unserved.length && entry.status === "verified") report(`is verified and leaves ${unserved.join(", ")} unserved`)
    const inProcess = list(entry.inProcessChannels)
    for (const channel of inProcess) {
      if (!entry.channels.includes(channel)) report(`has ${channel} in process, which is not among its channels`)
      if (unserved.includes(channel)) report(`has ${channel} both unserved and in process`)
    }
    if (inProcess.length && blank(entry.justification)) report(`needs no ${inProcess.join(", ")} and does not say why`)
    // Where no IPC name leads to a capability, the published file that carries it stands for it.
    if (entry.channels.length === 0 && list(entry.legacySourceFiles).length === 0)
      report("names neither an IPC channel nor a published source")
    for (const file of list(entry.legacySourceFiles))
      if (!isFile(file)) report(`names published source ${file}, which does not exist`)
  })

  const commands = nativeCommands("live")
  const chords = new Map<string, string>(SHORTCUTS.map((shortcut) => [shortcut.id, shortcut.defaultKeybind]))
  checkCover(
    "menu or shortcut command",
    legacyCommands("live"),
    manifest.commands.flatMap((entry) => list(entry.legacyIds)),
    errors,
  )
  checkCover(
    "native command",
    [...commands.keys()],
    manifest.commands.flatMap((entry) => list(entry.nativeCommands)),
    errors,
  )
  checkEntries("command", manifest.commands, COMMAND_BINDINGS, errors, (entry, report) => {
    checkPublished(entry.id, list(entry.legacyIds), COMMAND_BINDINGS, "published", report)
    checkPublished(
      entry.id,
      list(entry.nativeCommands).map((variant) => commands.get(variant)?.id ?? variant),
      COMMAND_BINDINGS,
      "native",
      report,
    )
    if (entry.status !== "verified") return
    for (const id of entry.legacyIds.filter((id) => chords.has(id))) {
      const native = entry.nativeCommands.map((variant) => commands.get(variant)?.chord)
      if (!native.includes(chords.get(id)!))
        report(`is verified, and ${id} is on ${chords.get(id)} there and on ${native.join(", ") || "nothing"} here`)
    }
  })

  checkCover(
    "system callback",
    SYSTEM_CALLBACKS,
    manifest.systemCallbacks
      .map((entry) => entry.id)
      .filter((id) => (SYSTEM_CALLBACKS as readonly string[]).includes(id)),
    errors,
  )
  checkCover(
    "system event",
    legacyEvents("live"),
    manifest.systemCallbacks.flatMap((entry) => list(entry.legacyEvents)),
    errors,
  )
  checkEntries("system callback", manifest.systemCallbacks, CALLBACKS, errors, (entry, report) =>
    checkPublished(entry.id, list(entry.legacyEvents), CALLBACKS, "published", report),
  )

  checkUpstream(manifest.upstreamGroups, errors)
  errors.push(...upstreamLeaks("live"), ...componentErrors("live"))
  checkAuthorities(manifest.authorities, new Set(manifest.ep14Corrections.flatMap((one) => one.authorities)), errors)
  checkCorrections(manifest.ep14Corrections, manifest.authorities, errors)

  const entryPoints = [...manifest.ipc, ...manifest.commands, ...manifest.systemCallbacks]
  const byClass = (name: Authority["class"]) => manifest.authorities.filter((row) => row.class === name)
  const open = (rows: Authority[]) => rows.filter((row) => !blank(row.gap)).map((row) => row.id)
  return {
    ok: errors.length === 0,
    errors,
    summary: {
      surfaces: manifest.surfaces.length,
      entrypoints: entryPoints.length,
      ipcCapabilities: manifest.ipc.length,
      ipcChannels: legacyChannels("live").length,
      ipcChannelsUnserved: manifest.ipc.flatMap((entry) => list(entry.unservedChannels)).length,
      ipcChannelsInProcess: manifest.ipc.flatMap((entry) => list(entry.inProcessChannels)).length,
      commands: manifest.commands.length,
      systemCallbacks: manifest.systemCallbacks.length,
      status: count([...manifest.surfaces, ...entryPoints].map((entry) => entry.status)),
      levels: count([...manifest.surfaces, ...entryPoints].map((entry) => entry.evidenceLevel)),
      withoutNativeCounterpart: entryPoints
        .filter((entry) => entry.nativeCounterpart === "none")
        .map((entry) => entry.id),
      upstreamGroups: manifest.upstreamGroups.length,
      activeAuthorities: manifest.authorities.length,
      previouslyGapped20: { total: byClass("previously-gapped").length, stillOpen: open(byClass("previously-gapped")) },
      previouslyStatic59: {
        total: byClass("previously-static").length,
        nativeProof: byClass("previously-static")
          .filter((row) => row.proofSide === "native")
          .map((row) => row.id),
      },
      authorityLevels: count(manifest.authorities.map((row) => row.evidenceLevel)),
      ep14CorrectionsVerified:
        manifest.ep14Corrections.length > 0 && !errors.some((error) => error.startsWith("EP-14")),
      candidate: candidate("report"),
    },
  }
}

// ── the mutations the verifier has to catch ──────────────────────────────────────────────────

type Mutation = { name: string; change: (manifest: T24Manifest) => void; expects: string }

const without = <T extends { id: string }>(entries: T[], id: string) =>
  entries.splice(
    entries.findIndex((entry) => entry.id === id),
    1,
  )
const entryOf = <T extends { id: string }>(entries: T[], id: string) => entries.find((entry) => entry.id === id)!
/** Hands the plan's component `name` from one group to another, with the file that shows it when `cited`. */
const handOver = (manifest: T24Manifest, name: keyof typeof COMPONENTS, to: string, cited: boolean) => {
  const { group, file, names: source } = COMPONENTS[name]
  const [from, into] = [entryOf(manifest.upstreamGroups, group), entryOf(manifest.upstreamGroups, to)]
  from.planComponents = from.planComponents.filter((component) => component !== name)
  into.planComponents.push(name)
  if (!cited) return
  for (const probe of from.probes) probe.contains = probe.contains.filter((path) => path !== source)
  into.probes.push({ file, contains: [source] })
}

/** Each takes one thing away from a manifest that holds; the verifier must fail and name exactly that thing. */
export const T24_MUTATIONS: Mutation[] = [
  ...FRONTEND_SURFACE_MANIFEST.map(({ id }) => ({
    name: `surface ${id} is deleted`,
    change: (manifest: T24Manifest) => without(manifest.surfaces, id),
    expects: `surface ${id} has no mapping`,
  })),
  ...Object.values(IPC_FAMILIES)
    .flat()
    .map((name) => ({
      name: `IPC capability ipc.${name} is deleted`,
      change: (manifest: T24Manifest) => without(manifest.ipc, `ipc.${name}`),
      expects: `IPC capability ipc.${name} has no mapping`,
    })),
  {
    name: "one IPC channel is dropped",
    change: (manifest) => {
      entryOf(manifest.ipc, "ipc.account").channels = entryOf(manifest.ipc, "ipc.account").channels.filter(
        (channel) => channel !== "auth-start",
      )
    },
    expects: "IPC channel auth-start has no mapping",
  },
  {
    name: "a menu command is dropped",
    change: (manifest) => {
      for (const entry of manifest.commands) entry.legacyIds = entry.legacyIds.filter((id) => id !== "project.open")
    },
    expects: "menu or shortcut command project.open has no mapping",
  },
  {
    name: "a shortcut is dropped",
    change: (manifest) => {
      for (const entry of manifest.commands) entry.legacyIds = entry.legacyIds.filter((id) => id !== "command.palette")
    },
    expects: "menu or shortcut command command.palette has no mapping",
  },
  {
    name: "a native command is dropped",
    change: (manifest) => {
      for (const entry of manifest.commands)
        entry.nativeCommands = entry.nativeCommands.filter((name) => name !== "ConversationStop")
    },
    expects: "native command ConversationStop has no mapping",
  },
  ...SYSTEM_CALLBACKS.map((id) => ({
    name: `system callback ${id} is deleted`,
    change: (manifest: T24Manifest) => without(manifest.systemCallbacks, id),
    expects: `system callback ${id} has no mapping`,
  })),
  {
    name: "a mapping names a Rust symbol that is not there",
    change: (manifest) => {
      entryOf(manifest.surfaces, "route.session").requiredSymbols.push("NoSuchSymbolInTheNativeDesktop")
    },
    expects: "surface route.session does not find native symbol `NoSuchSymbolInTheNativeDesktop`",
  },
  {
    name: "a mapping names a Rust file that is not there",
    change: (manifest) => {
      entryOf(manifest.ipc, "ipc.turn").nativeSourceFiles.push(`${NATIVE}/crates/codepuppy-session/src/no_such_file.rs`)
    },
    expects: `IPC capability ipc.turn names native source file ${NATIVE}/crates/codepuppy-session/src/no_such_file.rs, which does not exist`,
  },
  {
    name: "a mapping names a test that is not there",
    change: (manifest) => {
      entryOf(manifest.systemCallbacks, "single-instance").verificationTests = [
        `${NATIVE}/crates/codepuppy-platform/src/single_instance/tests.rs::no_such_test`,
      ]
    },
    expects: "system callback single-instance has a broken test reference: test no_such_test is not in",
  },
  {
    name: "a level is claimed that no test shows",
    change: (manifest) => {
      entryOf(manifest.surfaces, "route.directory").evidenceLevel = "⑤"
    },
    expects: "surface route.directory claims ⑤, and its tests show no more than ④",
  },
  {
    name: "a level of a candidate is claimed that no run on it shows",
    change: (manifest) => {
      entryOf(manifest.surfaces, "overlay.settings").evidenceLevel = "⑦"
    },
    expects: "surface overlay.settings claims ⑦, and its tests show no more than",
  },
  // `commands.rs` holds a table of the desktop's own commands: it lives beside the host and starts none.
  {
    name: "a test of the desktop that opens no window is claimed at ④",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "dev.surface-map")
      entry.evidenceLevel = "④"
      entry.verificationTests = [
        `${NATIVE}/apps/desktop/src/commands.rs::every_surface_has_exactly_one_navigation_command`,
      ]
    },
    expects: "surface dev.surface-map claims ④, and its tests show no more than ②",
  },
  {
    name: "a helper's test beside a run on the candidate is claimed at its level",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "overlay.settings")
      entry.evidenceLevel = "⑥"
      entry.verificationTests = [
        `${NATIVE}/tests/scenarios/candidate_runtime_benchmarks.rs::a_failed_look_at_the_sockets_is_an_error_and_not_zero`,
      ]
    },
    expects: "surface overlay.settings claims ⑥, and its tests show no more than",
  },
  {
    name: "a partial entry loses its gap",
    change: (manifest) => {
      delete entryOf(manifest.systemCallbacks, "feedback-report").gap
    },
    expects: "system callback feedback-report is partial and does not say what is missing",
  },
  {
    name: "a channel nobody needs here loses its reason",
    change: (manifest) => {
      delete entryOf(manifest.ipc, "ipc.skill-consent").justification
    },
    expects: "IPC capability ipc.skill-consent needs no mcp-skill-consents-changed and does not say why",
  },
  {
    name: "an unserved channel is passed off as verified",
    change: (manifest) => {
      entryOf(manifest.ipc, "ipc.wipe").status = "verified"
    },
    expects: "IPC capability ipc.wipe is verified and leaves storage-usage unserved",
  },
  {
    name: "a missing feature is given a native level",
    change: (manifest) => {
      entryOf(manifest.systemCallbacks, "cli-installer").evidenceLevel = "④"
    },
    expects: "system callback cli-installer has no native counterpart and claims more than a gap at ②",
  },
  {
    name: "a missing feature is there after all",
    change: (manifest) => {
      entryOf(manifest.systemCallbacks, "cli-installer").absentInNative!.push("launch_config")
    },
    expects: "system callback cli-installer says the native desktop has no `launch_config`, and",
  },
  ...UPSTREAM_GROUPS.map((id) => ({
    name: `upstream group ${id} is deleted`,
    change: (manifest: T24Manifest) => without(manifest.upstreamGroups, id),
    expects: `upstream group ${id} has no mapping`,
  })),
  ...[false, true].map((cited) => ({
    name: `the owners of the pickers and of the AI SDK are exchanged${cited ? ", and what shows them too" : ""}`,
    change: (manifest: T24Manifest) => {
      handOver(manifest, "opencode-pickers", "rust-ai-sdk-candidate", cited)
      handOver(manifest, "ai", "rune-ui-primitives", cited)
    },
    expects: "upstream group rust-ai-sdk-candidate holds opencode-pickers, which belongs to rune-ui-primitives",
  })),
  {
    name: "a group of the user interface is proven by the probe of the AI SDK",
    change: (manifest) => {
      entryOf(manifest.upstreamGroups, "rune-ui-primitives").probes = entryOf(
        manifest.upstreamGroups,
        "rust-ai-sdk-candidate",
      ).probes
    },
    expects:
      "upstream group rune-ui-primitives cites scripts/native-sdk-probe/switch-axes.ts as its probe, which is about another component",
  },
  {
    name: "a component is there without its own manifest",
    change: (manifest) => {
      const { probes } = entryOf(manifest.upstreamGroups, "rune-ui-primitives")
      probes[0]!.contains = probes[0]!.contains.filter((path) => !path.includes("session-view"))
    },
    expects:
      "upstream group rune-ui-primitives holds session-view and does not cite packages/desktop/crates/session-view/Cargo.toml",
  },
  ...["TBD", "TODO: 稍后写", "待补", "N/A", "首页 TBD"].map((reason) => ({
    name: `a gap says ${reason}`,
    change: (manifest: T24Manifest) => {
      entryOf(manifest.surfaces, "route.home").gap = reason
    },
    expects: `surface route.home has \`${reason}\` as its gap, which is a placeholder and no reason`,
  })),
  {
    name: "what holds a component back is a placeholder",
    change: (manifest) => {
      entryOf(manifest.upstreamGroups, "generic-mcp-runtime").hold = "TBD"
    },
    expects: "upstream group generic-mcp-runtime has `TBD` as its hold, which is a placeholder and no reason",
  },
  {
    name: "the closure of an authority is a placeholder",
    change: (manifest) => {
      entryOf(manifest.authorities, "composer-tier-matrix").closure = "tbd"
    },
    expects: "authority composer-tier-matrix has `tbd` as its closure, which is a placeholder and no reason",
  },
  {
    name: "a justification says nothing of the entry",
    change: (manifest) => {
      entryOf(manifest.commands, "view.reload").justification = "已经和相关的人确认过，这一项没有问题。"
    },
    expects: "command view.reload gives a justification that does not speak of 重新加载网页",
  },
  {
    name: "the ids of the home page and of a project's entry are exchanged",
    change: (manifest) => {
      const [home, directory] = [
        entryOf(manifest.surfaces, "route.home"),
        entryOf(manifest.surfaces, "route.directory"),
      ]
      home.id = "route.directory"
      directory.id = "route.home"
    },
    expects: "surface route.directory does not name `DeepLinkRoute`, which is what does it",
  },
  {
    name: "a command is owned by a crate that does not do it",
    change: (manifest) => {
      entryOf(manifest.commands, "sidebar.toggle").nativeOwnerCrate = "codepuppy-desktop"
    },
    expects: "command sidebar.toggle has `NavTab` done by codepuppy-desktop, and no file it cites there defines it",
  },
  {
    name: "a test of something else is cited",
    change: (manifest) => {
      entryOf(manifest.ipc, "ipc.memory").verificationTests.push(
        `${NATIVE}/crates/codepuppy-platform/src/process/tests.rs::a_tree_ignoring_sigterm_is_killed_at_the_deadline_with_no_orphan`,
      )
    },
    expects: `IPC capability ipc.memory cites ${NATIVE}/crates/codepuppy-platform/src/process/tests.rs::a_tree_ignoring_sigterm_is_killed_at_the_deadline_with_no_orphan, which says none of`,
  },
  {
    name: "an IPC channel is mapped to another capability",
    change: (manifest) => {
      const [account, wallet] = [entryOf(manifest.ipc, "ipc.account"), entryOf(manifest.ipc, "ipc.wallet")]
      account.channels = account.channels.filter((channel) => channel !== "auth-start")
      wallet.channels.push("auth-start")
    },
    expects: "IPC capability ipc.wallet claims auth-start, which belongs to ipc.account",
  },
  {
    name: "a check of this repository is said to run in the engine",
    change: (manifest) => {
      entryOf(manifest.authorities, "adr043-owned-file-predicate").gap = entryOf(
        manifest.authorities,
        "tool-renames",
      ).gap
    },
    expects: "authority adr043-owned-file-predicate says that scripts/north-star-guard.sh runs in the engine",
  },
  {
    name: "a recorded upstream fact is altered",
    change: (manifest) => {
      entryOf(manifest.upstreamGroups, "engine-server-event-stream").facts[0]!.equals = "altered"
    },
    expects: "upstream group engine-server-event-stream expects",
  },
  {
    name: "an active authority is deleted",
    change: (manifest) => without(manifest.authorities, "execution-fence-scope"),
    expects: "active authority execution-fence-scope has no mapping",
  },
  {
    name: "an authority nobody registered is added",
    change: (manifest) => {
      manifest.authorities.push({ ...manifest.authorities[0]!, id: "no-such-authority" })
    },
    expects: "active authority no-such-authority is mapped and does not exist in its live source",
  },
  // Only the history can tell, and a shallow clone has none of it.
  ...(batch("#2058")
    ? [
        {
          name: "a batch is credited with what it did not do",
          change: (manifest: T24Manifest) => {
            entryOf(manifest.authorities, "chat-install-main-owned").closedBy = ["#2058"]
          },
          expects: "authority chat-install-main-owned credits #2058",
        },
      ]
    : []),
  {
    name: "a TypeScript proof is passed off as a native one",
    change: (manifest) => {
      manifest.authorities.find((row) => row.proofSide === "engine-ts")!.evidenceLevel = "⑤"
    },
    expects: "claims ⑤ for the native desktop with TypeScript proofs only",
  },
  {
    name: "an EP-14 correction is deleted",
    change: (manifest) => without(manifest.ep14Corrections, "execution-host-is-bundled"),
    expects: "EP-14 correction execution-host-is-bundled has no mapping",
  },
]

/** The mutations the verifier let through or named wrongly. */
export function missedMutations(mutations = T24_MUTATIONS): string[] {
  return mutations.flatMap(({ name, change, expects }) => {
    const manifest = structuredClone(T24_MANIFEST)
    change(manifest)
    const { errors } = verifyT24Parity(manifest)
    return errors.some((error) => error.includes(expects))
      ? []
      : [`${name}: expected "${expects}", got ${JSON.stringify(errors.slice(0, 3))}`]
  })
}

// ── the command ──────────────────────────────────────────────────────────────────────────────

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const { ok, errors, summary } = verifyT24Parity()
  const missed = missedMutations()
  const passed = ok && missed.length === 0
  const compact = { ...summary, negativeChecks: T24_MUTATIONS.length, negativeChecksPassed: missed.length === 0 }
  console.log(
    process.argv.includes("--json")
      ? JSON.stringify(
          {
            schemaVersion: 1,
            ticket: "S4-2 T24 + EP-14",
            ok: passed,
            summary: compact,
            errors: [...errors, ...missed],
            manifest: T24_MANIFEST,
          },
          null,
          2,
        )
      : JSON.stringify(compact, null, 2),
  )
  for (const error of [...errors, ...missed]) console.error(error)
  process.exitCode = passed ? 0 : 1
}
