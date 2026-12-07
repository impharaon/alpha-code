import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { sha256Hex } from "@codepuppy/kernel"
import { catalogFixture, catalogWithPackages, agentZip, producerArchive } from "../../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { prepareCatalogPackage, fetchPackageAsset } from "./packages-store/catalog"
import { installDesktopPackageV1, createPackageAdmissionCoordinator, splitPackageCredentialValues, type PackageAdmissionDeps } from "./package-admission"
import { installedPackages, packageView } from "./packages-store/queries"
import { hasPreinstalledTombstone, setComponentState, uninstallPackage } from "./packages-store/packages"
import { packagesStore } from "./packages-store/service"

let directory: string
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => { directory = mkdtempSync(join(tmpdir(), "catalog-v2-install-")); ledger = packageStoreFixture(join(directory, "user-data")) })
afterEach(async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) })
const catalog = () => catalogFixture()
const packageId = () => catalog().usable[0]!.manifest.id
function deps(): PackageAdmissionDeps {
  return { root: () => ledger.paths.engine, userDataPath: join(directory, "user-data"), loadVerifiedCatalog: async () => ({ source: "remote", catalog: catalog(), snapshotDigest: "a".repeat(64) }), advisoryGate: () => ({ allowed: true }), fetchAsset: agentZip }
}

// AC-03: a package that needs nothing more is on as soon as it is installed.
test("real producer ZIP installs its exact manifest and file tree, on at once", async () => {
  const prepared = await prepareCatalogPackage({ catalog: catalog(), packageId: packageId(), fetchAsset: agentZip })
  expect([...prepared.files.keys()]).toEqual(prepared.manifest.tree.filter(node => node.kind === "file").map(node => node.path))
  const result = await installDesktopPackageV1(packageId(), deps())
  expect(result).toMatchObject({ ok: true, activateMcp: [] })
  expect(result).not.toHaveProperty("installedDisabled")
  const installed = installedPackages().find(pkg => pkg.manifest.id === packageId())!
  expect(installed.enabled).toBe(true)
  expect(installed.entries.map(item => [item.hostName, item.enabled])).toEqual(prepared.manifest.entries.map(entry => [entry.sourceName, true]))
  expect(installed.manifest).toEqual(catalog().usable[0]!.manifest)
  // DESIGN-v033-plugins-preview-office §4.7:目录安装在同一事务里记下目录渠道。
  expect(installed.metadata.installChannel).toEqual({ kind: "catalog", catalogId: packageId() })
})

test("a package still waiting for a secret installs off and says so", async () => {
  const manifest = catalog().usable.find(item => item.manifest.id === "package:github")!.manifest
  expect(manifest.secrets.length).toBeGreaterThan(0)
  const install = { ...deps(), loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog: catalogWithPackages(manifest), snapshotDigest: "a".repeat(64) }), fetchAsset: producerArchive }
  expect(await installDesktopPackageV1(manifest.id, install)).toMatchObject({ ok: true, installedDisabled: true })
  expect(installedPackages()[0]!.enabled).toBe(false)
  expect(installedPackages()[0]!.entries.every(item => !item.enabled)).toBe(true)
})

// AC-04 (manual update path): a newer catalog version keeps the package switch and every component switch.
test("installing a newer catalog version over an installed package keeps the user's switches", async () => {
  const manifest = catalog().usable.find(item => item.manifest.id === "package:supabase")!.manifest
  const versioned = (version: string) => ({ ...deps(), loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog: catalogWithPackages({ ...manifest, version }), snapshotDigest: "a".repeat(64) }), fetchAsset: producerArchive })
  expect(await installDesktopPackageV1(manifest.id, versioned("1.0.0"))).not.toHaveProperty("installedDisabled")
  const off = manifest.entries[0]!.id
  await setComponentState(packagesStore(), deps().userDataPath, manifest.id, "global", off, false)
  expect(await installDesktopPackageV1(manifest.id, versioned("9.0.0"))).not.toHaveProperty("installedDisabled")
  const installed = installedPackages()[0]!
  expect([installed.manifest.version, installed.enabled, installed.generation]).toEqual(["9.0.0", true, 2])
  expect(installed.entries.map(item => [item.entry.id, item.enabled])).toEqual(manifest.entries.map(entry => [entry.id, entry.id !== off]))
  expect(installed.entries.map(item => item.hostName)).toEqual(manifest.entries.map(entry => entry.sourceName))
  expect(installed.metadata.installChannel).toEqual({ kind: "catalog", catalogId: manifest.id })
})

