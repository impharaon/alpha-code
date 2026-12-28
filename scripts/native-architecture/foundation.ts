// Design §6.8 inputs that the gate consumes beyond the original five: the module standards, the capability wiring
// targets, the Rust workspace classes and the four runtime inputs. These checks validate planned ownership and
// references against architecture.json only; they do not claim that any provider or runtime behavior exists.
import assert from "node:assert/strict"
import type capabilityWiring from "./baseline/capability-wiring.json"
import type moduleStandardsBaseline from "./baseline/module-standards.json"
import type runtimeComponents from "./baseline/runtime-components.json"
import type runtimeResources from "./baseline/runtime-resources.json"
import type { Policy } from "./rules"
import type { RustWorkspaces } from "./upstream-inventory"

export type ModuleStandards = typeof moduleStandardsBaseline
export type CapabilityWiring = typeof capabilityWiring
export type PortTarget = {
  symbol: string
  consumer?: string
  definedBy?: string
  consumers?: string[]
  consumerUses?: Record<string, string[]>
  implementedBy?: string
  provider: string
  proposed?: boolean
}
export function portDefiner(port: PortTarget): string {
  return port.definedBy ?? port.consumer ?? ""
}
export function portConsumers(port: PortTarget): string[] {
  return port.consumers ?? (port.consumer ? [port.consumer] : [])
}
export type FoundationInputs = {
  moduleStandards: ModuleStandards
  capabilityWiring: CapabilityWiring
  rustWorkspaces: RustWorkspaces
  runtime: {
    components: typeof runtimeComponents
    resources: typeof runtimeResources
    transitions: { version: number; status: string }
    benchmarks: { version: number; status: string }
  }
}

const DESKTOP_RULES = [
  "allowed_layer_edges",
  "allowed_adapter_edges",
  "adapter_domains",
  "forbidden_ui_closure",
  "engine_process_only",
  "contract_allowed_external_crates",
  "io_only_external_crates",
  "direct_external_candidates",
]
const SCOPES = ["Application", "Account", "Server", "Window", "Workspace", "Session"]

function sorted(values: Iterable<string>) {
  return [...values].sort()
}

