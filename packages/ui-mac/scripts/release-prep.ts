#!/usr/bin/env bun
// R-08 (design §4.8, AC-06): `bun run release:prep <ver>` — prepare a desktop release in the current checkout.
//
// Fixed order, first failure stops with its stage code, nothing is committed, pushed or reset:
//   1. read: strict version, the pinned Bun, the shapes of every version copy (before anything is modified);
//   2. version: packages/ui-mac/package.json + every alpha-code consumer pin's consumer_version, then `bun install`
//      with HUSKY=0 (bun writes bun.lock); core.hooksPath and .githooks must be unchanged, and no copy may drift;
//   3. catalog: the existing sync-catalog-snapshot.mjs (signed stable Catalog V2, remote only);
//   4. samples: when a fixture's engine identity drifted, run the sampler's default set once, then require none stale;
//   5. preflight (verifyReleasePreparation): replay the stored catalog snapshot offline, upstream anchors, old-name scan,
//      and the packaging gate's plain-Node electron-vite config load.
// A rerun with the same version and the same signed catalog changes nothing and does not resample.
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { channelStatePath, refreshChannelCatalog } from "../src/main/catalog-channels"
import { openPackagesStore } from "../src/main/packages-store/index"
import { engineIdentity, staleFixtures, type EngineIdentity } from "../test-fixtures/engine-adapter-sampler/engine-identity"
import { checkMainBuildConfiguration } from "./packaging-gate"
import {
  ReleaseError,
  SHIPPED_VERSION_FILE,
  consumerPinFiles,
  driftingSites,
  parseReleaseVersion,
  shippedVersion,
  versionSites,
  type ReleaseVersion,
} from "./release-version"
import { runReleaseCli } from "./release-verify"

const UI_MAC = "packages/ui-mac"
const SAMPLER = "packages/ui-mac/test-fixtures/engine-adapter-sampler/sample.ts"
const FIXTURE_DIR = "packages/ui-mac/src/engine-adapter/fixtures"
const CATALOG_SNAPSHOT = "packages/ui-mac/resources/catalog-v2/snapshot.json"
const CATALOG_METADATA = "packages/ui-mac/src/renderer/extensions/codepuppy-catalog.snapshot.json"
const PREFLIGHT_TESTS = ["src/renderer/codepuppy-ui/upstream-anchors.test.ts", "src/main/old-name-scan.test.ts"]

export type ReleasePreparationReceipt = {
  version: ReleaseVersion
  sourceCommit: string
  changedPaths: readonly string[]
  catalog: { version: string; snapshotDigest: string; sha256: string }
  fixtureIdentity: EngineIdentity
  resampled: boolean
}

export async function prepareDesktopRelease(input: { repoRoot: string; version: string }): Promise<ReleasePreparationReceipt> {
  const root = input.repoRoot
  const version = parseReleaseVersion(input.version)
  assertPinnedBun(root)
  versionSites(root) // every copy's shape is readable before the first write
  const before = new Set(porcelainPaths(root))

  const synchronized = await synchronizeReleaseVersion({ repoRoot: root, version })

  const sync = spawnSync("bun", ["scripts/sync-catalog-snapshot.mjs"], { cwd: join(root, UI_MAC), stdio: "inherit" })
  if (sync.status !== 0) throw new ReleaseError("release-prep-catalog", `sync-catalog-snapshot.mjs exited ${sync.status ?? sync.signal} (offline, invalid signature/tree or a sequence rollback)`)

  let resampled = false
  if (staleFixtures(readFixtures(root), engineIdentity(root)).length > 0) {
    const sample = spawnSync("bun", [SAMPLER], { cwd: root, stdio: "inherit" })
    if (sample.status !== 0) throw new ReleaseError("release-prep-fixtures", `${SAMPLER} exited ${sample.status ?? sample.signal}`)
    resampled = true
  }

  const verified = await verifyReleasePreparation({ repoRoot: root, version })
  const changedPaths = [...new Set([...synchronized, ...porcelainPaths(root).filter((path) => !before.has(path))])].sort()
  return { ...verified, changedPaths, resampled }
}

