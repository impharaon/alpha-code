import assert from "node:assert/strict"
import { existsSync, readdirSync, readFileSync } from "node:fs"
import { join, posix } from "node:path"
import { layoutPaths } from "../../packages/ext/host/main/user-data-layout"
import type baseline from "./baseline/architecture.json"
import { nativeModuleProblems, type NativeModule } from "./engine-native"
import type { RustWorkspaces, UpstreamInventory } from "./upstream-inventory"

export { checkG5, collectG5Violations } from "./g5"

export type Policy = typeof baseline
export type Layer = keyof Policy["layers"]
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
type LockPackage = {
  name?: string
  version?: string
  source?: string
  dependencies?: string[]
}
type Lockfile = {
  package?: LockPackage[]
}
export type RustToken = {
  kind: "ident" | "string" | "punct"
  text: string
  value: string
  /** Byte offset of the token in its source, for file:line evidence. */
  offset?: number
}

const LIVE_LAYOUT_ENTRIES = Object.entries(layoutPaths("")).map(([key, rel]) => [key, rel.slice(1)] as const)
const LAYOUT_REL_PATHS = new Set<string>([
  ...LIVE_LAYOUT_ENTRIES.map(([, rel]) => rel),
  "state/cloud",
  "state/cloud/pending-runs.json",
  "state/cloud/chat-archive-cursor.json",
])
const CONTROLLED_FILE_BASENAMES = new Set<string>([
  "default.dat",
  "user-last-good-automation.jsonc",
  "opencode.db",
  "pending-runs.json",
  ...LIVE_LAYOUT_ENTRIES.map(([, rel]) => posix.basename(rel)).filter(base => /\.[a-z0-9]+$/i.test(base)),
])
const OS_CFG_IDENTS = new Set(["target_os", "target_family", "unix", "windows", "macos", "linux", "ios"])
const SECRET_FIELD_NAME =
  /(?:^|_)(?:password|secret|api_key|apikey|access_token|refresh_token|id_token|cookie|bearer_token|private_key|client_secret)(?:$|_)/i
