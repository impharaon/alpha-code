import { KERNEL_REVISION } from "./plugin-package"
import type { PackageId, PluginPackageV2, Sha256 } from "./plugin-package"
import { checkKeys, decodePluginPackageV2, packageId, record, revision, sha256 } from "./decoder"
import type { KernelError } from "./decoder"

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
    usable.push({ manifest: result.value,
      ...(item.payloadUrl === undefined ? {} : { payloadUrl: item.payloadUrl as string }),
      ...(item.payloadSha256 === undefined ? {} : { payloadSha256: item.payloadSha256 as Sha256 }),
      ...(item.payloadBytes === undefined ? {} : { payloadBytes: item.payloadBytes as number }),
    })
  })
  return errors.length ? { ok: false, errors } : { ok: true, version: input.version as string, generatedAt: input.generatedAt as string,
    kernelRevision: input.kernelRevision as number, usable, needsNewerApp }
}
