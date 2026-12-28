// `#1889` §4.4 item 3: the two first-party reconcilers against a real packages.db.
import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { KERNEL_REVISION, type PluginPackageV2 } from "@codepuppy/kernel"
import { agentZip, catalogFixture, catalogWithPackages } from "../../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { COMPUTER_USE_PACKAGE_ID, computerUseEnabled } from "../../../ext/host/shared/computer-use-service"
import { reconcilePreinstalledPackages, reconcileRemoteFirstPartyUpdates, type FirstPartyWarning } from "./first-party-reconcile"
import { PREINSTALL_SEED_SCHEMA, readPreinstallSeed, seedPackageFiles, type PreinstallSeedManifestV1, type PreinstallSeedPackage } from "./first-party-seed"
import { commitCatalogPackage, prepareCatalogPackage } from "./packages-store/catalog"
import { hasPreinstalledTombstone, setComponentState, uninstallPackage, upgradePreservingPreferences } from "./packages-store/packages"
import { installedPackages } from "./packages-store/queries"
import { packagesStore } from "./packages-store/service"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

let directory: string
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => { directory = mkdtempSync(join(tmpdir(), "first-party-reconcile-")); ledger = packageStoreFixture(join(directory, "user-data")) })
afterEach(async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) })

const userDataPath = () => join(directory, "user-data")
// The fixture's first package ships its files in agent.zip; a version is all a seed or catalog update changes here.
const base = () => catalogFixture().usable[0]!.manifest
const versioned = (version: string, overrides: Partial<PluginPackageV2> = {}) => ({ ...base(), version, ...overrides }) as PluginPackageV2
const seedOf = (...manifests: PluginPackageV2[]): PreinstallSeedManifestV1 => ({
  schema: PREINSTALL_SEED_SCHEMA, releaseVersion: "2026.12.02.1", gitCommit: "a".repeat(40), kernelRevision: KERNEL_REVISION,
  packages: manifests.map(manifest => ({ id: manifest.id, version: manifest.version!, preinstalled: true, manifest })),
})
const filesOf = async (item: PreinstallSeedPackage) =>
  (await prepareCatalogPackage({ catalog: catalogWithPackages({ ...item.manifest, id: base().id }), packageId: base().id, fetchAsset: agentZip })).files
function reconcile(seed: PreinstallSeedManifestV1, readSeedFiles = filesOf) {
  const warnings: FirstPartyWarning[] = []
  return reconcilePreinstalledPackages({ store: packagesStore(), userDataPath: userDataPath(), seed, readSeedFiles, warn: warning => warnings.push(warning) })
    .then(report => ({ report, warnings }))
}
const preinstalledFlag = (id: string) => packagesStore().read(db => db.prepare("SELECT preinstalled FROM packages WHERE package_id = ? AND scope = 'global'").get(id)?.preinstalled)

test("channel 1: a fresh seed package is installed enabled, every component on, marked preinstalled; a second start changes nothing", async () => {
  const manifest = versioned("1.0.0")
  const first = await reconcile(seedOf(manifest))
  expect(first.report).toMatchObject({ installed: [manifest.id], upgraded: [], failed: [] })
  const installed = installedPackages()[0]!
  expect([installed.manifest.id, installed.manifest.version, installed.enabled, installed.generation]).toEqual([manifest.id, "1.0.0", true, 1])
  expect(installed.entries.every(item => item.enabled)).toBe(true)
  expect(installed.entries.map(item => item.hostName)).toEqual(manifest.entries.map(entry => entry.sourceName))
  expect(preinstalledFlag(manifest.id)).toBe(1)
  const again = await reconcile(seedOf(manifest))
  expect(again.report).toMatchObject({ installed: [], upgraded: [], skipped: [{ packageId: manifest.id, reason: "not-newer" }] })
  expect(installedPackages()[0]!.generation).toBe(1)
})

