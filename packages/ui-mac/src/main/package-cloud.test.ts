import { afterEach, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { catalogFixture, catalogWithPackages, producerArchive } from "../../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { createPackageAdmissionCoordinator } from "./package-admission"
import { evaluatePackageForHost } from "./package-installability"
import { uninstallPackage } from "./packages-store/packages"
import { installedPackages } from "./packages-store/queries"

let cleanup: (() => Promise<void>) | undefined
afterEach(async () => { await cleanup?.(); cleanup = undefined })
test("V2 cloud behavior, dispatch grants and removal use the canonical package", async () => {
  const manifest = catalogFixture().usable.find(item => item.manifest.id === "package:cloud-image")!.manifest
  const entry = manifest.entries[0]!
  if (entry.kind !== "cloud") throw Error("Cloud fixture changed")
  expect((await evaluatePackageForHost(manifest)).cloud).toEqual(entry.behavior)
  expect((await evaluatePackageForHost(catalogFixture().usable[0]!.manifest)).cloud).toBeUndefined()
  const directory = mkdtempSync(join(tmpdir(), "cloud-v2-"))
  const userData = join(directory, "user-data")
  const ledger = packageStoreFixture(userData)
  cleanup = async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) }
  const admit = createPackageAdmissionCoordinator({ root: () => ledger.paths.engine, userDataPath: userData, loadVerifiedCatalog: async () => ({ source: "remote", catalog: catalogWithPackages(manifest), snapshotDigest: "a".repeat(64) }), advisoryGate: () => ({ allowed: true }), fetchAsset: producerArchive })
  const intent = { catalogId: manifest.id, scope: { scope: "global" }, attemptId: "cloud-dispatch" }
  const preview = await admit(intent)
  if (preview.ok || !("packageAuthorization" in preview)) throw Error("Expected authorization")
  expect(preview.authorization[0]!.requested).toEqual(["cloud:dispatch"])
  expect(await admit({ ...intent, authorization: { confirmed: Object.fromEntries(preview.authorization.map(item => [item.key, item.requested])), binding: preview.packageAuthorization.binding } })).not.toHaveProperty("installedDisabled")
  expect(installedPackages()[0]!.manifest).toEqual(manifest)
  expect(installedPackages()[0]!.enabled).toBe(true)
  expect(ledger.store.read(db => db.prepare("SELECT capability FROM grants").all())).toEqual([{ capability: "cloud:dispatch" }])
  await uninstallPackage(ledger.store, manifest.id, "global")
  expect(installedPackages()).toEqual([])
  expect(ledger.store.read(db => db.prepare("SELECT capability FROM grants").all())).toEqual([])
})
