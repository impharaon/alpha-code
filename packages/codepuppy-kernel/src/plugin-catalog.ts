import { KERNEL_REVISION, TARGET_PLATFORMS } from "./plugin-package"
import type { PackageId, PluginPackageV2, Sha256, TargetPlatform } from "./plugin-package"
import { checkKeys, decodePluginPackageV2, packageId, record, revision, sha256 } from "./decoder"
import type { KernelError } from "./decoder"
import { canonicalJsonBytes } from "./canonical-json"
import { sha256Hex } from "./sha256"

export type PluginCatalogV2 = {
  schema: "codepuppy.plugin-catalog.v2"
  version: string
  generatedAt: string
  kernelRevision: number
  packages: Array<{ id: PackageId; minKernelRevision: number; manifest: unknown; payloadUrl?: string; payloadSha256?: Sha256; payloadBytes?: number }>
}
type UsablePackage = { manifest: PluginPackageV2; payloadUrl?: string; payloadSha256?: Sha256; payloadBytes?: number }
export type CatalogDecodeResult =
  | { ok: true; version: string; generatedAt: string; kernelRevision: number; usable: UsablePackage[]; needsNewerApp: PackageId[] }
  | { ok: false; errors: KernelError[] }

/** Channel signature, exact payload bytes and target.catalogVersion are checked by the channel consumer. */
export function decodePluginCatalogV2(input: unknown, kernelRevision = KERNEL_REVISION): CatalogDecodeResult {
  try {
    const value = input instanceof Uint8Array ? JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(input)) : input
    return decode(value, kernelRevision)
  } catch { return { ok: false, errors: [{ code: "schema", path: "", detail: "Invalid catalog value" }] } }
}

function decode(input: unknown, kernelRevision: number): CatalogDecodeResult {
  const errors: KernelError[] = []
  const invalid = (path: string, detail: string) => errors.push({ code: "schema", path, detail })
  if (!record(input)) return { ok: false, errors: [{ code: "schema", path: "", detail: "Expected a catalog" }] }
  checkKeys(input, ["schema", "version", "generatedAt", "kernelRevision", "packages"], "", errors)
  if (input.schema !== "codepuppy.plugin-catalog.v2") invalid("/schema", "Expected codepuppy.plugin-catalog.v2")
  if (typeof input.version !== "string" || !input.version) invalid("/version", "Expected a catalog version")
  if (typeof input.generatedAt !== "string" || !input.generatedAt) invalid("/generatedAt", "Expected generatedAt")
  if (!revision(input.kernelRevision) || !revision(kernelRevision)) invalid("/kernelRevision", "Expected a kernel revision")
  const usable: UsablePackage[] = []
  const needsNewerApp: PackageId[] = []
  const ids = new Set<string>()
  if (!Array.isArray(input.packages)) invalid("/packages", "Expected packages")
  if (Array.isArray(input.packages)) input.packages.forEach((item, index) => {
    const path = "/packages/" + index
    if (!record(item)) { invalid(path, "Expected a package envelope"); return }
    checkKeys(item, ["id", "minKernelRevision", "manifest", "payloadUrl", "payloadSha256", "payloadBytes"], path, errors)
    if (!packageId(item.id)) { errors.push({ code: "bad-id", path: path + "/id", detail: "Invalid package ID" }); return }
    if (ids.has(item.id)) errors.push({ code: "bad-id", path: path + "/id", detail: "Duplicate package ID" })
    ids.add(item.id)
    if (!revision(item.minKernelRevision)) { invalid(path + "/minKernelRevision", "Expected a minimum kernel revision"); return }
    if (!("manifest" in item)) { invalid(path + "/manifest", "Missing manifest"); return }
    // Future manifests are opaque; one package never prevents supported siblings being used.
    if (item.minKernelRevision > kernelRevision) { needsNewerApp.push(item.id); return }
    if (item.payloadUrl !== undefined && (typeof item.payloadUrl !== "string" || !item.payloadUrl)) invalid(path + "/payloadUrl", "Expected a payload URL")
    if (item.payloadSha256 !== undefined && !sha256(item.payloadSha256)) invalid(path + "/payloadSha256", "Invalid SHA-256")
    if (item.payloadBytes !== undefined && (!Number.isSafeInteger(item.payloadBytes) || Number(item.payloadBytes) < 0)) invalid(path + "/payloadBytes", "Invalid byte count")
    const result = decodePluginPackageV2(item.manifest)
    if (!result.ok) { errors.push(...result.errors.map(error => ({ ...error, path: path + "/manifest" + error.path }))); return }
    if (result.value.id !== item.id) errors.push({ code: "bad-id", path: path + "/manifest/id", detail: "Envelope and manifest IDs differ" })
    if (result.value.requires.kernelRevision > item.minKernelRevision) invalid(path + "/minKernelRevision", "Minimum revision is below the manifest requirement")
    // The envelope keys are unchanged for KR 4 clients (G-13); a platform package's payload is its platform payload index.
    if (result.value.materialization === "copy" && result.value.platformTrees !== undefined &&
      (item.payloadUrl === undefined || item.payloadSha256 === undefined || item.payloadBytes === undefined))
      invalid(path + "/payloadUrl", "Platform packages point at a platform payload index")
    usable.push({ manifest: result.value,
      ...(item.payloadUrl === undefined ? {} : { payloadUrl: item.payloadUrl as string }),
      ...(item.payloadSha256 === undefined ? {} : { payloadSha256: item.payloadSha256 as Sha256 }),
      ...(item.payloadBytes === undefined ? {} : { payloadBytes: item.payloadBytes as number }),
    })
  })
  return errors.length ? { ok: false, errors } : { ok: true, version: input.version as string, generatedAt: input.generatedAt as string,
    kernelRevision: input.kernelRevision as number, usable, needsNewerApp }
}

