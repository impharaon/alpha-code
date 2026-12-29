// T24 + EP-14: what the published desktop offers, and what stands for it in the native one (AC-17, AC-18).
//
// `t24-parity-manifest.json` holds the claims. This file proves them on the files of this checkout: every
// denominator (surfaces, ways out of a failure, IPC names, menus, shortcuts, operating-system callbacks, authorities) is
// read from its live source, every native symbol from Rust code without its comments and tests, and a claim never
// ranks above what the one test shows that it is proven by. `check.ts` runs it in the gate. A shallow clone has nothing to compare an
// old commit with: there the manifest is held to the files alone. A full one that lacks such a commit fails.
//
// What a test shows is one thing, that it ran another. That is said by the records of the candidate, which `prove-candidates.ts --records`
// makes in one go: an entry counts for what it claims only while they are of the product as it lies here. The product goes on after
// a candidate, which is no error; until the next one is proven, the entries read `not proven on this candidate`.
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
import { RECOVERY_ACTIONS } from "../../packages/ui-mac/src/shared/recovery"
import { type Engine, otherPackage, type Population, reportProblems, type Subject } from "../native-package/benchmarks"
import { SHIPPED } from "../native-package/builds"
import { inputsHere } from "../native-package/inputs"
import { UPGRADE_FILE } from "../native-package/release"
import { G10_BENCHMARKS, G10_EVIDENCE } from "./g10"
import { isOfReplaced, receiptOf, RECORDS } from "./records"
import {
  AUTHORITIES,
  type Binding,
  CALLBACKS,
  COMMANDS as COMMAND_BINDINGS,
  COMPONENTS,
  CORRECTIONS,
  ENGINE_SIDE,
  IPC,
  type Proof as Shows,
  type Reason,
  SURFACES,
  UPSTREAM,
} from "./t24-bindings"
import manifestJson from "./t24-parity-manifest.json"
import { functionBody, registeredTests, withoutScriptComments } from "./ts-tests"
import { hasCommit as commitIn } from "./upstream-inventory"

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..")
const NATIVE = "codepuppy-desktop"
export const REGISTRY = "docs/architecture/codepuppy-authority-registry.json"
const BASELINE = "scripts/native-architecture/baseline/architecture.json"
export const READINESS = receiptOf("readiness-report.json")
const READINESS_FOLDER = dirname(READINESS)
/** The manifest inside the candidate, as G10 keeps it beside its release: it says which engine that package has. */
export const RUNTIME = `${G10_EVIDENCE}/release/runtime-manifest.json`
/** What became of a released client that updated itself to the candidate. G10 judges it, and here is asked which candidate that was. */
export const UPGRADE = `${G10_EVIDENCE}/${UPGRADE_FILE}`
/** What became of every case that is cited here and runs on no candidate, on the sources the candidate was built from. */
export const CASES = `${READINESS_FOLDER}/t24-cases.json`
/** The commit whose readiness report split the authorities and said what EP-14 corrects. Later reports replace it. */
const REPORTED_AT = "939bd1ecc0d04e5f42c2b8a9c4b4ed92c54cbe9f"
const COMMANDS = `${NATIVE}/crates/codepuppy-ui/src/commands.rs`
/** What runs in the engine or in the sidecar that hosts it. The older client is a package of its own and no part of either. */
const IN_THE_ENGINE = /^packages\/(ext\/(engine|host)|(?!ui-mac\/)[^/]+\/src)\//
const LEVELS = ["②", "③", "④", "⑤", "⑥", "⑦"] as const
const STATUSES = ["verified", "partial-with-gap", "justified-not-applicable"] as const
/** What a test that drives an engine started from this checkout names (`tests/support/candidate.rs`). */
const REPOSITORY_ENGINE = "Machine::new"
/** One built package. Another platform, engine or build is another one, and what one showed or measured says nothing of the other. */
type Package = { [name in keyof Subject]?: unknown }
/** What a record holds: the package it is of, and what became of each case it ran, by the name of the case (`file::name`). */
type Recorded = { on: Package | undefined; cases: Record<string, string> | undefined }
const recorded = (facts: any): Recorded => ({ on: facts.candidate, cases: facts.cases })
/**
 * What runs against a built candidate, by the very test (`file::name`): the level that shows (`evidenceLevels` of the report), and the
 * evidence it leaves. A claim of ⑥ or ⑦ has to cite one of them. Another test beside it runs on no candidate.
 */
const CANDIDATE_RUNS: Record<string, { level: Level; evidence: string; of: (facts: any) => Recorded }> = {
  [`${NATIVE}/tests/scenarios/candidate_core_journey.rs::one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one`]:
    { level: "⑥", evidence: receiptOf("t22-evidence.json"), of: recorded },
  // G10 judges every run of the report.
  [`${NATIVE}/tests/scenarios/candidate_runtime_benchmarks.rs::a_run_measures_every_duration_and_counts_every_invariant_as_zero`]:
    { level: "⑥", evidence: G10_BENCHMARKS, of: recorded },
  // The program asks the detached candidate for this file and is one run as a whole (`PROGRAMS`).
  "scripts/native-package/verify-candidate.ts::codepuppy-identity.md": {
    level: "⑦",
    evidence: `${G10_EVIDENCE}/g10-evidence.json`,
    of: ({ platforms }) => {
      const { status, candidate, execution } = platforms?.["macOS-arm64"] ?? {}
      const { files, identity, behavior } = execution?.dataRoot?.instructions ?? {}
      const became = /^verified-/.test(status ?? "") && identity && behavior ? "ok" : "FAILED"
      const asked = list(files).map((name) => [`scripts/native-package/verify-candidate.ts::${name}`, became])
      return { on: candidate, cases: Object.fromEntries(asked) }
    },
  },
}

/** The programs of this repository that are cited like a test, and the function that is the run. */
const PROGRAMS: Record<string, string> = { "scripts/native-package/verify-candidate.ts::codepuppy-identity.md": "main" }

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
  /** The one of them that shows the level. The others say more about the entry and count for no level. */
  provenBy?: string
  evidenceLevel: string
  status: string
  gap?: string
  justification?: string
  /** Names the native sources must not have: a gap that was closed since has to leave the manifest. */
  absentInNative?: string[]
}
/** `none` says that nothing native stands for the entry; what it cites is then the nearest code there is. */
type Entry = Proof & { id: string; nativeCounterpart?: "none" }
/** `recoveryActions` are the ways out of a failure it gives, by the names of the published desktop. */
type SurfaceEntry = Entry & { recoveryActions?: string[] }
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
  /** The test that failed once `place` of `file`, where the component is used, was taken out. */
  missedBy: { test: string; file: string; place: string }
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
  provenBy?: string
}
type Correction = { id: string; corrects: Fact[]; correction: string; requires: Citation[]; authorities: string[] }

/** What the manifest file has to hold. JSON gives no literal types, so the checks below read it as this. */
export type T24Manifest = {
  schemaVersion: number
  surfaces: SurfaceEntry[]
  ipc: IpcEntry[]
  commands: CommandEntry[]
  systemCallbacks: SystemEntry[]
  upstreamGroups: UpstreamGroup[]
  authorities: Authority[]
  ep14Corrections: Correction[]
}

export const T24_MANIFEST = manifestJson as unknown as T24Manifest

// ── the files of the checkout ────────────────────────────────────────────────────────────────