test("channel 1: the shipped seed adds package:computer-use, enabled, to an installation that already has the four earlier packages", async () => {
  // `#2010` slice B: the committed seed and its ZIPs, not a fixture. Starting the new app over the previous four-package
  // installation installs the fifth package with every component on and leaves the four untouched.
  const resources = join(import.meta.dir, "../../../ext/resources")
  const seed = readPreinstallSeed(resources)
  const readSeedFiles = (item: PreinstallSeedPackage) => seedPackageFiles(resources, item)
  const earlier = seed.packages.filter(item => item.id !== COMPUTER_USE_PACKAGE_ID)
  expect(earlier.map(item => item.id).sort()).toEqual(["package:core-skills", "package:dev-kit", "package:office", "package:video"])
  expect((await reconcile({ ...seed, packages: earlier }, readSeedFiles)).report.installed.sort()).toEqual(earlier.map(item => item.id).sort())
  const generations = new Map(installedPackages().map(pkg => [pkg.manifest.id, pkg.generation]))
  expect(computerUseEnabled(readRuntimeSnapshot(layoutPaths(userDataPath()).engine))).toBe(false)

  const { report, warnings } = await reconcile(seed, readSeedFiles)
  expect(warnings).toEqual([])
  expect(report).toMatchObject({ installed: [COMPUTER_USE_PACKAGE_ID], upgraded: [], failed: [] })
  expect(report.skipped).toEqual(earlier.map(item => ({ packageId: item.id, reason: "not-newer" })))
  const computerUse = installedPackages().find(pkg => pkg.manifest.id === COMPUTER_USE_PACKAGE_ID)!
  const seededVersion = seed.packages.find(item => item.id === COMPUTER_USE_PACKAGE_ID)!.version
  expect(seededVersion).not.toBe("")
  expect([computerUse.manifest.version, computerUse.enabled, computerUse.entries.every(item => item.enabled)]).toEqual([seededVersion, true, true])
  expect(preinstalledFlag(COMPUTER_USE_PACKAGE_ID)).toBe(1)
  for (const [id, generation] of generations) expect(installedPackages().find(pkg => pkg.manifest.id === id)?.generation, id).toBe(generation)
  // What the host, the engine projection and the identity file read: the runtime snapshot now says computer use is on.
  expect(computerUseEnabled(readRuntimeSnapshot(layoutPaths(userDataPath()).engine))).toBe(true)
})

test("channel 1: a package the user removed leaves a tombstone and is never reinstalled", async () => {
  const manifest = versioned("1.0.0")
  await reconcile(seedOf(manifest))
  await uninstallPackage(packagesStore(), manifest.id, "global", true)
  expect(packagesStore().read(db => hasPreinstalledTombstone(db, manifest.id))).toBe(true)
  const { report } = await reconcile(seedOf(versioned("2.0.0")))
  expect(report).toMatchObject({ installed: [], upgraded: [], skipped: [{ packageId: manifest.id, reason: "removed-by-user" }] })
  expect(installedPackages()).toEqual([])
})

test("channel 1: a newer seed upgrades in place and keeps a component the user turned off; an older seed never downgrades", async () => {
  const manifest = versioned("1.0.0")
  await reconcile(seedOf(manifest))
  const off = manifest.entries[0]!.id
  await setComponentState(packagesStore(), userDataPath(), manifest.id, "global", off, false)
  const upgraded = await reconcile(seedOf(versioned("1.2.0")))
  expect(upgraded.report.upgraded).toEqual([manifest.id])
  const after = installedPackages()[0]!
  expect([after.manifest.version, after.enabled, after.generation]).toEqual(["1.2.0", true, 2])
  expect(after.entries.find(item => item.entry.id === off)!.enabled).toBe(false)
  expect(preinstalledFlag(manifest.id)).toBe(1)
  // Older and pre-release seeds are not newer than 1.2.0.
  for (const version of ["1.1.9", "1.2.0", "1.2.0-rc.1"]) {
    const { report } = await reconcile(seedOf(versioned(version)))
    expect(report.skipped).toEqual([{ packageId: manifest.id, reason: "not-newer" }])
  }
  expect(installedPackages()[0]!.manifest.version).toBe("1.2.0")
})

test("channel 1: a newer seed that now needs host code is not applied silently", async () => {
  const manifest = versioned("1.0.0")
  await reconcile(seedOf(manifest))
  const { report } = await reconcile(seedOf(versioned("2.0.0", { risk: { ...base().risk, hostCode: true } })))
  expect(report.skipped).toEqual([{ packageId: manifest.id, reason: "needs-review" }])
  expect(installedPackages()[0]!.manifest.version).toBe("1.0.0")
})

