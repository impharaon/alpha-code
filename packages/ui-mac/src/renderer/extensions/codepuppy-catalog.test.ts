import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { decodePluginCatalogV2 } from "@codepuppy/kernel"
import snapshot from "../../../../ext/resources/catalog-v2/snapshot.json"
import metadata from "./codepuppy-catalog.snapshot.json"

test("bundled signed V2 payload matches its metadata and decodes non-empty packages", () => {
  const bytes = Buffer.from(snapshot.channels.stable.payload.body, "utf8")
  const decoded = decodePluginCatalogV2(bytes)
  expect(createHash("sha256").update(bytes).digest("hex")).toBe(metadata.sha256)
  expect(createHash("sha256").update(snapshot.channels.stable.snapshot.body).digest("hex")).toBe(metadata.snapshotDigest)
  expect(decoded.ok).toBe(true)
  if (!decoded.ok) throw Error("Bundled V2 catalog invalid")
  expect(decoded.version).toBe(metadata.version)
  expect(decoded.usable.length).toBeGreaterThan(0)
  expect(decoded.usable.length + decoded.needsNewerApp.length).toBe(metadata.packages)
  const ids = decoded.usable.map(item => item.manifest.id)
  expect(new Set(ids).size).toBe(ids.length)
  for (const item of decoded.usable) {
    expect(item.manifest.id).not.toMatch(/^(mcp:excel|mcp:word|mcp:powerpoint|plugin:opencode-notify)$/)
    expect(JSON.stringify(item.manifest)).not.toMatch(/excel-mcp-server|office-word-mcp-server|office-powerpoint-mcp-server/)
  }
})
