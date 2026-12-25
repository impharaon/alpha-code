import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import signedSnapshot from "../../../ext/resources/catalog-v2/snapshot.json"
import { channelBaseUrl, type SignedCatalogSnapshot, type ChannelDoc } from "./catalog-channels"
import { refreshRemoteCatalog, readCachedCatalog } from "./remote-catalog"
import { registryChannelFor } from "../../../ext/host/main/codepuppy-environment"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { producerArchive } from "../../test-fixtures/catalog-v2/fixture"
import { installDesktopPackageV1 } from "./package-admission"
import { installedPackages } from "./packages-store/queries"
import { makeAdvisoryGate } from "./ext-advisory-gate"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

const NOW = Date.parse("2026-12-02T12:00:00.000Z")
let directory: string
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => { directory = mkdtempSync(join(tmpdir(), "remote-v2-")); ledger = packageStoreFixture(directory) })
afterEach(async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) })

function producerServer() {
  const snapshot = signedSnapshot as SignedCatalogSnapshot
  const stable = snapshot.channels!.stable!
  const channel = JSON.parse(stable.doc.body) as ChannelDoc
  const routes = new Map<string, string>()
  for (const [name, doc] of [["trust", snapshot.trust!], ["snapshot", stable.snapshot!], ["stable", stable.doc], ["advisories", snapshot.advisories!]] as const) {
    routes.set(`${channelBaseUrl()}/channels/${name}.json`, doc.body)
    routes.set(`${channelBaseUrl()}/channels/${name}.json.sig`, doc.sig)
  }
  routes.set(channel.target.url, stable.payload.body)
  routes.set(channel.target.sigUrl, stable.payload.sig)
  const calls: string[] = []
  const fetchImpl = (async (input: string | URL | Request) => { const url = String(input); calls.push(url); return routes.has(url) ? new Response(routes.get(url)) : new Response("missing", { status: 404 }) }) as typeof fetch
  return { routes, calls, fetchImpl, payloadUrl: channel.target.url }
}
const deps = () => ({ store: ledger.store, now: () => NOW })

test("real signed V2 producer verifies 26 packages and installs GitHub and Supabase with fresh advisories", async () => {
  const server = producerServer()
  const result = await refreshRemoteCatalog(directory, "stable", { ...deps(), fetchImpl: server.fetchImpl })
  expect(result.source).toBe("remote")
  if (result.source === "none") throw Error(result.error)
  // 2026-12-14.1:20 个 + 5 个领域包(legal / legal-practice / finance / financial-modeling / marketing,都是 git 来源)。
  // 2026-12-14.2:再加随包的 package:computer-use(bundled,locator "cua-mcp"),不计入下面那 22 个。
  expect(result.catalog.usable.length).toBe(26)
  expect(result.catalog.usable.filter(item => item.manifest.source.kind !== "bundled" || item.manifest.source.locator === "office-mcp").length).toBe(22)
  const gate = makeAdvisoryGate(directory, deps())
  // U-27: both are on as soon as they land; GitHub's missing token shows 待配置 on the package, not 已停用.
  for (const [id, waiting] of [["package:github", false], ["package:supabase", false]] as const) {
    expect(gate({ catalogId: id, provenance: "remote" })).toEqual({ allowed: true })
    const installed = await installDesktopPackageV1(id, { root: () => ledger.paths.engine, userDataPath: directory, loadVerifiedCatalog: async () => ({ source: "remote", catalog: result.catalog, snapshotDigest: result.snapshotDigest }), advisoryGate: gate, fetchAsset: producerArchive })
    expect(installed).toMatchObject({ ok: true })
    expect("installedDisabled" in installed).toBe(waiting)
  }
  expect(installedPackages().map(pkg => [pkg.manifest.id, pkg.enabled])).toEqual([["package:github", true], ["package:supabase", true]])
  const before = installedPackages().map(pkg => [pkg.manifest.id, pkg.enabled])
  await refreshRemoteCatalog(directory, "stable", { ...deps(), fetchImpl: (async () => new Response("offline", { status: 503 })) as typeof fetch })
  expect(installedPackages().map(pkg => [pkg.manifest.id, pkg.enabled])).toEqual(before)
  expect(server.calls.every(url => url.includes("/catalog/v2/"))).toBe(true)
})

test("stable availability failures use the signed V2 offline snapshot and bundled adapter", async () => {
  const calls: string[] = []
  const result = await refreshRemoteCatalog(directory, "stable", { ...deps(), fetchImpl: (async input => { calls.push(String(input)); return new Response("offline", { status: 503 }) }) as typeof fetch })
  expect(result.source).toBe("cache")
  if (result.source === "none") throw Error(result.error)
  expect(result.catalog.usable.some(item => item.manifest.source.kind === "bundled" && item.manifest.source.locator !== "office-mcp")).toBe(true)
  expect(readCachedCatalog(directory, "stable", deps())?.catalog.version).toBe(result.version)
  expect(calls.every(url => url.includes("/catalog/v2/"))).toBe(true)
})

test("preview never falls back to a stable snapshot or legacy V1 endpoint", async () => {
  const calls: string[] = []
  const result = await refreshRemoteCatalog(directory, "preview", { ...deps(), fetchImpl: (async input => { calls.push(String(input)); return new Response("offline", { status: 503 }) }) as typeof fetch })
  expect(result.source).toBe("none")
  expect(calls.every(url => url.includes("/catalog/v2/"))).toBe(true)
})

test("concurrent refreshes share one signature chain fetch", async () => {
  const server = producerServer()
  const [first, second] = await Promise.all([refreshRemoteCatalog(directory, "stable", { ...deps(), fetchImpl: server.fetchImpl }), refreshRemoteCatalog(directory, "stable", { ...deps(), fetchImpl: server.fetchImpl })])
  expect(first).toBe(second)
  expect(server.calls.filter(url => url.endsWith("/trust.json"))).toHaveLength(1)
})
test("registry environments retain their signed channel identities", () => {
  expect(["prod", "beta", "dev"].map(env => registryChannelFor(env as "prod" | "beta" | "dev"))).toEqual(["stable", "preview", "dev"])
})