const RAW_SECRET_CARRIERS = new Set(["String", "str", "Vec", "Box", "Cow", "OsString", "CString", "Bytes"])
const ITEM_KEYWORDS = new Set([
  "mod",
  "use",
  "fn",
  "struct",
  "enum",
  "union",
  "trait",
  "impl",
  "type",
  "const",
  "static",
  "macro_rules",
  "extern",
])
const ENV_FORBIDDEN_ITEMS = new Set([
  "var",
  "var_os",
  "vars",
  "vars_os",
  "current_dir",
  "temp_dir",
  "home_dir",
  "set_var",
  "remove_var",
])
const CLOCK_TYPES = new Set(["SystemTime", "Instant", "Utc", "Local"])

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
  // U-28: interactive and unattended sessions share the single primary engine and its one projection.
  assert.deepEqual(resources.engineConfig.purposes, ["interactive"], "G1 single primary engine projection")
  assert.equal(contracts.UserSettingsV1.writer, resources.settings.writer, "G1 document owner")
  assert.equal(contracts.SettingsWriteResult.writer, resources.settings.writer, "G1 submission owner")

  const layoutOwners: Record<string, { kind: string; writer?: string; path?: string; nativeOnly?: boolean }> = policy.configuration.layoutOwners
  const sharedKeys = Object.entries(layoutOwners).filter(([, s]) => !s.nativeOnly).map(([k]) => k).sort()
  assert.deepEqual(
    sharedKeys,
    LIVE_LAYOUT_ENTRIES.map(([key]) => key).sort(),
    "G1 LAYER_LAYOUT keys drifted from policy layoutOwners",
  )
  assert.equal(layoutOwners.ui?.kind, "retired-in-native", "G1 state/ui bypass must stay retired")
  assert.equal(layoutOwners.chatArchiveCursor?.kind, "relocated-to-state-cloud", "G1 archive cursor must live in state/cloud")
  const seenNativePaths = new Set<string>()
  for (const [key, spec] of Object.entries(layoutOwners)) {
    if (spec.writer) assert(Object.hasOwn(writers, spec.writer), "G1 unknown layout writer " + key)
    if (spec.nativeOnly === undefined) continue
    assert.equal(spec.nativeOnly, true, "G1 nativeOnly must be true when present on " + key)
    assert(typeof spec.path === "string" && spec.path && !spec.path.startsWith("/") && !spec.path.split("/").includes(".."),
      "G1 invalid nativeOnly path on " + key)
    assert(!seenNativePaths.has(spec.path), "G1 duplicate nativeOnly path " + spec.path)
    seenNativePaths.add(spec.path)
    if (spec.kind !== "directory") assert(spec.writer, "G1 nativeOnly entry missing writer " + key)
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
      if (src === "ui" && kind !== "dev-dependencies") {
        assert(dependencies["codepuppy-ui"]?.includes(to),
          "G4 D2 " + file + ": codepuppy-ui production dependencies are restricted to approved Rune crates (" + to + ")")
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

/** Every Rust manifest outside the desktop workspace and how it was classified (ADR-061). */
export type ManifestSources = {
  inventory: UpstreamInventory
  rustWorkspaces: RustWorkspaces
  /** Who owns and who loads the engine-native module; without it no manifest of one passes. */
  native?: NativeModule
}

// Classifies each manifest outside codepuppy-desktop by its exact (path, package) pair against the inventory of the
// pinned upstream tree. A path prefix is never enough: an unknown manifest, a renamed upstream package, an upstream
// name at another path, an escaped desktop member and any engine-native candidate before registration fail closed.
export function checkRepoManifestLocations(
  entries: Array<{ file: string; raw: string }>,
  workspace: string,
  layers: Map<string, Layer>,
  sources: ManifestSources,
) {
  const { inventory, rustWorkspaces } = sources
  const native = rustWorkspaces.classes.engineNative
  const pinned = inventory.source + "@" + inventory.revision
  const byPath = new Map(inventory.manifests.map(manifest => [manifest.path, manifest]))
  const byPackage = new Map<string, string[]>()
  for (const manifest of inventory.manifests) {
    if (manifest.package) byPackage.set(manifest.package, [...(byPackage.get(manifest.package) ?? []), manifest.path])
  }
  for (const entry of entries) {
    if (!entry.file || entry.file === workspace + "/Cargo.toml" || entry.file.startsWith(workspace + "/")) continue
    const cargo = Bun.TOML.parse(entry.raw) as { package?: { name?: string } }
    const pkgName = cargo.package?.name ?? ""
    const label = entry.file + " (" + (pkgName ? "package " + pkgName : "virtual workspace") + ")"
    if (pkgName === native.candidatePackage || entry.file === native.candidateManifest) {
      assert(native.registered,
        "G4 engine-native candidate " + label + " is not registered: rust-workspaces.json engineNative.registered=false" +
          " grants no exemption before the T07 registration")
      assert(pkgName === native.candidatePackage && entry.file === native.candidateManifest,
        "G4 engine-native candidate " + label + " does not match the registered pair " + native.candidatePackage +
          " @ " + native.candidateManifest)
      assert(sources.native, "G4 engine-native candidate " + label + ": registration also requires the " + native.loader +
        " loader and " + native.ownershipCheck + " self-ownership checks, and nothing was read for them")
      assert(!byPath.has(entry.file) && !byPackage.has(pkgName),
        "G4 engine-native candidate " + label + " is of the pinned upstream " + pinned + ", not of ours")
      const problems = nativeModuleProblems(sources.native)
      assert(problems.length === 0,
        "G4 engine-native candidate " + label + ":\n" + problems.map(problem => "  " + problem.message).join("\n"))
      continue
    }
    assert(!layers.has(pkgName) && !/^(?:codepuppy-|feature-)/.test(pkgName),
      "G4 native package outside " + workspace + ": " + label + " is an escaped desktop member")
    const upstream = byPath.get(entry.file)
    if (upstream) {
      assert.equal(pkgName || null, upstream.package,
        "G4 upstream impersonation: " + label + " but pinned " + pinned + " declares " +
          (upstream.package ? "package " + upstream.package : "a virtual workspace") + " there")
      continue
    }
    const homes = pkgName ? byPackage.get(pkgName) : undefined
    assert(!homes,
      "G4 upstream impersonation: " + label + " reuses an upstream package name that pinned " + pinned +
        " places at " + homes?.join(", "))
    assert.fail("G4 unregistered Cargo manifest outside " + workspace + ": " + label +
      " is not in the pinned upstream inventory " + pinned)
  }
}

// The gate and its tests read the same inputs: every Cargo manifest, lockfile and Rust source outside target/.
// Top-level entries are enumerated first so the build output under target/ (thousands of generated files) is
// never walked; every other entry, hidden ones included, is scanned exactly as a whole-tree glob would.
const WORKSPACE_SOURCE_FILE = new Bun.Glob("{Cargo.toml,Cargo.lock,*.rs}")

export function readWorkspaceSources(workspace: string) {
  const files = new Map<string, string>()
  if (!existsSync(workspace)) return files
  for (const entry of readdirSync(workspace, { withFileTypes: true })) {
    if (entry.name === "target") continue
    if (entry.isDirectory()) {
      const pattern = entry.name + "/**/{Cargo.toml,Cargo.lock,*.rs}"
      for (const file of new Bun.Glob(pattern).scanSync({ cwd: workspace, dot: true })) {
        files.set(file, readFileSync(join(workspace, file), "utf8"))
      }
    } else if (WORKSPACE_SOURCE_FILE.match(entry.name)) {
      files.set(entry.name, readFileSync(join(workspace, entry.name), "utf8"))
    }
  }
  return files
}

export function checkManifests(
  files: Map<string, string>,
  rules: ReturnType<typeof checkPolicy>,
  options?: { requireCompleteWorkspace?: boolean },
) {
  const manifests = new Map<string, Manifest>()
  for (const [file, raw] of files) {
    if (file === "Cargo.toml" || file.endsWith("/Cargo.toml")) manifests.set(file, Bun.TOML.parse(raw) as Manifest)
  }
  const root = manifests.get("Cargo.toml")
  assert(root?.workspace && !root.package, "G4 expected a virtual workspace in codepuppy-desktop/Cargo.toml")
  if (options?.requireCompleteWorkspace) {
    // Checked before edges so a partial tree names every absent crate instead of the first dangling path.
    const named = new Set([...manifests.values()].map(manifest => manifest.package?.name))
    const missing = [...rules.layers.keys()].filter(name => !named.has(name))
    assert(missing.length === 0, "G4 incomplete workspace: missing " + missing.join(", "))
    // A manifest alone is not a crate: every member must carry its entry source, non-empty.
    for (const [file, manifest] of manifests) {
      const name = manifest.package?.name
      if (file === "Cargo.toml" || !name || !rules.layers.has(name)) continue
      const dir = posix.dirname(file)
      const entries = rules.layers.get(name) === "application"
        ? [dir + "/src/main.rs", dir + "/src/lib.rs"]
        : [dir + "/src/lib.rs"]
      assert(entries.some(entry => (files.get(entry) ?? "").trim().length > 0),
        "G4 missing crate entry source " + entries.join(" or "))
    }
  }
  for (const [alias, spec] of Object.entries(root.workspace.dependencies ?? {})) {
    const to = typeof spec === "string" ? alias : spec.package ?? alias
    assert(!rules.policy.engine_process_only.includes(to), "G4 Cargo.toml workspace.dependencies." + alias)
    checkRunePin(to, spec, "Cargo.toml workspace.dependencies." + alias, rules.policy.pins)
  }
  const members = root.workspace.members?.map(pattern => new Bun.Glob(pattern.replace(/\/$/, "")))
  const declaredPackages = new Set<string>()
  for (const [file, manifest] of manifests) {
    if (file === "Cargo.toml") continue
    const from = manifest.package?.name
    const path = posix.dirname(file)
    const layer = from && rules.layers.get(from)
    assert(from && layer, "G4 unregistered member " + file + " " + from)
    declaredPackages.add(from)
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

  checkLockfileClosures(files.get("Cargo.lock"), declaredPackages, rules)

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
  if (files.has("crates/codepuppy-storage/src/layout.rs")) checkNativeLayoutOwners(files, rules.policy)
}

/** What makes or changes a file. */
const WRITES = new Map([
  ["DocumentFile", ["new"]],
  ["WholeDocument", ["new"]],
  ["OpenOptions", ["new"]],
  ["File", ["create", "create_new", "options"]],
  ["fs", ["write", "rename", "copy"]],
  ["Connection", ["open", "open_with_flags"]],
])

/**
 * Verifies every `nativeOnly` layout entry in `architecture.json` against `layout.rs` and its single writer store, and
 * that no other entry with an owner has a second one: its owner is one, also inside the storage crate. A store that is
 * handed its path from outside is not seen here.
 */
export function checkNativeLayoutOwners(files: Map<string, string>, policy: Policy) {
  const layoutOwners = policy.configuration.layoutOwners as Record<string, { kind: string; writer?: string; path?: string; nativeOnly?: boolean }>
  const nativeEntries = Object.entries(layoutOwners).filter(([, spec]) => spec.nativeOnly)
  if (!nativeEntries.length) return
  const layoutFile = "crates/codepuppy-storage/src/layout.rs"
  const layoutRaw = files.get(layoutFile)
  assert(layoutRaw, "G1 nativeOnly layout verification requires " + layoutFile)
  const layoutToks = stripCfgTestTokens(lexRust(layoutRaw, layoutFile), layoutFile)
  const layoutKeyRel = new Map<string, string>()
  const cloudFileRel = new Map<string, string>()
  const layoutDirs = new Set<string>()
  const strConsts = (toks: RustToken[]) => {
    const out = new Map<string, string>()
    for (let i = 0; i < toks.length - 6; i += 1) {
      if (toks[i]!.value === "const" && toks[i + 1]!.kind === "ident" && toks[i + 2]!.value === ":") {
        const eq = toks.findIndex((t, j) => j > i + 2 && j < i + 10 && t.value === "=")
        if (eq !== -1 && toks[eq + 1]?.kind === "string") out.set(toks[i + 1]!.value, toks[eq + 1]!.value)
      }
    }
    return out
  }
  for (const val of strConsts(layoutToks).values()) layoutDirs.add(val)
  for (let i = 0; i < layoutToks.length - 5; i += 1) {
    if (layoutToks[i + 1]!.value === "::" && layoutToks[i + 2]!.kind === "ident" && layoutToks[i + 3]!.value === "=" && layoutToks[i + 4]!.value === ">" && layoutToks[i + 5]?.kind === "string") {
      if (layoutToks[i]!.value === "LayoutKey") { layoutKeyRel.set(layoutToks[i + 2]!.value, layoutToks[i + 5]!.value); layoutDirs.add(layoutToks[i + 5]!.value) }
      if (layoutToks[i]!.value === "CloudStateFile") cloudFileRel.set(layoutToks[i + 2]!.value, layoutToks[i + 5]!.value)
    }
  }
  const writersByPath = new Map<string, Set<string>>()
  const writersByKey = new Map<string, Set<string>>()
  for (const [file, raw] of files) {
    if (!file.startsWith("crates/codepuppy-storage/src/") || !file.endsWith(".rs") || /(?:^|\/)tests\.rs$|_test\.rs$|\/tests\//.test(file)) continue
    const toks = stripCfgTestTokens(lexRust(raw, file), file)
    const consts = strConsts(toks)
    const hasWrite = toks.some((t, i) => t.value === "write_durable" || (toks[i + 1]?.value === "::" && WRITES.get(t.value)?.includes(toks[i + 2]?.value ?? "")))
    if (!hasWrite) continue
    const record = (p: string | undefined) => { if (p) writersByPath.set(p, (writersByPath.get(p) ?? new Set()).add(file)) }
    for (let i = 0; i < toks.length - 4; i += 1) {
      if (toks[i]!.value === "LayoutKey" && toks[i + 1]!.value === "::" && toks[i + 2]!.kind === "ident") {
        const key = toks[i + 2]!.value
        writersByKey.set(key, (writersByKey.get(key) ?? new Set()).add(file))
      }
      if (toks[i]!.value === "cloud_state_path" && toks[i + 1]!.value === "(") {
        let specific: string | undefined
        for (let j = i + 2; j < Math.min(toks.length - 2, i + 12); j += 1) {
          if (toks[j]!.value === "CloudStateFile" && toks[j + 1]!.value === "::" && toks[j + 2]!.kind === "ident") { specific = cloudFileRel.get(toks[j + 2]!.value); break }
        }
        if (specific) record(specific)
        else for (const p of cloudFileRel.values()) record(p)
      }
      if (toks[i]!.value === "LayoutKey" && toks[i + 1]!.value === "::" && toks[i + 2]!.kind === "ident" && toks[i + 3]!.value === ")" && toks[i + 4]!.value === "." && toks[i + 5]?.value === "join" && toks[i + 6]?.value === "(") {
        const base = layoutKeyRel.get(toks[i + 2]!.value)
        const arg = toks[i + 7]
        const seg = arg?.kind === "string" ? arg.value : arg?.kind === "ident" ? consts.get(arg.value) : undefined
        if (base && seg) record(`${base}/${seg}`)
      }
    }
  }
  for (const [key, spec] of nativeEntries) {
    const p = spec.path!
    if (spec.kind === "directory") {
      assert(layoutDirs.has(p), `G1 nativeOnly directory ${key} (${p}) missing from ${layoutFile}`)
      continue
    }
    const parent = posix.dirname(p)
    assert(layoutDirs.has(parent), `G1 nativeOnly ${key} (${p}) parent ${parent} missing from ${layoutFile}`)
    const stores = [...(writersByPath.get(p) ?? [])].sort()
    assert.equal(stores.length, 1, `G1 nativeOnly ${key} (${p}, writer ${spec.writer}) expected 1 storage writer, found ${stores.length}: ${stores.join(", ") || "none"}`)
  }
  for (const [key, spec] of Object.entries(layoutOwners)) {
    if (spec.nativeOnly || !spec.writer) continue
    const variant = key[0]!.toUpperCase() + key.slice(1)
    const stores = [...(writersByKey.get(variant) ?? [])].sort()
    assert(stores.length < 2, `G1 ${key} (${layoutKeyRel.get(variant)}, writer ${spec.writer}) expected 1 storage writer, found ${stores.length}: ${stores.join(", ")}`)
  }
}

function checkRunePin(to: string, spec: DependencySpec, where: string, pins: Policy["pins"]) {
  const touchesRune =
    /^rune(?:-|$)/.test(to) || (typeof spec === "object" && Boolean(spec.git?.includes("anomalyco/rune")))
  if (!touchesRune) return
  assert(
    typeof spec === "object" &&
      spec.git?.replace(/\.git$/, "") === pins.runeGit &&
      spec.rev === pins.rune &&
      !spec.branch &&
      !spec.tag,
    "G4 E5 " + where + ": Rune dependency must pin exact git " + pins.runeGit + " @ " + pins.rune,
  )
}

function lockNodeId(pkg: LockPackage) {
  return `${pkg.name ?? ""} ${pkg.version ?? ""}${pkg.source ? ` (${pkg.source})` : ""}`.trim()
}

function checkLockfileClosures(
  lockRaw: string | undefined,
  declaredPackages: Set<string>,
  rules: ReturnType<typeof checkPolicy>,
) {
  if (lockRaw === undefined) return
  const lock = Bun.TOML.parse(lockRaw) as Lockfile
  assert(Array.isArray(lock.package), "G4 invalid Cargo.lock format")
  const byExact = new Map<string, string>()
  const byNameVer = new Map<string, string[]>()
  const byName = new Map<string, string[]>()
  const pkgNames = new Map<string, string>()
  for (const pkg of lock.package) {
    assert(pkg.name, "G4 unnamed package in Cargo.lock")
    const id = lockNodeId(pkg)
    pkgNames.set(id, pkg.name)
    byExact.set(id, id)
    const nv = `${pkg.name} ${pkg.version ?? ""}`.trim()
    byNameVer.set(nv, [...(byNameVer.get(nv) ?? []), id])
    byName.set(pkg.name, [...(byName.get(pkg.name) ?? []), id])
  }
  for (const declared of declaredPackages) {
    assert(byName.has(declared), "G4 Cargo.lock missing declared workspace package " + declared)
  }
  // What the lockfile resolved is what builds: every Rune package must come from the pinned git rev.
  for (const pkg of lock.package) {
    if (!/^rune(?:-|$)/.test(pkg.name ?? "")) continue
    const source = pkg.source ?? ""
    assert(source.includes(rules.policy.pins.runeGit) && source.includes(rules.policy.pins.rune),
      "G4 E5 Cargo.lock: Rune package " + pkg.name + " drifted from pinned git/rev")
  }
  const graph = new Map<string, Set<string>>()
  for (const pkg of lock.package) {
    const id = lockNodeId(pkg)
    const edges = graph.get(id) ?? new Set<string>()
    for (const rawDep of pkg.dependencies ?? []) {
      const parsed = /^(\S+)(?:\s+(\S+)(?:\s+\(([^)]+)\))?)?$/.exec(rawDep.trim())
      assert(parsed, "G4 malformed Cargo.lock dependency " + rawDep)
      const targets = parsed[3]
        ? [byExact.get(`${parsed[1]} ${parsed[2]} (${parsed[3]})`)].filter((x): x is string => Boolean(x))
        : parsed[2]
          ? byNameVer.get(`${parsed[1]} ${parsed[2]}`) ?? []
          : byName.get(parsed[1]!) ?? []
      assert(targets.length > 0, "G4 unresolved Cargo.lock dependency " + rawDep)
      for (const target of targets) edges.add(target)
    }
    graph.set(id, edges)
  }

  const forbiddenContract = new Set([...rules.policy.io_only_external_crates, ...rules.policy.engine_process_only])
  for (const rootId of byName.get("codepuppy-contracts") ?? []) {
    for (const reachedId of reachableNodes(graph, rootId)) {
      const reachedName = pkgNames.get(reachedId) ?? reachedId
      assert(!forbiddenContract.has(reachedName),
        "G4 D1 Cargo.lock: codepuppy-contracts transitively depends on " + reachedName)
    }
  }
  const forbiddenUi = new Set([...rules.policy.forbidden_ui_closure, ...rules.policy.engine_process_only])
  for (const [pkgName, layer] of rules.layers) {
    if (layer !== "ui" && layer !== "feature") continue
    for (const rootId of byName.get(pkgName) ?? []) {
      for (const reachedId of reachableNodes(graph, rootId)) {
        const reachedName = pkgNames.get(reachedId) ?? reachedId
        assert(!forbiddenUi.has(reachedName),
          "G4 D2 Cargo.lock: " + pkgName + " transitively depends on " + reachedName)
      }
    }
  }
  // HC-03 / ADR-061: engine-only libraries never enter the desktop link, whatever the layer (all six layers,
  // rust-workspaces.json engineOnlyClosureRoots = all-desktop-members). Reports the shortest offending path.
  const engineOnly = new Set(rules.policy.engine_process_only)
  for (const [pkgName, layer] of rules.layers) {
    for (const rootId of byName.get(pkgName) ?? []) {
      const path = shortestPath(graph, rootId, id => engineOnly.has(pkgNames.get(id) ?? ""))
      assert(!path,
        "G4 HC-03 Cargo.lock: " + layer + " member " + pkgName + " transitively links engine-only " +
          pkgNames.get(path?.at(-1) ?? "") + " via " + path?.map(id => pkgNames.get(id) ?? id).join(" -> "))
    }
  }
}

function shortestPath(graph: Map<string, Set<string>>, start: string, hit: (id: string) => boolean) {
  const parent = new Map<string, string>()
  const queue = [start]
  const seen = new Set([start])
  for (const item of queue) {
    for (const next of graph.get(item) ?? []) {
      if (seen.has(next)) continue
      seen.add(next)
      parent.set(next, item)
      if (hit(next)) {
        const path = [next]
        while (path[0] !== start) path.unshift(parent.get(path[0]!)!)
        return path
      }
      queue.push(next)
    }
  }
  return undefined
}

function reachableNodes(graph: Map<string, Set<string>>, start: string) {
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

export function lexRust(source: string, file: string): RustToken[] {
  const tokens: RustToken[] = []
  const cur = { i: 0 }
  while (cur.i < source.length) {
    const ch = source[cur.i]!
    if (/\s/.test(ch)) {
      cur.i += 1
      continue
    }
    if (source.startsWith("//", cur.i)) {
      const nl = source.indexOf("\n", cur.i + 2)
      cur.i = nl === -1 ? source.length : nl + 1
      continue
    }
    if (source.startsWith("/*", cur.i)) {
      const block = { depth: 1, pos: cur.i + 2 }
      while (block.pos < source.length && block.depth > 0) {
        if (source.startsWith("/*", block.pos)) {
          block.depth += 1
          block.pos += 2
          continue
        }
        if (source.startsWith("*/", block.pos)) {
          block.depth -= 1
          block.pos += 2
          continue
        }
        block.pos += 1
      }
      assert(block.depth === 0, "G4 unclosed block comment in " + file)
      cur.i = block.pos
      continue
    }
    const tail = source.slice(cur.i)
    const rawStr = /^(?:b|c)?r(#*)"/.exec(tail)
    if (rawStr) {
      const closing = '"' + rawStr[1]
      const startContent = cur.i + rawStr[0].length
      const endContent = source.indexOf(closing, startContent)
      assert(endContent !== -1, "G4 unclosed raw string in " + file)
      const endFull = endContent + closing.length
      tokens.push({ kind: "string", text: source.slice(cur.i, endFull), value: source.slice(startContent, endContent), offset: cur.i })
      cur.i = endFull
      continue
    }
    const normalStr = /^(?:b|c)?"/.exec(tail)
    if (normalStr) {
      const scan = { pos: cur.i + normalStr[0].length, closed: false, chars: "" }
      while (scan.pos < source.length) {
        const sc = source[scan.pos]!
        if (sc === "\\") {
          const next = source[scan.pos + 1] ?? ""
          scan.chars += next === "n" ? "\n" : next === "t" ? "\t" : next === "r" ? "\r" : next
          scan.pos += 2
          continue
        }
        if (sc === '"') {
          scan.closed = true
          scan.pos += 1
          break
        }
        scan.chars += sc
        scan.pos += 1
      }
      assert(scan.closed, "G4 unclosed string literal in " + file)
      tokens.push({ kind: "string", text: source.slice(cur.i, scan.pos), value: scan.chars, offset: cur.i })
      cur.i = scan.pos
      continue
    }
    const charLit = /^b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\\n])'/.exec(tail)
    if (charLit) {
      cur.i += charLit[0].length
      continue
    }
    const lifetime = /^'[A-Za-z_][A-Za-z0-9_]*/.exec(tail)
    if (lifetime) {
      cur.i += lifetime[0].length
      continue
    }
    const ident = /^(?:r#)?[A-Za-z_][A-Za-z0-9_]*/.exec(tail)
    if (ident) {
      tokens.push({ kind: "ident", text: ident[0], value: ident[0].replace(/^r#/, ""), offset: cur.i })
      cur.i += ident[0].length
      continue
    }
    if (source.startsWith("::", cur.i)) {
      tokens.push({ kind: "punct", text: "::", value: "::", offset: cur.i })
      cur.i += 2
      continue
    }
    tokens.push({ kind: "punct", text: ch, value: ch, offset: cur.i })
    cur.i += 1
  }
  verifyBalancedDelimiters(tokens, file)
  return tokens
}

function verifyBalancedDelimiters(tokens: RustToken[], file: string) {
  const stack: string[] = []
  const pairs: Record<string, string> = { "(": ")", "[": "]", "{": "}" }
  for (const tok of tokens) {
    if (tok.kind !== "punct") continue
    if (pairs[tok.value]) {
      stack.push(pairs[tok.value]!)
      continue
    }
    if (tok.value === ")" || tok.value === "]" || tok.value === "}") {
      assert(stack.pop() === tok.value, "G4 unbalanced delimiter in " + file)
    }
  }
  assert(stack.length === 0, "G4 unclosed delimiter in " + file)
}

export function findMatchingClose(tokens: RustToken[], openIdx: number, openCh: string, closeCh: string, file: string) {
  const state = { depth: 0, idx: openIdx }
  while (state.idx < tokens.length) {
    const tok = tokens[state.idx]!
    if (tok.kind === "punct" && tok.value === openCh) state.depth += 1
    if (tok.kind === "punct" && tok.value === closeCh) {
      state.depth -= 1
      if (state.depth === 0) return state.idx
    }
    state.idx += 1
  }
  assert.fail("G4 unclosed " + openCh + " in " + file)
}

function isOuterCfgTestAttr(tokens: RustToken[], idx: number, file: string) {
  if (tokens[idx]?.kind !== "punct" || tokens[idx]?.value !== "#") return undefined
  if (tokens[idx + 1]?.kind !== "punct" || tokens[idx + 1]?.value !== "[") return undefined
  const closeIdx = findMatchingClose(tokens, idx + 1, "[", "]", file)
  const inner = tokens.slice(idx + 2, closeIdx)
  const isCfgTest =
    inner.length === 4 &&
    inner[0]?.kind === "ident" &&
    inner[0].value === "cfg" &&
    inner[1]?.kind === "punct" &&
    inner[1].value === "(" &&
    inner[2]?.kind === "ident" &&
    inner[2].value === "test" &&
    inner[3]?.kind === "punct" &&
    inner[3].value === ")"
  return isCfgTest ? closeIdx : undefined
}

function skipStackedOuterAttrs(tokens: RustToken[], start: number, file: string) {
  const cur = { idx: start }
  while (tokens[cur.idx]?.kind === "punct" && tokens[cur.idx]?.value === "#" && tokens[cur.idx + 1]?.value === "[") {
    cur.idx = findMatchingClose(tokens, cur.idx + 1, "[", "]", file) + 1
  }
  return cur.idx
}

function classifyAnnotatedTarget(tokens: RustToken[], start: number, file: string): "item" | "let" | "block" | "member" {
  const cur = { idx: start }
  if (tokens[cur.idx]?.kind === "ident" && tokens[cur.idx]?.value === "pub") {
    cur.idx += 1
    if (tokens[cur.idx]?.kind === "punct" && tokens[cur.idx]?.value === "(") {
      cur.idx = findMatchingClose(tokens, cur.idx, "(", ")", file) + 1
    }
  }
  while (
    tokens[cur.idx]?.kind === "ident" &&
    (tokens[cur.idx]?.value === "default" || tokens[cur.idx]?.value === "async" || tokens[cur.idx]?.value === "unsafe")
  ) {
    cur.idx += 1
  }
  const head = tokens[cur.idx]
  if (!head) return "member"
  if (head.kind === "punct" && head.value === "{") return "block"
  if (head.kind === "ident" && head.value === "let") return "let"
  if (head.kind === "ident" && ITEM_KEYWORDS.has(head.value)) return "item"
  return "member"
}

function findAnnotatedSpanEnd(tokens: RustToken[], afterAttrIdx: number, file: string) {
  const targetStart = skipStackedOuterAttrs(tokens, afterAttrIdx, file)
  assert(targetStart < tokens.length, "G4 dangling #[cfg(test)] in " + file)
  const kind = classifyAnnotatedTarget(tokens, targetStart, file)
  if (kind === "block") return findMatchingClose(tokens, targetStart, "{", "}", file) + 1

  const cur = { idx: targetStart, parens: 0, brackets: 0, braces: 0 }
  while (cur.idx < tokens.length) {
    const tok = tokens[cur.idx]!
    if (tok.kind === "punct") {
      if (tok.value === "(") {
        cur.parens += 1
        cur.idx += 1
        continue
      }
      if (tok.value === ")") {
        if (cur.parens === 0 && cur.brackets === 0 && cur.braces === 0 && kind === "member") return cur.idx
        cur.parens -= 1
        cur.idx += 1
        continue
      }
      if (tok.value === "[") {
        cur.brackets += 1
        cur.idx += 1
        continue
      }
      if (tok.value === "]") {
        if (cur.parens === 0 && cur.brackets === 0 && cur.braces === 0 && kind === "member") return cur.idx
        cur.brackets -= 1
        cur.idx += 1
        continue
      }
      if (tok.value === "{") {
        const closeBrace = findMatchingClose(tokens, cur.idx, "{", "}", file)
        if (cur.parens === 0 && cur.brackets === 0 && kind === "item") return closeBrace + 1
        cur.idx = closeBrace + 1
        continue
      }
      if (tok.value === "}") {
        if (cur.parens === 0 && cur.brackets === 0 && cur.braces === 0 && kind === "member") return cur.idx
      }
      if (cur.parens === 0 && cur.brackets === 0 && cur.braces === 0) {
        if (tok.value === ";") return cur.idx + 1
        if (tok.value === "," && kind === "member") return cur.idx + 1
      }
    }
    cur.idx += 1
  }
  return kind === "member" ? tokens.length : assert.fail("G4 unterminated #[cfg(test)] item in " + file)
}

export function stripCfgTestTokens(tokens: RustToken[], file: string): RustToken[] {
  const out: RustToken[] = []
  const cur = { idx: 0 }
  while (cur.idx < tokens.length) {
    const attrClose = isOuterCfgTestAttr(tokens, cur.idx, file)
    if (attrClose !== undefined) {
      cur.idx = findAnnotatedSpanEnd(tokens, attrClose + 1, file)
      continue
    }
    out.push(tokens[cur.idx]!)
    cur.idx += 1
  }
  return out
}

export type UseBinding = { path: string[]; alias?: string }

export function expandUseBindings(tokens: RustToken[], file: string): UseBinding[] {
  const bindings: UseBinding[] = []
  const cur = { idx: 0 }
  while (cur.idx < tokens.length) {
    const tok = tokens[cur.idx]!
    // `impl Trait + use<'a, T>` names what a return type captures; it imports nothing.
    if (tok.kind === "ident" && tok.value === "use" && tokens[cur.idx + 1]?.value !== "<") {
      const semi = findTopLevelSemicolon(tokens, cur.idx + 1, file)
      bindings.push(...parseUseTree(tokens.slice(cur.idx + 1, semi), [], file))
      cur.idx = semi + 1
      continue
    }
    // `extern crate serde_json as sj;` binds a crate name the same way `use serde_json as sj;` does.
    if (
      tok.kind === "ident" &&
      tok.value === "extern" &&
      tokens[cur.idx + 1]?.value === "crate" &&
      tokens[cur.idx + 2]?.kind === "ident" &&
      tokens[cur.idx + 3]?.value === "as" &&
      tokens[cur.idx + 4]?.kind === "ident"
    ) {
      bindings.push({ path: [tokens[cur.idx + 2]!.value], alias: tokens[cur.idx + 4]!.value })
      cur.idx += 5
      continue
    }
    cur.idx += 1
  }
  return bindings
}

function expandUsePaths(tokens: RustToken[], file: string): string[][] {
  return expandUseBindings(tokens, file).map(binding => binding.path)
}

/** `use std as system;` binds `system` to `["std"]`; `use std::{fs as f};` binds `f` to `["std", "fs"]`. */
export function collectUseAliases(tokens: RustToken[], file: string): Map<string, string[]> {
  const aliases = new Map<string, string[]>()
  for (const binding of expandUseBindings(tokens, file)) {
    if (binding.alias && binding.alias !== "_") aliases.set(binding.alias, binding.path)
  }
  return aliases
}

/** Rewrites a leading alias to the path it names, following aliases of aliases. */
export function resolveAliases(chain: string[], aliases: Map<string, string[]>): string[] {
  const resolved = [...chain]
  const seen = new Set<string>()
  while (resolved.length && aliases.has(resolved[0]!) && !seen.has(resolved[0]!)) {
    seen.add(resolved[0]!)
    resolved.splice(0, 1, ...aliases.get(resolved[0]!)!)
  }
  return resolved
}

export function findTopLevelSemicolon(tokens: RustToken[], start: number, file: string) {
  const cur = { idx: start, depth: 0 }
  while (cur.idx < tokens.length) {
    const tok = tokens[cur.idx]!
    if (tok.kind === "punct") {
      if (tok.value === "{" || tok.value === "(" || tok.value === "[") cur.depth += 1
      if (tok.value === "}" || tok.value === ")" || tok.value === "]") cur.depth -= 1
      if (tok.value === ";" && cur.depth === 0) return cur.idx
    }
    cur.idx += 1
  }
  assert.fail("G4 unterminated use statement in " + file)
}

function parseUseTree(slice: RustToken[], prefix: string[], file: string): UseBinding[] {
  const segments = [...prefix]
  const cur = { idx: 0 }
  if (slice[0]?.kind === "punct" && slice[0].value === "::") cur.idx = 1
  while (cur.idx < slice.length) {
    const tok = slice[cur.idx]!
    if (tok.kind === "ident" && tok.value === "as") {
      const alias = slice[cur.idx + 1]
      return [{ path: segments, alias: alias?.kind === "ident" ? alias.value : undefined }]
    }
    if (tok.kind === "punct" && tok.value === "*") return [{ path: [...segments, "*"] }]
    if (tok.kind === "ident") {
      if (tok.value !== "self") segments.push(tok.value)
      cur.idx += 1
      if (slice[cur.idx]?.kind === "punct" && slice[cur.idx]?.value === "::") {
        cur.idx += 1
        continue
      }
      if (slice[cur.idx]?.kind === "ident" && slice[cur.idx]?.value === "as") continue
      return [{ path: segments }]
    }
    if (tok.kind === "punct" && tok.value === "{") {
      const close = findMatchingClose(slice, cur.idx, "{", "}", file)
      const children = splitCommaTopLevel(slice.slice(cur.idx + 1, close))
      return children.flatMap(child => parseUseTree(child, segments, file))
    }
    cur.idx += 1
  }
  return segments.length ? [{ path: segments }] : []
}

function splitCommaTopLevel(slice: RustToken[]): RustToken[][] {
  const parts: RustToken[][] = []
  const state = { current: [] as RustToken[], depth: 0 }
  for (const tok of slice) {
    if (tok.kind === "punct" && (tok.value === "{" || tok.value === "(" || tok.value === "[")) state.depth += 1
    if (tok.kind === "punct" && (tok.value === "}" || tok.value === ")" || tok.value === "]")) state.depth -= 1
    if (tok.kind === "punct" && tok.value === "," && state.depth === 0) {
      if (state.current.length) parts.push(state.current)
      state.current = []
      continue
    }
    state.current.push(tok)
  }
  if (state.current.length) parts.push(state.current)
  return parts
}

export function collectQualifiedPaths(tokens: RustToken[]): string[][] {
  const paths: string[][] = []
  const cur = { idx: 0 }
  while (cur.idx < tokens.length) {
    if (tokens[cur.idx]?.kind === "ident" && tokens[cur.idx + 1]?.kind === "punct" && tokens[cur.idx + 1]?.value === "::") {
      const chain = [tokens[cur.idx]!.value]
      const walk = { pos: cur.idx + 1 }
      while (tokens[walk.pos]?.kind === "punct" && tokens[walk.pos]?.value === "::" && tokens[walk.pos + 1]?.kind === "ident") {
        chain.push(tokens[walk.pos + 1]!.value)
        walk.pos += 2
      }
      paths.push(chain)
      cur.idx = walk.pos
      continue
    }
    cur.idx += 1
  }
  return paths
}

function matchesControlledLayoutLiteral(rawValue: string, policy?: Policy) {
  const norm = rawValue.trim().replace(/\\/g, "/").replace(/^(?:\.\/|\/)+/, "").replace(/\/+$/, "")
  if (!norm) return false
  const nativePaths = Object.values((policy?.configuration?.layoutOwners ?? {}) as Record<string, { path?: string; nativeOnly?: boolean }>)
    .filter(s => s.nativeOnly && s.path).map(s => s.path!)
  if (LAYOUT_REL_PATHS.has(norm) || nativePaths.includes(norm)) return true
  const base = posix.basename(norm)
  if (CONTROLLED_FILE_BASENAMES.has(base) || nativePaths.some(p => /\.[a-z0-9]+$/i.test(p) && posix.basename(p) === base)) return true
  for (const rel of [...LAYOUT_REL_PATHS, ...nativePaths]) {
    if (!rel.includes("/")) continue
    if (norm.startsWith(rel + "/") || norm.endsWith("/" + rel) || norm.includes("/" + rel + "/")) return true
  }
  return ["credentials", "Crashpad", "Partitions", "engine-scratch-cwd", "package-managers"].some(
    dir => norm.startsWith(dir + "/") || norm.endsWith("/" + dir),
  )
}

function checkAttributeAndMacroTrees(tokens: RustToken[], pkg: string, layer: Layer, file: string) {
  const cur = { idx: 0 }
  while (cur.idx < tokens.length) {
    const tok = tokens[cur.idx]!
    // Outer #[...] or inner #![...] attributes
    const isOuterAttr = tok.kind === "punct" && tok.value === "#" && tokens[cur.idx + 1]?.value === "["
    const isInnerAttr =
      tok.kind === "punct" && tok.value === "#" && tokens[cur.idx + 1]?.value === "!" && tokens[cur.idx + 2]?.value === "["
    if (isOuterAttr || isInnerAttr) {
      const openBracket = isInnerAttr ? cur.idx + 2 : cur.idx + 1
      const closeBracket = findMatchingClose(tokens, openBracket, "[", "]", file)
      const body = tokens.slice(openBracket + 1, closeBracket)
      const attrHead = body[0]?.kind === "ident" ? body[0].value : ""
      if (layer !== "adapter" && attrHead === "allow" && body.some(t => t.kind === "ident" && t.value === "unsafe_code")) {
        assert.fail("G4 R5 " + file + ": unsafe_code allowance is forbidden outside adapter crates")
      }
      if (pkg !== "codepuppy-platform" && (attrHead === "cfg" || attrHead === "cfg_attr")) {
        assert(
          !body.some(t => t.kind === "ident" && OS_CFG_IDENTS.has(t.value)),
          "G4 E5 " + file + ": OS-conditional compilation belongs exclusively to codepuppy-platform",
        )
      }
    }
    // cfg!(...) macro anywhere outside codepuppy-platform
    if (
      pkg !== "codepuppy-platform" &&
      tok.kind === "ident" &&
      tok.value === "cfg" &&
      tokens[cur.idx + 1]?.value === "!" &&
      (tokens[cur.idx + 2]?.value === "(" || tokens[cur.idx + 2]?.value === "[" || tokens[cur.idx + 2]?.value === "{")
    ) {
      const openCh = tokens[cur.idx + 2]!.value
      const closeCh = openCh === "(" ? ")" : openCh === "[" ? "]" : "}"
      const closeIdx = findMatchingClose(tokens, cur.idx + 2, openCh, closeCh, file)
      const body = tokens.slice(cur.idx + 3, closeIdx)
      assert(
        !body.some(t => t.kind === "ident" && OS_CFG_IDENTS.has(t.value)),
        "G4 E5 " + file + ": cfg!(target_os/...) belongs exclusively to codepuppy-platform",
      )
    }
    cur.idx += 1
  }
}

export function isDirectIoModule(sub: string | undefined) {
  return sub === "fs" || sub === "net" || sub === "process"
}

function checkDirectIoAndPlatformPaths(allPaths: string[][], pkg: string, layer: Layer, file: string) {
  for (const chain of allPaths) {
    const rootIdx = chain.findIndex(seg => seg === "std" || seg === "tokio")
    if (rootIdx !== -1) {
      const root = chain[rootIdx]!
      const sub = chain[rootIdx + 1]
      if (layer !== "adapter" && isDirectIoModule(sub)) {
        assert.fail("G4 R5 " + file + ": direct " + root + "::" + sub + " IO is restricted to adapter crates")
      }
      if (
        pkg !== "codepuppy-platform" &&
        root === "std" &&
        sub === "os" &&
        ["unix", "windows", "macos", "linux", "fd", "raw"].includes(chain[rootIdx + 2] ?? "")
      ) {
        assert.fail("G4 E5 " + file + ": std::os platform extensions belong exclusively to codepuppy-platform")
      }
    }
  }
}

function checkAmbientClockAndEnv(tokens: RustToken[], allPaths: string[][], file: string) {
  for (const chain of allPaths) {
    const envIdx = chain.findIndex(seg => seg === "env")
    if (envIdx !== -1 && (envIdx === 0 || chain[envIdx - 1] === "std")) {
      const item = chain[envIdx + 1]
      if (!item || item === "*" || ENV_FORBIDDEN_ITEMS.has(item)) {
        assert.fail("G4 E6 " + file + ": inject DataRootLayout/config instead of std::env")
      }
    }
    for (const seg of chain) {
      if (seg === "home_dir") {
        assert.fail("G4 E6 " + file + ": inject DataRootLayout instead of ambient home_dir")
      }
    }
    // Catches `SystemTime::now` reached through an alias, which the token scan below cannot see.
    const clockIdx = chain.findIndex(seg => CLOCK_TYPES.has(seg))
    if (clockIdx !== -1 && chain[clockIdx + 1] === "now") {
      assert.fail("G4 E6 " + file + ": inject ClockPort instead of " + chain[clockIdx] + "::now()")
    }
  }
  for (const [idx, tok] of tokens.entries()) {
    if (tok.kind === "ident" && tok.value === "home_dir" && tokens[idx + 1]?.value === "(") {
      assert.fail("G4 E6 " + file + ": inject DataRootLayout instead of ambient home_dir()")
    }
    if (
      tok.kind === "ident" &&
      CLOCK_TYPES.has(tok.value) &&
      tokens[idx + 1]?.value === "::" &&
      tokens[idx + 2]?.kind === "ident" &&
      tokens[idx + 2]?.value === "now" &&
      tokens[idx + 3]?.value === "("
    ) {
      assert.fail("G4 E6 " + file + ": inject ClockPort instead of " + tok.value + "::now()")
    }
  }
}

function checkUnredactedSecrets(prod: RustToken[], file: string) {
  const cur = { idx: 0 }
  while (cur.idx < prod.length) {
    const tok = prod[cur.idx]!
    if (tok.kind === "ident" && SECRET_FIELD_NAME.test(tok.value) && prod[cur.idx + 1]?.value === ":") {
      const typeTokens: RustToken[] = []
      const walk = { pos: cur.idx + 2, angles: 0, parens: 0, brackets: 0 }
      while (walk.pos < prod.length) {
        const tt = prod[walk.pos]!
        if (tt.kind === "punct") {
          if (tt.value === "<") walk.angles += 1
          if (tt.value === ">") {
            if (walk.angles === 0) break
            walk.angles -= 1
          }
          if (tt.value === "(") walk.parens += 1
          if (tt.value === ")") {
            if (walk.parens === 0) break
            walk.parens -= 1
          }
          if (tt.value === "[") walk.brackets += 1
          if (tt.value === "]") {
            if (walk.brackets === 0) break
            walk.brackets -= 1
          }
          if (
            walk.angles === 0 &&
            walk.parens === 0 &&
            walk.brackets === 0 &&
            (tt.value === "," || tt.value === "}" || tt.value === ";" || tt.value === "=" || tt.value === "{")
          ) {
            break
          }
        }
        typeTokens.push(tt)
        walk.pos += 1
      }
      const hasRawCarrier = typeTokens.some(t => t.kind === "ident" && RAW_SECRET_CARRIERS.has(t.value))
      const hasRedactedWrapper = typeTokens.some(t => t.kind === "ident" && t.value === "Redacted")
      assert(!hasRawCarrier || hasRedactedWrapper,
        "G3 E3 " + file + ": secret field `" + tok.value + "` must wrap raw secret data in Redacted<T>")
    }
    cur.idx += 1
  }
}

function checkBrandLiterals(prod: RustToken[], policy: Policy, file: string) {
  for (const tok of prod) {
    if (tok.kind !== "string") continue
    for (const banned of policy.brand_banned_literals) {
      const pattern = /^[A-Za-z]+$/.test(banned)
        ? new RegExp(`\\b${banned}\\b`, "i")
        : new RegExp(banned.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i")
      assert(!pattern.test(tok.value),
        "G2 E4 " + file + ": forbidden upstream brand or billing literal " + tok.text)
    }
  }
}

function checkRustSource(file: string, raw: string, pkg: string, layer: Layer, policy: Policy) {
  const allTokens = lexRust(raw, file)
  const dedicatedTest = /(?:^|\/)tests\.rs$|_test\.rs$|\/tests\//.test(file)
  const prod = dedicatedTest ? [] : stripCfgTestTokens(allTokens, file)
  // Paths through a `use ... as alias` binding are judged by the path the alias names.
  const aliases = collectUseAliases(allTokens, file)
  const resolve = (paths: string[][]) => paths.map(chain => resolveAliases(chain, aliases))
  const allPaths = resolve([...expandUsePaths(allTokens, file), ...collectQualifiedPaths(allTokens)])
  const prodPaths = dedicatedTest ? [] : resolve([...expandUsePaths(prod, file), ...collectQualifiedPaths(prod)])

  if (pkg !== "codepuppy-storage") {
    for (const tok of prod) {
      if (tok.kind === "string") {
        assert(!matchesControlledLayoutLiteral(tok.value, policy),
          "G1 " + file + ": use codepuppy-storage layout instead of hardcoded path " + tok.text)
      }
    }
  }

  checkAttributeAndMacroTrees(allTokens, pkg, layer, file)
  checkDirectIoAndPlatformPaths(allPaths, pkg, layer, file)
  // Also where it is compiled for another system only, which no build here sees.
  assert(!prod.some(t => t.kind === "ident" && t.value === "RandomState"),
    "G3 E3 " + file + ": what nobody may guess comes from the system, not from the keys of a hash map (RandomState)")

  if (layer !== "adapter") {
    assert(!allTokens.some(t => t.kind === "ident" && t.value === "unsafe"),
      "G4 R5 " + file + ": unsafe code is forbidden outside adapter crates")
    for (const [idx, tok] of prod.entries()) {
      if (
        tok.kind === "punct" &&
        tok.value === "." &&
        prod[idx + 1]?.kind === "ident" &&
        ["unwrap", "unwrap_err", "unwrap_unchecked", "expect"].includes(prod[idx + 1]!.value) &&
        prod[idx + 2]?.value === "("
      ) {
        assert.fail("G4 R5 " + file + ": ." + prod[idx + 1]!.value + "() is forbidden in non-adapter production code")
      }
      if (
        tok.kind === "ident" &&
        ["panic", "todo", "unimplemented"].includes(tok.value) &&
        prod[idx + 1]?.value === "!"
      ) {
        assert.fail("G4 R5 " + file + ": " + tok.value + "! is forbidden in non-adapter production code")
      }
    }
  }

  if (layer === "contract" || layer === "domain") {
    checkAmbientClockAndEnv(allTokens, allPaths, file)
    checkUnredactedSecrets(prod, file)
  }

  if (pkg === "codepuppy-contracts") {
    for (const chain of prodPaths) {
      const idx = chain.findIndex(seg => seg === "serde_json")
      if (
        idx !== -1 &&
        ["Value", "*", "from_value", "to_value"].includes(chain[idx + 1] ?? "")
      ) {
        assert.fail("G3 R1 " + file + ": codepuppy-contracts forbids untyped serde_json::Value payloads")
      }
      if (idx !== -1 && chain[idx + 1] === "value" && ["Value", "*"].includes(chain[idx + 2] ?? "")) {
        assert.fail("G3 R1 " + file + ": codepuppy-contracts forbids untyped serde_json::value::Value payloads")
      }
    }
  }

  if (layer === "ui" || layer === "feature") {
    checkBrandLiterals(prod, policy, file)
  }
}
