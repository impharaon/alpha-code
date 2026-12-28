// `#1889` §4.4 item 3: the preinstall seed, its lock, the maintainer sync script and the offline integrity check;
// plus the legacy factory-link cleanup that replaced the factory-skill bypass.
import { afterEach, expect, test } from "bun:test"
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { KERNEL_REVISION, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"
import { syncFromDirectory } from "../../../../scripts/sync-preinstall-seed"
import { agentZip, catalogFixture, catalogWithPackages } from "../../test-fixtures/catalog-v2/fixture"
import { cleanupLegacyFactorySkillLinks } from "./factory-skills"
import {
  FIRST_PARTY_LOCK_PATH, FIRST_PARTY_RELEASE_REPOSITORY, FIRST_PARTY_RELEASE_SCHEMA, PREINSTALL_SEED_PATH,
  compareSemver, decodePreinstallSeed, manifestSha256Hex, readPreinstallSeed, seedPackageFiles, semverGt, verifyPreinstallSeedIntegrity,
} from "./first-party-seed"
import { prepareCatalogPackage } from "./packages-store/catalog"

const roots: string[] = []
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }) })
const temp = (prefix: string) => { const root = mkdtempSync(join(tmpdir(), prefix)); roots.push(root); return root }

test("semverGt follows SemVer precedence and never treats an unparseable version as newer", () => {
  expect(semverGt("1.2.0", "1.1.9")).toBe(true)
  expect(semverGt("1.10.0", "1.9.0")).toBe(true)
  expect(semverGt("2.0.0", "2.0.0-rc.1")).toBe(true)
  expect(semverGt("2.0.0-rc.10", "2.0.0-rc.2")).toBe(true)
  expect(semverGt("2.0.0-rc.1", "2.0.0-beta")).toBe(true)
  expect(semverGt("1.0.0+build.2", "1.0.0+build.1")).toBe(false)
  for (const [a, b] of [["1.0.0", "1.0.0"], ["1.0.0", "1.0.1"], ["1.0.0-rc.1", "1.0.0"], ["latest", "1.0.0"], ["1.0.0", ""], ["01.0.0", "0.9.0"]])
    expect(semverGt(a!, b!)).toBe(false)
  expect(compareSemver("1.0.0-alpha", "1.0.0-alpha.1")).toBe(-1)
})

// A one-package release as #24 emits it: the fixture's first package with its real ZIP.
async function releaseDirectory(overrides: { manifest?: PluginPackageV2; minKernelRevision?: number } = {}) {
  const dir = temp("first-party-release-")
  const zip = await agentZip()
  const manifest = overrides.manifest ?? { ...catalogFixture().usable[0]!.manifest, version: "1.0.0" }
  mkdirSync(join(dir, "packages"), { recursive: true })
  writeFileSync(join(dir, "packages", "core.zip"), zip)
  const item = (id: string, preinstalled: boolean, distributionSurface: string) => ({
    id, version: manifest.version, minKernelRevision: overrides.minKernelRevision ?? 1, preinstalled, distributionSurface,
    manifest: { ...manifest, id }, manifestSha256Hex: manifestSha256Hex({ ...manifest, id }),
    zipRelPath: "packages/core.zip", zipSha256: "sha256:" + sha256Hex(zip), zipBytes: zip.length,
  })
  writeFileSync(join(dir, "release-manifest.json"), JSON.stringify({
    schema: FIRST_PARTY_RELEASE_SCHEMA, releaseVersion: "2026.12.02.1", gitRepository: FIRST_PARTY_RELEASE_REPOSITORY, gitCommit: "b".repeat(40),
    packages: [item(manifest.id, true, "catalog-v2"), item(manifest.id + "-ondemand", false, "catalog-v2"), item(manifest.id + "-marketplace", true, "claude-marketplace-only")],
  }))
  return { dir, zip, manifest }
}
function resourcesDirectory() {
  const root = temp("first-party-resources-")
  mkdirSync(join(root, "catalog-v2", "packages"), { recursive: true })
  writeFileSync(join(root, "catalog-v2", "packages", "stale.zip"), "stale")
  return root
}