/** Something that was read or worked out, and what was worked out from it in turn. */
type Known = { value?: unknown; users: Set<Known>; drop: () => void }
/** What is being worked out, the innermost last. */
const working: Known[] = []
/** `make`, once for each key: until a file it goes by is another one (`withProduct`). */
const once = <K, V>(make: (key: K) => V) => {
  const all = new Map<K, Known>()
  const find = (key: K): V => {
    let known = all.get(key)
    if (!known) {
      known = { users: new Set(), drop: () => all.delete(key) }
      working.push(known)
      try {
        known.value = make(key)
      } finally {
        working.pop()
      }
      all.set(key, known)
    }
    const user = working.at(-1)
    if (user) known.users.add(user)
    return known.value as V
  }
  return Object.assign(find, { forget: (key: K) => forget(all.get(key)) })
}
function forget(known: Known | undefined): void {
  if (!known) return
  const users = [...known.users]
  known.users.clear()
  known.drop()
  users.forEach(forget)
}

/** What stands in place of files of this checkout while a mutation changes the product. */
const instead = new Map<string, string>()
const isFile = once((file: string) => {
  const path = join(ROOT, file)
  return !file.includes("..") && existsSync(path) && statSync(path).isFile()
})
const text = once((file: string) => instead.get(file) ?? readFileSync(join(ROOT, file), "utf8"))
const json = once((file: string): any => JSON.parse(text(file)))
/** What `look` finds where `files` hold something else than they do here. */
function withProduct<T>(files: Record<string, string>, look: () => T): T {
  const reread = () => Object.keys(files).forEach((file) => text.forget(file))
  for (const [file, content] of Object.entries(files)) instead.set(file, content)
  reread()
  try {
    return look()
  } finally {
    instead.clear()
    reread()
  }
}

function filesBelow(directory: string, extension: string): string[] {
  return readdirSync(join(ROOT, directory), { withFileTypes: true }).flatMap((entry) => {
    const path = `${directory}/${entry.name}`
    if (entry.isDirectory()) return ["target", "node_modules"].includes(entry.name) ? [] : filesBelow(path, extension)
    return entry.name.endsWith(extension) ? [path] : []
  })
}

/**
 * `source` of Rust without comments, every other byte where it was. With `blankStrings` the contents of literals are
 * blanked too, which leaves only brackets that are code. Rust nests block comments and has lifetimes and raw strings.
 */
