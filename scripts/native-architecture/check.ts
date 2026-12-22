import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { checkFoundation } from "./foundation"
import { checkG11Native, readDecisionRegistry, readG11Files } from "./g11"
import { checkG5, checkManifests, checkPolicy, checkRepoManifestLocations, readWorkspaceSources } from "./rules"
import { directory, verifySnapshot } from "./snapshot"
import { readInventory, verifyUpstreamInventory } from "./upstream-inventory"

const root = resolve(import.meta.dir, "../..")
const commit = verifySnapshot()
const read = (name: string) => Bun.file(join(directory, name)).json()
const policy = await read("architecture.json")
const catalog = await read("contracts.json")
const moduleStandards = await read("module-standards.json")
const rustWorkspaces = await read("rust-workspaces.json")
const rules = checkPolicy(policy, catalog.contracts)
checkFoundation(policy, {
  moduleStandards,
  capabilityWiring: await read("capability-wiring.json"),
  rustWorkspaces,
  runtime: {
    components: await read("runtime-components.json"),
    resources: await read("runtime-resources.json"),
    transitions: await read("runtime-transitions.json"),
    benchmarks: await read("runtime-benchmarks.json"),
  },
})
const result = Bun.spawnSync([process.execPath, join(directory, "verify_contracts.mjs"), root, "--worktree"],
  { stdout: "inherit", stderr: "inherit" })
assert.equal(result.exitCode, 0, "G1–G3 candidate configuration, authority or contract check failed")
const workspace = join(root, policy.workspace)
// Every Cargo manifest outside codepuppy-desktop must match the pinned upstream inventory exactly (ADR-061).
const inventory = readInventory()
const upstream = verifyUpstreamInventory(inventory, rustWorkspaces, policy.pins, root)
const manifests = execFileSync("git",
  ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "Cargo.toml", "**/Cargo.toml"],
  { cwd: root, encoding: "utf8" })
const repoManifests = manifests
  .split("\0")
  .filter(Boolean)
  .map(file => ({ file, raw: readFileSync(join(root, file), "utf8") }))
checkRepoManifestLocations(repoManifests, policy.workspace, rules.layers, { inventory, rustWorkspaces })

const files = readWorkspaceSources(workspace)
if (files.size) {
  assert(files.has("Cargo.toml") && files.has("Cargo.lock"),
    "G4 expected both Cargo.toml and Cargo.lock in " + policy.workspace)
  // Once the native tree exists, every registered crate must be present; a partial workspace fails closed.
  checkManifests(files, rules, { requireCompleteWorkspace: true })
}
const g5 = files.size ? checkG5(files, rules, moduleStandards) : undefined
const g11 = checkG11Native(readG11Files(root), readDecisionRegistry(root))
console.log("G1–G4 policy", commit, files.size
  ? "checked declarations in " + files.size + " Rust inputs across all " + rules.layers.size + " crates"
  : "no native sources or manifests yet. Native acceptance is unverified.")
console.log("G4 upstream", inventory.source + "@" + inventory.revision, inventory.manifests.length, "manifests,",
  upstream.crossVerified ? "re-derived from the pinned git tree" : "committed inventory (pinned commit not fetched)")
if (g5) console.log("G5 public module APIs checked across " + g5.crates + " crates")
console.log("G11 native decision citations in force:", g11.cited, "in", g11.files, "files")
