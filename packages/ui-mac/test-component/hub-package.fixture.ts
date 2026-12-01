import { catalogFixture, producerArchive } from "../test-fixtures/catalog-v2/fixture"

// Real V2 manifests and ZIPs from the producer pinned by test-fixtures/catalog-v2/fixture.ts.
export function hubPackageFixture() {
  const catalog = catalogFixture()
  catalog.usable = ["package:github", "package:supabase"].map(id => catalog.usable.find(item => item.manifest.id === id)!)
  const packages = catalog.usable.map(item => item.manifest)
  return { packages, catalog, fetchBytes: producerArchive, async verify() { for (const item of catalog.usable) if (item.payloadUrl && item.payloadBytes !== undefined && item.payloadSha256) await producerArchive({ url: item.payloadUrl, bytes: item.payloadBytes, sha256: item.payloadSha256.slice(7) }) } }
}
