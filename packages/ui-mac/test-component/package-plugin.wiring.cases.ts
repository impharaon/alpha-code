import { expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { pluginKitFixture, PLUGIN_KIT_PACKAGE_ID } from "./package-plugin.fixture"
import { packageStoreFixture } from "./package-store-fixture"
import { installDesktopPackageV1 } from "../src/main/package-admission"
import { setPackageState } from "../src/main/packages-store/packages"

test("V2 native code remains inert without the prepared host-code grant and runtime binding", async () => {
  const fixture = await pluginKitFixture()
  const directory = mkdtempSync(join(tmpdir(), "catalog-native-v2-"))
  const ledger = packageStoreFixture(directory)
  try {
    expect(await installDesktopPackageV1(PLUGIN_KIT_PACKAGE_ID, { root: () => ledger.paths.engine, userDataPath: directory, fetchAsset: fixture.fetchAsset, advisoryGate: () => ({ allowed: true }), loadVerifiedCatalog: async () => ({ source: "remote", catalog: fixture.catalog, snapshotDigest: "a".repeat(64) }) })).toMatchObject({ ok: false, reason: "consent-required" })
    const native = () => ledger.store.read(db => db.prepare("SELECT enabled,runtime_digest FROM components WHERE kind = 'opencode-plugin'").get())
    expect(native()).toBeUndefined()
    await expect(setPackageState(ledger.store, directory, PLUGIN_KIT_PACKAGE_ID, "global", true)).rejects.toThrow("Package is not installed")
    expect(native()).toBeUndefined()
    expect(ledger.store.read(db => db.prepare("SELECT * FROM grants WHERE capability = 'host-code'").all())).toEqual([])
  } finally { await ledger.close(); rmSync(directory, { recursive: true, force: true }) }
})
