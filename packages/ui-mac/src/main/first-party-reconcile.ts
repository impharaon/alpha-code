// `#1889` §4.4 item 3: the two channels that keep first-party packages current without asking.
//   Channel 1 (startup, before the first engine spawn): install each seed package once, upgrade it when the app ships
//     a newer seed; never reinstall what the user removed (tombstone), never downgrade.
//   Channel 2 (after a catalog refresh, never blocking): upgrade preinstalled packages from the verified catalog V2
//     when nothing new is asked of the user (no host code, no new secret).
// Both keep the user's package and component switches through upgradePreservingPreferences, and isolate failures per package.
import { KERNEL_REVISION, type PluginPackageV2 } from "@codepuppy/kernel"
import type { DecodedCatalog } from "./catalog-channels"
import { compareSemver, semverGt, type PreinstallSeedManifestV1, type PreinstallSeedPackage } from "./first-party-seed"
import { PackagesStoreError, type PackagesStore } from "./packages-store/index"
import { exactComponentNames, hasPreinstalledTombstone, installPackage, upgradePreservingPreferences } from "./packages-store/packages"

export type FirstPartyWarning = { event: "first-party.preinstall" | "first-party.remote-update"; packageId: string; code: string; detail: string }
type Warn = (warning: FirstPartyWarning) => void
const defaultWarn: Warn = warning => console.warn("[first-party] reconcile failed", warning)

function warningFor(event: FirstPartyWarning["event"], packageId: string, error: unknown): FirstPartyWarning {
  const code = error instanceof PackagesStoreError ? error.code : "corrupt-file"
  const detail = error instanceof PackagesStoreError ? error.detail : error instanceof Error ? error.message : String(error)
  return { event, packageId, code, detail }
}

const readerOf = (files: ReadonlyMap<string, Uint8Array>) => async (path: string) => files.get(path) ?? Promise.reject(Error("Package asset is missing"))

function installedGlobal(store: PackagesStore, packageId: string) {
  return store.read(db => {
    const row = db.prepare("SELECT manifest_json FROM packages WHERE package_id = ? AND scope = 'global' AND scope_key = ''").get(packageId)
    return { installed: row !== undefined, version: row ? (JSON.parse(String(row.manifest_json)) as PluginPackageV2).version ?? "" : "", tombstone: hasPreinstalledTombstone(db, packageId) }
  })
}

export type ReconcileReport = { installed: string[]; upgraded: string[]; skipped: Array<{ packageId: string; reason: string }>; failed: FirstPartyWarning[] }

/** Channel 1. Serial, one package at a time; a failing package is logged and the rest continue. */
export async function reconcilePreinstalledPackages(input: {
  store: PackagesStore
  userDataPath: string
  seed: PreinstallSeedManifestV1
  readSeedFiles: (item: PreinstallSeedPackage) => Promise<ReadonlyMap<string, Uint8Array>>
  warn?: Warn
}): Promise<ReconcileReport> {
  const report: ReconcileReport = { installed: [], upgraded: [], skipped: [], failed: [] }
  for (const item of input.seed.packages) {
    try {
      const manifest = item.manifest
      const installed = installedGlobal(input.store, item.id)
      if (!installed.installed) {
        if (installed.tombstone) { report.skipped.push({ packageId: item.id, reason: "removed-by-user" }); continue }
        const files = await input.readSeedFiles(item)
        await installPackage(input.store, input.userDataPath, {
          manifest, scope: "global", componentNames: exactComponentNames(manifest),
          componentStates: new Map(manifest.entries.map(entry => [entry.id, true])),
          desiredState: "enabled", preinstalled: true, readFile: readerOf(files),
        })
        report.installed.push(item.id)
        continue
      }
      if (!semverGt(item.version, installed.version)) { report.skipped.push({ packageId: item.id, reason: "not-newer" }); continue }
      if (manifest.requires.kernelRevision > KERNEL_REVISION || manifest.risk.hostCode) { report.skipped.push({ packageId: item.id, reason: "needs-review" }); continue }
      const files = await input.readSeedFiles(item)
      // The version is re-checked inside the commit: a newer row committed meanwhile is never downgraded.
      const result = await upgradePreservingPreferences(input.store, input.userDataPath, { manifest, scope: "global", readFile: readerOf(files), preinstalled: true, requireNewerVersion: true })
      if (result.skipped) report.skipped.push({ packageId: item.id, reason: "not-newer" })
      else report.upgraded.push(item.id)
    } catch (error) {
      const warning = warningFor("first-party.preinstall", item.id, error)
      report.failed.push(warning)
      ;(input.warn ?? defaultWarn)(warning)
    }
  }
  return report
}

/** Channel 2. Reads the preinstalled global rows, then upgrades each one the verified catalog offers a newer silent version of. */
export async function reconcileRemoteFirstPartyUpdates(input: {
  store: PackagesStore
  userDataPath: string
  catalog: DecodedCatalog
  prepare: (packageId: string) => Promise<{ manifest: PluginPackageV2; files: ReadonlyMap<string, Uint8Array> }>
  warn?: Warn
}): Promise<ReconcileReport> {
  const report: ReconcileReport = { installed: [], upgraded: [], skipped: [], failed: [] }
  const rows = input.store.read(db => db.prepare("SELECT pkg, package_id, manifest_json FROM packages WHERE preinstalled = 1 AND scope = 'global'").all().map(row => ({
    packageId: String(row.package_id),
    version: (JSON.parse(String(row.manifest_json)) as PluginPackageV2).version,
    secretIds: new Set(db.prepare("SELECT secret_id FROM package_secrets WHERE pkg = ?").all(row.pkg!).map(secret => String(secret.secret_id))),
  })))
  for (const row of rows) {
    try {
      const remote = input.catalog.usable
        .filter(item => item.manifest.id === row.packageId)
        .map(item => item.manifest)
        .sort((a, b) => compareSemver(b.version ?? "", a.version ?? "") ?? 0)[0]
      if (!remote) continue
      const silent = remote.ownership.distributed === "codepuppy" && remote.ownership.supportTier === "first-party"
        && !remote.risk.hostCode && remote.secrets.every(secret => row.secretIds.has(secret.id))
      if (!silent || !semverGt(remote.version ?? "", row.version ?? "")) { report.skipped.push({ packageId: row.packageId, reason: silent ? "not-newer" : "needs-review" }); continue }
      const prepared = await input.prepare(row.packageId)
      if (prepared.manifest.version !== remote.version) throw Error("Prepared package differs from the catalog version")
      const result = await upgradePreservingPreferences(input.store, input.userDataPath, { manifest: prepared.manifest, scope: "global", readFile: readerOf(prepared.files), preinstalled: true, requireNewerVersion: true })
      if (result.skipped) report.skipped.push({ packageId: row.packageId, reason: "not-newer" })
      else report.upgraded.push(row.packageId)
    } catch (error) {
      const warning = warningFor("first-party.remote-update", row.packageId, error)
      report.failed.push(warning)
      ;(input.warn ?? defaultWarn)(warning)
    }
  }
  return report
}
