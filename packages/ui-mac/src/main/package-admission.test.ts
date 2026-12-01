import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { sha256Hex } from "@codepuppy/kernel"
import { catalogFixture, catalogWithPackages, agentZip } from "../../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { prepareCatalogPackage, fetchPackageAsset } from "./packages-store/catalog"
import { installDesktopPackageV1, createPackageAdmissionCoordinator, type PackageAdmissionDeps } from "./package-admission"
import { installedPackages } from "./packages-store/queries"

let directory: string
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => { directory = mkdtempSync(join(tmpdir(), "catalog-v2-install-")); ledger = packageStoreFixture(join(directory, "user-data")) })
afterEach(async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) })
const catalog = () => catalogFixture()
const packageId = () => catalog().usable[0]!.manifest.id
function deps(): PackageAdmissionDeps {
  return { root: () => ledger.paths.engine, userDataPath: join(directory, "user-data"), loadVerifiedCatalog: async () => ({ source: "remote", catalog: catalog(), snapshotDigest: "a".repeat(64) }), advisoryGate: () => ({ allowed: true }), fetchAsset: agentZip }
}

test("real producer ZIP installs its exact manifest and file tree disabled", async () => {
  const prepared = await prepareCatalogPackage({ catalog: catalog(), packageId: packageId(), fetchAsset: agentZip })
  expect([...prepared.files.keys()]).toEqual(prepared.manifest.tree.filter(node => node.kind === "file").map(node => node.path))
  const result = await installDesktopPackageV1(packageId(), deps())
  expect(result).toMatchObject({ ok: true, installedDisabled: true, activateMcp: [] })
  const installed = installedPackages().find(pkg => pkg.manifest.id === packageId())!
  expect(installed.enabled).toBe(false)
  expect(installed.manifest).toEqual(catalog().usable[0]!.manifest)
})

test("ZIP payloadBytes and payloadSha256 reject altered or incomplete bytes", async () => {
  const bytes = await agentZip()
  for (const value of [bytes.slice(0,-1), new Uint8Array([...bytes,0]), bytes.map((byte,index) => index === 0 ? byte ^ 1 : byte)]) {
    await expect(prepareCatalogPackage({ catalog: catalog(), packageId: packageId(), fetchAsset: async () => value })).rejects.toThrow("integrity")
  }
})

test("ZIP tree rejects extra files, traversal, absolute paths, symlinks and mismatched file hashes", async () => {
  const original = await agentZip()
  const variants = [
    (bytes: Buffer) => { for (const match of [...bytes.toString("latin1").matchAll(/agents\/bug-triage.md/g)]) bytes.write("../xxx/bug-triage.md",match.index,"latin1") },
    (bytes: Buffer) => { for (const match of [...bytes.toString("latin1").matchAll(/agents\/bug-triage.md/g)]) bytes.write("/gents/bug-triage.md",match.index,"latin1") },
    (bytes: Buffer) => { const central=bytes.indexOf(Buffer.from([0x50,0x4b,0x01,0x02])); bytes.writeUInt32LE((0o120777 * 65536) >>> 0,central+38) },
    (bytes: Buffer) => { const first=bytes.indexOf(Buffer.from("agents/bug-triage.md")); bytes[first+20] ^= 1 },
    (bytes: Buffer) => { for (const match of [...bytes.toString("latin1").matchAll(/agents\/bug-triage.md/g)]) bytes.write("agents/extra-file.md",match.index,"latin1") },
  ]
  for (const mutate of variants) {
    const bytes = Buffer.from(original); mutate(bytes)
    const value = catalog(); const item = value.usable[0]!; item.payloadSha256 = `sha256:${sha256Hex(bytes)}`; item.payloadBytes = bytes.length
    await expect(prepareCatalogPackage({ catalog: value, packageId: packageId(), fetchAsset: async () => bytes })).rejects.toThrow()
  }
})

test("local IDs and future kernel packages are refused without writing siblings", async () => {
  await expect(prepareCatalogPackage({ catalog: catalog(), packageId: "local:example" })).rejects.toThrow("reserved")
  const value = catalog(); value.needsNewerApp.push("opencode:future")
  await expect(prepareCatalogPackage({ catalog: value, packageId: "opencode:future" })).rejects.toThrow("需要更新 Code Puppy")
  expect((await installDesktopPackageV1(packageId(), deps())).ok).toBe(true)
})

