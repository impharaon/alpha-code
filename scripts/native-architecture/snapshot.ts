// Refresh only from a reviewed documentation commit. Normal checks use only tracked local inputs.
import { strict as assert } from "node:assert"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join } from "node:path"

export const directory = join(import.meta.dir, "baseline")
// Design §6.8: the five original rule inputs, the four runtime inputs (§4.9) and the three architecture
// foundation inputs are imported together from one merged documentation commit.
export const names = [
  "architecture.json",
  "contracts.json",
  "recovery.json",
  "settings.example.json",
  "verify_contracts.mjs",
  "runtime-components.json",
  "runtime-resources.json",
  "runtime-transitions.json",
  "runtime-benchmarks.json",
  "module-standards.json",
  "capability-wiring.json",
  "rust-workspaces.json",
  // The scenes of the permissions and the form of what is found of each (execution-permissions.md §6).
  "permission-acceptance.json",
  "permission-evidence.schema.json",
]
const source = "docs/specs/codepuppy-native-upgrade/assets"
const origin = "impharaon/alpha-work/" + source
const lock = join(directory, "source.lock.json")

function digest(bytes: Uint8Array) {
  return new Bun.CryptoHasher("sha256").update(bytes).digest("hex")
}

export function verifySnapshot(dir = directory) {
  const pin = JSON.parse(readFileSync(join(dir, "source.lock.json"), "utf8"))
  assert.match(pin.commit, /^[0-9a-f]{40}$/)
  assert.equal(pin.source, origin)
  assert.deepEqual(Object.keys(pin.files).sort(), [...names].sort())
  for (const name of names) {
    assert.equal(digest(readFileSync(join(dir, name))), pin.files[name], "Refresh the locked snapshot instead of editing " + name)
  }
  return pin.commit
}

if (import.meta.main) {
  const [repo, commit] = Bun.argv.slice(2)
  assert(repo && /^[0-9a-f]{40}$/.test(commit), "Usage: bun scripts/native-architecture/snapshot.ts <docs-repo> <full-commit>")
  const inputs = names.map(name => ({
    name, bytes: execFileSync("git", ["-C", repo, "cat-file", "blob", commit + ":" + source + "/" + name]),
  }))
  const files = Object.fromEntries(inputs.map(input => [input.name, digest(input.bytes)]))
  for (const input of inputs) await Bun.write(join(directory, input.name), input.bytes)
  await Bun.write(lock, JSON.stringify({ source: origin, commit, files }, null, 2) + "\n")
  console.log("Review the snapshot diff before running the gate:", verifySnapshot())
}