/** Version source + every consumer pin, then `bun install`; returns the paths whose bytes changed. */
export async function synchronizeReleaseVersion(input: { repoRoot: string; version: ReleaseVersion }): Promise<readonly string[]> {
  const root = input.repoRoot
  const changed = writeReleaseVersion(root, input.version)
  const hooks = hooksState(root)
  const lock = digest(join(root, "bun.lock"))
  const install = spawnSync("bun", ["install"], { cwd: root, env: { ...process.env, HUSKY: "0" }, stdio: "inherit" })
  if (install.status !== 0) throw new ReleaseError("release-prep-install", `bun install exited ${install.status ?? install.signal}`)
  if (hooksState(root) !== hooks)
    throw new ReleaseError("release-prep-hooks", "bun install changed core.hooksPath or .githooks — the repository's push gate must stay as it was")
  const drift = driftingSites(root)
  if (drift.length > 0)
    throw new ReleaseError("release-prep-version-drift", drift.map((site) => `${site.where} = ${site.declared} (${site.howToFix})`).join("\n"))
  if (digest(join(root, "bun.lock")) !== lock) changed.push("bun.lock")
  return changed
}

/**
 * Write the version into packages/ui-mac/package.json and every consumer pin's consumer_version, touching only those
 * fields (producer schema, commit and hash stay as they are). Returns the repository-relative paths that changed.
 */
