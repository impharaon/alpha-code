import { expect, test } from "bun:test"
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { packageStoreFixture } from "./package-store-fixture"
import { producerArchive } from "../test-fixtures/catalog-v2/fixture"
import { refreshRemoteCatalog } from "../src/main/remote-catalog"
import { makeAdvisoryGate } from "../src/main/ext-advisory-gate"
import { createPackageAdmissionCoordinator } from "../src/main/package-admission"
import { installedPackages } from "../src/main/packages-store/queries"

test("verified V2 snapshot binds admission and keeps declared secrets in protected storage", async () => {
  const directory = mkdtempSync(join(tmpdir(), "signed-v2-admission-"))
  const ledger = packageStoreFixture(directory)
  try {
    const channel = { store: ledger.store, now: () => Date.parse("2026-12-02T12:00:00.000Z") }
    const loaded = await refreshRemoteCatalog(directory, "stable", { ...channel, fetchImpl: (async (_input: string | URL | Request) => new Response("offline", { status: 503 })) as typeof fetch })
    if (loaded.source === "none" || !loaded.snapshotDigest) throw Error("Signed snapshot unavailable")
    const snapshotDigest = loaded.snapshotDigest
    const admit = createPackageAdmissionCoordinator({ root: () => ledger.paths.engine, userDataPath: directory,
      loadVerifiedCatalog: async () => ({ source: loaded.source, catalog: loaded.catalog, snapshotDigest }),
      advisoryGate: makeAdvisoryGate(directory, channel), fetchAsset: producerArchive,
    })
    const intent = { catalogId: "package:github", scope: { scope: "global" }, attemptId: "signed-v2-attempt" }
    const preview = await admit(intent)
    if (preview.ok || !("packageAuthorization" in preview)) throw Error("Expected preview")
    expect(preview.packageAuthorization.binding.snapshotDigest).toBe(loaded.snapshotDigest)
    const secret = "SIGNED_V2_SECRET_CANARY_c919"
    const confirmed = Object.fromEntries(preview.authorization.map(item => [item.key, item.requested]))
    const result = await admit({ ...intent, grants: { secrets: { GITHUB_PERSONAL_ACCESS_TOKEN: secret } }, authorization: { confirmed, binding: preview.packageAuthorization.binding } })
    expect(result).toMatchObject({ ok: true })
    expect(result).not.toHaveProperty("installedDisabled")
    expect(JSON.stringify(result)).not.toContain(secret)
    const file = ledger.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
    expect(readFileSync(file, "utf8")).toBe(secret)
    expect(statSync(file).mode & 0o777).toBe(0o600)
    expect(readFileSync(ledger.paths.runtimeSnapshot, "utf8")).not.toContain(secret)
    expect(installedPackages()[0]!.manifest.id).toBe(intent.catalogId)
  } finally { await ledger.close(); rmSync(directory, { recursive: true, force: true }) }
})
