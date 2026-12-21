import { strict as assert } from "node:assert"
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { checkManifests, checkPolicy } from "./rules"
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
// Detect a relocated first-party crate without claiming unrelated upstream Rust workspaces.
const manifests = execFileSync("git",
  ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "Cargo.toml", "**/Cargo.toml"],
  { cwd: root, encoding: "utf8" })
for (const file of manifests.split("\0")) {
  if (!file || file.startsWith(policy.workspace + "/") || file.startsWith("packages/desktop/")) continue
  const raw = readFileSync(join(root, file), "utf8")
  if (!file.split("/").includes(policy.workspace) && !raw.includes("codepuppy-") && !raw.includes("feature-")) continue
  const cargo = Bun.TOML.parse(raw) as { package?: { name?: string } }
  assert(!file.split("/").includes(policy.workspace) && !rules.layers.has(cargo.package?.name ?? ""),
    "G4 native package outside " + policy.workspace + ": " + file)
}
const files = new Map<string, string>()
if (existsSync(workspace)) {
  for (const file of new Bun.Glob("**/{Cargo.toml,*.rs}").scanSync({ cwd: workspace, dot: true })) {
    if (!file.startsWith("target/")) files.set(file, readFileSync(join(workspace, file), "utf8"))
  }
}
if (files.size) checkManifests(files, rules)
console.log("G1–G4 policy", commit, files.size ? "checked declarations in " + files.size + " Rust inputs"
  : "no native sources or manifests yet. Native acceptance is unverified.")
