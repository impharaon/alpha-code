import { expect, test } from "bun:test"
import { KERNEL_REVISION, canonicalJsonBytes, decodePluginCatalogV2, sha256Hex } from "./index"
import { manifest } from "../test/fixture"

function catalog() {
  return { schema: "codepuppy.plugin-catalog.v2", version: "2026-11-30.1", generatedAt: "2026-11-30T00:00:00Z", kernelRevision: KERNEL_REVISION,
    packages: [{ id: manifest().id, minKernelRevision: KERNEL_REVISION, manifest: manifest(), payloadUrl: "https://example.test/plugin.zip", payloadSha256: "sha256:" + "a".repeat(64), payloadBytes: 123 }] }
}

test("catalog exposes version and all signed payload metadata; future manifests remain opaque", () => {
  const value = catalog()
  const result = decodePluginCatalogV2({ ...value, kernelRevision: KERNEL_REVISION + 1,
    packages: [...value.packages, { id: "opencode:future", minKernelRevision: KERNEL_REVISION + 1, manifest: { unknownFutureGrammar: true } }] })
  expect(result).toEqual({ ok: true, version: value.version, generatedAt: value.generatedAt, kernelRevision: KERNEL_REVISION + 1,
    usable: [{ manifest: manifest(), payloadUrl: value.packages[0]!.payloadUrl, payloadSha256: value.packages[0]!.payloadSha256, payloadBytes: 123 }], needsNewerApp: ["opencode:future"] })
  expect(decodePluginCatalogV2({ ...value, packages: [] })).toMatchObject({ ok: true, usable: [], needsNewerApp: [] })
})

test("catalog rejects invalid V2 versions, nested schemas, IDs and payload metadata", () => {
  const value = catalog()
  for (const variant of [
    { ...value, schema: "codepuppy.plugin-catalog.v1" }, { ...value, version: undefined }, { ...value, extra: true },
    { ...value, packages: [{ ...value.packages[0], minKernelRevision: 0 }] },
    { ...value, packages: [{ ...value.packages[0], id: "claude-code:other" }] },
    { ...value, packages: [...value.packages, ...value.packages] },
    ...["payloadSha256", "payloadBytes", "payloadUrl"].map(key => ({ ...value, packages: [{ ...value.packages[0], [key]: key === "payloadBytes" ? -1 : "" }] })),
    { ...value, packages: [{ ...value.packages[0], manifest: { ...manifest(), extra: true } }] },
  ]) expect(decodePluginCatalogV2(variant).ok).toBe(false)
  const tampered = structuredClone(value)
  if (tampered.packages[0]!.manifest.materialization !== "copy") throw Error("copy fixture")
  tampered.packages[0]!.manifest.tree[0]!.path += "x"
  expect(decodePluginCatalogV2(tampered).ok).toBe(false)
  // Signature/R13 verification belongs to the channel consumer, over these exact bytes.
  expect(sha256Hex(canonicalJsonBytes(tampered))).not.toBe(sha256Hex(canonicalJsonBytes(value)))
})

test("a caller-selected kernel revision gates packages independently", () => {
  const value = catalog()
  expect(decodePluginCatalogV2(value, 0).ok).toBe(false)
  expect(decodePluginCatalogV2({ ...value, packages: [{ ...value.packages[0], minKernelRevision: 2 }] }, 1)).toMatchObject({ ok: true, usable: [], needsNewerApp: [manifest().id] })
})

test("catalog decodes exact UTF-8 bytes without losing localized presentation or future siblings", () => {
  const value = catalog()
  value.packages[0]!.manifest.presentation = { displayName: "本地化扩展" }
  const input = { ...value, packages: [...value.packages,
    { id: "opencode:future", minKernelRevision: KERNEL_REVISION + 1, manifest: { future: true } },
  ] }
  const decoded = decodePluginCatalogV2(canonicalJsonBytes(input))
  expect(decoded).toEqual(decodePluginCatalogV2(input))
  expect(decoded).toMatchObject({ ok: true, usable: [{ manifest: { presentation: { displayName: "本地化扩展" } } }], needsNewerApp: ["opencode:future"] })
})

test("catalog byte decoding rejects malformed JSON and malformed UTF-8 inside valid JSON", () => {
  const bytes = canonicalJsonBytes({ ...catalog(), version: "目录" })
  bytes[bytes.indexOf(0xe7)] = 0xff
  for (const input of [bytes, canonicalJsonBytes(catalog()).slice(0, -1), new Uint8Array()]) {
    expect(decodePluginCatalogV2(input)).toMatchObject({ ok: false, errors: [{ code: "schema" }] })
  }
})
