import { canonicalJsonBytes, decodePluginPackageV2, sha256Hex, type PluginPackageV2, type TargetPlatform } from "@codepuppy/kernel"
import type { DecodedCatalog } from "./catalog-channels"
import { hostTargetPlatform } from "./platform"
import type { CatalogPackageActionV1, CatalogPackageReasonCodeV1, CatalogPackageViewV1 } from "../shared/catalog-package-view"

export const PACKAGE_FETCH_TIMEOUT_MS = 8000
export type PackageInstallabilityDeps = {
  accepted?: (manifest: PluginPackageV2) => void
  /** The host's native-code target; absent means this host's, an explicit undefined means a host with no native build. */
  platform?: TargetPlatform | undefined
}

/** The one place a package decision reads the host target; callers inject it to evaluate another host. */
export function packageHostPlatform(deps?: PackageInstallabilityDeps): TargetPlatform | undefined {
  return deps && "platform" in deps ? deps.platform : hostTargetPlatform()
}
export type PackageEvaluator = (manifest: PluginPackageV2, deps?: PackageInstallabilityDeps) => Promise<CatalogPackageViewV1>

export function packageActionForReason(reasonCode: CatalogPackageReasonCodeV1): CatalogPackageActionV1 {
  if (reasonCode === "package-compatible") return { kind: "install", enabled: true, reasonCode }
  if (reasonCode === "package-prerequisite-required") return { kind: "resolve-prerequisite", enabled: true, reasonCode }
  if (reasonCode === "package-host-update-required") return { kind: "update-codepuppy", enabled: true, reasonCode }
  return { kind: "none", enabled: false, reasonCode }
}

export type PackageEnvelopeIdentityV1 = {
  packageId: string
  version: string
  envelopeDigest: string
  components: Array<{ id: string; payloadSha256: string }>
}
export type VerifiedPackageResolutionV1 =
  | { status: "refused"; reason: string }
  | { status: "missing"; anyVersionPresent: boolean }
  | { status: "found"; identity: PackageEnvelopeIdentityV1 }

export function resolveVerifiedPackageV1(catalog: DecodedCatalog, packageId: string, version: string): VerifiedPackageResolutionV1 {
  const item = catalog.usable.find(item => item.manifest.id === packageId)
  if (!item || item.manifest.version !== version) return { status: "missing", anyVersionPresent: !!item || catalog.needsNewerApp.includes(packageId) }
  return { status: "found", identity: {
    packageId, version, envelopeDigest: "sha256:" + sha256Hex(canonicalJsonBytes(item.manifest)),
    components: item.manifest.entries.map(entry => ({ id: entry.id, payloadSha256: sha256Hex(canonicalJsonBytes(entry)) })),
  } }
}

export async function evaluateCatalogPackagesForHost(catalog: DecodedCatalog, deps?: PackageInstallabilityDeps, evaluator: PackageEvaluator = evaluatePackageForHost) {
  const usable = await Promise.all(catalog.usable.map(item => evaluator(item.manifest, deps)))
  return { ok: true as const, views: [...usable, ...catalog.needsNewerApp.map(catalogId => ({
    catalogId, verdict: "update-required" as const, action: packageActionForReason("package-host-update-required"),
    components: [], prerequisites: { status: "ready" as const, items: [] },
    presentation: { displayName: "需要更新 Code Puppy", description: catalogId, version: "" },
  }))] }
}

export async function evaluatePackageForHost(manifest: PluginPackageV2, deps: PackageInstallabilityDeps = {}): Promise<CatalogPackageViewV1> {
  const decoded = decodePluginPackageV2(manifest)
  if (!decoded.ok) throw Error("Invalid catalog package: " + decoded.errors.map(error => error.detail).join("; "))
  deps.accepted?.(decoded.value)
  const secrets = manifest.secrets.map(need => ({ prerequisiteId: need.id, label: need.label, required: true }))
  const cloudEntries = manifest.entries.flatMap(entry => entry.kind === "cloud" ? [{ id: entry.id, behavior: entry.behavior }] : [])
  const cloud = cloudEntries[0]?.behavior
  const platform = packageHostPlatform(deps)
  const unsupported = manifest.materialization === "copy" && manifest.platformTrees !== undefined && (!platform || !manifest.platformTrees[platform])
  return {
    catalogId: manifest.id, verdict: unsupported ? "blocked" : "compatible",
    action: packageActionForReason(unsupported ? "package-platform-unsupported" : secrets.length ? "package-prerequisite-required" : "package-compatible"),
    components: manifest.entries.map((entry, index) => ({ componentId: entry.id, kind: entry.kind, role: index === 0 ? "root" : "leaf", required: true, included: true, skipReasonCode: null })),
    prerequisites: { status: secrets.length ? "required-action" : "ready", items: secrets },
    presentation: { ...manifest.presentation, displayName: manifest.presentation?.displayName ?? manifest.name, description: manifest.description ?? "", version: manifest.version ?? "" },
    ownership: manifest.ownership,
    ...(cloud ? { cloud } : {}),
    ...(cloudEntries.length > 1 ? { cloudEntries } : {}),
  }
}