export function checkFoundation(policy: Policy, inputs: FoundationInputs) {
  const { moduleStandards: modules, capabilityWiring: wiring, rustWorkspaces: projects, runtime } = inputs
  for (const [name, doc] of Object.entries({ modules, wiring, projects, ...runtime })) {
    assert(doc.version === 1 && doc.status === "draft", "G5 invalid draft input " + name)
  }
  const layers: Record<string, string[]> = policy.layers
  assert(modules.policy === "architecture.json" && projects.policy === "architecture.json", "G5 unexpected policy source")
  assert.deepEqual(sorted(Object.keys(modules.publicSurface)), sorted(Object.keys(layers)), "G5 public surface layer mismatch")
  assert.deepEqual(sorted(Object.keys(modules.stateScopes)), sorted(SCOPES), "G5 lifecycle scope mismatch")
  assert.deepEqual(modules.publicSurface.domain.coreRoles, ["Snapshot", "Command", "DomainError", "Ports"],
    "G5 domain core roles drifted")
  assert.deepEqual(modules.publicSurface.feature.entry, ["ViewProps", "FeatureAction", "view"], "G5 feature entry drifted")

  const ports = new Map<string, PortTarget>()
  const domains: Record<string, string[]> = policy.adapter_domains
  for (const item of modules.portTargets as PortTarget[]) {
    assert(!ports.has(item.symbol), "G5 duplicate port target " + item.symbol)
    const definer = portDefiner(item)
    assert(layers.domain!.includes(definer), "G5 port " + item.symbol + " consumer is not a domain: " + definer)
    assert(layers.adapter!.includes(item.provider), "G5 port " + item.symbol + " provider is not an adapter: " + item.provider)
    const domain = definer.replace(/^codepuppy-/, "")
    assert(domains[item.provider]?.includes(domain),
      "G5 port " + item.symbol + " provider " + item.provider + " may not serve " + definer)
    const consumers = portConsumers(item)
    assert(consumers.length > 0, "G5 port " + item.symbol + " has no consumers")
    for (const c of consumers) {
      assert(c === definer || (layers.adapter!.includes(c) && domains[c]?.includes(domain)),
        "G5 port " + item.symbol + " consumer " + c + " may not consume " + definer)
    }
    if (item.consumerUses) {
      assert.deepEqual(sorted(Object.keys(item.consumerUses)), sorted(consumers), "G5 port " + item.symbol + " consumerUses keys mismatch")
      for (const [c, uses] of Object.entries(item.consumerUses)) {
        assert(Array.isArray(uses) && uses.length > 0 && uses.every(u => typeof u === "string" && u.length > 0),
          "G5 port " + item.symbol + " empty consumerUses for " + c)
      }
    }
    if (item.implementedBy) {
      assert(layers.application!.includes(item.implementedBy) || item.implementedBy === item.provider,
        "G5 port " + item.symbol + " invalid implementedBy: " + item.implementedBy)
    }
    assert.match(item.symbol, /^[A-Z][A-Za-z0-9]*(?:::[a-z_][a-z0-9_]*)?$/, "G5 malformed port symbol " + item.symbol)
    ports.set(item.symbol, item)
  }

  assert.deepEqual(sorted(Object.keys(wiring.profiles)), ["development", "offline", "production", "test"],
    "G5 missing wiring profile")
  const capabilities = new Set<string>()
  for (const key of ["feature", "domain"] as const) {
    assert.deepEqual(sorted(new Set(wiring.capabilities.map(item => item[key]))), sorted(layers[key]!),
      "G5 wiring coverage " + key)
  }
  const used = new Set<string>()
  for (const item of wiring.capabilities) {
    assert(!capabilities.has(item.id), "G5 duplicate capability " + item.id)
    capabilities.add(item.id)
    assert(item.actions.length && item.ports.length && item.adapters.length && item.criteria.length,
      "G5 missing capability evidence " + item.id)
    for (const criterion of item.criteria) assert.match(criterion, /^AC-\d{2}$/, "G5 malformed criterion " + item.id)
    for (const adapter of item.adapters) {
      const domains: Record<string, string[]> = policy.adapter_domains
      assert(layers.adapter!.includes(adapter) && domains[adapter]?.includes(item.domain.replace(/^codepuppy-/, "")),
        "G5 invalid adapter " + item.id + "/" + adapter)
    }
    for (const name of item.ports) {
      const port = ports.get(name)
      assert(port && portDefiner(port) === item.domain && item.adapters.includes(port.provider),
        "G5 invalid port " + item.id + "/" + name)
      used.add(name)
    }
  }
  assert.deepEqual(sorted(used), sorted(ports.keys()), "G5 unused port target")

  const classes = projects.classes
  assert.deepEqual(sorted(Object.keys(classes)), ["desktop", "engineNative", "upstream"], "G4 Rust workspace classes")
  const { desktop, upstream, engineNative: native } = classes
  assert(desktop.workspaceRef === "workspace" && desktop.membersRef === "layers" &&
      desktop.engineOnlyClosureRoots === "all-desktop-members" &&
      sorted(desktop.dependencyRules).join() === sorted(DESKTOP_RULES).join() &&
      desktop.dependencyRules.every(rule => Object.hasOwn(policy, rule)),
    "G4 desktop policy drift in rust-workspaces.json")
  assert(upstream.source === "anomalyco/opencode" && upstream.revisionRef === "pins.opencode" &&
      /^[0-9a-f]{40}$/.test(policy.pins.opencode) && upstream.inventoryFrom === "pinned-git-tree",
    "G4 unverified upstream reference")
  const pkg = native.candidatePackage
  assert(/^codepuppy-[a-z0-9-]+$/.test(pkg) && Object.values(layers).every(names => !names.includes(pkg)) &&
      native.candidateManifest === "packages/" + pkg + "/Cargo.toml" && native.match === "exact-package-manifest-loader" &&
      native.loader === "managed-engine" && native.ownershipCheck === "north-star-guard" &&
      native.requiresVerifiedSelfOwnedPackage === true && native.desktopLink === false,
    "G4 invalid engine-native candidate")

  const writers: Record<string, string> = policy.writers
  const resources: Record<string, unknown> = runtime.resources.resources
  for (const [name, item] of Object.entries(runtime.components.components)) {
    assert(Object.hasOwn(writers, item.writer) && Object.hasOwn(resources, item.resource),
      "G5 runtime component owner/resource " + name)
  }
  return { ports, capabilities: wiring.capabilities }
}