export function writeReleaseVersion(root: string, version: ReleaseVersion): string[] {
  const edit = (path: string, field: RegExp): [string, string] | undefined => {
    const text = readFileSync(join(root, path), "utf8")
    const matches = text.match(new RegExp(field.source, "gm"))
    if (matches?.length !== 1) throw new ReleaseError("release-prep-shape", `${path}: expected exactly one ${field.source}, found ${matches?.length ?? 0}`)
    const next = text.replace(new RegExp(field.source, "m"), (_whole, head: string) => `${head}${JSON.stringify(version)}`)
    return next === text ? undefined : [path, next]
  }
  // Every target is read and edited in memory first, so a bad shape stops before the first byte is written.
  const edits = [
    edit(SHIPPED_VERSION_FILE, /^(  "version":\s*)"[^"]*"/),
    ...consumerPinFiles(root).map((pin) => edit(pin, /^(\s*"consumer_version":\s*)"[^"]*"/)),
  ].filter((entry): entry is [string, string] => entry !== undefined)
  for (const [path, next] of edits) writeFileSync(join(root, path), next)
  return edits.map(([path]) => path)
}

/** The read-only half of prep, reused by release:cut on its detached checkout: nothing is refreshed or resampled. */
export async function verifyReleasePreparation(input: {
  repoRoot: string
  version: ReleaseVersion
}): Promise<Omit<ReleasePreparationReceipt, "changedPaths" | "resampled">> {
  const root = input.repoRoot
  const notPrepared = (detail: string) => new ReleaseError("release-source-not-prepared", `${detail} — run release:prep ${input.version} and land it on origin/alpha`)
  if (shippedVersion(root) !== input.version) throw notPrepared(`${SHIPPED_VERSION_FILE} is ${shippedVersion(root)}, not ${input.version}`)
  const drift = driftingSites(root)
  if (drift.length > 0) throw notPrepared(`version copies drifted: ${drift.map((site) => `${site.where} = ${site.declared}`).join("; ")}`)
  const fixtureIdentity = engineIdentity(root)
  const stale = staleFixtures(readFixtures(root), fixtureIdentity)
  if (stale.length > 0) throw notPrepared(`stale engine fixtures: ${stale.join("; ")}`)
  const catalog = await verifyStoredCatalog(root)

  const ui = join(root, UI_MAC)
  for (const test of PREFLIGHT_TESTS) {
    const result = spawnSync("bun", ["test", test], { cwd: ui, stdio: "inherit" })
    if (result.status !== 0) throw new ReleaseError("release-prep-preflight", `bun test ${test} exited ${result.status ?? result.signal}`)
  }
  try {
    await checkMainBuildConfiguration({ packageDir: ui, channel: "prod", environment: "prod" })
  } catch (error) {
    throw new ReleaseError("release-prep-preflight", error instanceof Error ? error.message : String(error))
  }

  const head = spawnSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" })
  if (head.status !== 0) throw new ReleaseError("release-prep-git", `git rev-parse HEAD failed: ${head.stderr.trim()}`)
  return { version: input.version, sourceCommit: head.stdout.trim(), catalog, fixtureIdentity }
}

/**
 * Re-verify the stored signed snapshot through the production channel consumer, replaying only its stored bytes:
 * every network request is refused, so the result is the snapshot's own verified identity (source "cache").
 */
async function verifyStoredCatalog(root: string) {
  const metadata = JSON.parse(readFileSync(join(root, CATALOG_METADATA), "utf8")) as { version?: string; snapshotDigest?: string; sha256?: string }
  const scratch = mkdtempSync(join(tmpdir(), "release-prep-catalog-"))
  const store = openPackagesStore({ userDataPath: scratch, pluginDataHome: join(scratch, "engine"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })
  try {
    store.recover()
    const state = channelStatePath(scratch)
    mkdirSync(dirname(state), { recursive: true })
    writeFileSync(state, readFileSync(join(root, CATALOG_SNAPSHOT)))
    const result = await refreshChannelCatalog(scratch, "stable", {
      store,
      fetchImpl: (async (request: string | URL | Request) => {
        throw new Error(`release preparation replays the stored snapshot only (refused ${String(request)})`)
      }) as unknown as typeof fetch,
    })
    if (result.source === "none") throw new ReleaseError("release-prep-catalog", `stored Catalog V2 snapshot does not verify: ${result.error}`)
    if (!result.snapshotDigest) throw new ReleaseError("release-prep-catalog", "stored Catalog V2 snapshot carries no snapshot digest")
    const catalog = { version: result.version, snapshotDigest: result.snapshotDigest, sha256: result.sha256 }
    if (catalog.version !== metadata.version || catalog.snapshotDigest !== metadata.snapshotDigest || catalog.sha256 !== metadata.sha256)
      throw new ReleaseError("release-prep-catalog", `${CATALOG_METADATA} ${JSON.stringify(metadata)} does not describe the verified snapshot ${JSON.stringify(catalog)}`)
    return catalog
  } finally {
    await store.close()
    rmSync(scratch, { recursive: true, force: true })
  }
}

function readFixtures(root: string): Record<string, { _engine?: EngineIdentity }> {
  const dir = join(root, FIXTURE_DIR)
  return Object.fromEntries(
    readdirSync(dir)
      .filter((name) => name.endsWith(".json"))
      .map((name) => [name, JSON.parse(readFileSync(join(dir, name), "utf8")) as { _engine?: EngineIdentity }]),
  )
}

/** The sampler and bun.lock must come from the Bun the repository pins (root packageManager). */
function assertPinnedBun(root: string) {
  const pinned = (JSON.parse(readFileSync(join(root, "package.json"), "utf8")) as { packageManager?: string }).packageManager
  const bun = spawnSync("bun", ["--version"], { encoding: "utf8" })
  if (bun.status !== 0) throw new ReleaseError("release-prep-tools", "bun is not available")
  if (pinned !== `bun@${bun.stdout.trim()}`) throw new ReleaseError("release-prep-tools", `bun ${bun.stdout.trim()} is not the repository's ${pinned}`)
}

function hooksState(root: string) {
  const hooksPath = spawnSync("git", ["config", "--get", "core.hooksPath"], { cwd: root, encoding: "utf8" }).stdout.trim()
  const dir = join(root, ".githooks")
  const files = existsSync(dir)
    ? readdirSync(dir, { withFileTypes: true }).filter((entry) => entry.isFile()).map((entry) => `${entry.name}:${digest(join(dir, entry.name))}`).sort()
    : []
  return JSON.stringify([hooksPath, files])
}

function porcelainPaths(root: string) {
  const result = spawnSync("git", ["status", "--porcelain", "-z", "--untracked-files=all"], { cwd: root, encoding: "utf8" })
  if (result.status !== 0) throw new ReleaseError("release-prep-git", `git status failed: ${result.stderr.trim()}`)
  return result.stdout.split("\0").filter(Boolean).map((entry) => entry.slice(3))
}

function digest(file: string) {
  return createHash("sha256").update(readFileSync(file)).digest("hex")
}

if (import.meta.main)
  await runReleaseCli("release:prep", async () => {
    const [version, ...rest] = process.argv.slice(2)
    if (!version || rest.length > 0) throw new ReleaseError("release-version-invalid", "usage: release:prep <version>")
    return prepareDesktopRelease({ repoRoot: resolve(import.meta.dir, "../../.."), version })
  })
