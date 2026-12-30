import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { readNativeModule } from "./engine-native"
import { checkFoundation } from "./foundation"
import type { LayersSorted } from "./g5"
import { readHostUseCases } from "./g5-host"
import { analyzeHostMethods, compareHostScopes, readPriorEnforcedMethods } from "./g5-methods"
import type { PlanTablesSnapshot } from "./plan-tables"
import { checkG6 } from "./g6"
import { checkEngineChanges, checkG7 } from "./g7"
import { checkG8 } from "./g8"
import { checkG9, readG9Options } from "./g9"
import { checkG12 } from "./g12"
import { checkG10, readG10Inputs } from "./g10"
import { checkG11Native, readDecisionRegistry, readG11Files } from "./g11"
import { checkSamples } from "./samples"
import { checkG5, checkManifests, checkPolicy, checkRepoManifestLocations, readWorkspaceSources } from "./rules"
import { directory, verifySnapshot } from "./snapshot"
import { readInventory, verifyUpstreamInventory } from "./upstream-inventory"
import { checkT08 } from "./t08-consumers"
import { T24_MUTATIONS, UNPROVEN, missedMutations, verifyT24Parity } from "./verify-t24-parity"
import { checkWire, readWireInputs } from "./wire"

const root = resolve(import.meta.dir, "../..")
const commit = verifySnapshot()
const read = (name: string) => Bun.file(join(directory, name)).json()
const policy = await read("architecture.json")
const catalog = await read("contracts.json")
const moduleStandards = await read("module-standards.json")
const rustWorkspaces = await read("rust-workspaces.json")
const capabilityWiring = await read("capability-wiring.json")
const planTables = await read("plan-tables.json") as PlanTablesSnapshot
const runtime = {
  components: await read("runtime-components.json"),
  resources: await read("runtime-resources.json"),
  transitions: await read("runtime-transitions.json"),
  benchmarks: await read("runtime-benchmarks.json"),
}
const rules = checkPolicy(policy, catalog.contracts)
checkFoundation(policy, { moduleStandards, capabilityWiring, rustWorkspaces, runtime })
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
checkRepoManifestLocations(repoManifests, policy.workspace, rules.layers, { inventory, rustWorkspaces, native: readNativeModule(root, policy.workspace) })

const files = readWorkspaceSources(workspace)
if (files.size) {
  assert(files.has("Cargo.toml") && files.has("Cargo.lock"),
    "G4 expected both Cargo.toml and Cargo.lock in " + policy.workspace)
  // Once the native tree exists, every registered crate must be present; a partial workspace fails closed.
  checkManifests(files, rules, { requireCompleteWorkspace: true })
}
const samples = files.size ? checkSamples(root) : undefined
const wire = files.size ? checkWire(files, readWireInputs(root)) : undefined
let layers: LayersSorted | undefined
const g5 = files.size
  ? checkG5(files, rules, moduleStandards, { priorEnforced: readPriorEnforcedMethods(root, policy.workspace) }, sorted => { layers = sorted })
  : undefined
const hostMethods = files.size ? analyzeHostMethods(files) : undefined
const hostScopes = files.size && planTables.tables.designScopes
  ? compareHostScopes(readHostUseCases(files, { name: "codepuppy-desktop", dir: "apps/desktop" }), planTables.tables.designScopes)
  : undefined
const g6 = files.size ? checkG6(files, rules, capabilityWiring, moduleStandards) : undefined
const g7 = files.size ? checkG7(files, rules, runtime) : undefined
if (g7) await checkEngineChanges()
const g8 = files.size ? checkG8(files, rules) : undefined
const g9 = files.size ? checkG9(readG9Options(root)) : undefined
const g10 = files.size ? checkG10(files, readG10Inputs(root)) : undefined
const registry = readDecisionRegistry(root)
checkG12()
console.log("G12 evidence controls checked, no product acceptance inferred")
const g11 = checkG11Native(readG11Files(root, registry), registry)
const t08 = checkT08()
const t24 = verifyT24Parity()
assert(t24.ok, "T24/EP-14 parity failed:\n" + t24.errors.join("\n"))
const missed = missedMutations()
assert.equal(missed.length, 0, "T24 negative mutations missed: " + missed.join(", "))
console.log("G1–G4 policy", commit, files.size
  ? "checked declarations in " + files.size + " Rust inputs across all " + rules.layers.size + " crates"
  : "no native sources or manifests yet. Native acceptance is unverified.")
