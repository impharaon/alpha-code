import { strict as assert } from "node:assert"
import { posix } from "node:path"
import type baseline from "./baseline/architecture.json"

type Policy = typeof baseline
type Layer = keyof Policy["layers"]
type Dependencies = Record<string, string | { package?: string; path?: string; workspace?: boolean }>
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

export function checkPolicy(policy: Policy, contracts: Record<string, { writer: string }>) {
  const layers = new Map<string, Layer>()
  for (const key of Object.keys(policy.layers) as Layer[]) {
    for (const name of policy.layers[key]) {
      assert(!layers.has(name), "G4 duplicate module " + name)
      layers.set(name, key)
    }
  }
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
  assert.equal(visited.size, 5, "G4 missing layer")
  assert.deepEqual(policy.allowed_layer_edges.feature, ["ui"], "G4 feature isolation")
  assert.deepEqual(policy.allowed_layer_edges.domain, [], "G4 domain isolation")
  assert.deepEqual(policy.allowed_layer_edges.ui, [], "G4 UI isolation")
  for (const name of policy.first_slice) assert(layers.has(name), "G4 unknown module " + name)
  const writers: Record<string, string> = policy.writers
  const resources = policy.configuration.resources
  assert.equal(writers[resources.settings.writer], "codepuppy-settings", "G1 preference owner")
  assert.equal(writers[resources.config.writer], "codepuppy-settings", "G1 capability edits")
  assert.equal(writers[resources.engineConfig.writer], "codepuppy-engine", "G1 projection owner")
  assert.equal(resources.engineConfig.mode, "derived", "G1 engine input must be derived")
  assert.equal(contracts.UserSettingsV1.writer, resources.settings.writer, "G1 document owner")
  assert.equal(contracts.SettingsWriteResult.writer, resources.settings.writer, "G1 submission owner")
  const decisions = policy.authority
  const names = [...Object.keys(writers), ...decisions.opencode, ...decisions.platform,
    ...Object.values(decisions.codepuppyBindings).flat()]
  const seen = new Set<string>()
  for (const name of names) {
    assert(!seen.has(name), "G2 overlapping authority " + name)
    seen.add(name)
  }
  for (const [key, name] of Object.entries(writers)) {
    const layer = layers.get(name)
    assert(layer && layer !== "feature" && layer !== "ui", "G2 invalid writer " + key + " -> " + name)
  }
  for (const [name, contract] of Object.entries(contracts)) {
    assert(Object.hasOwn(writers, contract.writer), "G3 unowned contract " + name)
  }
  for (const [name, deps] of Object.entries(policy.direct_external_candidates)) {
    assert(layers.get(name) === "ui" || layers.get(name) === "adapter", "G4 external dependency in " + name)
    for (const dep of deps) assert(!policy.engine_process_only.includes(dep), "G4 engine-only library " + dep)
  }
  const dependencies: Record<string, string[]> = policy.direct_external_candidates
  const controlled = new Set(Object.values(dependencies).flat())
  const domains: Record<string, string[]> = policy.adapter_domains
  function checkEdge(from: string, to: string, file: string) {
    const src = layers.get(from)
    const dst = layers.get(to)
    const reason = "G4 " + file + ": " + from + " -> " + to
    assert(src && !policy.engine_process_only.includes(to), reason)
    if (!dst) {
      if (controlled.has(to) || /^(?:rune(?:-|$)|opencode-|codepuppy-|feature-)/.test(to)) {
        assert(dependencies[from]?.includes(to), reason)
      }
      return
    }
    assert(policy.allowed_layer_edges[src].some(layer => layer === dst), reason)
    if (src === "adapter") assert(domains[from]?.includes(to.replace(/^codepuppy-/, "")), reason)
  }
  return { layers, checkEdge }
}

export function checkManifests(files: Map<string, string>, rules: ReturnType<typeof checkPolicy>) {
  const manifests = new Map<string, Manifest>()
  for (const [file, raw] of files) {
    if (file === "Cargo.toml" || file.endsWith("/Cargo.toml")) manifests.set(file, Bun.TOML.parse(raw) as Manifest)
  }
  const root = manifests.get("Cargo.toml")
  assert(root?.workspace && !root.package, "G4 expected a virtual workspace in codepuppy-desktop/Cargo.toml")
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
          const inherited = typeof declared === "object" && declared.workspace
          const dep = inherited ? root.workspace.dependencies?.[alias] : declared
          assert(dep, "G4 missing workspace dependency " + file + " " + alias)
          const to = typeof dep === "string" ? alias : dep.package ?? alias
          rules.checkEdge(from, to, file + " " + kind + "." + alias)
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
  for (const [file, raw] of files) {
    if (!file.endsWith(".rs")) continue
    const owner = [...manifests.keys()].find(key => file.startsWith(posix.dirname(key) + "/"))
    if (file.startsWith("tests/")) continue
    assert(owner, "G4 source outside declared package " + file)
    if (manifests.get(owner)?.package?.name !== "codepuppy-storage") {
      assert(!/"(?:[^"\n]*[/\\])?(?:default\.dat|settings\.json|config\.jsonc|user-last-good(?:-automation)?\.jsonc)"/.test(raw),
        "G1 " + file + ": use the storage layout instead of a private preference or projection path")
    }
  }
}