/** The per-platform ZIPs of one platform package; the catalog envelope's single payload triple points at this document. */
export type PlatformPayloadIndexV1 = {
  schema: "codepuppy.platform-payloads.v1"
  id: PackageId
  version: string
  manifestSha256Hex: string
  platforms: Partial<Record<TargetPlatform, { payloadUrl: string; payloadSha256: Sha256; payloadBytes: number }>>
}
export type PlatformPayloadIndexDecodeResult = { ok: true; value: PlatformPayloadIndexV1 } | { ok: false; errors: KernelError[] }

/** `manifest` is the catalog's own decoded manifest for the same package; input is an object or its UTF-8 bytes. */
export function decodePlatformPayloadIndexV1(input: unknown, manifest: PluginPackageV2): PlatformPayloadIndexDecodeResult {
  try {
    const value = input instanceof Uint8Array ? JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(input)) : input
    return decodeIndex(value, manifest)
  } catch { return { ok: false, errors: [{ code: "schema", path: "", detail: "Invalid platform payload index" }] } }
}

function decodeIndex(input: unknown, manifest: PluginPackageV2): PlatformPayloadIndexDecodeResult {
  const errors: KernelError[] = []
  const invalid = (path: string, detail: string) => errors.push({ code: "schema", path, detail })
  if (!record(input)) return { ok: false, errors: [{ code: "schema", path: "", detail: "Expected a platform payload index" }] }
  checkKeys(input, ["schema", "id", "version", "manifestSha256Hex", "platforms"], "", errors)
  if (input.schema !== "codepuppy.platform-payloads.v1") invalid("/schema", "Expected codepuppy.platform-payloads.v1")
  if (typeof input.id !== "string" || input.id !== manifest.id) invalid("/id", "Index and manifest IDs differ")
  if (typeof input.version !== "string" || input.version !== manifest.version) invalid("/version", "Index and manifest versions differ")
  if (input.manifestSha256Hex !== sha256Hex(canonicalJsonBytes(manifest))) invalid("/manifestSha256Hex", "Index is not for this manifest")
  const expected = manifest.materialization === "copy" && manifest.platformTrees ? Object.keys(manifest.platformTrees).sort().join("\0") : undefined
  if (!record(input.platforms)) invalid("/platforms", "Expected platform payloads")
  else {
    if (Object.keys(input.platforms).sort().join("\0") !== expected) invalid("/platforms", "Index platforms differ from the manifest's platformTrees")
    for (const [platform, item] of Object.entries(input.platforms)) {
      const path = "/platforms/" + platform.replaceAll("~", "~0").replaceAll("/", "~1")
      if (!(TARGET_PLATFORMS as readonly string[]).includes(platform)) { errors.push({ code: "unknown-field", path, detail: "Unknown target platform" }); continue }
      if (!record(item)) { invalid(path, "Expected a platform payload"); continue }
      checkKeys(item, ["payloadUrl", "payloadSha256", "payloadBytes"], path, errors)
      if (!httpsUrl(item.payloadUrl)) invalid(path + "/payloadUrl", "Expected an HTTPS URL without credentials")
      if (!sha256(item.payloadSha256)) invalid(path + "/payloadSha256", "Invalid SHA-256")
      if (!Number.isSafeInteger(item.payloadBytes) || Number(item.payloadBytes) < 0) invalid(path + "/payloadBytes", "Invalid byte count")
    }
  }
  return errors.length ? { ok: false, errors } : { ok: true, value: input as PlatformPayloadIndexV1 }
}

function httpsUrl(value: unknown): boolean {
  if (typeof value !== "string" || !URL.canParse(value)) return false
  const url = new URL(value)
  return url.protocol === "https:" && !url.username && !url.password
}
