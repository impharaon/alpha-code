import assert from "node:assert/strict"
import { posix } from "node:path"
import type baseline from "./baseline/architecture.json"

type Policy = typeof baseline
type Layer = keyof Policy["layers"]
type DependencyKind = "dependencies" | "build-dependencies" | "dev-dependencies"
type DependencyObject = {
  package?: string
  path?: string
  workspace?: boolean
  git?: string
  rev?: string
  branch?: string
  tag?: string
}
type DependencySpec = string | DependencyObject
type Dependencies = Record<string, DependencySpec>
type Group = {
  dependencies?: Dependencies
  "dev-dependencies"?: Dependencies
  "build-dependencies"?: Dependencies
}
type Manifest = Group & {
  package?: { name: string }
  workspace?: { dependencies?: Dependencies; members?: string[] }
  target?: Record<string, Group>
}
type Lockfile = {
  package?: Array<{ name?: string; dependencies?: string[] }>
}

const ALLOWED_EXTERNAL_RUST_ROOTS = ["packages/desktop/", "packages/process-daemon/"]
const CONTROLLED_PATH_LITERAL =
  /"(?:[^"\n]*[/\\])?(?:default\.dat|settings\.json|config\.jsonc|user-last-good(?:-automation)?\.jsonc|packages\.db|opencode\.db|runtime-snapshot\.json|governance-materialized\.json|capability-rules\.json|custom-providers\.json|chat-archive-cursor\.json|pending-runs\.json|write-locations\.json|workspaces\.json|sites\.json|passes\.jsonl|byok-keys\.json|auth\.json|pkce\.json|app\.json)"|"(?:credentials|state\/(?:engine|cloud|policy|fence|egress|automations|packages|ui))(?:[/\\][^"\n]*)?"/
const DIRECT_IO_PATH =
  /\b(?:std|tokio)\s*::\s*(?:fs|net|process)\b|\buse\s+(?:std|tokio)\s*::\s*\{[^}]*\b(?:fs|net|process)\b/
const OS_CFG_GUARD =
  /#\s*\[\s*cfg(?:_attr)?\s*\([^)]*\b(?:target_os|unix|windows|macos)\b|\bcfg!\s*\([^)]*\b(?:target_os|unix|windows|macos)\b|\bstd\s*::\s*os\s*::\s*(?:unix|windows|macos|fd)\b/
const AMBIENT_CLOCK_OR_ENV =
  /\b(?:SystemTime|Instant|Utc|Local)\s*::\s*now\s*\(|\bstd\s*::\s*env\s*::\s*(?:var|var_os|vars|current_dir|temp_dir|home_dir)\b|\bhome_dir\s*\(/
const UNSAFE_CODE_GUARD =
  /#\s*!?\s*\[\s*allow\s*\([^)]*\bunsafe_code\b|\bunsafe\s+(?:fn|impl|trait|mod|extern|\{)/
const PANIC_OR_UNWRAP_GUARD =
  /\.\s*(?:unwrap|unwrap_err|unwrap_unchecked|expect)\s*\(|\b(?:panic|todo|unimplemented)!\s*[\(\[\{]/
const UNTYPED_JSON_VALUE =
  /\bserde_json\s*::\s*Value\b|\bValue\s*::\s*(?:Null|Bool|Number|String|Array|Object)\b/
const UNREDACTED_SECRET_FIELD =
  /\b(?:pub(?:\([^)]*\))?\s+)?[a-z0-9_]*(?:password|secret|api_key|access_token|refresh_token|id_token|cookie|bearer_token|private_key)\s*:\s*(?:Option\s*<\s*)?(?:String|&(?:'[a-z_]+\s+)?str|Vec\s*<\s*u8\s*>)\b/i

export function checkPolicy(policy: Policy, contracts: Record<string, { writer: string }>) {
  const layers = new Map<string, Layer>()
  for (const key of Object.keys(policy.layers) as Layer[]) {
    for (const name of policy.layers[key]) {
      assert(!layers.has(name), "G4 duplicate module " + name)
      layers.set(name, key)
    }
  }
  assert.deepEqual(policy.layers.contract, ["codepuppy-contracts"], "G4 missing zero-IO contract crate")
  const visited = new Set<Layer>()
  function visit(layer: Layer, stack: Layer[]) {
    if (visited.has(layer)) return
    assert(!stack.includes(layer), "G4 cycle " + [...stack, layer].join(" -> "))
    const next = policy.allowed_layer_edges[layer] as Layer[]
    assert(next && policy.layers[layer].length, "G4 missing layer " + layer)
    for (const child of next) visit(child, [...stack, layer])
    visited.add(layer)
  }
  visit("application", [])
  assert.equal(visited.size, 6, "G4 missing layer")
  assert.deepEqual(policy.allowed_layer_edges.contract, [], "G4 contract isolation")
  assert.deepEqual(policy.allowed_layer_edges.ui, ["contract"], "G4 UI isolation")
  assert.deepEqual(policy.allowed_layer_edges.domain, ["contract"], "G4 domain isolation")
  assert.deepEqual([...policy.allowed_layer_edges.feature].sort(), ["contract", "ui"], "G4 feature isolation")
  assert.deepEqual([...policy.allowed_layer_edges.adapter].sort(), ["contract", "domain"], "G4 adapter isolation")

  const adapterEdges: Record<string, string[]> = policy.allowed_adapter_edges
  assert.deepEqual(Object.keys(adapterEdges).sort(), [...policy.layers.adapter].sort(), "G4 adapter edge map mismatch")
  const visitedAdapters = new Set<string>()
  function visitAdapter(adapter: string, stack: string[]) {
    if (visitedAdapters.has(adapter)) return
    assert(!stack.includes(adapter), "G4 cycle " + [...stack, adapter].join(" -> "))
    for (const child of adapterEdges[adapter] ?? []) {
      assert(layers.get(child) === "adapter" && child !== adapter, "G4 invalid adapter edge " + adapter + " -> " + child)
      visitAdapter(child, [...stack, adapter])
    }
    visitedAdapters.add(adapter)
  }
  for (const adapter of policy.layers.adapter) visitAdapter(adapter, [])

  for (const name of policy.first_slice) assert(layers.has(name), "G4 unknown module " + name)
  assert.equal(new Set(policy.first_slice.map(name => layers.get(name))).size, 6, "G4 incomplete first slice")
  assert(policy.primitives.length >= 8, "G3 missing foundational primitives")
  assert(Object.keys(policy.entities).length >= 16, "G3 missing operable entity groups")

  const writers: Record<string, string> = policy.writers
  const resources = policy.configuration.resources
  assert.equal(writers[resources.settings.writer], "codepuppy-settings", "G1 preference owner")
  assert.equal(writers[resources.config.writer], "codepuppy-settings", "G1 capability edits")
  assert.equal(writers[resources.engineConfig.writer], "codepuppy-engine", "G1 projection owner")
  assert.equal(writers[resources.packagesDb.writer], "codepuppy-extensions", "G1 packages ledger owner")
  assert.equal(resources.engineConfig.mode, "derived", "G1 engine input must be derived")
  assert(new Set(resources.engineConfig.purposes).size >= 2, "G1 shared engine projection")
  assert.equal(contracts.UserSettingsV1.writer, resources.settings.writer, "G1 document owner")
  assert.equal(contracts.SettingsWriteResult.writer, resources.settings.writer, "G1 submission owner")

  const layoutOwners: Record<string, { kind: string; writer?: string }> = policy.configuration.layoutOwners
  assert.equal(Object.keys(layoutOwners).length, 68, "G1 incomplete LAYER_LAYOUT ownership")
  assert.equal(layoutOwners.ui?.kind, "retired-in-native", "G1 state/ui bypass must stay retired")
  assert.equal(layoutOwners.chatArchiveCursor?.kind, "relocated-to-state-cloud", "G1 archive cursor must live in state/cloud")
  for (const [key, spec] of Object.entries(layoutOwners)) {
    if (spec.writer) assert(Object.hasOwn(writers, spec.writer), "G1 unknown layout writer " + key)
  }
  for (const staticName of policy.configuration.staticContracts) {
    assert(Object.hasOwn(contracts, staticName), "G1 missing static config contract " + staticName)
  }

  const decisions = policy.authority
  assert.equal(decisions.boundaries.length, 10, "G2 expected 10 sole-authority boundaries")
  for (const row of decisions.boundaries) {
    assert(decisions.opencode.includes(row.opencode) && Object.hasOwn(writers, row.codepuppy),
      "G2 unmapped sole-authority boundary " + row.capability)
  }
  for (const key of Object.keys(decisions.codepuppyBindings)) {
    assert(Object.hasOwn(writers, key), "G2 unbound desktop authority " + key)
  }
  for (const key of Object.keys(decisions.engineExtensionBindings)) {
    assert(Object.hasOwn(writers, key), "G2 unbound engine-extension authority " + key)
  }
  const boundRegistryIds = [
    ...Object.values(decisions.codepuppyBindings).flat(),
    ...Object.values(decisions.engineExtensionBindings).flat(),
  ]
  const names = [
    ...Object.keys(writers),
    ...decisions.opencode,
    ...decisions.platform,
    ...boundRegistryIds,
  ]
  const seen = new Set<string>()
  for (const name of names) {
    assert(!seen.has(name), "G2 overlapping authority " + name)
    seen.add(name)
  }
  assert.equal(boundRegistryIds.length, 88, "G2 expected all 88 active authority decisions bound")
  for (const [key, name] of Object.entries(writers)) {
    const layer = layers.get(name)
    assert(layer && layer !== "feature" && layer !== "ui" && layer !== "contract",
      "G2 invalid writer " + key + " -> " + name)
  }
  for (const [name, contract] of Object.entries(contracts)) {
    assert(Object.hasOwn(writers, contract.writer), "G3 unowned contract " + name)
  }

  const dependencies: Record<string, string[]> = policy.direct_external_candidates
  for (const [name, deps] of Object.entries(dependencies)) {
    assert(layers.get(name) === "ui" || layers.get(name) === "adapter", "G4 external dependency in " + name)
    for (const dep of deps) assert(!policy.engine_process_only.includes(dep), "G4 engine-only library " + dep)
  }
  for (const dep of dependencies["codepuppy-ui"] ?? []) {
    assert(!policy.forbidden_ui_closure.includes(dep), "G4 D2 forbidden UI library " + dep)
  }
  for (const dep of policy.contract_allowed_external_crates) {
    assert(!policy.io_only_external_crates.includes(dep), "G4 D1 IO crate allowed in contract layer " + dep)
  }

  const controlled = new Set(Object.values(dependencies).flat())
  const domains: Record<string, string[]> = policy.adapter_domains
  function checkEdge(from: string, to: string, file: string, kind: DependencyKind = "dependencies") {
    const src = layers.get(from)
    const dst = layers.get(to)
    const reason = "G4 " + file + ": " + from + " -> " + to
    assert(src && !policy.engine_process_only.includes(to), reason)
    if (!dst) {
      if (src === "ui" || src === "feature") {
        assert(!policy.forbidden_ui_closure.includes(to), "G4 D2 " + file + ": " + from + " -> " + to)
      }
      if (policy.io_only_external_crates.includes(to)) {
        assert(src === "adapter", "G4 R5 " + file + ": IO library " + to + " restricted to adapter layer")
      }
      if (src === "contract" && kind !== "dev-dependencies") {
        assert(policy.contract_allowed_external_crates.includes(to),
          "G4 D1 " + file + ": zero-IO contract crate cannot depend on " + to)
      }
      if (controlled.has(to) || /^(?:rune(?:-|$)|opencode-|codepuppy-|feature-)/.test(to)) {
        assert(dependencies[from]?.includes(to), reason)
      }
      return
    }
    if (src === "adapter" && dst === "adapter") {
      assert(adapterEdges[from]?.includes(to), reason)
      return
    }
    assert(policy.allowed_layer_edges[src].some(layer => layer === dst), reason)
    if (src === "adapter" && dst === "domain") {
      assert(domains[from]?.includes(to.replace(/^codepuppy-/, "")), reason)
    }
  }
  return { policy, layers, checkEdge }
}

export function checkRepoManifestLocations(
  entries: Array<{ file: string; raw: string }>,
  workspace: string,
  layers: Map<string, Layer>,
) {
  for (const entry of entries) {
    if (!entry.file || entry.file === workspace + "/Cargo.toml" || entry.file.startsWith(workspace + "/")) continue
    const cargo = Bun.TOML.parse(entry.raw) as { package?: { name?: string } }
    const pkgName = cargo.package?.name ?? ""
    assert(!layers.has(pkgName) && !/^(?:codepuppy-|feature-)/.test(pkgName),
      "G4 native package outside " + workspace + ": " + entry.file)
    assert(ALLOWED_EXTERNAL_RUST_ROOTS.some(prefix => entry.file.startsWith(prefix)),
      "G4 unregistered Cargo manifest outside " + workspace + ": " + entry.file)
  }
}

export function checkManifests(files: Map<string, string>, rules: ReturnType<typeof checkPolicy>) {
  const manifests = new Map<string, Manifest>()
  for (const [file, raw] of files) {
    if (file === "Cargo.toml" || file.endsWith("/Cargo.toml")) manifests.set(file, Bun.TOML.parse(raw) as Manifest)
  }
  const root = manifests.get("Cargo.toml")
  assert(root?.workspace && !root.package, "G4 expected a virtual workspace in codepuppy-desktop/Cargo.toml")
  for (const [alias, spec] of Object.entries(root.workspace.dependencies ?? {})) {
    const to = typeof spec === "string" ? alias : spec.package ?? alias
    assert(!rules.policy.engine_process_only.includes(to), "G4 Cargo.toml workspace.dependencies." + alias)
    checkRunePin(to, spec, "Cargo.toml workspace.dependencies." + alias, rules.policy.pins)
  }
  const members = root.workspace.members?.map(pattern => new Bun.Glob(pattern.replace(/\/$/, "")))
  for (const [file, manifest] of manifests) {
    if (file === "Cargo.toml") continue
    const from = manifest.package?.name
    const path = posix.dirname(file)
    const layer = from && rules.layers.get(from)
    assert(from && layer, "G4 unregistered member " + file + " " + from)
    const expected = layer === "application" ? "apps/desktop"
      : layer === "feature" ? "features/" + from.replace(/^feature-/, "") : "crates/" + from
    assert(path === expected && members?.some(pattern => pattern.match(path)), "G4 invalid member location " + file)
    for (const group of [manifest, ...Object.values(manifest.target ?? {})]) {
      for (const kind of ["dependencies", "build-dependencies", "dev-dependencies"] as const) {
        for (const [alias, declared] of Object.entries(group[kind] ?? {})) {
          const inherited = typeof declared === "object" && Boolean(declared.workspace)
          assert(!(inherited && typeof declared === "object" && declared.package),
            "G4 workspace dependency cannot rename package " + file + " " + alias)
          const dep = inherited ? root.workspace.dependencies?.[alias] : declared
          assert(dep, "G4 missing workspace dependency " + file + " " + alias)
          const to = typeof dep === "string" ? alias : dep.package ?? alias
          const location = file + " " + kind + "." + alias
          checkRunePin(to, dep, location, rules.policy.pins)
          rules.checkEdge(from, to, location, kind)
          if (rules.layers.has(to)) {
            assert(typeof dep === "object" && dep.path, "G4 expected a local path for " + to)
            const target = posix.join(inherited ? "." : path, dep.path, "Cargo.toml")
            assert(!posix.isAbsolute(dep.path) && manifests.get(target)?.package?.name === to,
              "G4 path does not match package " + file + " -> " + to)
          }
        }
      }
    }
  }

  checkLockfileClosures(files.get("Cargo.lock"), rules)

  for (const [file, raw] of files) {
    if (!file.endsWith(".rs")) continue
    if (file.startsWith("tests/")) continue
    const owner = [...manifests.keys()].find(key => file.startsWith(posix.dirname(key) + "/"))
    assert(owner, "G4 source outside declared package " + file)
    const pkg = manifests.get(owner)?.package?.name
    const layer = pkg ? rules.layers.get(pkg) : undefined
    assert(pkg && layer, "G4 unregistered package source " + file)
    checkRustSource(file, raw, pkg, layer, rules.policy)
  }
}

function checkRunePin(to: string, spec: DependencySpec, where: string, pins: Policy["pins"]) {
  if (typeof spec !== "object") return
  const touchesRune = /^rune(?:-|$)/.test(to) || Boolean(spec.git?.includes("anomalyco/rune"))
  if (!touchesRune) return
  if (!spec.git && !spec.rev && !spec.branch && !spec.tag) return
  assert(
    spec.git?.replace(/\.git$/, "") === pins.runeGit && spec.rev === pins.rune && !spec.branch && !spec.tag,
    "G4 E5 " + where + ": Rune git dependency must pin " + pins.runeGit + " @ " + pins.rune,
  )
}

function checkLockfileClosures(lockRaw: string | undefined, rules: ReturnType<typeof checkPolicy>) {
  if (lockRaw === undefined) return
  const lock = Bun.TOML.parse(lockRaw) as Lockfile
  assert(Array.isArray(lock.package), "G4 invalid Cargo.lock format")
  const graph = new Map<string, Set<string>>()
  for (const pkg of lock.package) {
    assert(pkg.name, "G4 unnamed package in Cargo.lock")
    const edges = graph.get(pkg.name) ?? new Set<string>()
    for (const entry of pkg.dependencies ?? []) {
      const target = entry.trim().split(/\s+/)[0]
      if (target) edges.add(target)
    }
    graph.set(pkg.name, edges)
  }
  const forbiddenUi = new Set([...rules.policy.forbidden_ui_closure, ...rules.policy.engine_process_only])
  for (const [pkgName, layer] of rules.layers) {
    if ((layer === "ui" || layer === "feature") && graph.has(pkgName)) {
      for (const reached of reachablePackages(graph, pkgName)) {
        assert(!forbiddenUi.has(reached), "G4 D2 Cargo.lock: " + pkgName + " transitively depends on " + reached)
      }
    }
  }
  const forbiddenContract = new Set([...rules.policy.io_only_external_crates, ...rules.policy.engine_process_only])
  if (graph.has("codepuppy-contracts")) {
    for (const reached of reachablePackages(graph, "codepuppy-contracts")) {
      assert(!forbiddenContract.has(reached),
        "G4 D1 Cargo.lock: codepuppy-contracts transitively depends on " + reached)
    }
  }
}

function reachablePackages(graph: Map<string, Set<string>>, start: string) {
  const seen = new Set<string>()
  const queue = [...(graph.get(start) ?? [])]
  for (const item of queue) {
    if (seen.has(item)) continue
    seen.add(item)
    for (const next of graph.get(item) ?? []) {
      if (!seen.has(next)) queue.push(next)
    }
  }
  return seen
}

function stripRustComments(source: string) {
  return source.replace(
    /(r(#*)"[\s\S]*?"\2|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'|\/\/[^\n]*|\/\*[\s\S]*?\*\/)/g,
    match => (match.startsWith("/") ? " " : match),
  )
}

function stripCfgTestItems(cleaned: string, file: string): string {
  const match = /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/.exec(cleaned)
  if (!match) return cleaned
  const end = findCfgItemEnd(cleaned, match.index + match[0].length, file)
  return stripCfgTestItems(cleaned.slice(0, match.index) + " " + cleaned.slice(end), file)
}

function findCfgItemEnd(cleaned: string, start: number, file: string) {
  const tokenRe = /(r(#*)"[\s\S]*?"\2|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'|[{}]|;)/g
  tokenRe.lastIndex = start
  const state = { depth: 0, entered: false }
  for (const token of matchTokens(tokenRe, cleaned)) {
    if (token.text === ";" && !state.entered) return token.end
    if (token.text === "{") {
      state.depth += 1
      state.entered = true
    }
    if (token.text === "}" && state.entered) {
      state.depth -= 1
      if (state.depth === 0) return token.end
    }
  }
  assert.fail("G4 unclosed #[cfg(test)] item in " + file)
}

function matchTokens(regex: RegExp, text: string) {
  const out: Array<{ text: string; end: number }> = []
  for (const hit of text.slice(regex.lastIndex).matchAll(new RegExp(regex.source, "g"))) {
    out.push({ text: hit[0], end: regex.lastIndex + (hit.index ?? 0) + hit[0].length })
  }
  return out
}

function checkRustSource(file: string, raw: string, pkg: string, layer: Layer, policy: Policy) {
  const cleaned = stripRustComments(raw)
  const dedicatedTest = /(?:^|\/)tests\.rs$|_test\.rs$|\/tests\//.test(file)
  const prod = dedicatedTest ? "" : stripCfgTestItems(cleaned, file)

  if (pkg !== "codepuppy-storage") {
    assert(!CONTROLLED_PATH_LITERAL.test(prod),
      "G1 " + file + ": use codepuppy-storage layout instead of a hardcoded persistent path")
  }
  if (pkg !== "codepuppy-platform") {
    assert(!OS_CFG_GUARD.test(cleaned),
      "G4 E5 " + file + ": OS-conditional compilation belongs exclusively to codepuppy-platform")
  }
  if (layer === "contract" || layer === "ui" || layer === "feature" || layer === "domain") {
    assert(!DIRECT_IO_PATH.test(cleaned),
      "G4 R5 " + file + ": direct fs/net/process IO is restricted to adapter crates")
    assert(!UNSAFE_CODE_GUARD.test(cleaned),
      "G4 R5 " + file + ": unsafe code is forbidden in non-adapter crates")
    assert(!PANIC_OR_UNWRAP_GUARD.test(prod),
      "G4 R5 " + file + ": unwrap/expect/panic are forbidden in non-adapter production code")
  }
  if (layer === "contract" || layer === "domain") {
    assert(!AMBIENT_CLOCK_OR_ENV.test(cleaned),
      "G4 E6 " + file + ": inject ClockPort and DataRootLayout instead of ambient clock or host env")
  }
  if (pkg === "codepuppy-contracts") {
    assert(!UNTYPED_JSON_VALUE.test(prod),
      "G3 R1 " + file + ": codepuppy-contracts forbids untyped serde_json::Value payloads")
    assert(!UNREDACTED_SECRET_FIELD.test(prod),
      "G3 E3 " + file + ": secret fields in codepuppy-contracts must use Redacted<T>")
  }
  if (layer === "ui" || layer === "feature") {
    for (const banned of policy.brand_banned_literals) {
      assert(!prod.includes(banned), "G2 E4 " + file + ": forbidden upstream brand or billing literal " + banned)
    }
  }
}