test("manual admission binds the V2 manifest, scope, capabilities and one-use attempt", async () => {
  const coordinator = createPackageAdmissionCoordinator(deps())
  const input = { catalogId: packageId(), scope: { scope: "global" }, attemptId: "attempt" }
  const preview = await coordinator(input)
  expect(preview).toMatchObject({ ok: false, stage: "authorize" })
  if (preview.ok || preview.stage !== "authorize") throw Error("preview")
  const confirmed = Object.fromEntries(preview.authorization.map(item => [item.key,item.requested]))
  const submitted = { ...input, authorization: { binding: preview.packageAuthorization.binding, confirmed } }
  expect((await coordinator(submitted)).ok).toBe(true)
  expect((await coordinator(submitted)).ok).toBe(false)
})

test("regular enable binds V2 catalog identity for curated and uncurated packages", async () => {
  const { setPackageStateV1 } = await import("./ext-install-planner")
  const { resolveVerifiedPackageV1 } = await import("./package-installability")
  const value = catalog()
  value.usable[0]!.manifest.ownership.curated = false
  const install = { ...deps(), loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog: value, snapshotDigest: "a".repeat(64) }) }
  expect(await installDesktopPackageV1(packageId(), install)).toMatchObject({ ok: true, installedDisabled: true })
  const activation = { advisoryGate: install.advisoryGate, resolveEntry: async () => null, resolvePackage: async (id: string, version: string) => resolveVerifiedPackageV1(value, id, version) }
  expect(await setPackageStateV1({ packageId: packageId(), state: "enabled" }, activation)).toEqual({ ok: true })
  expect(installedPackages()[0]!.enabled).toBe(true)
  expect(await setPackageStateV1({ packageId: packageId(), state: "disabled" }, activation)).toEqual({ ok: true })
  value.usable[0]!.manifest.name += "-replacement"
  expect(await setPackageStateV1({ packageId: packageId(), state: "enabled" }, activation)).toMatchObject({ ok: false, code: "curation-unverifiable" })
  expect(installedPackages()[0]!.enabled).toBe(false)
})

test("ZIP fetching rejects insecure URLs, redirects and oversized streams", async () => {
  let requests = 0
  const noFetch = (async () => { requests++; return new Response() }) as typeof fetch
  for (const url of ["http://assets.test/package.zip", "https://user:pass@assets.test/package.zip", "file:///tmp/package.zip"])
    await expect(fetchPackageAsset({ url, bytes: 8, sha256: "a".repeat(64) }, noFetch)).rejects.toThrow("HTTPS")
  expect(requests).toBe(0)
  for (const url of ["http://assets.test/package.zip", "https://user:pass@assets.test/package.zip"]) {
    const fetchImpl = (async (_input, init) => {
      expect(init?.redirect).toBe("error")
      expect(init?.signal).toBeInstanceOf(AbortSignal)
      return Object.defineProperty(new Response(new Uint8Array([1])), "url", { value: url })
    }) as typeof fetch
    await expect(fetchPackageAsset({ url: "https://assets.test/package.zip", bytes: 8, sha256: "a".repeat(64) }, fetchImpl)).rejects.toThrow("HTTPS")
  }
  let cancelled = false
  const body = new ReadableStream<Uint8Array>({ start(controller) { controller.enqueue(new Uint8Array(9)) }, cancel() { cancelled = true } })
  await expect(fetchPackageAsset({ url: "https://assets.test/package.zip", bytes: 8, sha256: "a".repeat(64) }, (async () => new Response(body)) as typeof fetch)).rejects.toThrow("declared size")
  expect(cancelled).toBe(true)
})

// Integration: the shipped appResources declarations use the kernel bundled adapter and real files.
test("first-party appResources packages install through the bundled adapter without downloads", async () => {
  const { readBundledPackages } = await import("./bundled-packages")
  const bundled = await readBundledPackages()
  expect(bundled).toHaveLength(4)
  for (const item of bundled) {
    const value = catalogWithPackages(item.manifest)
    const prepared = await prepareCatalogPackage({ catalog: value, packageId: item.manifest.id, fetchAsset: async () => { throw Error("unexpected bundled download") } })
    expect(prepared.manifest).toEqual(item.manifest)
    expect(prepared.files).toEqual(item.files)
    expect(await installDesktopPackageV1(item.manifest.id, { ...deps(), loadVerifiedCatalog: async () => ({ source: "cache", catalog: value, snapshotDigest: "a".repeat(64) }) })).toMatchObject({ ok: true, installedDisabled: true })
  }
  expect(installedPackages().every(pkg => !pkg.enabled)).toBe(true)
})
