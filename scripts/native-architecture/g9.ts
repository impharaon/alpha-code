// G9 (ADR-061#rust, ADR-037#switch, ADR-048#sovereignty, ADR-060#boundaries): where Rust comes from, what the desktop
// links and loads, and what the T12 verification of the local Rust AI SDK may claim. While
// rust-workspaces.json says engineNative.registered=false, there is no native model module: no manifest, no loader, no
// link and no claim that production uses one. The desktop itself never calls a model; the managed engine does.
//
// These are static checks. That a request leaves once and a cancelled one closes its socket is measured by
// scripts/native-sdk-probe/verify-t12.ts; G9 checks that its receipt is complete, current and honest.
import assert from "node:assert/strict"
import { execFileSync, spawnSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join, resolve } from "node:path"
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
  candidatePackage: "codepuppy-engine-native",
  candidateManifest: "packages/codepuppy-engine-native/Cargo.toml",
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
  /** Product files that name the engine-native module, by their path from the root. */
  nativeReferences: readonly string[]
  /** The T12 receipt as committed, and the digest of every file of the harness as it is now. */
  evidence: { raw: string | undefined; harness: Record<string, string> }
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
    nativeReferences: findNativeReferences(root, policy.workspace),
    evidence: {
      raw: existsSync(evidence) ? readFileSync(evidence, "utf8") : undefined,
      harness: Object.fromEntries(listed(T12_HARNESS).map(file =>
        [file, new Bun.CryptoHasher("sha256").update(readFileSync(join(root, file))).digest("hex")])),
    },
  }
}

function findNativeReferences(root: string, workspace: string) {
  const found = spawnSync("git", ["grep", "-lzE", "--untracked", "codepuppy[-_]engine[-_]native", "--",
    "packages", workspace, ":(exclude,glob)**/*.test.ts"], { cwd: root, encoding: "utf8" })
  // 1 is git's way to say that nothing matched.
  assert(found.status === 0 || found.status === 1, "G9 cannot search for the engine-native module: " + found.stderr)
  return found.stdout.split("\0").filter(Boolean)
}

