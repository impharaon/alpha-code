// G9 (ADR-061#rust, ADR-037#switch, ADR-048#sovereignty, ADR-060#boundaries): where Rust comes from, what the desktop
// links and loads, and what the T12 verification of the Rust AI SDK may claim. The module of the SDK exists only as
// rust-workspaces.json registers it: this package at this path, ours, opened by the managed engine alone and linked by
// no desktop crate. The desktop itself never calls a model; the managed engine does.
//
// These are static checks. That each step leaves once, through the module, and a cancelled one closes its socket is
// measured by scripts/native-sdk-probe/verify-t12.ts; G9 checks that its receipt is complete, current and honest.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { MANIFEST, PACKAGE, nativeModuleProblems, readNativeModule, type NativeModule } from "./engine-native"
import { receiptOf } from "./records"
import { checkRepoManifestLocations, findMatchingClose, lexRust, readWorkspaceSources, stripCfgTestTokens } from "./rules"
import type { Layer, Policy, RustToken } from "./rules"
import { lineOf, testOnlyFiles } from "./rust-items"
import { directory } from "./snapshot"
import { readInventory, type RustWorkspaces, type UpstreamInventory } from "./upstream-inventory"

export const T12_EVIDENCE = receiptOf("t12-evidence.json")
export const T12_HARNESS = "scripts/native-sdk-probe"
/** The only status AC-03 may have before production is switched by a change of its own (ADR-037#switch). */
export const AC03_PENDING = "isolated-verified-pending-adr037-production-switch"
/** The six axes ADR-037#switch requires a capability inventory to answer. */
export const SWITCH_AXES = ["credentials", "toolRuntime", "pluginHooks", "events", "persistence", "approvals"] as const

/** The one engine-native module ADR-061#rust leaves room for; a registration must match it in every part. */
const NATIVE = {
  candidatePackage: PACKAGE,
  candidateManifest: MANIFEST,
  loader: "managed-engine",
  desktopLink: false,
} as const
const SDK = "opencode-ai"
/** Ways to load a library by name at run time, and crates that offer one. */
const LOADERS = new Set(["libloading", "dlopen", "dlopen2", "dlmopen", "dlsym", "LoadLibraryA", "LoadLibraryW", "LoadLibraryExA", "LoadLibraryExW", "napi", "napi_sys"])
/**
 * Paths that ask a model for an answer. `/v1/models`, `/v1/cloud/jobs` and `/v1/tools/*` are the platform's catalog,
 * jobs and tools, which the desktop calls by right.
 */
const MODEL_DISPATCH = /\/chat\/completions\b|(?:^|\/)v1\/(?:messages|responses|completions)\b|:(?:streamG|g)enerateContent\b/

export type G9Check =
  | "source-ownership"
  | "manifest-classification"
  | "resolved-dependency-closure"
  | "actual-loader"
  | "desktop-model-dispatch"
  | "t12-evidence"
export type G9Violation = { check: G9Check; message: string }
export type G9Options = {
  policy: Policy
  rustWorkspaces: RustWorkspaces
  inventory: UpstreamInventory
  /** Every Cargo manifest of the repository, by its path from the root. */
  manifests: ReadonlyArray<{ file: string; raw: string }>
  /** The native sources, by their path in the workspace, as `readWorkspaceSources` returns them. */
  files: ReadonlyMap<string, string>
  /** Who owns the engine-native module and what names it. */
  native: NativeModule
  /** The T12 receipt as committed, the version of the engine in this repository, and the digest of every file the receipt speaks for as it is now. */
  evidence: { raw: string | undefined; engine: string; inputs: Record<string, string> }
}

type Report = (check: G9Check, message: string) => void
type DependencyTables = Partial<Record<"dependencies" | "build-dependencies" | "dev-dependencies", Record<string, unknown>>>
type Cargo = DependencyTables & {
  package?: { name?: string }
  workspace?: DependencyTables
  target?: Record<string, DependencyTables>
}
type Declared = { key: string; name: string; spec: { workspace?: boolean; git?: string; rev?: string; branch?: string; tag?: string } }