// §4.7 / R10:目录渠道装的包,来源一律是目录,不看 ownership.curated(非策展的目录包不再被推导成 marketplace)。
test("a package installed from the catalog reads back as catalog even when it is not curated", async () => {
  const listed = catalog().usable.find(item => item.manifest.id === "package:supabase")!.manifest
  const manifest = { ...listed, ownership: { ...listed.ownership, curated: false }, source: { kind: "git" as const, locator: "https://github.com/example/upstream" } }
  const install = { ...deps(), loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog: catalogWithPackages(manifest), snapshotDigest: "a".repeat(64) }), fetchAsset: producerArchive }
  expect(await installDesktopPackageV1(manifest.id, install)).toMatchObject({ ok: true })
  const view = packageView()
  expect(view.packageGraphs.find(graph => graph.packageId === manifest.id)?.source).toEqual({ kind: "catalog" })
  expect(view.records.filter(record => record.id.startsWith(manifest.id) || record.kind === "bundle").every(record => record.origin === "catalog")).toBe(true)
  // 它在目录之外的上游来源另作 upstreamOrigin,只用于展示。
  expect(view.packageGraphs.find(graph => graph.packageId === manifest.id)?.upstreamOrigin).toMatchObject({ kind: "git", repository: "https://github.com/example/upstream" })
})

// §4.7:目录自己打包的包(listing 来源)没有目录之外的上游,不投影 upstreamOrigin。
test("a catalog package whose source is the catalog listing itself has no upstream origin", async () => {
  expect(catalog().usable[0]!.manifest.source.kind).toBe("listing")
  expect(await installDesktopPackageV1(packageId(), deps())).toMatchObject({ ok: true })
  const graph = packageView().packageGraphs.find(item => item.packageId === packageId())!
  expect(graph.source).toEqual({ kind: "catalog" })
  expect(graph).not.toHaveProperty("upstreamOrigin")
})

test("installing a removed preinstalled package from the catalog clears its tombstone", async () => {
  await installDesktopPackageV1(packageId(), deps())
  await uninstallPackage(packagesStore(), packageId(), "global", true)
  expect(packagesStore().read(db => hasPreinstalledTombstone(db, packageId()))).toBe(true)
  expect(await installDesktopPackageV1(packageId(), deps())).toMatchObject({ ok: true })
  expect(packagesStore().read(db => hasPreinstalledTombstone(db, packageId()))).toBe(false)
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
  expect(await installDesktopPackageV1(packageId(), install)).not.toHaveProperty("installedDisabled")
  const activation = { advisoryGate: install.advisoryGate, resolveEntry: async () => null, resolvePackage: async (id: string, version: string) => resolveVerifiedPackageV1(value, id, version) }
  expect(await setPackageStateV1({ packageId: packageId(), state: "disabled" }, activation)).toEqual({ ok: true })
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

// `#1889`: seed-backed catalog installs are covered in first-party-seed.test.ts (the bundled-packages adapter is retired).

// #1994 R1 #6:必填的(敏感)插件选项走 options[key],不被当成未声明的密钥。
test("credential values split into declared secrets and typed plugin options", () => {
  const option = (key: string, type: "string" | "number" | "boolean", sensitive = false) => ({ kind: "option" as const, componentId: "c", prerequisiteId: `pkg#option:${key}`, serviceName: "s", label: key, key, type, description: "", required: true, sensitive, configured: false })
  const items = [option("token", "string", true), option("port", "number"), option("verbose", "boolean"), { kind: "secret" as const, componentId: "c", prerequisiteId: "api-key", serviceName: "s", label: "API Key", saved: false }]
  expect(splitPackageCredentialValues({ "pkg#option:token": "t0k", "pkg#option:port": "8080", "pkg#option:verbose": "true", "api-key": "k" }, items)).toEqual({
    secrets: { "api-key": "k" },
    options: { token: "t0k", port: 8080, verbose: true },
  })
  expect(splitPackageCredentialValues({ "pkg#option:port": "eighty" }, items)).toBeUndefined()
  expect(splitPackageCredentialValues({ "pkg#option:verbose": "yes" }, items)).toBeUndefined()
})