test("channel 1: one failing package (corrupt file, component conflict) is logged and the others still reconcile", async () => {
  const good = versioned("1.0.0")
  const corrupt = versioned("1.0.0", { id: base().id + "-corrupt" })
  // Same component name as `good` but a different definition (entry id) ⇒ the ledger refuses it as a conflict.
  const conflicting = versioned("1.0.0", { id: base().id + "-twin", entries: base().entries.map((entry, index) => index === 0 ? { ...entry, id: entry.id + "-twin" } : entry) as PluginPackageV2["entries"] })
  const { report, warnings } = await reconcile(seedOf(corrupt, good, conflicting), async item => {
    if (item.id === corrupt.id) throw Error("seed ZIP failed integrity verification")
    return filesOf(item)
  })
  expect(report.installed).toEqual([good.id])
  expect(warnings.map(warning => [warning.event, warning.packageId, warning.code])).toEqual([
    ["first-party.preinstall", corrupt.id, "corrupt-file"],
    ["first-party.preinstall", conflicting.id, "component-conflict"],
  ])
  expect(installedPackages().map(pkg => pkg.manifest.id)).toEqual([good.id])
})

test("channel 2: a newer first-party catalog version upgrades a preinstalled package silently and keeps its switches", async () => {
  const manifest = versioned("1.0.0")
  await reconcile(seedOf(manifest))
  const off = manifest.entries[0]!.id
  await setComponentState(packagesStore(), userDataPath(), manifest.id, "global", off, false)
  const remote = versioned("1.5.0", { ownership: { ...base().ownership, distributed: "codepuppy", supportTier: "first-party" } })
  const catalog = catalogWithPackages(remote)
  const prepared: string[] = []
  const result = await reconcileRemoteFirstPartyUpdates({
    store: packagesStore(), userDataPath: userDataPath(), catalog,
    prepare: async packageId => { prepared.push(packageId); return prepareCatalogPackage({ catalog, packageId, fetchAsset: agentZip }) },
  })
  expect(result.upgraded).toEqual([manifest.id])
  expect(prepared).toEqual([manifest.id])
  const after = installedPackages()[0]!
  expect([after.manifest.version, after.entries.find(item => item.entry.id === off)!.enabled, preinstalledFlag(manifest.id)]).toEqual(["1.5.0", false, 1])
})

test("channel 2: not first-party, host code, a new secret, not newer, or not preinstalled ⇒ nothing is prepared or changed", async () => {
  const manifest = versioned("1.0.0")
  await reconcile(seedOf(manifest))
  const firstParty = { ...base().ownership, distributed: "codepuppy", supportTier: "first-party" } as PluginPackageV2["ownership"]
  const cases: PluginPackageV2[] = [
    versioned("2.0.0", { ownership: { ...firstParty, supportTier: "community" } as PluginPackageV2["ownership"] }),
    versioned("2.0.0", { ownership: firstParty, risk: { ...base().risk, hostCode: true } }),
    versioned("2.0.0", { ownership: firstParty, secrets: [{ id: "NEW_TOKEN", componentId: base().entries[0]!.id, label: "NEW_TOKEN", targets: [] }] as PluginPackageV2["secrets"] }),
    versioned("1.0.0", { ownership: firstParty }),
  ]
  for (const remote of cases) {
    const warnings: FirstPartyWarning[] = []
    const result = await reconcileRemoteFirstPartyUpdates({
      store: packagesStore(), userDataPath: userDataPath(), catalog: catalogWithPackages(remote),
      prepare: async () => { throw Error("must not prepare") }, warn: warning => warnings.push(warning),
    })
    expect([result.upgraded, warnings]).toEqual([[], []])
  }
  expect(installedPackages()[0]!.manifest.version).toBe("1.0.0")
  // A package the user installed from the catalog (not preinstalled) is never touched by channel 2.
  await uninstallPackage(packagesStore(), manifest.id, "global", false)
  await commitCatalogPackage(userDataPath(), await prepareCatalogPackage({ catalog: catalogWithPackages(manifest), packageId: manifest.id, fetchAsset: agentZip }), "global", "manual")
  expect(preinstalledFlag(manifest.id)).toBe(0)
  const result = await reconcileRemoteFirstPartyUpdates({
    store: packagesStore(), userDataPath: userDataPath(), catalog: catalogWithPackages(versioned("3.0.0", { ownership: firstParty })),
    prepare: async () => { throw Error("must not prepare") },
  })
  expect(result).toEqual({ installed: [], upgraded: [], skipped: [], failed: [] })
})

