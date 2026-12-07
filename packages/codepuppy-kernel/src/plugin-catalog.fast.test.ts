import { expect, test } from "bun:test"
import { KERNEL_REVISION, canonicalJsonBytes, decodePlatformPayloadIndexV1, decodePluginCatalogV2, sha256Hex } from "./index"
import { checkKeys, record } from "./decoder"
import type { KernelError } from "./decoder"
import { manifest, nativeManifest } from "../test/fixture"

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

const nativeItem = () => ({ id: nativeManifest().id.replace("superpowers", "dbtool"), minKernelRevision: 5,
  manifest: { ...nativeManifest(), id: nativeManifest().id.replace("superpowers", "dbtool") },
  payloadUrl: "https://catalog.test/v2/packages/x/" + "b".repeat(64) + ".platforms.json", payloadSha256: "sha256:" + "b".repeat(64), payloadBytes: 321 })

test("a platform package's single payload triple is required: it points at the platform payload index", () => {
  const value = { ...catalog(), packages: [...catalog().packages, nativeItem()] }
  expect(decodePluginCatalogV2(value)).toMatchObject({ ok: true, usable: [{ manifest: manifest() }, { manifest: nativeItem().manifest, payloadBytes: 321 }], needsNewerApp: [] })
  for (const key of ["payloadUrl", "payloadSha256", "payloadBytes"] as const) {
    const { [key]: _, ...missing } = nativeItem()
    expect(decodePluginCatalogV2({ ...value, packages: [value.packages[0], missing] })).toEqual({ ok: false,
      errors: [{ code: "schema", path: "/packages/1/payloadUrl", detail: "Platform packages point at a platform payload index" }] })
  }
})

test("KR 4 clients set a platform package aside and keep its siblings", () => {
  const sibling = { ...manifest(), requires: { kernelRevision: 1 } }
  const value = { ...catalog(), kernelRevision: 5, packages: [{ ...catalog().packages[0]!, minKernelRevision: 1, manifest: sibling }, nativeItem()] }
  expect(decodePluginCatalogV2(value, 4)).toMatchObject({ ok: true, usable: [{ manifest: sibling }], needsNewerApp: [nativeItem().id] })
  // Frozen copy of @codepuppy/kernel 0.0.2's envelope gate (plugin-catalog.ts:42-49), the one shipped desktops run:
  // exactly these six keys are checked before `minKernelRevision > 4`, so any new envelope key rejects the whole catalog.
  const shippedEnvelopeGate = (item: unknown) => {
    const errors: KernelError[] = []
    if (!record(item)) return { errors }
    checkKeys(item, ["id", "minKernelRevision", "manifest", "payloadUrl", "payloadSha256", "payloadBytes"], "/packages/0", errors)
    return { errors, needsNewerApp: Number(item.minKernelRevision) > 4 }
  }
  expect(shippedEnvelopeGate(nativeItem())).toEqual({ errors: [], needsNewerApp: true })
  expect(shippedEnvelopeGate({ ...nativeItem(), platformPayloads: {} }).errors).toEqual([{ code: "unknown-field", path: "/packages/0/platformPayloads", detail: "Unknown field" }])
})

function payloadIndex() {
  const value = nativeManifest()
  const zip = (name: string) => ({ payloadUrl: "https://catalog.test/v2/packages/x/" + name + ".zip", payloadSha256: "sha256:" + name.repeat(64).slice(0, 64), payloadBytes: 4096 })
  return { manifest: value, index: { schema: "codepuppy.platform-payloads.v1", id: value.id, version: value.version, manifestSha256Hex: sha256Hex(canonicalJsonBytes(value)),
    platforms: { "darwin-arm64": zip("c"), "win32-x64": zip("d") } } }
}

test("platform payload index decodes from an object or its exact bytes and is bound to the manifest", () => {
  const { manifest: value, index } = payloadIndex()
  expect(decodePlatformPayloadIndexV1(index, value)).toEqual({ ok: true, value: index })
  expect(decodePlatformPayloadIndexV1(canonicalJsonBytes(index), value)).toEqual({ ok: true, value: index })
})

test("platform payload index rejects every mismatch with its code and path", () => {
  const { manifest: value, index } = payloadIndex()
  const darwin = index.platforms["darwin-arm64"]
  const cases: [unknown, string, string, typeof value?][] = [
    [{ ...index, extra: true }, "unknown-field", "/extra"],
    [{ ...index, schema: "codepuppy.platform-payloads.v2" }, "schema", "/schema"],
    [{ ...index, id: "claude-code:other" }, "schema", "/id"],
    [{ ...index, version: "9.9.9" }, "schema", "/version"],
    [{ ...index, manifestSha256Hex: "0".repeat(64) }, "schema", "/manifestSha256Hex"],
    [index, "schema", "/manifestSha256Hex", { ...value, description: "changed" }],
    [{ ...index, platforms: { "darwin-arm64": darwin } }, "schema", "/platforms"],
    [{ ...index, platforms: { ...index.platforms, "win32-arm64": darwin } }, "schema", "/platforms"],
    [{ ...index, platforms: { ...index.platforms, "linux-x64": darwin } }, "unknown-field", "/platforms/linux-x64"],
    [{ ...index, platforms: [] }, "schema", "/platforms"],
    [{ ...index, platforms: { ...index.platforms, "darwin-arm64": "zip" } }, "schema", "/platforms/darwin-arm64"],
    [{ ...index, platforms: { ...index.platforms, "darwin-arm64": { ...darwin, extra: 1 } } }, "unknown-field", "/platforms/darwin-arm64/extra"],
    ...["http://catalog.test/x.zip", "https://user:pw@catalog.test/x.zip", "not a url", 7].map(payloadUrl =>
      [{ ...index, platforms: { ...index.platforms, "darwin-arm64": { ...darwin, payloadUrl } } }, "schema", "/platforms/darwin-arm64/payloadUrl"] as [unknown, string, string]),
    ...["sha256:" + "A".repeat(64), "c".repeat(64), undefined].map(payloadSha256 =>
      [{ ...index, platforms: { ...index.platforms, "darwin-arm64": { ...darwin, payloadSha256 } } }, "schema", "/platforms/darwin-arm64/payloadSha256"] as [unknown, string, string]),
    ...[-1, 1.5, "4096", Number.MAX_SAFE_INTEGER + 1].map(payloadBytes =>
      [{ ...index, platforms: { ...index.platforms, "darwin-arm64": { ...darwin, payloadBytes } } }, "schema", "/platforms/darwin-arm64/payloadBytes"] as [unknown, string, string]),
    [index, "schema", "/platforms", manifest()],
    [canonicalJsonBytes(index).slice(0, -1), "schema", ""],
    [null, "schema", ""],
  ]
  for (const [input, code, path, against] of cases) {
    const result = decodePlatformPayloadIndexV1(input, against ?? value)
    expect(result.ok, path).toBe(false)
    if (!result.ok) expect(result.errors.map(error => error.code + " " + error.path), path).toContain(code + " " + path)
  }
})