function withoutComments(source: string, blankStrings = false): string {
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
        else if (two === "/*") depth++
        end += two === "*/" || two === "/*" ? 2 : 1
      }
      out.push(blank(source.slice(at, end)))
      at = end
      continue
    }
    const raw = !/\w/.test(source[at - 1] ?? "") ? /^b?r(#*)"/.exec(source.slice(at, at + 24)) : null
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
    const lifetime = char === "'" && !/^'(\\.[^']*|[^\\'])'/u.test(source.slice(at, at + 14))
    if (char === '"' || (char === "'" && !lifetime)) {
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

const scriptCode = once((file: string) => withoutScriptComments(text(file), file))
/** The product code of a Rust file: no comments, and no item that only a test build has. */
const productCode = once((file: string) => {
  let code = withoutComments(text(file))
  const shape = withoutComments(text(file), true)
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

/** What `file` says, without what stands in it as a comment. */
function codeOf(file: string): string {
  if (file.endsWith(".rs")) return productCode(file)
  if (/\.([cm]?js|tsx?)$/.test(file)) return scriptCode(file)
  return file.endsWith(".toml") ? text(file).replace(/^\s*#.*$/gm, "") : text(file)
}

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
  const code = withoutComments(text(file), true)
  const says = withoutComments(text(file))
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

/** The bodies of what `file::name` stands for in TypeScript: the tests registered under a title with that name, or a program's run. */
const scriptBodies = once((test: string): string[] => {
  const [file, name] = [test.slice(0, test.indexOf("::")), test.slice(test.indexOf("::") + 2)]
  if (PROGRAMS[test]) return [functionBody(text(file), join(ROOT, file), PROGRAMS[test])].filter(Boolean)
  return testsOf(file)
    .filter((registered) => registered.name.includes(name))
    .map((registered) => registered.body)
})
const testsOf = once((file: string) => registeredTests(text(file), join(ROOT, file)))

/** The highest level a test can show, by where it stands and what it drives (`evidenceLevels` of the report). */
const testProof = once((test: string): TestProof => {
  const split = test.indexOf("::")
  const [file, name] = split < 0 ? [test, ""] : [test.slice(0, split), test.slice(split + 2)]
  if (!name) return { error: `${test} names no test` }
  if (!isFile(file)) return { error: `test file ${file} does not exist` }
  if (/\.tsx?$/.test(file))
    return scriptBodies(test).length ? { ceiling: "②" } : { error: `test ${name} is not in ${file}` }
  const code = withoutComments(text(file))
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

/** What the test `file::name` says of what it drives, body by body: its own, or that of the step `inside` it runs. */
const bodiesOf = once((test: string) =>
  once((inside: string | undefined): string[] => {
    const [file, name] = [test.slice(0, test.indexOf("::")), test.slice(test.indexOf("::") + 2)]
    if (/\.tsx?$/.test(file)) return scriptBodies(test).map((body) => withoutScriptComments(body, file))
    return reachedBy(file, name)
      .filter((fn) => !inside || fn.name === inside)
      .map((fn) => fn.says)
  }),
)

/** Whether `test` says `word`. The rows and their mutations ask the same again and again. */
export const says = (test: string, word: string) => wordsOf(test)(word)
const wordsOf = once((test: string) => once((word: string) => names(bodiesOf(test)(undefined).join("\n"), word)))

/** What of `proof` the body it is about does not do, in the order it is stated, or null. Lines are broken as the formatter likes. */
function unshown(test: string, { in: step, says: wanted }: Shows): string | null {
  const plain = (code: string) => code.replace(/\s+/g, " ")
  const own = step ?? test.slice(test.indexOf("::") + 2)
  const bodies = bodiesOf(test)(/\.tsx?::/.test(test) ? undefined : own).map(plain)
  if (!bodies.length) return `a step ${own}`
  const missing = bodies.map((body) => {
    let from = 0
    return wanted.find((said) => {
      const at = body.indexOf(plain(said), from)
      from = at + plain(said).length
      return at < 0
    })
  })
  return missing.includes(undefined) ? null : `\`${missing[0]}\`${step ? ` in ${step}` : ""}`
}

const rank = (level: string) => LEVELS.indexOf(level as Level)

const git = (...args: string[]) =>
  execFileSync("git", args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "ignore"] })
const hasCommit = once((revision: string) => commitIn(ROOT, revision))
const isShallow = once((_: "clone") => git("rev-parse", "--is-shallow-repository").trim() === "true")

/** The two folders every candidate names. What else it is made from is in `INPUTS`. */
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
/** What is wrong with a measured report. The rows and their mutations read the same one again and again. */
const measuredProblems = once((report: any): string[] => reportProblems(report))

/** Where the records are read, and what the product is made from as it lies here, or null while a file of it is in no commit. */
export type Records = { read: (file: string) => any; here: Record<string, string> | null }
const inputs = once((_: "here") => inputsHere(ROOT))
const KEPT: Records = {
  read: (file) => (isFile(file) ? json(file) : {}),
  get here() {
    return inputs("here")
  },
}

/** What an entry reads that no record of the product as it lies here bears out. */
export const UNPROVEN = "not proven on this candidate"

/**
 * Whether `on` is the build that is shipped, made from the product as it lies here and tried with nothing else. The content of all it
 * was made from says so and not its commit: a pull request is squashed, which leaves that commit behind and the content as it is.
 */
const isOfHere = (on: Package | undefined, here: Records["here"]) =>
  here !== null &&
  on?.buildId === SHIPPED &&
  isDeepStrictEqual(on.productTrees, here) &&
  isDeepStrictEqual(on.changedInputs, [])

/**
 * What became of a case on the candidate `said`, as the record of its run has it, or null where no record of that candidate speaks of the
 * product as it lies here.
 */
export function runsHere(said: Package, { read, here }: Records = KEPT): (test: string) => string | null {
  const casesOf = ({ on, cases }: Recorded) => (otherPackage(on, said).length === 0 && isOfHere(on, here) ? (cases ?? {}) : null)
  const runs = new Map(Object.entries(CANDIDATE_RUNS).map(([test, { evidence, of }]) => [test, casesOf(of(read(evidence)))]))
  const cited = casesOf(recorded(read(CASES)))
  return (test) => {
    const cases = runs.has(test) ? runs.get(test)! : cited
    return cases && (cases[test] ?? "never ran")
  }
}

/** What is wrong with the candidate the report names. Where its commit is at hand, the trees are held to it. */
function candidateErrors(said: any, read: Records["read"]): string[] {
  const { sourceCommit, productTrees, bundleSha256 } = said ?? {}
  const malformed = [
    ["sourceCommit", sourceCommit],
    ...PRODUCT.map((path) => [`productTrees["${path}"]`, productTrees?.[path]]),
  ].filter(([, id]) => typeof id !== "string" || !/^[0-9a-f]{40}$/.test(id))
  const errors = malformed.map(([name, id]) => `candidate.${name} of ${READINESS} is ${id}, which is no git id`)
  for (const name of ["platform", "engine"])
    if (blank(said?.[name])) errors.push(`candidate.${name} of ${READINESS} is ${said?.[name]}, which names none`)
  if (typeof bundleSha256 !== "string" || !/^[0-9a-f]{64}$/.test(bundleSha256))
    errors.push(`candidate.bundleSha256 of ${READINESS} is ${bundleSha256}, which is no digest of a package`)
  if (errors.length) return errors
  return [
    ...packageErrors(said, read),
    ...(hasCommit(sourceCommit) ? Object.keys(productTrees) : [])
      .filter((path) => productTrees[path] !== treeOf(`${sourceCommit}:${path}`))
      .map(
        (path) =>
          `candidate.productTrees["${path}"] is ${productTrees[path]}, and that of ${sourceCommit} is ${treeOf(`${sourceCommit}:${path}`)}`,
      ),
  ]
}

/** One population and one way to start, by the medians of its runs. */
type Cell = {
  population: Population
  start: string
  runs: number
  failures: number
  timeouts: number
  p50Ms: Record<string, number | string>
  loopbackObservedP50Ms: Record<string, number | string>
  invariantsAllZero: boolean
}
/** What the readiness report repeats of the measured report `matrix`: the medians of each cell, and that nothing was broken in it. */
export function numbersOf(matrix: any): { runs: number; cells: Cell[] } {
  const p50 = (times: Record<string, any>) =>
    Object.fromEntries(
      Object.entries(times).map(([name, time]) => [
        name,
        typeof time === "string" ? time : Math.round(time.p50 * 10) / 10,
      ]),
    )
  return {
    runs: matrix.raw.length,
    cells: matrix.cells.map((cell: any) => ({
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
    })),
  }
}

/**
 * That everything run on a candidate was run on the package `said`, with the engine that is inside of it, and that the report repeats
 * its numbers as they were measured. There is one measured report, the one G10 judges: whatever repeats a number takes it from there.
 */
export function packageErrors(said: Package, read: (file: string) => any = json): string[] {
  const errors: string[] = []
  const inside = ({ engine, buildId, sdkMode, sourceCommit }: Engine & Package) =>
    ({ ...said, engine, buildId, sdkMode, sourceCommit }) as Package
  for (const [evidence, on] of [
    ...Object.values(CANDIDATE_RUNS).map(({ evidence, of }) => [evidence, of(read(evidence)).on] as const),
    [RUNTIME, inside(read(RUNTIME))] as const,
    [UPGRADE, read(UPGRADE).candidate] as const,
  ])
    for (const { name, is, not } of otherPackage(on, said))
      errors.push(`${evidence} is of the ${name} ${is}, and ${READINESS} speaks of ${not}`)

  const { benchmarks } = read(READINESS)
  if (`${READINESS_FOLDER}/${benchmarks.file}` !== G10_BENCHMARKS)
    errors.push(`${READINESS} takes its numbers from ${benchmarks.file}, and the measured report is ${G10_BENCHMARKS}`)
  const matrix = read(G10_BENCHMARKS)
  for (const problem of measuredProblems(matrix)) errors.push(`${G10_BENCHMARKS} ${problem}`)
  const { runs, cells: repeated } = numbersOf(matrix)
  if (benchmarks.cells.length !== repeated.length || benchmarks.runs !== runs)
    errors.push(`${READINESS} has other cells or runs than ${G10_BENCHMARKS}`)
  for (const [at, cell] of repeated.entries())
    if (!isDeepStrictEqual(cell, benchmarks.cells[at]))
      errors.push(`benchmarks.cells/${at} of ${READINESS} is not what ${G10_BENCHMARKS} measured`)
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
    const code = scriptCode(file)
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
  const added = scriptCode("packages/ui-mac/src/main/menu.ts")
  for (const label of added.matchAll(/label:\s*"([^"]+)"[^{}]*?click:/g)) found.add(`label:${label[1]}`)
  return [...found].sort()
})

/** What the operating system calls the published main process for. */
export const legacyEvents = once((_: "live"): string[] => {
  const found = new Set<string>()
  for (const file of filesBelow("packages/ui-mac/src/main", ".ts")) {
    if (isTestSource(file) || /\.harness\.ts$/.test(file)) continue
    const code = scriptCode(file)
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

/** What gets a user out of a failure in the published desktop: what its main process does, and what the page of the failure does itself. */
export const legacyRecoveries = once((_: "live"): string[] => {
  const page = scriptCode("packages/ui-mac/src/renderer/codepuppy-ui/RecoverySurface.tsx")
  const own = [...page.matchAll(/\bt\("codepuppy\.error\.(\w+)"\)/g)].map((label) => label[1]!)
  return [...Object.values(RECOVERY_ACTIONS), ...new Set(own)]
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
/** The group of the authority `id`. One that was registered after that report was in none of its groups. */
export const classOf = (id: string) => {
  const classes = authorityClasses("report")
  return classes && (classes.get(id) ?? "other")
}

// ── the checks ───────────────────────────────────────────────────────────────────────────────

type Report = (message: string) => void

const blank = (value: unknown) => typeof value !== "string" || value.trim().length === 0
const list = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((member) => typeof member === "string") : []
/** The lists whose members are a file and what is in it. Those of every other list are texts. */
const SOURCES = ["consumers", "probes", "facts", "corrects", "requires"]
/** The list `field` of a row that cannot do without one: it is there, something is in it, and nothing of that is blank. */
function needed<Row extends object, Field extends keyof Row & string>(row: Row, field: Field, report: Report) {
  const value = row[field] as unknown
  const members = (Array.isArray(value) ? value : []) as Extract<NonNullable<Row[Field]>, unknown[]>
  if (members.length === 0) report(`has no ${field}`)
  const whole = members.filter((member) =>
    SOURCES.includes(field) ? typeof member === "object" && member !== null : !blank(member),
  )
  if (whole.length < members.length) report(`has an empty member in its ${field}`)
  return whole as typeof members
}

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
  if (blank(fact.file) || !isFile(fact.file)) return report(`cites ${fact.file}, which does not exist`)
  if (!fact.at && isOfReplaced(fact.file)) return report(`cites ${fact.file}, which another record replaced`)
  if (typeof fact.pointer !== "string") return report(`cites ${fact.file} and does not say where in it`)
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

function checkCitation(citation: Citation, report: Report): void {
  const { file } = citation
  if (blank(file) || !isFile(file)) return report(`cites ${file}, which does not exist`)
  if (isOfReplaced(file)) return report(`cites ${file}, which another record replaced`)
  for (const symbol of needed(citation, "contains", (message) => report(`cites ${file}, which ${message}`)))
    if (!names(codeOf(file), symbol)) report(`does not find \`${symbol}\` in ${file}`)
}

/** That every source `wanted` is cited with what it has to hold there. */
function checkCited(wanted: Citation[], cited: Citation[], report: Report): void {
  for (const { file, contains } of wanted)
    for (const name of contains)
      if (!cited.some((citation) => citation.file === file && list(citation.contains).includes(name)))
        report(`does not cite \`${name}\` of ${file}, which it rests on`)
}

type Claim = Partial<Proof> & { evidenceLevel: string; nativeCounterpart?: "none" }

/** The native files, symbols and tests of a claim, and that the one test it is proven by shows `shows` and its level. */
function checkNative(proof: Claim, shows: Shows | undefined, report: Report): void {
  const files = needed(proof, "nativeSourceFiles", report)
  const symbols = needed(proof, "requiredSymbols", report)
  const tests = needed(proof, "verificationTests", report)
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
  for (const test of tests) {
    const result = testProof(test)
    if ("error" in result) report(`has a broken test reference: ${result.error}`)
  }
  if (rank(proof.evidenceLevel) < 0)
    return report(`has evidence level ${proof.evidenceLevel}, which is none of ${LEVELS.join("")}`)
  // Nothing native stands for it, so no test proves that anything does.
  if (proof.nativeCounterpart === "none") return
  const by = proof.provenBy
  if (!by || !tests.includes(by)) return report(`is proven by ${by}, which is none of its tests`)
  const result = testProof(by)
  if ("error" in result) return
  const missing = shows ? unshown(by, shows) : "what its binding does not state"
  if (missing) report(`is proven by ${by}, which does not have ${missing}`)
  const shown = CANDIDATE_RUNS[by]?.level ?? result.ceiling
  if (rank(proof.evidenceLevel) > rank(shown))
    report(`claims ${proof.evidenceLevel}, and ${by} shows no more than ${shown}`)
}

function checkEntry(entry: Entry, shows: Shows | undefined, report: Report): void {
  checkNative(entry, shows, report)
  const home = crates("all").get(entry.nativeOwnerCrate)
  if (!home) report(`names owner crate ${entry.nativeOwnerCrate}, which is no member of the native workspace`)
  else if (!list(entry.nativeSourceFiles).some((file) => file.startsWith(`${home}/`)))
    report(`names no source file of its owner crate ${entry.nativeOwnerCrate}`)
  if (!(STATUSES as readonly string[]).includes(entry.status)) report(`has status ${entry.status}`)
  if (entry.status === "partial-with-gap" && blank(entry.gap)) report("is partial and does not say what is missing")
  if (entry.status === "justified-not-applicable" && blank(entry.justification))
    report("does not apply and does not say why")
  const excused =
    entry.status === "justified-not-applicable" || list((entry as Partial<IpcEntry>).inProcessChannels).length
  if (!excused && !blank(entry.justification)) report("gives a justification for nothing it leaves out")
  if (entry.status === "verified" && !blank(entry.gap)) report("is verified and still states a gap")
  if (entry.nativeCounterpart === "none") {
    if (entry.status !== "partial-with-gap" || entry.evidenceLevel !== "②")
      report("has no native counterpart and claims more than a gap at ②")
    if (entry.provenBy) report(`has no native counterpart and is proven by ${entry.provenBy}`)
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

/** That a row gives the reasons it owes, and that each is one and about the row: it says the word this row is about. */
function checkReasons(row: Partial<Record<Reason, string>>, says: Binding["says"], report: Report): void {
  for (const field of ["gap", "justification", "closure", "hold", "correction"] as const) {
    const reason = row[field]
    const word = says?.[field]
    if (blank(reason)) {
      if (word) report(`does not give its ${field}, which is about ${word}`)
      continue
    }
    if (PLACEHOLDER.test(reason!)) report(`has \`${reason}\` as its ${field}, which is a placeholder and no reason`)
    else if (!word) report(`gives a ${field}, and its binding does not say what that is about`)
    else if (!reason!.includes(word)) report(`gives a ${field} that does not speak of ${word}: ${reason}`)
  }
}

const ITEM = /\b(?:fn|struct|enum|trait|const(?!\s+fn\b)|static|type|mod)\s+(\w+)/g
/** What the product code of `file` defines: its items, and the variants of its enums. */
const defined = once((file: string) => {
  const code = productCode(file)
  const [items, variants] = [new Set([...code.matchAll(ITEM)].map(([, name]) => name!)), new Set<string>()]
  const shape = withoutComments(code, true)
  for (const found of shape.matchAll(/\benum\s+\w+[^;{}]*\{/g)) {
    let depth = 0
    let head = true
    for (let at = found.index + found[0].length; at < shape.length && depth >= 0; at++) {
      const char = shape[at]!
      if (head && depth === 0 && /[A-Z]/.test(char)) {
        variants.add(/^\w+/.exec(shape.slice(at))![0])
        head = false
      }
      if ("([{".includes(char)) depth++
      if (")]}".includes(char)) depth--
      if (char === "," && depth === 0) head = true
    }
  }
  return { items, variants }
})
/** Where the product defines each name: an item, or a variant in its enum. */
const definitions = once((_: "all") => {
  const places = (of: (file: string) => Set<string>) => {
    const found = new Map<string, string[]>()
    for (const file of nativeProductFiles("all"))
      for (const name of of(file)) found.set(name, [...(found.get(name) ?? []), file])
    return found
  }
  return { items: places((file) => defined(file).items), variants: places((file) => defined(file).variants) }
})
/** The product files that define `name`: as an item or a variant, or by the literal that says a name of the wire or of a file. */
const definers = once((name: string): string[] => {
  const { items, variants } = definitions("all")
  if (!IDENTIFIER.test(name)) return nativeProductFiles("all").filter((file) => productCode(file).includes(`"${name}"`))
  return items.get(name) ?? variants.get(name) ?? []
})

/** That a row stands for what its id says: its action, the crate that owns it, the tests that drive it and its reasons. */
function checkBinding(
  row: Partial<Entry>,
  binding: Binding | undefined,
  crate: string | undefined,
  report: Report,
): void {
  if (!binding) return report("has no binding")
  const { action, seen = [] } = binding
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
    if (!own.some((file) => defined.includes(file)))
      report(
        `has \`${action}\` done by ${crate}, and no file it cites there defines it (${defined.join(", ") || "nothing"} does)`,
      )
  }
  // What the test it is proven by has to show is stated in full. Any other one is about the row when it says one of its words.
  for (const test of list(row.verificationTests)) {
    if (test === row.provenBy || "error" in testProof(test)) continue
    if (![action, ...seen].some((word) => says(test, word)))
      report(`cites ${test}, which says none of ${[action, ...seen].join(", ")}`)
  }
}

/** That a row claims the `live` names of its id, all of them and no other, and that no other row of the section may claim one. */
function checkPublished(
  id: string,
  claimed: string[],
  live: readonly string[],
  bindings: Record<string, Binding>,
  field: "published" | "native",
  report: Report,
): void {
  const owns = (row: string, name: string) => {
    const binding = bindings[row]!
    return binding[field] ? binding[field].test(name) : name === row
  }
  if (!bindings[id]) return
  for (const name of live)
    if (owns(id, name) && !claimed.includes(name)) report(`does not claim ${name}, which is its own`)
  for (const name of claimed) {
    const owners = Object.keys(bindings).filter((row) => owns(row, name))
    if (!owners.includes(id)) report(`claims ${name}, which belongs to ${owners.join(", ") || "no row"}`)
    else if (owners.length > 1) report(`claims ${name}, and so may ${owners.filter((row) => row !== id).join(", ")}`)
  }
}

/** That a surface gives the ways out of its own, each through product code that is there. The entry alone is none. */
function checkRecoveries(entry: SurfaceEntry, report: Report): void {
  const own = SURFACES[entry.id]?.recovers ?? {}
  const claimed = list(entry.recoveryActions)
  for (const action of Object.keys(own)) if (!claimed.includes(action)) report(`does not claim ${action}, which is its own`)
  for (const action of claimed) {
    const way = own[action]
    if (!way) report(`claims ${action}, which is no way out of its own`)
    else if (way.length === 0 && entry.status === "verified") report(`is verified and has nothing for ${action}`)
    for (const step of way ?? []) checkCitation(step, (message) => report(`gives no way out by ${action}: it ${message}`))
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
    checkEntry(entry, bindings[entry.id]?.proof, report)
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
    const consumers = needed(group, "consumers", report)
    const probes = needed(group, "probes", report)
    const facts = needed(group, "facts", report)
    for (const citation of [...consumers, ...probes]) checkCitation(citation, report)
    for (const fact of facts) checkFact(fact, report)
    checkEvidenceOf({ ...group, consumers, probes, facts }, report)
    checkMissed({ ...group, consumers }, report)
  })
}

/** Taken out where it is used, a component was missed by a test of its group. Neither the use nor the test goes unnoticed. */
function checkMissed({ missedBy, consumers, verificationTests }: UpstreamGroup, report: Report): void {
  const { test, file, place } = missedBy ?? {}
  if (blank(test) || blank(file) || blank(place)) return report("names no test that failed with it taken out")
  const found = testProof(test)
  if ("error" in found) report(`was missed by a test that is gone: ${found.error}`)
  else if (!list(verificationTests).includes(test)) report(`was missed by ${test}, which it does not cite`)
  if (!consumers.some((used) => used.file === file && list(used.contains).includes(place)))
    report(`was taken out at \`${place}\` of ${file}, which is none of its uses`)
}

/** What the group stands for, where it is used and what probed it are about its own components. */
function checkEvidenceOf(group: UpstreamGroup, report: Report): void {
  const own = UPSTREAM[group.id as keyof typeof UPSTREAM]
  if (!own) return
  if (!blank(group.component) && !group.component.includes(own.component))
    report(`calls its component ${group.component}, and it is ${own.component}`)
  checkCited(own.consumers, group.consumers, report)
  for (const { file } of group.consumers)
    if (!own.consumers.some((consumer) => consumer.file === file))
      report(`cites ${file} as its consumer, which is about another component`)
  for (const [what, place, files] of [
    ["probe", own.probes, group.probes.map(({ file }) => file)],
    ["recorded fact", own.facts, group.facts.map(({ file, pointer }) => `${file}#${pointer}`)],
  ] as const)
    for (const file of files)
      if (!place.test(file)) report(`cites ${file} as its ${what}, which is about another component`)

  // Each component is there by its own manifest or pin, and no manifest of another group's component is.
  const shown = (file: string, name: string) =>
    group.probes.some((probe) => probe.file === file && list(probe.contains).includes(name)) ||
    group.facts.some((fact) => fact.file === file && fact.pointer === name)
  for (const [component, { group: home, file, names: name }] of Object.entries(COMPONENTS)) {
    const claimed = list(group.planComponents).includes(component)
    if (claimed && home !== group.id) report(`holds ${component}, which belongs to ${home}`)
    else if (!claimed && home === group.id) report(`does not hold ${component}, which is its own`)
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
      definitions("all").items.has(name)
        ? [...added.matchAll(ITEM)].some(([, item]) => item === name)
        : names(added, name),
    )
  }),
)
/** The pull requests of batches 1 to 3B: what one of them brought has to be credited to it. A later change can be credited like them. */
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
  for (const row of rows) {
    const report: Report = (message) => errors.push(`authority ${row.id} ${message}`)
    const entry = active.find((entry) => entry.id === row.id)
    if (!entry) continue
    const left = classOf(row.id)
    if (left && left !== row.class) report(`is classed ${row.class} and the readiness report makes it ${left}`)
    // The proof the registry itself names, on the engine's side.
    if (!isFile(entry.mechanism.file)) report(`has its mechanism in ${entry.mechanism.file}, which does not exist`)
    if (!entry.tests?.length) report("has no registered test")
    for (const test of entry.tests) {
      const result = testProof(`${test.file}::${test.name}`)
      if ("error" in result) report(`has a broken registered proof: ${result.error}`)
    }
    const binding = AUTHORITIES[row.id]
    if (row.proofSide === "native") {
      checkNative(row, binding?.proof, report)
      checkBinding(row, binding, binding?.crate ?? writers[roles.get(row.id) ?? ""], report)
    } else if (row.proofSide !== "engine-ts") report(`has proof side ${row.proofSide}`)
    else {
      if (row.evidenceLevel !== "②")
        report(`claims ${row.evidenceLevel} for the native desktop with TypeScript proofs only`)
      if (blank(row.gap)) report("has no native proof and does not say what is open")
      if (row.nativeSourceFiles || row.requiredSymbols || row.verificationTests || row.provenBy)
        report("cites native proofs and is not on the native side")
      checkReasons(row, binding?.says ?? { gap: ENGINE_SIDE }, report)
      if (row.gap?.includes(ENGINE_SIDE) && !IN_THE_ENGINE.test(entry.mechanism.file))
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
    if ((row.class === "previously-gapped" || corrected.has(row.id)) && row.proofSide === "native")
      for (const change of BATCHES) {
        const brought = cited.flatMap(([file, wanted]) => wanted.filter(brings(change)(file)))
        if (brought.length && !list(row.closedBy).includes(change))
          report(`does not credit ${change}, which added ${brought[0]}`)
      }
    for (const change of list(row.closedBy)) {
      if (!/^#[1-9]\d*$/.test(change)) {
        report(`credits ${change}, which is no pull request`)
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
    const corrects = needed(correction, "corrects", report)
    const requires = needed(correction, "requires", report)
    const about = needed(correction, "authorities", report)
    const binding = CORRECTIONS[correction.id]
    checkReasons(correction, { correction: binding?.says }, report)
    for (const { pointer: at } of corrects) {
      const id = /\[id=(.+?)\]/.exec(at)?.[1]
      if (id && !about.includes(id)) report(`corrects what was said of ${id}, and is about ${about.join(", ")}`)
      if (binding && !binding.corrects.includes(at)) report(`corrects ${at}, which is not what it is about`)
    }
    for (const at of binding?.corrects ?? [])
      if (!corrects.some((fact) => fact.pointer === at)) report(`does not say what was said at ${at}`)
    checkCited(binding?.requires ?? [], requires, report)
    for (const fact of corrects) checkFact(fact, report)
    for (const citation of requires) checkCitation(citation, report)
    for (const id of about) {
      if (!authorities.some((row) => row.id === id && row.proofSide === "native"))
        report(`is about ${id}, which has no native proof`)
    }
  }
}

const count = (values: string[]) =>
  Object.fromEntries(
    [...new Set(values)].sort().map((value) => [value, values.filter((other) => other === value).length]),
  )

/** The proofs the registry itself names for each decision in force. */
const registered = once(
  (_: "live") => new Map(activeAuthorities("live").map(({ id, tests }) => [id, tests.map(({ file, name }: any) => `${file}::${name}`)])),
)
/** Every entry of `manifest` by what it is called in an error, with the cases it rests on: it needs them all. */
function restsOn(manifest: T24Manifest): { kind: string; entry: Entry | Authority; cases: string[] }[] {
  const of = (kind: string, entries: (Entry | Authority)[], more: (id: string) => string[] = () => []) =>
    entries.map((entry) => ({ kind, entry, cases: [...more(entry.id), ...(blank(entry.provenBy) ? [] : [entry.provenBy!])] }))
  return [
    ...of("surface", manifest.surfaces),
    ...of("IPC capability", manifest.ipc),
    ...of("command", manifest.commands),
    ...of("system callback", manifest.systemCallbacks),
    ...of("upstream group", manifest.upstreamGroups),
    ...of("authority", manifest.authorities, (id) => registered("live").get(id) ?? []),
  ]
}
/** The cases the manifest rests on that run on no candidate. Whoever proves a candidate runs them on its sources (`CASES`). */
export const citedCases = (manifest = T24_MANIFEST) =>
  [...new Set(restsOn(manifest).flatMap(({ cases }) => cases))].filter((test) => !CANDIDATE_RUNS[test]).sort()

/**
 * Checks `manifest`, and the candidate `said` to have shown its highest levels, against this checkout and its `records`. `errors` names
 * every surface, entry point, component or authority that is missing, broken or claimed too high; it is empty exactly when both hold.
 */
export function verifyT24Parity(manifestOverride?: T24Manifest, said: any = measured("report"), records: Records = KEPT) {
  const manifest = manifestOverride ?? T24_MANIFEST
  const errors: string[] = []
  if (manifest.schemaVersion !== 1) errors.push(`manifest has schema version ${manifest.schemaVersion}`)
  errors.push(...missingHistory(), ...candidateErrors(said, records.read))

  checkCover(
    "surface",
    FRONTEND_SURFACE_MANIFEST.map((surface) => surface.id),
    manifest.surfaces.map((entry) => entry.id),
    errors,
  )
  checkCover(
    "recovery action",
    legacyRecoveries("live"),
    manifest.surfaces.flatMap((entry) => list(entry.recoveryActions)),
    errors,
  )
  checkEntries("surface", manifest.surfaces, SURFACES, errors, checkRecoveries)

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
  const published = [...legacyChannels("live"), ...manifest.ipc.flatMap((entry) => list(entry.legacySourceFiles))]
  checkEntries("IPC capability", manifest.ipc, IPC, errors, (entry, report) => {
    const claimed = [...list(entry.channels), ...list(entry.legacySourceFiles)]
    checkPublished(entry.id, claimed, published, IPC, "published", report)
    if (new Map<string, string>(families).get(entry.id) !== entry.family) report(`is in family ${entry.family}`)
    const unserved = list(entry.unservedChannels)
    const open = IPC[entry.id]?.unserved ?? 0
    if (unserved.length !== open) report(`leaves ${unserved.length} channels unserved, and its binding counts ${open}`)
    for (const channel of unserved)
      if (!list(entry.channels).includes(channel)) report(`leaves ${channel} unserved, which is not among its channels`)
    if (unserved.length && entry.status === "verified") report(`is verified and leaves ${unserved.join(", ")} unserved`)
    const inProcess = list(entry.inProcessChannels)
    for (const channel of inProcess) {
      if (!list(entry.channels).includes(channel)) report(`has ${channel} in process, which is not among its channels`)
      if (unserved.includes(channel)) report(`has ${channel} both unserved and in process`)
    }
    if (inProcess.length && blank(entry.justification)) report(`needs no ${inProcess.join(", ")} and does not say why`)
    // Where no IPC name leads to a capability, the published file that carries it stands for it.
    if (list(entry.channels).length === 0 && list(entry.legacySourceFiles).length === 0)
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
    checkPublished(entry.id, list(entry.legacyIds), legacyCommands("live"), COMMAND_BINDINGS, "published", report)
    checkPublished(
      entry.id,
      list(entry.nativeCommands).map((variant) => commands.get(variant)?.id ?? variant),
      [...commands.values()].map((command) => command.id),
      COMMAND_BINDINGS,
      "native",
      report,
    )
    if (entry.status !== "verified") return
    for (const id of list(entry.legacyIds).filter((id) => chords.has(id))) {
      const native = list(entry.nativeCommands).map((variant) => commands.get(variant)?.chord)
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
    checkPublished(entry.id, list(entry.legacyEvents), legacyEvents("live"), CALLBACKS, "published", report),
  )

  checkUpstream(manifest.upstreamGroups, errors)
  errors.push(...upstreamLeaks("live"), ...componentErrors("live"))
  checkAuthorities(
    manifest.authorities,
    new Set(manifest.ep14Corrections.flatMap((one) => list(one.authorities))),
    errors,
  )
  checkCorrections(manifest.ep14Corrections, manifest.authorities, errors)

  const ranHere = runsHere(said, records)
  const unproven = new Set<object>()
  for (const { kind, entry, cases } of restsOn(manifest))
    for (const test of cases) {
      const became = ranHere(test)
      if (became === "ok") continue
      unproven.add(entry)
      if (became !== null) errors.push(`${kind} ${entry.id} rests on ${test}, and the record of this candidate has it as ${became}`)
    }
  /** What an entry counts for: `value` as long as all it rests on ran here. */
  const reads = (entry: object, value: string) => (unproven.has(entry) ? UNPROVEN : value)
  const levels = (entries: (Entry | Authority)[]) => count(entries.map((entry) => reads(entry, entry.evidenceLevel)))
  const corrected = ({ id, authorities }: Correction) => {
    if (errors.some((error) => error.startsWith(`EP-14 correction ${id} `))) return "broken"
    const about = manifest.authorities.filter((row) => list(authorities).includes(row.id))
    return about.some((row) => unproven.has(row)) ? UNPROVEN : "verified"
  }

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
      status: count([...manifest.surfaces, ...entryPoints].map((entry) => reads(entry, entry.status))),
      levels: levels([...manifest.surfaces, ...entryPoints]),
      withoutNativeCounterpart: entryPoints
        .filter((entry) => entry.nativeCounterpart === "none")
        .map((entry) => entry.id),
      upstreamGroups: manifest.upstreamGroups.length,
      upstreamLevels: levels(manifest.upstreamGroups),
      activeAuthorities: manifest.authorities.length,
      previouslyGapped20: { total: byClass("previously-gapped").length, stillOpen: open(byClass("previously-gapped")) },
      previouslyStatic59: {
        total: byClass("previously-static").length,
        nativeProof: byClass("previously-static")
          .filter((row) => row.proofSide === "native")
          .map((row) => row.id),
      },
      authorityLevels: levels(manifest.authorities),
      ep14Corrections: count(manifest.ep14Corrections.map(corrected)),
      /** The candidate all of this is said of, whether it was built from what lies here, and how many entries it leaves open. */
      candidate: {
        sourceCommit: String(said?.sourceCommit),
        bundleSha256: String(said?.bundleSha256),
        current: isOfHere(said, records.here),
        entries: restsOn(manifest).length,
        unproven: unproven.size,
      },
    },
  }
}

// ── the mutations the verifier has to catch ──────────────────────────────────────────────────

/** `product` are the files it changes, for one that takes something out of the product and leaves what is said of it. */
type Mutation = {
  name: string
  change?: (manifest: T24Manifest) => void
  product?: () => Record<string, string>
  expects: string
}

/** `file` with every line that has `code` as a comment: the words are still there, and nothing does what they say. */
const commentedOut = (file: string, code: string) => {
  const comment = file.endsWith(".toml") ? "#" : "//"
  return { [file]: text(file).replace(/^.*$/gm, (line) => (line.includes(code) ? `${comment} ${line}` : line)) }
}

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

const [JOURNEY] = Object.keys(CANDIDATE_RUNS) as [string]
const LINK = `${NATIVE}/tests/scenarios/wave1_settings_memory_deeplink.rs::a_chat_link_opens_its_workspace_and_session_and_leaves_every_other_draft_alone`
const HELPER = `${NATIVE}/tests/scenarios/candidate_runtime_benchmarks.rs::a_failed_look_at_the_sockets_is_an_error_and_not_zero`
/** The lists an entry of each section cannot do without. */
export const NEEDED = {
  surfaces: ["nativeSourceFiles", "requiredSymbols", "verificationTests"],
  ipc: ["nativeSourceFiles", "requiredSymbols", "verificationTests"],
  commands: ["nativeSourceFiles", "requiredSymbols", "verificationTests"],
  systemCallbacks: ["nativeSourceFiles", "requiredSymbols", "verificationTests"],
  upstreamGroups: ["nativeSourceFiles", "requiredSymbols", "verificationTests", "consumers", "probes", "facts"],
  authorities: ["nativeSourceFiles", "requiredSymbols", "verificationTests"],
  ep14Corrections: ["corrects", "requires", "authorities"],
} as const
/** One entry of each section without each of its lists, with an empty one, and with nothing in it. */
const emptied = Object.entries(NEEDED).flatMap(([section, fields]) =>
  fields.flatMap((field) =>
    ([undefined, [], [""]] as const).map((value) => {
      const rows = (manifest: T24Manifest) =>
        (manifest as unknown as Record<string, ({ id: string } & Record<string, unknown>)[]>)[section]!
      const { id } = rows(T24_MANIFEST).findLast((row) => field in row)!
      return {
        name: `${field} of ${id} is ${value ? JSON.stringify(value) : "deleted"}`,
        change: (manifest: T24Manifest) => {
          const row = entryOf(rows(manifest), id)
          if (value) row[field] = [...value]
          else delete row[field]
        },
        expects: `${id} ${value?.length ? "has an empty member in its" : "has no"} ${field}`,
      }
    }),
  ),
)

/** Each takes one thing away from a manifest that holds, or from the product; the verifier must fail and name exactly that thing. */
export const T24_MUTATIONS: Mutation[] = [
  ...emptied,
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
    name: "a way out of a failure is dropped",
    change: (manifest) => {
      entryOf(manifest.surfaces, "boot.recovery").recoveryActions!.shift()
    },
    expects: "recovery action restore-latest-backup has no mapping",
  },
  // The entry is as it was, in the product and here, and nobody gets out of the failure by it any more.
  ...Object.entries(SURFACES).flatMap(([id, { recovers = {} }]) =>
    Object.entries(recovers).flatMap(([action, way]) =>
      way.flatMap(({ file, contains }) =>
        contains.map((code) => ({
          name: `${id} stays and ${action} is gone from the product: ${code}`,
          product: () => commentedOut(file, code),
          expects: `surface ${id} gives no way out by ${action}: it does not find \`${code}\` in ${file}`,
        })),
      ),
    ),
  ),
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
    name: "a level is claimed that its proof does not show",
    change: (manifest) => {
      entryOf(manifest.surfaces, "route.directory").evidenceLevel = "⑤"
    },
    expects: `surface route.directory claims ⑤, and ${LINK} shows no more than ③`,
  },
  {
    name: "a level of a candidate is claimed that no run on it shows",
    change: (manifest) => {
      entryOf(manifest.surfaces, "overlay.settings").evidenceLevel = "⑦"
    },
    expects: `surface overlay.settings claims ⑦, and ${JOURNEY} shows no more than ⑥`,
  },
  {
    name: "a level is borrowed from another test the entry cites",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "route.directory")
      entry.verificationTests.push(JOURNEY)
      entry.evidenceLevel = "⑥"
    },
    expects: `surface route.directory claims ⑥, and ${LINK} shows no more than ③`,
  },
  {
    name: "an entry is proven by a journey that does nothing of it",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "route.directory")
      entry.verificationTests.push(JOURNEY)
      Object.assign(entry, { evidenceLevel: "⑥", provenBy: JOURNEY })
    },
    expects: `surface route.directory is proven by ${JOURNEY}, which does not have`,
  },
  {
    name: "the page after the start is taken from a journey that opens its pages itself",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "route.home")
      entry.verificationTests.push(JOURNEY)
      Object.assign(entry, { evidenceLevel: "⑥", provenBy: JOURNEY })
    },
    expects: `surface route.home is proven by ${JOURNEY}, which does not have`,
  },
  {
    name: "a chat without an id is proven by one that is opened by its id",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "route.session-admission")
      entry.verificationTests = entry.verificationTests.filter((test) => test !== LINK)
      Object.assign(entry, { evidenceLevel: "④", provenBy: entry.verificationTests[0] })
    },
    expects:
      'c5_product_entrypoints_g8.rs::the_conversation_entry_settles_one_answer_and_never_sends_twice, which does not have `assert_eq!(host.ingest_deep_link("codepuppy://chat?prompt=Fresh%20start")',
  },
  {
    name: "the test an entry is proven by is no longer cited",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "route.session-admission")
      entry.verificationTests = entry.verificationTests.filter((test) => test !== LINK)
    },
    expects: `surface route.session-admission is proven by ${LINK}, which is none of its tests`,
  },
  {
    name: "an entry does not say which test proves it",
    change: (manifest) => {
      delete entryOf(manifest.surfaces, "route.session-admission").provenBy
    },
    expects: "surface route.session-admission is proven by undefined, which is none of its tests",
  },
  {
    name: "the table of the bindings is passed off as a test",
    change: (manifest) => {
      entryOf(manifest.commands, "logs.export").verificationTests = [
        "scripts/native-architecture/t24-bindings.ts::logs.export",
      ]
    },
    expects:
      "command logs.export has a broken test reference: test logs.export is not in scripts/native-architecture/t24-bindings.ts",
  },
  // `commands.rs` holds a table of the desktop's own commands: it lives beside the host and starts none.
  {
    name: "a test of the desktop that opens no window is claimed at ④",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "dev.surface-map")
      entry.evidenceLevel = "④"
    },
    expects: `surface dev.surface-map claims ④, and ${NATIVE}/apps/desktop/src/commands.rs::every_surface_has_exactly_one_navigation_command shows no more than ②`,
  },
  {
    name: "a helper's test beside a run on the candidate is claimed at its level",
    change: (manifest) => {
      const entry = entryOf(manifest.surfaces, "overlay.settings")
      entry.verificationTests = [HELPER]
      entry.provenBy = HELPER
    },
    expects: `surface overlay.settings claims ⑥, and ${HELPER} shows no more than ③`,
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
      entryOf(manifest.ipc, "ipc.hub-install").status = "verified"
    },
    expects: "IPC capability ipc.hub-install is verified and leaves ext-curation-blob unserved",
  },
  {
    name: "a missing feature is given a native level",
    change: (manifest) => {
      entryOf(manifest.systemCallbacks, "feedback-report").evidenceLevel = "④"
    },
    expects: "system callback feedback-report has no native counterpart and claims more than a gap at ②",
  },
  {
    name: "a missing feature is there after all",
    change: (manifest) => {
      entryOf(manifest.systemCallbacks, "feedback-report").absentInNative!.push("launch_config")
    },
    expects: "system callback feedback-report says the native desktop has no `launch_config`, and",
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
  ...filesBelow(RECORDS, ".md")
    .filter(isOfReplaced)
    .slice(0, 1)
    .map((file) => ({
      name: "a component is probed by a record that another one replaced",
      change: (manifest: T24Manifest) => {
        entryOf(manifest.upstreamGroups, "rust-ai-sdk-candidate").probes!.push({ file, contains: ["evidence"] })
      },
      expects: `upstream group rust-ai-sdk-candidate cites ${file}, which another record replaced`,
    })),
  {
    name: "a component is used by nothing that is named",
    change: (manifest) => {
      entryOf(manifest.upstreamGroups, "rune-ui-primitives").consumers = [
        { file: `${NATIVE}/Cargo.toml`, contains: [""] },
      ]
    },
    expects: `upstream group rune-ui-primitives cites ${NATIVE}/Cargo.toml, which has an empty member in its contains`,
  },
  {
    name: "a component is there and nothing depends on it",
    change: (manifest) => {
      entryOf(manifest.upstreamGroups, "rune-ui-primitives").consumers.splice(1, 1)
    },
    expects: `upstream group rune-ui-primitives does not cite \`rune = { workspace = true }\` of ${NATIVE}/crates/codepuppy-ui/Cargo.toml, which it rests on`,
  },
  // What is said of a component is as it was, and nothing in the product uses it at that place any more.
  ...Object.entries(UPSTREAM).flatMap(([id, { consumers }]) =>
    consumers.flatMap(({ file, contains }) =>
      contains.map((code) => ({
        name: `${id} is named and its use is gone from the product: ${code}`,
        product: () => commentedOut(file, code),
        expects: `upstream group ${id} does not find \`${code}\` in ${file}`,
      })),
    ),
  ),
  // Nor does the test that failed without it.
  ...T24_MANIFEST.upstreamGroups.map(({ id, missedBy: { test } }) => {
    const [file, name] = test.split("::") as [string, string]
    return {
      name: `${id} is missed by nobody any more: ${name}`,
      product: () => commentedOut(file, `fn ${name}(`),
      expects: `upstream group ${id} was missed by a test that is gone: test ${name} is not in ${file}`,
    }
  }),
  {
    name: "a component is used and no test ever failed without it",
    change: (manifest) => {
      delete (entryOf(manifest.upstreamGroups, "engine-model-registration") as Partial<UpstreamGroup>).missedBy
    },
    expects: "upstream group engine-model-registration names no test that failed with it taken out",
  },
  {
    name: "a component was taken out where nothing uses it",
    change: (manifest) => {
      entryOf(manifest.upstreamGroups, "engine-config-interpretation").missedBy.place = "port: input.port"
    },
    expects:
      "upstream group engine-config-interpretation was taken out at `port: input.port` of packages/ext/host/main/engine-server-options.ts, which is none of its uses",
  },
  {
    name: "a component was missed by a test its group does not cite",
    change: (manifest) => {
      entryOf(manifest.upstreamGroups, "rune-ui-primitives").missedBy.test = JOURNEY
    },
    expects: `upstream group rune-ui-primitives was missed by ${JOURNEY}, which it does not cite`,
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
    expects: "command sidebar.toggle has `Columns` done by codepuppy-desktop, and no file it cites there defines it",
  },
  // Each of these only takes the command and passes it on.
  ...["session.stop", "settings.open", "mode.chat", "native.approval"].map((id) => ({
    name: `the command ${id} is owned by the crate that calls it`,
    change: (manifest: T24Manifest) => {
      entryOf(manifest.commands, id).nativeOwnerCrate = "codepuppy-desktop"
    },
    expects: `command ${id} has \`${COMMAND_BINDINGS[id]!.action}\` done by codepuppy-desktop, and no file it cites there defines it (${COMMANDS} does)`,
  })),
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
  {
    name: "an EP-14 correction corrects one fact of the two it is about",
    change: (manifest) => {
      entryOf(manifest.ep14Corrections, "execution-fence-scope").corrects.pop()
    },
    expects:
      "EP-14 correction execution-fence-scope does not say what was said at /authorities/[id=execution-fence-scope]/gaps",
  },
  // A file of that name in the package says neither that the host is installed nor where the file comes from.
  ...[
    ["await installExecutionHost(", "packages/ext/host/main/sidecar.ts"],
    ["export async function installExecutionHost", "packages/ext/host/main/execution-host.ts"],
    ['"host/main/sidecar.ts"', "scripts/native-package/engine-runtime.ts"],
  ].map(([source, file]) => ({
    name: `the execution host is said to be bundled without ${source}`,
    change: (manifest: T24Manifest) => {
      const correction = entryOf(manifest.ep14Corrections, "execution-host-is-bundled")
      correction.requires = correction.requires.filter(({ file }) => file.endsWith("/candidate.ts"))
    },
    expects: `EP-14 correction execution-host-is-bundled does not cite \`${source}\` of ${file}, which it rests on`,
  })),
]

/** What the verifier says once a mutation took its one thing away. */
export function errorsAfter({ change, product }: Mutation): string[] {
  const manifest = structuredClone(T24_MANIFEST)
  change?.(manifest)
  return withProduct(product?.() ?? {}, () => verifyT24Parity(manifest).errors)
}

/** The mutations the verifier let through or named wrongly. */
export function missedMutations(mutations = T24_MUTATIONS): string[] {
  return mutations.flatMap((mutation) => {
    const errors = errorsAfter(mutation)
    return errors.some((error) => error.includes(mutation.expects))
      ? []
      : [`${mutation.name}: expected "${mutation.expects}", got ${JSON.stringify(errors.slice(0, 3))}`]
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
