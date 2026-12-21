import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { checkManifests, checkPolicy, checkRepoManifestLocations, readWorkspaceSources } from "./rules"
import { directory, verifySnapshot } from "./snapshot"

const root = resolve(import.meta.dir, "../..")
const commit = verifySnapshot()
const policy = await Bun.file(join(directory, "architecture.json")).json()
const catalog = await Bun.file(join(directory, "contracts.json")).json()
const rules = checkPolicy(policy, catalog.contracts)
const result = Bun.spawnSync([process.execPath, join(directory, "verify_contracts.mjs"), root, "--worktree"],
  { stdout: "inherit", stderr: "inherit" })
assert.equal(result.exitCode, 0, "G1–G3 candidate configuration, authority or contract check failed")
const workspace = join(root, policy.workspace)
// Fail closed on any unregistered Cargo manifest outside codepuppy-desktop and explicitly listed existing Rust packages.
const manifests = execFileSync("git",
  ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "Cargo.toml", "**/Cargo.toml"],
  { cwd: root, encoding: "utf8" })
const repoManifests = manifests
  .split("\0")
  .filter(Boolean)
  .map(file => ({ file, raw: readFileSync(join(root, file), "utf8") }))
checkRepoManifestLocations(repoManifests, policy.workspace, rules.layers)

const files = readWorkspaceSources(workspace)
if (files.size) {
  assert(files.has("Cargo.toml") && files.has("Cargo.lock"),
    "G4 expected both Cargo.toml and Cargo.lock in " + policy.workspace)
  // Once the native tree exists, every registered crate must be present; a partial workspace fails closed.
  checkManifests(files, rules, { requireCompleteWorkspace: true })
}
console.log("G1–G4 policy", commit, files.size
  ? "checked declarations in " + files.size + " Rust inputs across all " + rules.layers.size + " crates"
  : "no native sources or manifests yet. Native acceptance is unverified.")
