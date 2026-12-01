import { expect, test } from "bun:test"
import { catalogFixture, catalogWithPackages } from "../../test-fixtures/catalog-v2/fixture"
import { prepareCatalogPackage } from "./packages-store/catalog"
import { RETIRED_OFFICE_MCP_REASON } from "./ext-mcp-policy"

test("retired Office catalog identities refuse the whole V2 package before archive fetching", async () => {
  const manifest = catalogFixture().usable.find(item => item.manifest.id === "mcp:filesystem")!.manifest
  const entry = manifest.entries[0]!
  if (entry.kind !== "mcp") throw Error("MCP fixture changed")
  entry.id = "mcp:excel"
  entry.sourceName = "excel"
  let fetched = false
  await expect(prepareCatalogPackage({ catalog: catalogWithPackages(manifest), packageId: manifest.id, fetchAsset: async () => { fetched = true; throw Error("must not fetch") } })).rejects.toThrow(RETIRED_OFFICE_MCP_REASON)
  expect(fetched).toBe(false)
})