test("sync --from-dir seeds only preinstalled catalog-v2 packages, pins them in the lock and passes the offline check", async () => {
  const { dir, zip, manifest } = await releaseDirectory()
  const resources = resourcesDirectory()
  expect(syncFromDirectory(dir, resources)).toEqual([])
  const seed = readPreinstallSeed(resources)
  expect([seed.releaseVersion, seed.gitCommit, seed.kernelRevision, seed.packages.map(item => item.id)]).toEqual(["2026.12.02.1", "b".repeat(40), KERNEL_REVISION, [manifest.id]])
  const zipRelPath = `packages/${manifest.id.replace(/[^A-Za-z0-9._-]/g, ".")}-${sha256Hex(zip)}.zip`
  expect(seed.packages[0]).toMatchObject({ version: "1.0.0", preinstalled: true, zipRelPath, zipSha256: "sha256:" + sha256Hex(zip), zipBytes: zip.length })
  const lock = JSON.parse(readFileSync(join(resources, FIRST_PARTY_LOCK_PATH), "utf8"))
  expect(lock).toMatchObject({
    releaseVersion: "2026.12.02.1", gitCommit: "b".repeat(40),
    releaseManifestSha256: sha256Hex(readFileSync(join(dir, "release-manifest.json"))),
    preinstallSeedSha256: sha256Hex(readFileSync(join(resources, PREINSTALL_SEED_PATH))),
    packages: [{ id: manifest.id, version: "1.0.0", zipRelPath, zipSha256: "sha256:" + sha256Hex(zip), zipBytes: zip.length }],
  })
  // The unpinned ZIP from before the sync is gone; the seed ZIP is byte-identical to the release's.
  expect(existsSync(join(resources, "catalog-v2", "packages", "stale.zip"))).toBe(false)
  expect(sha256Hex(readFileSync(join(resources, "catalog-v2", zipRelPath)))).toBe(sha256Hex(zip))
  // The seed's files are the manifest tree, from the committed ZIP.
  const files = await seedPackageFiles(resources, seed.packages[0]!)
  expect([...files.keys()].sort()).toEqual((manifest.materialization === "copy" ? manifest.tree : []).flatMap(node => node.kind === "file" ? [node.path] : []).sort())
})

test("the offline check catches a changed seed, a changed ZIP, a missing ZIP and an unpinned ZIP", async () => {
  const { dir, manifest } = await releaseDirectory()
  const resources = resourcesDirectory()
  syncFromDirectory(dir, resources)
  const seedFile = join(resources, PREINSTALL_SEED_PATH)
  const zipFile = join(resources, "catalog-v2", readPreinstallSeed(resources).packages[0]!.zipRelPath!)
  const original = { seed: readFileSync(seedFile), zip: readFileSync(zipFile) }
  writeFileSync(seedFile, Buffer.concat([original.seed, Buffer.from(" ")])) // still a valid seed, different bytes
  expect(verifyPreinstallSeedIntegrity(resources).join("\n")).toContain("sha256 differs from the lock")
  writeFileSync(seedFile, original.seed)
  writeFileSync(zipFile, Buffer.concat([original.zip, Buffer.from("x")]))
  expect(verifyPreinstallSeedIntegrity(resources).join("\n")).toContain("bytes differ from the lock")
  rmSync(zipFile)
  expect(verifyPreinstallSeedIntegrity(resources).length).toBeGreaterThan(0)
  writeFileSync(zipFile, original.zip)
  writeFileSync(join(resources, "catalog-v2", "packages", "extra.zip"), "x")
  expect(verifyPreinstallSeedIntegrity(resources)).toEqual(["catalog-v2/packages/extra.zip: not pinned by the lock"])
  rmSync(join(resources, "catalog-v2", "packages", "extra.zip"))
  expect(verifyPreinstallSeedIntegrity(resources)).toEqual([])
  expect(manifest.id).toBeTruthy()
})

test("sync refuses a release whose ZIP differs from its declaration, a manifest digest that lies, or a package needing a newer kernel", async () => {
  const { dir } = await releaseDirectory()
  writeFileSync(join(dir, "packages", "core.zip"), "changed after publishing")
  expect(() => syncFromDirectory(dir, resourcesDirectory())).toThrow("ZIP differs from its declared bytes or sha256")
  const lying = await releaseDirectory()
  const release = JSON.parse(readFileSync(join(lying.dir, "release-manifest.json"), "utf8"))
  release.packages[0].manifestSha256Hex = "0".repeat(64)
  writeFileSync(join(lying.dir, "release-manifest.json"), JSON.stringify(release))
  expect(() => syncFromDirectory(lying.dir, resourcesDirectory())).toThrow("manifestSha256Hex")
  const newer = await releaseDirectory({ minKernelRevision: KERNEL_REVISION + 1 })
  expect(() => syncFromDirectory(newer.dir, resourcesDirectory())).toThrow(`this app has ${KERNEL_REVISION}`)
})

