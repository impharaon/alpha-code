import { expect, test } from "bun:test"
import { readFileSync, statSync } from "node:fs"
import { handlers, userData, ledgerFixture, snapshotDigest, envelope, fetchCount } from "./package-admission.fixture"
import type { PackageAdmissionPreviewV1 } from "../src/shared/package-admission"
import { installedPackages } from "../src/main/packages-store/queries"

test("real V2 install IPC binds preview, revalidates ZIP pins and commits declared secrets", async () => {
  const handler = handlers.get("ext-install-catalog")!
  const intent = { catalogId: envelope.id, scope: { scope: "global" }, attemptId: "ipc-attempt-1" }
  const first = await handler({ sender: { id: 1 } }, intent) as { ok: false; stage: string; packageAuthorization: PackageAdmissionPreviewV1 }
  expect(first.stage).toBe("authorize")
  expect(first.packageAuthorization.binding.snapshotDigest).toBe(snapshotDigest)
  expect(first.packageAuthorization.plan.items.map(item => item.componentId)).toEqual(envelope.entries.map(entry => entry.id))
  const secret = "IPC_SECRET_CANARY_64c3b7"
  const confirmed = Object.fromEntries(first.packageAuthorization.items.map(item => [item.key, item.requested]))
  const result = await handler({ sender: { id: 1 } }, { ...intent, grants: { secrets: { GITHUB_PERSONAL_ACCESS_TOKEN: secret } }, authorization: { confirmed, binding: first.packageAuthorization.binding } })
  // The declared secret arrived with the install, so nothing is left to supply: the package is on at once.
  expect(result).toMatchObject({ ok: true })
  expect(result).not.toHaveProperty("installedDisabled")
  expect(JSON.stringify(result)).not.toContain(secret)
  expect(fetchCount()).toBe(2)
  expect(installedPackages()[0]!.manifest).toEqual(envelope)
  expect(installedPackages()[0]!.enabled).toBe(true)
  const file = ledgerFixture.store.read(db => String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
  expect(readFileSync(file, "utf8")).toBe(secret)
  expect(statSync(file).mode & 0o777).toBe(0o600)
  expect(readFileSync(ledgerFixture.paths.runtimeSnapshot, "utf8")).not.toContain(secret)
  expect(await handler({ sender: { id: 1 } }, { ...intent, authorization: { confirmed, binding: first.packageAuthorization.binding } })).toMatchObject({ ok: false })
})