console.log("G4 upstream", inventory.source + "@" + inventory.revision, inventory.manifests.length, "manifests,",
  upstream.crossVerified ? "re-derived from the pinned git tree" : "committed inventory (pinned commit not fetched)")
if (samples) {
  console.log("Native samples:", samples.samples, "files with their origin and digest,", samples.files, "native sources without a path into the released client")
}
if (wire) {
  console.log("G3 cross-language wire:", wire.contracts, "contracts by", wire.documents, "document vectors and", wire.behaviour,
    "behaviour vectors, Rust types derived again from TypeScript")
}
if (g5) console.log("G5 public module APIs checked across " + g5.crates + " crates")
if (hostMethods) {
  const { totalFiles, enforcedFiles, totalHints } = hostMethods.counts
  const open = hostMethods.hints.filter(hint => hint.answerStatus !== "answered")
  console.log("G5 host methods:", enforcedFiles, "of", totalFiles, "files enforced;", totalHints, "hints,", totalHints - open.length, "answered and",
    open.length, "open in files that are only observed (g5-methods.ts lists them)")
}
if (layers) {
  assert.equal(layers.void.length, 0, "g5-layer-answers.ts names what is not found any more; take it off:\n  " + layers.void.join("\n  "))
  console.log("G5 around the domains:", layers.answered.length, "findings answered,", layers.unsettled.length, "known and not settled,", layers.observed.length, "in files another change works on")
  for (const one of [...layers.unsettled, ...layers.observed]) console.log("  " + one.file + ":" + one.line, one.fn, one.why)
}
if (hostScopes) {
  assert(
    hostScopes.missingOwnerRow.length === 0 && hostScopes.missingScope.length === 0,
    "G5 host scopes drift vs design §6.14: missing owner rows=" +
      (hostScopes.missingOwnerRow.map(s => s.name).join(", ") || "none") +
      "; missing scopes=" +
      (hostScopes.missingScope.map(s => s.group).join(", ") || "none"),
  )
  console.log(
    "G5 host scopes:", hostScopes.registered.length, "registered,", hostScopes.design.length, "in design §6.14;",
    "missing owner rows:", hostScopes.missingOwnerRow.map(s => s.name).join(", ") || "none",
    "| missing scopes:", hostScopes.missingScope.map(s => s.group).join(", ") || "none",
  )
}
if (g6) console.log("G6 production composition:", g6.capabilities, "capabilities on real adapters across", g6.ports, "ports")
if (g7) {
  console.log("G7 runtime lifecycle:", g7.transitions, "transitions,", g7.kinds, "resource kinds,", g7.axes, "invalidation axes and",
    g7.invariants, "per-run invariants proven by", g7.tests, "tests")
}
if (g8) {
  console.log("G8 product entries:", g8.entries, "entries,", g8.actions, "actions and", g8.proofs, "proofs by", g8.tests, "tests")
}
if (g9) {
  console.log("G9 Rust origins:", g9.classes.desktop, "desktop,", g9.classes.upstream, "upstream and", g9.classes.engineNative,
    "engine-native manifests,", g9.desktop, "desktop crates without an engine-only link,", g9.sources, "sources without a model call or loader")
}
if (g10) {
  console.log("G10 native candidate:", g10.proofs, "proofs by", g10.tests, "tests,", g10.refused, "refused contents,",
    Object.entries(g10.platforms).map(([name, status]) => name + " " + status).join(", "))
}
console.log("G11 native decision citations in force:", g11.cited, "in", g11.files, "files")
console.log("T08 shared packages: the kernel and the desktop on", t08.definitions, "definitions with", t08.differences, "named differences, the engine's snapshot reader on",
  t08.reader.valid, "valid and", t08.reader.malformed, "malformed ones, of which it reads", t08.reader.loaded)
const { surfaces, entrypoints, upstreamGroups, activeAuthorities, candidate } = t24.summary
console.log("T24 parity:", surfaces, "surfaces,", entrypoints, "entry points,", upstreamGroups, "upstream groups and", activeAuthorities,
  "authorities,", T24_MUTATIONS.length, "deletions, exchanges and placeholders caught.", candidate.unproven, "of", candidate.entries, `entries are ${UNPROVEN}:`,
  candidate.sourceCommit.slice(0, 10) + ", package", candidate.bundleSha256.slice(0, 10) + ", built from", candidate.current ? "what lies here" : "other inputs than lie here")
