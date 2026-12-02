#!/usr/bin/env bun
// `#1889` §4.4 item 3: maintainer-only lock update. Takes one codepuppy-plugins release (downloaded with gh, or a local
// release directory), verifies it, and rewrites the preinstall seed committed into the app:
//   packages/ui-mac/resources/first-party-plugins.lock.json
//   packages/ui-mac/resources/catalog-v2/preinstall-seed.json
//   packages/ui-mac/resources/catalog-v2/packages/<id>-<sha256>.zip
// The build never needs cross-repository credentials: it ships what this script committed.
//
//   bun scripts/sync-preinstall-seed.ts --release <tag>
//   bun scripts/sync-preinstall-seed.ts --from-dir <local-release-dir>
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { basename, dirname, join, resolve } from "node:path"
import { FIRST_PARTY_LOCK_PATH, FIRST_PARTY_RELEASE_REPOSITORY, PREINSTALL_SEED_PATH, SEED_ZIP_DIR, seedFromRelease, verifyPreinstallSeedIntegrity, type SeedFromRelease } from "../packages/ui-mac/src/main/first-party-seed"

const RESOURCES = resolve(import.meta.dir, "../packages/ui-mac/resources")

/** Writes the seed, lock and ZIP set; removes ZIPs the new lock no longer pins. Returns the integrity problems after writing. */
export function writePreinstallSeed(resourcesRoot: string, result: SeedFromRelease) {
  const zipDir = join(resourcesRoot, "catalog-v2", SEED_ZIP_DIR)
  mkdirSync(zipDir, { recursive: true })
  const keep = new Set(result.zips.map(zip => zip.relPath))
  for (const name of readdirSync(zipDir)) if (!keep.has(`${SEED_ZIP_DIR}/${name}`)) rmSync(join(zipDir, name))
  for (const zip of result.zips) writeFileSync(join(resourcesRoot, "catalog-v2", zip.relPath), zip.bytes)
  mkdirSync(dirname(join(resourcesRoot, PREINSTALL_SEED_PATH)), { recursive: true })
  writeFileSync(join(resourcesRoot, PREINSTALL_SEED_PATH), result.seedBytes)
  writeFileSync(join(resourcesRoot, FIRST_PARTY_LOCK_PATH), JSON.stringify(result.lock, null, 2) + "\n")
  return verifyPreinstallSeedIntegrity(resourcesRoot)
}

/**
 * `flatAssets`: a GitHub release stores every asset at its top level, so `packages/x.zip` in the manifest is the
 * asset `x.zip`; a local build directory keeps the manifest's relative layout.
 */
export function syncFromDirectory(releaseDir: string, resourcesRoot = RESOURCES, flatAssets = false) {
  const root = resolve(releaseDir)
  const read = (relPath: string) => {
    const file = resolve(root, flatAssets ? basename(relPath) : relPath)
    if (!file.startsWith(root + "/")) throw Error(`release path escapes the release directory: ${relPath}`)
    return readFileSync(file)
  }
  return writePreinstallSeed(resourcesRoot, seedFromRelease(read("release-manifest.json"), read))
}

function arg(name: string) {
  const index = process.argv.indexOf(name)
  return index === -1 ? undefined : process.argv[index + 1]
}

if (import.meta.main) {
  const tag = arg("--release")
  const fromDir = arg("--from-dir")
  if (!tag === !fromDir) {
    console.error("usage: bun scripts/sync-preinstall-seed.ts --release <tag> | --from-dir <local-release-dir>")
    process.exit(2)
  }
  let dir = fromDir
  if (tag) {
    dir = mkdtempSync(join(tmpdir(), "codepuppy-plugins-release-"))
    const download = Bun.spawnSync(["gh", "release", "download", tag, "--repo", FIRST_PARTY_RELEASE_REPOSITORY, "--dir", dir], { stdout: "inherit", stderr: "inherit" })
    if (download.exitCode !== 0) process.exit(download.exitCode ?? 1)
  }
  try {
    const problems = syncFromDirectory(dir!, RESOURCES, tag !== undefined)
    if (problems.length) {
      for (const problem of problems) console.error("✗ " + problem)
      process.exit(1)
    }
    const lock = JSON.parse(readFileSync(join(RESOURCES, FIRST_PARTY_LOCK_PATH), "utf8"))
    console.log(`✓ preinstall seed ${lock.releaseVersion} (${lock.packages.length} packages) @ ${lock.gitCommit}`)
  } catch (error) {
    console.error("✗ " + (error instanceof Error ? error.message : String(error)))
    process.exit(1)
  }
}