export function collectG9Violations(options: G9Options) {
  const violations: G9Violation[] = []
  const report: Report = (check, message) => violations.push({ check, message: "G9 " + check + ": " + message })
  const layers = new Map(Object.entries(options.policy.layers)
    .flatMap(([layer, names]) => names.map(name => [name, layer as Layer] as const)))
  checkSources(options, report)
  const classes = checkManifestClasses(options, layers, report)
  checkClosure(options, layers, report)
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

function checkRustSources({ policy, rustWorkspaces, files, nativeReferences }: G9Options, report: Report) {
  if (!rustWorkspaces.classes.engineNative.registered) {
    for (const file of nativeReferences) {
      report("actual-loader", file + " names " + NATIVE.candidatePackage + " while engineNative.registered=false: no loader is registered")
    }
  }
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

const PROVIDERS = ["anthropic", "google"] as const
/** Where each route sends its request. The endpoint of the verification answers 404 anywhere else. */
export const T12_ROUTES = {
  platform: "POST /v1/chat/completions",
  anthropic: "POST /v1/messages?beta=true",
  google: "POST /v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
  // The prefix is part of the address the user gave.
  custom: "POST /lab/v1/chat/completions",
} as const
/** The calls that left the SDK and reached the endpoint exactly once: the route of each and what it was answered with. */
const SINGLE_SENDS: Array<[path: string, route: string, answeredWith: number | null]> = [
  ["scenarios.platformGateway", T12_ROUTES.platform, 200],
  ...PROVIDERS.flatMap(provider => Object.entries({ explicitKey: 200, authNone: 200, status429: 429, status503: 503 })
    .map(([call, status]): [string, string, number] => ["scenarios.byok." + provider + "." + call, T12_ROUTES[provider], status])),
  ["scenarios.customEndpoint", T12_ROUTES.custom, 200],
  ["scenarios.cancellation.midStream", T12_ROUTES.custom, 200],
  ["scenarios.cancellation.beforeHeaders", T12_ROUTES.custom, null],
]
/** What else the receipt has to say, by its place. */
const FACTS: Record<string, unknown> = {
  schema: 1,
  task: "T12",
  "upstream.crate": SDK,
  "upstream.packagesOutsideUpstreamLock": 0,
  "transport.kind": "loopback-tcp",
  "transport.sendsToOtherHosts": 0,
  "scenarios.platformGateway.correlationIdOnTheWire": true,
  "scenarios.platformGateway.credentialOnTheWire": true,
  "scenarios.platformGateway.credentialBeforeRewrite": false,
  "scenarios.platformGateway.toolCalls.0.name": "get_weather",
  "scenarios.customEndpoint.credentialOnTheWire": true,
  "scenarios.cancellation.midStream.serverObservedDisconnectBeforeChunk2": true,
  "scenarios.cancellation.beforeHeaders.serverObservedDisconnectBeforeHeaders": true,
  "scenarios.reversal.outboundRequestsPerTurn": 1,
  "scenarios.reversal.duplicateTurnRequests": 0,
  "scenarios.reversal.nativeReferences": 0,
  ...Object.fromEntries(["midStream", "beforeHeaders"].flatMap(call =>
    ["leakedSockets", "leakedTasks"].map(key => ["scenarios.cancellation." + call + "." + key, 0]))),
  ...Object.fromEntries(PROVIDERS.flatMap(provider => {
    const at = "scenarios.byok." + provider
    return [
      [at + ".explicitKey.credentialOnTheWire", true], [at + ".explicitKey.ambientKeyOnTheWire", false],
      [at + ".authNone.credentialOnTheWire", false], [at + ".authNone.ambientKeyOnTheWire", false],
      // What the SDK made of the refusal, beside what the endpoint sent.
      [at + ".status429.status", 429], [at + ".status429.retryable", true], [at + ".status429.retryAfterMs", 1000],
      [at + ".status503.status", 503], [at + ".status503.retryable", true], [at + ".status503.retryAfterMs", null],
    ]
  })),
  // The observations that show the checks above can fail.
  "controls.wrongRoute.request": "POST /v1/chat/completions",
  "controls.wrongRoute.answeredWith": 404,
  "controls.wrongRoute.status": 404,
  "controls.wrongRoute.text": "",
  "controls.twoCalls.outboundRequests": 2,
  "controls.keyFromEnvironment.ambientKeyOnTheWire": true,
  "controls.heldWithoutCancel.serverObservedDisconnect": false,
}
const WITH_USAGE = ["scenarios.platformGateway", ...PROVIDERS.map(provider => "scenarios.byok." + provider + ".explicitKey"), "scenarios.customEndpoint"]

function checkEvidence({ policy, rustWorkspaces, evidence }: G9Options, report: Report) {
  const fail = (message: string) => report("t12-evidence", message)
  if (evidence.raw === undefined) return fail("there is no " + T12_EVIDENCE + "; run bun " + T12_HARNESS + "/verify-t12.ts")
  let receipt: unknown
  try {
    receipt = JSON.parse(evidence.raw)
  } catch (cause) {
    return fail(T12_EVIDENCE + " is no JSON: " + (cause as Error).message)
  }
  const at = (path: string) => path.split(".").reduce<unknown>((value, key) => (value as Record<string, unknown> | undefined)?.[key], receipt)
  const expect = (path: string, wanted: unknown) => {
    const actual = at(path)
    if (actual !== wanted) fail(path + " is " + JSON.stringify(actual) + ", not " + JSON.stringify(wanted))
  }

  expect("upstream.revision", policy.pins.opencode)
  for (const [path, route, answeredWith] of SINGLE_SENDS) {
    expect(path + ".outboundRequests", 1)
    expect(path + ".sdkSends", 1)
    expect(path + ".request", route)
    expect(path + ".answeredWith", answeredWith)
  }
  for (const [path, wanted] of Object.entries(FACTS)) expect(path, wanted)
  for (const path of WITH_USAGE) {
    const usage = at(path + ".usage") as Record<string, unknown> | undefined
    if (!["input", "output", "total"].every(key => Number.isInteger(usage?.[key]) && Number(usage?.[key]) > 0)) {
      fail(path + ".usage lacks input, output or total tokens")
    }
  }
  const deltas = at("scenarios.platformGateway.toolInputDeltas")
  if (!Number.isInteger(deltas) || Number(deltas) < 1) fail("scenarios.platformGateway.toolInputDeltas counts no part of a tool's input: " + JSON.stringify(deltas))
  if (!/^[0-9a-f]{40}$/.test(String(at("codepuppyRevision")))) fail("codepuppyRevision is no full commit id")

  // A receipt speaks for the harness that wrote it.
  const measured = at("harness") as Record<string, string> | undefined
  for (const file of new Set([...Object.keys(evidence.harness), ...Object.keys(measured ?? {})])) {
    if (evidence.harness[file] !== measured?.[file]) fail(file + " changed after the receipt was written; run bun " + T12_HARNESS + "/verify-t12.ts")
  }

  const registered = rustWorkspaces.classes.engineNative.registered
  if (at("scenarios.reversal.engineNativeRegistered") !== registered) {
    fail("the receipt was written with engineNative.registered=" + at("scenarios.reversal.engineNativeRegistered") + " and it is " + registered)
  }
  if (!registered && at("ac03Status") !== AC03_PENDING) {
    fail("ac03Status claims " + JSON.stringify(at("ac03Status")) + " while engineNative.registered=false: production still calls models through TypeScript, so it is " + AC03_PENDING)
  }

  const axes = at("capabilityInventory.axes") as Record<string, { today?: unknown; target?: unknown; open?: unknown }> | undefined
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
  if (at("capabilityInventory.switchAllowed") !== false && (open || !registered)) fail("the inventory allows a switch with open gaps (ADR-037#switch)")
  if (/\bsk-[a-z0-9]|Bearer (?!<redacted)/i.test(evidence.raw)) fail("the receipt contains a credential instead of <redacted>")
}

if (import.meta.main) {
  const { classes, desktop, sources } = checkG9(readG9Options())
  console.log("G9 Rust origins:", classes.desktop, "desktop,", classes.upstream, "upstream and", classes.engineNative, "engine-native manifests;",
    desktop, "desktop crates without an engine-only link,", sources, "sources without a model call or loader; T12 receipt", AC03_PENDING)
}