test("channel 2: a failing upgrade is only a structured warning", async () => {
  await reconcile(seedOf(versioned("1.0.0")))
  const warnings: FirstPartyWarning[] = []
  const remote = versioned("1.1.0", { ownership: { ...base().ownership, distributed: "codepuppy", supportTier: "first-party" } })
  const result = await reconcileRemoteFirstPartyUpdates({
    store: packagesStore(), userDataPath: userDataPath(), catalog: catalogWithPackages(remote),
    prepare: async () => { throw Error("Package asset could not be downloaded") }, warn: warning => warnings.push(warning),
  })
  expect(result.upgraded).toEqual([])
  expect(warnings).toEqual([{ event: "first-party.remote-update", packageId: remote.id, code: "corrupt-file", detail: "Package asset could not be downloaded" }])
  expect(installedPackages()[0]!.manifest.version).toBe("1.0.0")
})

// Codex R1 Major 1: the version is re-checked inside the serialized commit. Here channel 2 checked 1.1.0 > 1.0.0,
// and while it was still preparing 1.1.0 another refresh committed 1.2.0; the stale 1.1.0 must be a no-op.
test("channel 2: a slower, older candidate that lands after a newer upgrade committed never downgrades it", async () => {
  const manifest = versioned("1.0.0")
  await reconcile(seedOf(manifest))
  const firstParty = { ...base().ownership, distributed: "codepuppy", supportTier: "first-party" } as PluginPackageV2["ownership"]
  const older = versioned("1.1.0", { ownership: firstParty })
  const newer = versioned("1.2.0", { ownership: firstParty })
  const catalog = catalogWithPackages(older)
  const result = await reconcileRemoteFirstPartyUpdates({
    store: packagesStore(), userDataPath: userDataPath(), catalog,
    prepare: async packageId => {
      const files = (await prepareCatalogPackage({ catalog: catalogWithPackages(newer), packageId, fetchAsset: agentZip })).files
      await upgradePreservingPreferences(packagesStore(), userDataPath(), { manifest: newer, scope: "global", readFile: async path => files.get(path)!, preinstalled: true, requireNewerVersion: true })
      return prepareCatalogPackage({ catalog, packageId, fetchAsset: agentZip })
    },
  })
  expect(result).toMatchObject({ upgraded: [], skipped: [{ packageId: manifest.id, reason: "not-newer" }], failed: [] })
  const after = installedPackages()[0]!
  expect([after.manifest.version, after.generation]).toEqual(["1.2.0", 2])
  // Control: without the in-commit check the same stale candidate would have been written over 1.2.0.
  const files = await filesOf({ id: manifest.id, version: "1.1.0", preinstalled: true, manifest: older })
  await upgradePreservingPreferences(packagesStore(), userDataPath(), { manifest: older, scope: "global", readFile: async path => files.get(path)!, preinstalled: true })
  expect(installedPackages()[0]!.manifest.version).toBe("1.1.0")
})

// Codex R1 Major 2: the inherited component switches are read inside the serialized commit, so a toggle queued
// ahead of the upgrade's commit (toggles do not bump the package generation) is kept.
test("an upgrade queued behind a component toggle keeps the freshly disabled component off", async () => {
  const manifest = versioned("1.0.0")
  await reconcile(seedOf(manifest))
  const off = manifest.entries[0]!.id
  const next = versioned("1.1.0")
  const files = await filesOf({ id: manifest.id, version: "1.1.0", preinstalled: true, manifest: next })
  const toggle = setComponentState(packagesStore(), userDataPath(), manifest.id, "global", off, false)
  const upgrade = upgradePreservingPreferences(packagesStore(), userDataPath(), { manifest: next, scope: "global", readFile: async path => files.get(path)!, preinstalled: true, requireNewerVersion: true })
  await Promise.all([toggle, upgrade])
  const after = installedPackages()[0]!
  expect(after.manifest.version).toBe("1.1.0")
  expect(after.entries.find(item => item.entry.id === off)!.enabled).toBe(false)
})
