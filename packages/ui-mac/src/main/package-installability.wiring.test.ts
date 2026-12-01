import { expect, test } from "bun:test"
import { catalogFixture, catalogWithPackages } from "../../test-fixtures/catalog-v2/fixture"
import { evaluatePackageForHost } from "./package-installability"
import { evaluateRemoteCatalogPackages, registerPackageCatalogReadIpcHandlers, type RemoteCatalogResult } from "./remote-catalog"

test("V2 browse and detail share evaluated manifests and expose presentation without raw payloads", async () => {
  const catalog = catalogFixture()
  const ids = ["package:github", "package:supabase"]
  const selected = ids.map(id => catalog.usable.find(item => item.manifest.id === id)!.manifest)
  const calls: string[] = []
  const raw: RemoteCatalogResult = { source: "remote", channel: "stable", via: "channel-stable", catalog: catalogWithPackages(...selected), version: catalog.version, fetchedAt: catalog.generatedAt }
  const handlers = new Map<string, (event: unknown, ...args: unknown[]) => unknown>()
  let refreshes = 0
  registerPackageCatalogReadIpcHandlers((name, handler) => handlers.set(name, handler), async () => {
    refreshes++
    return evaluateRemoteCatalogPackages(raw, { packageEvaluator: async manifest => { calls.push(manifest.id); return evaluatePackageForHost(manifest) } })
  })
  const browse = await handlers.get("ext-remote-catalog")!(undefined) as { catalog: { packages: unknown[]; entries: unknown[] } }
  expect(browse.catalog.entries).toEqual([])
  for (const id of ids) {
    const detail = await handlers.get("ext-package-detail")!(undefined, id)
    expect(detail).toEqual(await evaluatePackageForHost(selected.find(manifest => manifest.id === id)!))
    expect(JSON.stringify(detail)).not.toMatch(/payloadUrl|payloadSha256|manifest|headers/)
    expect(calls.filter(call => call === id)).toHaveLength(1)
  }
  expect(refreshes).toBe(1)
  expect(await handlers.get("ext-package-detail")!(undefined, "package:absent")).toBeNull()
})

test("a failed catalog load is retried by the detail read", async () => {
  const handlers = new Map<string, (event: unknown, ...args: unknown[]) => unknown>()
  let loads = 0
  registerPackageCatalogReadIpcHandlers((key, handler) => handlers.set(key, handler), async () => { loads++; return { source: "none", reasonClass: "availability", error: "offline" } })
  await handlers.get("ext-remote-catalog")!(undefined)
  expect(await handlers.get("ext-package-detail")!(undefined, "package:github")).toBeNull()
  expect(loads).toBe(2)
})