test("the seed decoder refuses what the lock could not pin: duplicates, a non-preinstalled entry, a manifest that is not the entry's", () => {
  const manifest = { ...catalogFixture().usable[0]!.manifest, version: "1.0.0" }
  const seed = (packages: unknown[]) => ({ schema: "codepuppy.preinstall-seed.v1", releaseVersion: "r", gitCommit: "", kernelRevision: KERNEL_REVISION, packages })
  const item = { id: manifest.id, version: "1.0.0", preinstalled: true, manifest }
  expect(decodePreinstallSeed(seed([item])).packages).toHaveLength(1)
  expect(() => decodePreinstallSeed(seed([item, item]))).toThrow("duplicate package")
  expect(() => decodePreinstallSeed(seed([{ ...item, preinstalled: false }]))).toThrow("every seed package is preinstalled")
  expect(() => decodePreinstallSeed(seed([{ ...item, version: "2.0.0" }]))).toThrow("id/version differ")
  expect(() => decodePreinstallSeed(seed([{ ...item, zipRelPath: "../escape.zip", zipSha256: "sha256:" + "0".repeat(64), zipBytes: 1 }]))).toThrow("invalid relative path")
})

test("the committed seed and lock in this tree pass the offline check", () => {
  expect(verifyPreinstallSeedIntegrity(new URL("../../../ext/resources", import.meta.url).pathname)).toEqual([])
})

test("a catalog package without a payload URL installs from the seed ZIP, never a download, and only with the seed's exact manifest", async () => {
  const { dir, manifest } = await releaseDirectory()
  const resources = resourcesDirectory()
  syncFromDirectory(dir, resources)
  const catalog = catalogWithPackages(manifest)
  const item = catalog.usable[0]!
  const withoutPayload = { ...catalog, usable: [{ manifest: item.manifest }] } as typeof catalog
  const prepared = await prepareCatalogPackage({ catalog: withoutPayload, packageId: manifest.id, resourcesRoot: resources, fetchAsset: async () => { throw Error("unexpected download") } })
  expect(prepared.files).toEqual(await seedPackageFiles(resources, readPreinstallSeed(resources).packages[0]!))
  // A different manifest under the same id does not borrow the seed's files.
  const other = { ...withoutPayload, usable: [{ manifest: { ...manifest, version: "9.9.9" } }] } as typeof catalog
  await expect(prepareCatalogPackage({ catalog: other, packageId: manifest.id, resourcesRoot: resources })).rejects.toThrow("ZIP file set differs from the manifest tree")
})

test("legacy factory links are removed; user content, foreign links and the escape hatch are left alone", () => {
  const home = temp("legacy-factory-")
  const codepuppyRoot = join(home, "env")
  const opencodeHome = join(home, "opencode")
  for (const dir of [join(codepuppyRoot, "skills"), join(opencodeHome, "skill")]) mkdirSync(dir, { recursive: true })
  const app = "/Applications/Code Puppy.app/Contents/Resources"
  symlinkSync(`${app}/factory-skills/agent-creator`, join(codepuppyRoot, "skills", "agent-creator"))
  symlinkSync("/repo/packages/ui-mac/resources/skills/skill-creator", join(opencodeHome, "skill", "skill-creator"))
  symlinkSync("/their/skills/agent-creator", join(codepuppyRoot, "skills", "plugin-helper")) // other name ⇒ not ours
  symlinkSync(`${app}/factory-skills/other`, join(codepuppyRoot, "skills", "mine")) // name differs from target ⇒ not ours
  mkdirSync(join(codepuppyRoot, "skills", "installed"))
  const result = cleanupLegacyFactorySkillLinks({ codepuppyRoot, opencodeHome })
  expect(result.removed.sort()).toEqual([join(codepuppyRoot, "skills", "agent-creator"), join(opencodeHome, "skill", "skill-creator")].sort())
  expect(existsSync(join(opencodeHome, "skill"))).toBe(false) // emptied ⇒ removed
  for (const kept of ["plugin-helper", "mine", "installed"]) expect(lstatSync(join(codepuppyRoot, "skills", kept))).toBeTruthy()
  expect(cleanupLegacyFactorySkillLinks({ codepuppyRoot, opencodeHome })).toEqual({ removed: [], skipped: [] })
  // REQ-059 escape hatch: nothing is touched.
  symlinkSync(`${app}/factory-skills/agent-creator`, join(codepuppyRoot, "skills", "agent-creator"))
  process.env.CODEPUPPY_LEGACY_INSTALL_ROOT = "1"
  try { expect(cleanupLegacyFactorySkillLinks({ codepuppyRoot, opencodeHome }).removed).toEqual([]) }
  finally { delete process.env.CODEPUPPY_LEGACY_INSTALL_ROOT }
  expect(lstatSync(join(codepuppyRoot, "skills", "agent-creator")).isSymbolicLink()).toBe(true)
})
