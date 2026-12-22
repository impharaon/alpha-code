// Upstream Rust manifest inventory (ADR-061, rust-workspaces.json `classes.upstream`).
// The inventory is generated from the pinned anomalyco/opencode git tree and committed, so the gate stays
// offline in shallow clones. Whenever the pinned commit is present locally the committed file is regenerated
// in memory and must match exactly; a hand edit or a stale pin fails closed instead of widening the gate.
import assert from "node:assert/strict"
import { execFileSync, spawnSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join, posix, resolve } from "node:path"
import type rustWorkspacesBaseline from "./baseline/rust-workspaces.json"

export type RustWorkspaces = typeof rustWorkspacesBaseline
export type UpstreamManifest = {
  /** Repository-relative manifest path in the pinned tree. */
  path: string
  /** `[package].name`, or `null` for a virtual workspace manifest. */
  package: string | null
  /** Git blob id of the manifest at the pinned revision. */
  blob: string
}
export type UpstreamInventory = {
  source: string
  revision: string
  ownership: "upstream"
  candidateRoots: string[]
  manifests: UpstreamManifest[]
}

export const inventoryFile = join(import.meta.dir, "upstream-rust-inventory.json")
// A pinned commit's tree never changes, so one derivation per process is enough.
const derivedCache = new Map<string, UpstreamInventory>()
const repoRoot = resolve(import.meta.dir, "../..")

function git(root: string, args: string[], input?: string) {
  return execFileSync("git", args, { cwd: root, encoding: "utf8", input, maxBuffer: 64 * 1024 * 1024 })
}

export function hasCommit(root: string, revision: string) {
  return spawnSync("git", ["cat-file", "-e", revision + "^{commit}"], { cwd: root, stdio: "ignore" }).status === 0
}

export function readInventory(file = inventoryFile): UpstreamInventory {
  return JSON.parse(readFileSync(file, "utf8")) as UpstreamInventory
}

/** Reads every Cargo.toml under the candidate roots of the pinned tree, in path order. */
export function generateUpstreamInventory(
  root: string,
  source: string,
  revision: string,
  candidateRoots: string[],
): UpstreamInventory {
  assert.match(revision, /^[0-9a-f]{40}$/, "G4 upstream revision must be a full commit id")
  const listing = git(root, ["ls-tree", "-r", "-z", "--full-tree", revision, "--", ...candidateRoots])
  const blobs = listing
    .split("\0")
    .filter(Boolean)
    .map(line => {
      const [meta, path] = line.split("\t") as [string, string]
      const [, type, blob] = meta.split(" ") as [string, string, string]
      return { type, blob, path }
    })
    .filter(entry => entry.type === "blob" && posix.basename(entry.path) === "Cargo.toml")
    .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))
  // One `cat-file --batch` process reads every manifest blob.
  const batch = execFileSync("git", ["cat-file", "--batch"],
    { cwd: root, input: blobs.map(entry => entry.blob).join("\n") + "\n", maxBuffer: 64 * 1024 * 1024 })
  let pos = 0
  const manifests = blobs.map(entry => {
    const newline = batch.indexOf(10, pos)
    const [blob, type, size] = batch.subarray(pos, newline).toString("utf8").split(" ")
    assert(blob === entry.blob && type === "blob", "G4 cannot read upstream manifest " + entry.path)
    const raw = batch.subarray(newline + 1, newline + 1 + Number(size)).toString("utf8")
    pos = newline + 1 + Number(size) + 1
    const cargo = Bun.TOML.parse(raw) as { package?: { name?: string } }
    return { path: entry.path, package: cargo.package?.name ?? null, blob: entry.blob }
  })
  return { source, revision, ownership: "upstream", candidateRoots: [...candidateRoots], manifests }
}

/**
 * Checks the committed inventory against the pinned upstream reference. Returns whether it was re-derived from
 * local git objects; when the pinned commit is absent (shallow CI) only the committed file is used.
 */
export function verifyUpstreamInventory(
  inventory: UpstreamInventory,
  rustWorkspaces: RustWorkspaces,
  pins: { opencode: string },
  root = repoRoot,
) {
  const upstream = rustWorkspaces.classes.upstream
  assert.equal(upstream.revisionRef, "pins.opencode", "G4 upstream inventory must follow pins.opencode")
  assert.equal(inventory.source, upstream.source, "G4 upstream inventory source drifted from rust-workspaces.json")
  assert.equal(inventory.revision, pins.opencode,
    "G4 upstream inventory was generated from " + inventory.revision + " but architecture.json pins " + pins.opencode +
      "; regenerate with bun scripts/native-architecture/upstream-inventory.ts")
  assert.equal(inventory.ownership, "upstream", "G4 upstream inventory ownership")
  assert.deepEqual(inventory.candidateRoots, upstream.candidateRoots, "G4 upstream inventory candidate roots drifted")
  assert(inventory.manifests.length > 0, "G4 upstream inventory is empty")
  const seen = new Set<string>()
  for (const manifest of inventory.manifests) {
    assert(!seen.has(manifest.path), "G4 duplicate upstream inventory path " + manifest.path)
    seen.add(manifest.path)
    assert(upstream.candidateRoots.some(prefix => manifest.path.startsWith(prefix + "/")),
      "G4 upstream inventory path outside candidate roots " + manifest.path)
  }
  if (!hasCommit(root, pins.opencode)) return { crossVerified: false }
  const key = [root, upstream.source, pins.opencode, ...upstream.candidateRoots].join("\0")
  const derived = derivedCache.get(key) ?? generateUpstreamInventory(root, upstream.source, pins.opencode, upstream.candidateRoots)
  derivedCache.set(key, derived)
  assert.deepEqual(inventory, derived,
    "G4 committed upstream inventory differs from the pinned git tree " + pins.opencode +
      "; regenerate it instead of editing it by hand")
  return { crossVerified: true }
}

if (import.meta.main) {
  const policy = JSON.parse(readFileSync(join(import.meta.dir, "baseline/architecture.json"), "utf8"))
  const workspaces = JSON.parse(readFileSync(join(import.meta.dir, "baseline/rust-workspaces.json"), "utf8"))
  const upstream = workspaces.classes.upstream
  assert(hasCommit(repoRoot, policy.pins.opencode),
    "Fetch the pinned upstream commit " + policy.pins.opencode + " before regenerating the inventory")
  const inventory = generateUpstreamInventory(repoRoot, upstream.source, policy.pins.opencode, upstream.candidateRoots)
  await Bun.write(inventoryFile, JSON.stringify(inventory, null, 2) + "\n")
  console.log("Wrote", inventory.manifests.length, "upstream manifests from", upstream.source + "@" + inventory.revision)
}
