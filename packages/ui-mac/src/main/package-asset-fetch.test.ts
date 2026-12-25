import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { catalogFixture, agentZip } from "../../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { createPackageAdmissionCoordinator } from "./package-admission"
import { fetchPackageAsset } from "./packages-store/catalog"

// Integration: real producer ZIP and real admission/downloader, replacing only the HTTP transport.
let directory: string
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => { directory = mkdtempSync(join(tmpdir(), "catalog-zip-fetch-")); ledger = packageStoreFixture(directory) })
afterEach(async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) })
async function admit(fetchImpl: typeof fetch) {
  const catalog = catalogFixture()
  const coordinator = createPackageAdmissionCoordinator({
    root: () => ledger.paths.engine, userDataPath: directory,
    loadVerifiedCatalog: async () => ({ source: "remote", catalog, snapshotDigest: "5".repeat(64) }),
    advisoryGate: () => ({ allowed: true }),
    fetchAsset: ref => fetchPackageAsset(ref, fetchImpl),
  })
  return coordinator({ catalogId: catalog.usable[0]!.manifest.id, scope: { scope: "global" }, attemptId: "zip-fetch" })
}

test("the real ZIP downloader reaches authorization without committing an install", async () => {
  const requests: string[] = []
  const bytes = await agentZip()
  const result = await admit((async (input, init) => {
    requests.push(String(input))
    expect(init?.redirect).toBe("error")
    expect(init?.signal).toBeInstanceOf(AbortSignal)
    return new Response(bytes)
  }) as typeof fetch)
  expect(result).toMatchObject({ ok: false, stage: "authorize" })
  expect(requests).toEqual([catalogFixture().usable[0]!.payloadUrl!])
  expect(ledger.store.read(db => db.prepare("SELECT * FROM packages").all())).toEqual([])
})

test("a ZIP server that never responds is aborted by the production deadline", async () => {
  let signal: AbortSignal | undefined
  const result = await admit((async (_input, init) => {
    signal = init?.signal ?? undefined
    return new Promise<Response>((_resolve, reject) => signal?.addEventListener("abort", () => reject(signal!.reason)))
  }) as typeof fetch)
  expect(signal?.aborted).toBe(true)
  expect(result.ok).toBe(false)
  expect("stage" in result).toBe(false)
  expect(ledger.store.read(db => db.prepare("SELECT * FROM packages").all())).toEqual([])
}, 120_000)

for (const finalUrl of ["https://user:pass@assets.test/package.zip", "http://assets.test/package.zip"]) {
  test(`the final ZIP URL fails closed: ${finalUrl}`, async () => {
    let requested = false
    const bytes = await agentZip()
    const result = await admit((async () => {
      requested = true
      return Object.defineProperty(new Response(bytes), "url", { value: finalUrl })
    }) as typeof fetch)
    expect(requested).toBe(true)
    expect(result).toMatchObject({ ok: false, reason: "Package asset redirected outside HTTPS" })
    expect("stage" in result).toBe(false)
    expect(ledger.store.read(db => db.prepare("SELECT * FROM packages").all())).toEqual([])
  })
}