export function readG9Options(root = resolve(import.meta.dir, "../..")): G9Options {
  const json = (name: string) => JSON.parse(readFileSync(join(directory, name), "utf8"))
  const policy: Policy = json("architecture.json")
  const listed = (...paths: string[]) => execFileSync("git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...paths], { cwd: root, encoding: "utf8" })
    // A deleted file is listed until its deletion is staged.
    .split("\0").filter(file => file && existsSync(join(root, file)))
  const evidence = join(root, T12_EVIDENCE)
  return {
    policy,
    rustWorkspaces: json("rust-workspaces.json"),
    inventory: readInventory(),
    manifests: listed("Cargo.toml", "**/Cargo.toml").map(file => ({ file, raw: readFileSync(join(root, file), "utf8") })),
    files: readWorkspaceSources(join(root, policy.workspace)),
    native: readNativeModule(root, policy.workspace),
    evidence: {
      raw: existsSync(evidence) ? readFileSync(evidence, "utf8") : undefined,
      engine: JSON.parse(readFileSync(join(root, "packages/core/package.json"), "utf8")).version,
      inputs: t12Inputs(root),
    },
  }
}

export function collectG9Violations(options: G9Options) {
  const violations: G9Violation[] = []
  const report: Report = (check, message) => violations.push({ check, message: "G9 " + check + ": " + message })
  const layers = new Map(Object.entries(options.policy.layers)
    .flatMap(([layer, names]) => names.map(name => [name, layer as Layer] as const)))
  checkSources(options, report)
  const classes = checkManifestClasses(options, layers, report)
  checkClosure(options, layers, report)
  checkNativeModule(options, report)
  const sources = checkRustSources(options, report)
  checkEvidence(options, report)
  return { violations, classes, desktop: layers.size, sources }
}

export function checkG9(options: G9Options) {
  const { violations, ...counts } = collectG9Violations(options)
  assert(violations.length === 0,
    "G9 " + violations.length + " violation(s):\n" + violations.map(item => "  " + item.message).join("\n"))
  return counts
}

// ── source-ownership ────────────────────────────────────────────────────────────────────────

/** Every dependency a manifest declares, by the name of the package and not by the name it is given there. */
function declaredIn(cargo: Cargo): Declared[] {
  return [cargo, cargo.workspace ?? {}, ...Object.values(cargo.target ?? {})].flatMap(tables =>
    (["dependencies", "build-dependencies", "dev-dependencies"] as const).flatMap(kind =>
      Object.entries(tables[kind] ?? {}).map(([key, value]) => {
        const spec = (typeof value === "object" && value !== null ? value : {}) as Declared["spec"] & { package?: string }
        return { key, name: spec.package ?? key, spec }
      })))
}

function workspaceManifests(files: ReadonlyMap<string, string>) {
  return [...files].filter(([file]) => file === "Cargo.toml" || file.endsWith("/Cargo.toml"))
    .map(([file, raw]) => ({ file, cargo: Bun.TOML.parse(raw) as Cargo }))
}

function lockedPackages(files: ReadonlyMap<string, string>) {
  const lock = Bun.TOML.parse(files.get("Cargo.lock") ?? "") as { package?: Array<{ name: string; source?: string; dependencies?: string[] }> }
  return lock.package ?? []
}

function checkSources({ policy, rustWorkspaces, inventory, files }: G9Options, report: Report) {
  const { opencode, rune, runeGit } = policy.pins
  if (!/^[0-9a-f]{40}$/.test(opencode)) report("source-ownership", "pins.opencode is no full commit id: " + opencode)
  if (inventory.revision !== opencode || inventory.source !== rustWorkspaces.classes.upstream.source) {
    report("source-ownership", "upstream-rust-inventory.json is of " + inventory.source + "@" + inventory.revision +
      " but architecture.json pins " + rustWorkspaces.classes.upstream.source + "@" + opencode)
  }
  const isRune = (name: string, source: string | undefined) => /^rune(?:-|$)/.test(name) || Boolean(source?.includes("anomalyco/rune"))
  for (const { file, cargo } of workspaceManifests(files)) {
    for (const { key, name, spec } of declaredIn(cargo)) {
      if (!isRune(name, spec.git) || spec.workspace) continue
      if (spec.git?.replace(/\.git$/, "") !== runeGit || spec.rev !== rune || spec.branch || spec.tag) {
        report("source-ownership", file + " takes " + key + " from " + (spec.git ?? "elsewhere") + "@" +
          (spec.rev ?? spec.branch ?? spec.tag ?? "?") + ", not from the pinned " + runeGit + "@" + rune)
      }
    }
  }
  const pinned = "git+" + runeGit + "?rev=" + rune + "#" + rune
  const locked = lockedPackages(files).filter(item => isRune(item.name, item.source))
  if (!locked.length) report("source-ownership", "Cargo.lock resolves no Rune package, so its revision cannot be read")
  for (const item of locked) {
    if (item.source !== pinned) report("source-ownership", "Cargo.lock resolves " + item.name + " to " + (item.source ?? "a local path") + ", not to " + pinned)
  }
}

// ── manifest-classification ─────────────────────────────────────────────────────────────────

function checkManifestClasses(options: G9Options, layers: Map<string, Layer>, report: Report) {
  const { policy, rustWorkspaces, inventory, manifests } = options
  const native = rustWorkspaces.classes.engineNative
  const fail = (message: string) => report("manifest-classification", message)
  for (const [key, value] of Object.entries(NATIVE)) {
    const actual = native[key as keyof typeof NATIVE]
    if (actual !== value) fail("rust-workspaces.json engineNative." + key + " is " + actual + ", not " + value)
  }
  const classes = { desktop: 0, upstream: 0, engineNative: 0 }
  const members = new Map<string, string>()
  for (const { file, raw } of manifests) {
    const name = (Bun.TOML.parse(raw) as Cargo).package?.name
    const label = file + " (" + (name ? "package " + name : "virtual workspace") + ")"
    if (file === NATIVE.candidateManifest || name === NATIVE.candidatePackage) {
      if (!native.registered) {
        fail(label + " exists while engineNative.registered=false: the module is created by its own registered change (ADR-037#switch)")
      } else if (file !== NATIVE.candidateManifest || name !== NATIVE.candidatePackage) {
        fail(label + " is not the registered pair " + NATIVE.candidatePackage + " @ " + NATIVE.candidateManifest)
      } else classes.engineNative += 1
      continue
    }
    if (file.startsWith(policy.workspace + "/")) {
      if (file === policy.workspace + "/Cargo.toml") {
        if (name) fail(label + " must be the virtual workspace of the desktop")
      } else if (!name || !layers.has(name)) fail("unknown manifest " + label + " is no registered member of " + policy.workspace)
      else if (members.has(name)) fail(label + " repeats the member at " + members.get(name))
      else members.set(name, file)
      classes.desktop += 1
      continue
    }
    try {
      // G4 owns what makes a manifest upstream; G9 adds the two classes of our own.
      checkRepoManifestLocations([{ file, raw }], policy.workspace, layers, { inventory, rustWorkspaces })
      classes.upstream += 1
    } catch (cause) {
      fail((cause as Error).message.replace(/^G4 /, ""))
    }
  }
  for (const name of layers.keys()) if (!members.has(name)) fail("desktop member " + name + " has no manifest in " + policy.workspace)
  if (native.registered && !classes.engineNative) fail("engineNative.registered=true but there is no " + NATIVE.candidateManifest)
  return classes
}

// ── resolved-dependency-closure ─────────────────────────────────────────────────────────────

function checkClosure({ policy, files }: G9Options, layers: Map<string, Layer>, report: Report) {
  const engineOnly = new Set<string>([...policy.engine_process_only, SDK, NATIVE.candidatePackage])
  for (const { file, cargo } of workspaceManifests(files)) {
    for (const { key, name } of declaredIn(cargo)) {
      if (engineOnly.has(name)) {
        report("resolved-dependency-closure", file + " declares engine-only " + name + (key === name ? "" : " as " + key))
      }
      if (LOADERS.has(name.replaceAll("-", "_"))) {
        report("actual-loader", file + " declares " + name + ": the desktop loads no library by name")
      }
    }
  }
  // By name: two versions of a package share their edges, which can only find more than is there.
  const edges = new Map<string, Set<string>>()
  for (const item of lockedPackages(files)) {
    const out = edges.get(item.name) ?? new Set<string>()
    for (const dependency of item.dependencies ?? []) out.add(dependency.split(" ")[0]!)
    edges.set(item.name, out)
  }
  for (const member of layers.keys()) {
    if (!edges.has(member)) {
      report("resolved-dependency-closure", "Cargo.lock has no " + member + ", so what it links is unknown")
      continue
    }
    const path = pathTo(edges, member, engineOnly)
    if (path) report("resolved-dependency-closure", member + " links engine-only " + path.at(-1) + " via " + path.join(" -> "))
  }
}

function pathTo(edges: Map<string, Set<string>>, start: string, wanted: Set<string>) {
  const from = new Map<string, string | undefined>([[start, undefined]])
  for (const name of from.keys()) {
    for (const next of edges.get(name) ?? []) {
      if (from.has(next)) continue
      from.set(next, name)
      if (!wanted.has(next)) continue
      const path: string[] = []
      for (let at: string | undefined = next; at; at = from.get(at)) path.unshift(at)
      return path
    }
  }
  return undefined
}

// ── actual-loader and desktop-model-dispatch ────────────────────────────────────────────────

function checkNativeModule({ rustWorkspaces, native }: G9Options, report: Report) {
  if (rustWorkspaces.classes.engineNative.registered) {
    for (const { check, message } of nativeModuleProblems(native)) report(check, message)
    return
  }
  for (const file of native.sources.keys()) {
    report("actual-loader", file + " names " + NATIVE.candidatePackage + " while engineNative.registered=false: no loader is registered")
  }
}

function checkRustSources({ policy, files }: G9Options, report: Report) {
  let sources = 0
  const tests = testOnlyFiles(new Map(files))
  for (const [file, raw] of files) {
    if (!/^(?:apps|features|crates)\/.+\.rs$/.test(file)) continue
    sources += 1
    const where = (token: RustToken) => policy.workspace + "/" + file + ":" + lineOf(raw, token.offset)
    const tokens = lexRust(raw, file)
    for (const token of tokens) {
      const names = token.value.includes("codepuppy_engine_native") || token.value.includes(NATIVE.candidatePackage)
      if (names || (token.kind === "ident" && LOADERS.has(token.value))) {
        report("actual-loader", where(token) + " uses " + token.text + ": only the managed engine loads a native module")
      }
    }
    // A test may play the model on a loopback port; what ships may not call one.
    if (tests.has(file)) continue
    for (const { token, value } of stringsOf(stripCfgTestTokens(tokens, file), file)) {
      const path = MODEL_DISPATCH.exec(value)
      if (path) report("desktop-model-dispatch", where(token) + " calls a model at " + path[0] + ": model requests leave through the managed engine only")
    }
  }
  return sources
}

/** The string literals, with those of one `concat!` read as the one string it makes. */
function stringsOf(tokens: RustToken[], file: string) {
  const found: Array<{ token: RustToken; value: string }> = []
  for (let at = 0; at < tokens.length; at += 1) {
    const token = tokens[at]!
    if (token.kind === "string") found.push({ token, value: token.value })
    const open = token.value === "concat" && tokens[at + 1]?.value === "!" ? tokens[at + 2]?.value : undefined
    const close = open && { "(": ")", "[": "]", "{": "}" }[open]
    if (!close) continue
    const end = findMatchingClose(tokens, at + 2, open, close, file)
    found.push({ token, value: tokens.slice(at + 3, end).filter(item => item.kind === "string").map(item => item.value).join("") })
    at = end
  }
  return found
}

// ── t12-evidence ────────────────────────────────────────────────────────────────────────────

/** Where each route sends its request. The user's own server speaks the Messages API, and its path is part of the address the user gave. */
export const T12_ROUTES = {
  platform: "POST /v1/chat/completions",
  byok: "POST /minimax/v1/chat/completions",
  custom: "POST /lab/v1/messages",
} as const
/** The turns the managed engine ran over each route, and what each of its requests was answered with: `null` before any answer. */
export const T12_TURNS = {
  text: [200],
  "tool and next step": [200, 200],
  "tool and next step, once more": [200, 200],
  "a tool with a long result": [200, 200],
  "a tool that fails": [200, 200],
  "a tool that has to be approved": [200, 200],
  // Who refuses ends the turn (docs/specs/unattended-run-permissions/design.md, P-12): the model is not asked again in it.
  "a tool that is refused": [200],
  "401": [401],
  "400": [400],
  // The engine sums the conversation up and asks again.
  "400, too long": [400, 200, 200],
  "429, then the answer": [429, 200],
  "503, then the answer": [503, 200],
  "an error in the answer": [200],
  "the answer stops early": [200, 200],
  "the connection breaks": [200, 200],
  "a frame that is no JSON": [200],
  "cancelled in the answer": [200],
  "cancelled before the answer": [null],
  "a session without a name": [200, 200],
  "a hook answers by itself": [],
  "a hook changes the request": [200],
  "a hook changes the answer": [200],
} as const satisfies Record<string, readonly (number | null)[]>
const ROUTES = Object.keys(T12_ROUTES) as Array<keyof typeof T12_ROUTES>
/**
 * Each turn on each route, and two more: a server the user gave the name of a vendor, which the engine asks through the API of that
 * vendor, and the platform after its key was renewed under the running engine.
 */
export const T12_ASKED: Readonly<Record<string, readonly (number | null)[]>> = {
  ...Object.fromEntries(ROUTES.flatMap(route => Object.entries(T12_TURNS).map(([turn, answers]) => [route + ": " + turn, answers]))),
  "vendor: tool and next step": [200, 200],
  "platform: after a new key": [200],
}
const REQUESTS = Object.values(T12_ASKED).reduce((sum, answers) => sum + answers.length, 0)
const BUILDS = { native267: "ts", native267RustAi: "rust" } as const
/** How the turns end that do not succeed: their outcome, and the kind of the error. */
const ENDINGS: Readonly<Record<string, readonly [string, string | null]>> = {
  "401": ["failed", "provider.auth"],
  "400": ["failed", "provider.invalid-request"],
  "an error in the answer": ["failed", "provider.invalid-request"],
  "a frame that is no JSON": ["failed", "provider.invalid-output"],
  "a tool that is refused": ["interrupted", null],
  "cancelled in the answer": ["interrupted", null],
  "cancelled before the answer": ["interrupted", null],
}
/** What one turn has to come to in either engine. */
function resultOf(turn: string, answers: readonly (number | null)[]) {
  const [outcome, error] = ENDINGS[turn] ?? ["succeeded", null]
  return {
    // Both hooks run for each request. One that is given up has no answer, and one that a hook answers is not sent.
    hooks: turn === "a hook answers by itself" ? 2 : answers.reduce<number>((sum, status) => sum + (status === null ? 1 : 2), 0),
    asked: /approved|refused/.test(turn) ? ["shell"] : [],
    outcome,
    error,
  }
}
/** What the check of each axis (`switch-axes.ts`) says of a route when that axis is broken on purpose. */
export const AXIS_BROKEN: Readonly<Record<(typeof SWITCH_AXES)[number], string>> = {
  credentials: "each request has the key of its route and no other",
  toolRuntime: "the tool of the engine read the file",
  pluginHooks: "both hooks ran once for each request",
  events: "after each step comes one notice of what was used so far",
  persistence: "the next step gives back the call and the text as the provider gave them",
  approvals: "the approved command said its word to the history and to the model",
}
/** What the receipt has to say, by its place. */
const FACTS: Record<string, unknown> = {
  schema: 3,
  task: "T12",
  "upstream.crate": SDK,
  "upstream.packagesOutsideUpstreamLock": 0,
  "transport.kind": "loopback-tcp",
  "transport.sendsToOtherHosts": 0,
  ...Object.fromEntries(Object.entries(BUILDS).flatMap(([build, sdkMode]) => [
    ["builds." + build + ".sdkMode", sdkMode],
    ["builds." + build + ".requests", REQUESTS],
    ["builds." + build + ".requestsElsewhere", 0],
    // The check that nothing goes elsewhere saw the one request that did.
    ["builds." + build + ".seenElsewhere", ["refused.invalid:443"]],
    ["builds." + build + ".withoutKey.requests", 0],
    ["builds." + build + ".withoutKey.error", "provider.no-route"],
    // The runtime a native package ships: Node 24 with its own ABI, and no Electron.
    ["builds." + build + ".runtime.modules", "137"],
    ["builds." + build + ".runtime.electron", null],
  ])),
  "builds.native267.module": null,
  "builds.native267RustAi.module": "assets/" + PACKAGE + ".node",
  // One step of each route is answered by a hook of the user and not sent.
  "builds.native267RustAi.stepsAsked": REQUESTS + ROUTES.length,
  "builds.native267RustAi.stepsNotClosed": 0,
  // Taken away, the Rust part leaves nothing that could ask a model.
  "withoutTheModule.noModule.started": false,
  "withoutTheModule.noModule.requests": 0,
  "withoutTheModule.noModule.says": "Cannot find module './assets/" + PACKAGE + ".node'",
  "withoutTheModule.noCargo.built": false,
  "withoutTheModule.noCargo.says": "an engine with the Rust AI SDK needs its module, and cargo did not build it",
  // Each step was followed through the module, and a step that went around it was seen although the sums were right.
  "steps.proof": "passed",
  "steps.reversal.sumIsRight": true,
  "sideBySide.stepsNotClosed": 0,
}

/** The files a receipt speaks for: the adapter, its crate and what measured them. The command for real providers is not among them. */
export function t12Inputs(root = resolve(import.meta.dir, "../..")): Record<string, string> {
  const listed = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", T12_HARNESS, "packages/" + PACKAGE], { cwd: root, encoding: "utf8" })
  return Object.fromEntries(listed.split("\0")
    .filter(file => file && !file.startsWith(T12_HARNESS + "/live/") && !file.startsWith("packages/" + PACKAGE + "/test/") && existsSync(join(root, file))).sort()
    .map(file => [file, new Bun.CryptoHasher("sha256").update(readFileSync(join(root, file))).digest("hex")]))
}

function checkEvidence({ policy, evidence }: G9Options, report: Report) {
  const fail = (message: string) => report("t12-evidence", message)
  if (evidence.raw === undefined) return fail("there is no " + T12_EVIDENCE + "; run bun " + T12_HARNESS + "/verify-t12.ts " + T12_EVIDENCE)
  let receipt: unknown
  try {
    receipt = JSON.parse(evidence.raw)
  } catch (cause) {
    return fail(T12_EVIDENCE + " is no JSON: " + (cause as Error).message)
  }
  const at = (...path: string[]) => path.reduce<unknown>((value, key) => (value as Record<string, unknown> | null | undefined)?.[key], receipt)
  const same = (path: string[], wanted: unknown) => {
    const [actual, expected] = [at(...path), wanted].map(value => JSON.stringify(value))
    if (actual !== expected) fail(path.join(".") + " is " + actual + ", not " + expected)
  }

  /** When it was broken on purpose, its own check named every route. */
  const seenToFail = (path: string[], routes: readonly string[], line: string | undefined, what: string) => {
    const fails = at(...path)
    const missed = routes.filter(route => !(Array.isArray(fails) && fails.some(text => String(text).startsWith(route + ": ") && (line === undefined || String(text).endsWith(line)))))
    if (missed.length) fail("no check of its own failed on " + missed.join(", ") + " when " + what + " was broken on purpose")
  }

  same(["upstream", "revision"], policy.pins.opencode)
  for (const [path, wanted] of Object.entries(FACTS)) same(path.split("."), wanted)
  for (const [name, answers] of Object.entries(T12_ASKED)) {
    const place = ["turns", name], turn = name.slice(name.indexOf(": ") + 2)
    const result = resultOf(turn, answers)
    // The answer that asked for the refused tool was given and paid for, and nothing after it.
    const steps = turn === "a tool that is refused" ? 1 : result.outcome !== "succeeded" ? 0 : turn.includes("tool") ? 2 : 1
    for (const build of Object.keys(BUILDS)) {
      same([...place, build, "answeredWith"], answers)
      same([...place, build, "keyed"], true)
      if (turn.startsWith("cancelled")) same([...place, build, "hungUp"], [true])
      for (const [key, wanted] of Object.entries(result)) same([...place, build, key], wanted)
      const tokens = at(...place, build, "tokens")
      if (!Array.isArray(tokens) || tokens.length !== steps || !tokens.flat().every(count => Number.isInteger(count) && count > 0)) {
        fail([...place, build, "tokens"].join(".") + " is " + JSON.stringify(tokens) + ", not what " + steps + " answers used")
      }
    }
    if (JSON.stringify(at(...place, "native267", "tokens")) !== JSON.stringify(at(...place, "native267RustAi", "tokens"))) fail(place.join(".") + " used other tokens in one engine than in the other")
    same([...place, "same"], true)
  }
  for (const build of Object.keys(BUILDS)) {
    same(["builds", build, "runtime", "engineVersion"], evidence.engine)
    const node = at("builds", build, "runtime", "node")
    if (!/^24\.\d+\.\d+$/.test(String(node))) fail("builds." + build + ".runtime.node is " + JSON.stringify(node) + ", not the standalone Node 24")
    same(["crossing", build, "sameNextRequest"], ROUTES)
    same(["crossing", build, "givesBackTheAnswers"], ROUTES)
    same(["clientCertificate", build, "holds"], true)
  }
  const [comparisons, equal] = [at("sideBySide", "comparisons"), at("sideBySide", "equal")].map(Number)
  if (!(comparisons! > 0)) fail("sideBySide.comparisons compares nothing")
  if (!(equal! > 0 && equal! <= comparisons!)) fail("sideBySide.equal is " + equal + " of " + comparisons)
  if (!/^[0-9a-f]{40}$/.test(String(at("codepuppyRevision")))) fail("codepuppyRevision is no full commit id")

  // A receipt speaks for the files that made it.
  const measured = at("inputs") as Record<string, string> | undefined
  for (const file of new Set([...Object.keys(evidence.inputs), ...Object.keys(measured ?? {})])) {
    if (evidence.inputs[file] !== measured?.[file]) fail(file + " changed after the receipt was written; run bun " + T12_HARNESS + "/verify-t12.ts " + T12_EVIDENCE)
  }

  // Which engine ships is a decision of its own (ADR-037#switch), and this receipt is not it.
  if (at("ac03Status") !== AC03_PENDING) {
    fail("ac03Status claims " + JSON.stringify(at("ac03Status")) + ", but production still calls models through TypeScript, so it is " + AC03_PENDING)
  }
  const proofs = at("switchAxes") as Record<string, unknown> | undefined
  if (Object.keys(proofs ?? {}).sort().join() !== [...SWITCH_AXES].sort().join()) {
    fail("the receipt proves " + (Object.keys(proofs ?? {}).join(", ") || "nothing") + ", not the six axes of ADR-037#switch")
  }
  for (const axis of Object.keys(proofs ?? {})) {
    same(["switchAxes", axis, "isolatedProof"], "passed")
    // A check that was never seen to fail proves nothing, and neither does the failure of another one.
    seenToFail(["switchAxes", axis, "reversal", "fails"], ROUTES, AXIS_BROKEN[axis as keyof typeof AXIS_BROKEN], "switch axis " + axis)
  }
  seenToFail(["steps", "reversal", "fails"], ["platform", "byok"], undefined, "the way of a step through the module")

  const axes = at("capabilityInventory", "axes") as Record<string, { today?: unknown; target?: unknown; open?: unknown }> | undefined
  if (Object.keys(axes ?? {}).sort().join() !== [...SWITCH_AXES].sort().join()) {
    fail("the capability inventory answers " + (Object.keys(axes ?? {}).join(", ") || "nothing") + ", not the six axes of ADR-037#switch")
  }
  for (const [axis, answer] of Object.entries(axes ?? {})) {
    for (const side of ["today", "target"] as const) {
      const cited = answer[side]
      if (!Array.isArray(cited) || !cited.length || !cited.every(item => /^[^\s:]+:[1-9]\d*$/.test(String(item)))) {
        fail("capability axis " + axis + " cites no file:line for " + side)
      }
    }
  }
  const open = Object.values(axes ?? {}).some(answer => typeof answer.open === "string" && answer.open)
  if (at("capabilityInventory", "switchAllowed") !== false && open) fail("the inventory allows a switch with open gaps (ADR-037#switch)")
  if (/\bsk-[a-z0-9]|Bearer (?!<redacted)/i.test(evidence.raw)) fail("the receipt contains a credential")
}

if (import.meta.main) {
  const { classes, desktop, sources } = checkG9(readG9Options())
  console.log("G9 Rust origins:", classes.desktop, "desktop,", classes.upstream, "upstream and", classes.engineNative, "engine-native manifests;",
    desktop, "desktop crates without an engine-only link,", sources, "sources without a model call or loader; T12 receipt", AC03_PENDING)
}
