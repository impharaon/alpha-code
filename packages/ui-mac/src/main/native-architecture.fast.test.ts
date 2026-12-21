import { expect, test } from "bun:test"
import architecture from "../../../../scripts/native-architecture/baseline/architecture.json"
import catalog from "../../../../scripts/native-architecture/baseline/contracts.json"
import { checkManifests, checkPolicy } from "../../../../scripts/native-architecture/rules"

const rules = checkPolicy(architecture, catalog.contracts)

// In-memory declarations follow the package positions and allowed edges of the design.
function declarations(extra = "") {
  return new Map([
    ["Cargo.toml", '[workspace]\nmembers=["features/*","crates/*"]\n[workspace.dependencies]\nfiles = { package="codepuppy-storage", path="crates/codepuppy-storage" }'],
    ["features/settings/Cargo.toml", '[package]\nname="feature-settings"\n[dependencies]\nwidgets={ package="codepuppy-ui", path="../../crates/codepuppy-ui" }\n' + extra],
    ["crates/codepuppy-ui/Cargo.toml", '[package]\nname="codepuppy-ui"\n[dependencies]\nrune="*"'],
    ["crates/codepuppy-storage/Cargo.toml", '[package]\nname="codepuppy-storage"'],
    ["crates/codepuppy-storage/src/lib.rs", 'const NAME: &str = "settings.json";'],
  ])
}

test("a feature uses the UI while the path belongs to storage", () => {
  const tree = declarations()
  expect(() => checkManifests(tree, rules)).not.toThrow()
  tree.set("features/settings/src/lib.rs", 'fn open() { read("default.dat") }')
  expect(() => checkManifests(tree, rules)).toThrow("G1")
})

test("a second decision authority, a view writer and an unowned contract are rejected", () => {
  const policy = structuredClone(architecture)
  policy.authority.opencode.push("tool-policy-execution-gate")
  expect(() => checkPolicy(policy, catalog.contracts)).toThrow("G2")
  const other = structuredClone(architecture)
  other.writers["model-choice"] = "feature-models"
  expect(() => checkPolicy(other, catalog.contracts)).toThrow("G2")
  expect(() => checkPolicy(architecture, { ...catalog.contracts, Incomplete: { writer: "missing" } })).toThrow("G3")
})

test("target, build, optional, renamed and inherited dependencies obey the same graph", () => {
  for (const edge of [
    'files = { workspace=true }',
    '[target.\'cfg(windows)\'.build-dependencies]\nfiles={package="codepuppy-storage",path="../../crates/codepuppy-storage"}',
    'kit={ package="opencode-kit", version="*", optional=true }',
    '[dev-dependencies]\nsdk={package="opencode-ai",version="*"}',
    'copy={package="codepuppy-ui", path="../../crates/codepuppy-storage"}',
  ]) expect(() => checkManifests(declarations(edge), rules)).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-session", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-settings", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-models", "rune", "test")).toThrow("G4")
})

test("ordinary third-party libraries remain usable while controlled families stay isolated", () => {
  expect(() => rules.checkEdge("codepuppy-settings", "serde", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-storage", "serde_json", "test")).not.toThrow()
  for (const key of ["rune-kit-core", "opencode-kit", "opencode-ai", "session-view", "terminal", "codepuppy-new"]) {
    expect(() => rules.checkEdge("codepuppy-settings", key, "test")).toThrow("G4")
  }
})

test("sources without a workspace and cycles cannot silently disable validation", () => {
  expect(() => checkManifests(new Map([["src/lib.rs", ""]]), rules)).toThrow("G4")
  const policy = structuredClone(architecture)
  policy.allowed_layer_edges.adapter.push("application")
  expect(() => checkPolicy(policy, catalog.contracts)).toThrow("G4 cycle")
})
