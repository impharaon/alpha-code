import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { catalogFixture, catalogWithPackages, producerArchive } from "../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "./package-store-fixture"
import { prepareCatalogPackage } from "../src/main/packages-store/catalog"
import { installPackage } from "../src/main/packages-store/packages"
import { packageView } from "../src/main/packages-store/queries"
import { installDesktopPackageV1 } from "../src/main/package-admission"

let directory: string
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => { directory = mkdtempSync(join(tmpdir(), "namespace-v2-")); ledger = packageStoreFixture(directory) })
afterEach(async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) })
const fixture = () => catalogFixture().usable.find(item => item.manifest.id === "package:github")!.manifest

test("catalog admission refuses the local namespace before fetching any archive", async () => {
  const manifest = fixture()
  manifest.id = "local:forged"
  let fetches = 0
  await expect(prepareCatalogPackage({ catalog: catalogWithPackages(manifest), packageId: manifest.id, fetchAsset: async () => { fetches++; return new Uint8Array() } })).rejects.toThrow("reserved")
  expect(fetches).toBe(0)
})

test("the same real V2 package in the catalog namespace installs disabled", async () => {
  const manifest = fixture()
  expect(await installDesktopPackageV1(manifest.id, { root: () => ledger.paths.engine, userDataPath: directory, advisoryGate: () => ({ allowed: true }), loadVerifiedCatalog: async () => ({ source: "remote", catalog: catalogWithPackages(manifest), snapshotDigest: "a".repeat(64) }), fetchAsset: producerArchive })).toMatchObject({ ok: true, installedDisabled: true })
})

for (const [id, curated, expected] of [["package:looks-imported", false, "imported-claude"], ["local:looks-catalog", true, "catalog"]] as const)
  test(`installed origin follows canonical source and ownership for ${id}`, async () => {
    const original = fixture()
    const prepared = await prepareCatalogPackage({ catalog: catalogWithPackages(original), packageId: original.id, fetchAsset: producerArchive })
    const manifest = { ...prepared.manifest, id, source: { kind: "folder" as const, locator: "fixture-capture" }, ownership: { ...prepared.manifest.ownership, curated } }
    await installPackage(ledger.store, directory, { manifest, scope: "global", readFile: async path => prepared.files.get(path)! })
    expect(packageView().records[0]!.origin).toBe(expected)
  })
