import { mainOutboundFetch } from "../main-outbound"
import { pluginRelativePath, pluginTreeDigest, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"
import { manifestSha256Hex, packageFilesFromArchive, readPreinstallSeed, seedPackageFiles, seedPackageIds } from "../first-party-seed"
import { resourcesRoot } from "../runtime-resources"
import { RETIRED_OFFICE_MCP_REASON } from "../ext-mcp-policy"
import { isRetiredOfficeMcp, retiredCommunityOfficeFor } from "../../shared/office-advisories"
import { isLocalPackageId, LOCAL_PACKAGE_ID_PREFIX } from "../../shared/local-package-namespace"
import { PACKAGE_FETCH_TIMEOUT_MS, evaluatePackageForHost, type PackageInstallabilityDeps } from "../package-installability"
import type { DecodedCatalog } from "../catalog-channels"
import { exactComponentNames, installPackage, isPackageReadyToEnable, packageScope, upgradePreservingPreferences, type PackageScope } from "./packages"
import { packagesStore } from "./service"

export type PackageAssetRef = { sha256: string; bytes: number; url: string }

export async function acceptedCatalogPackage(input: { catalog: DecodedCatalog; packageId: string; version?: string; installability?: PackageInstallabilityDeps }) {
  if (isLocalPackageId(input.packageId)) throw Error(`catalog package ID prefix ${LOCAL_PACKAGE_ID_PREFIX} is reserved for locally imported packages`)
  if (input.catalog.needsNewerApp.includes(input.packageId)) throw Error("需要更新 Code Puppy")
  const selected = input.catalog.usable.find(item => item.manifest.id === input.packageId && (input.version === undefined || item.manifest.version === input.version))
  if (!selected) throw Error("Package is not in the verified catalog")
  const manifest = selected.manifest
  if (retiredCommunityOfficeFor({ id: manifest.id }) || manifest.entries.some(entry => entry.kind === "mcp" && (retiredCommunityOfficeFor({ id: entry.id }) || isRetiredOfficeMcp(entry.sourceName, entry.transport === "stdio" ? { command: entry.command.map(text => text.filter(part => typeof part === "string").join("")) } : {})))) throw Error(RETIRED_OFFICE_MCP_REASON)
  const reserved = manifest.entries.find(entry => entry.kind === "command" && ["init", "review", "customize-opencode"].includes(entry.sourceName))
  if (reserved) throw Error(`package admission: command name "${reserved.sourceName}" is reserved (R1-1)`)
  return { item: selected, manifest, view: await evaluatePackageForHost(manifest, input.installability) }
}

/** The catalog already contains the canonical manifest. Only its pinned ZIP is materialized here. */
export async function prepareCatalogPackage(input: { catalog: DecodedCatalog; packageId: string; installability?: PackageInstallabilityDeps; fetchAsset?: (ref: PackageAssetRef) => Promise<Uint8Array>; resourcesRoot?: string }) {
  const accepted = await acceptedCatalogPackage(input)
  const manifest = accepted.manifest
  if (manifest.materialization !== "copy") throw Error("Catalog packages must carry a copied tree")
  if (manifest.tree.some(node => node.kind === "symlink") || pluginTreeDigest(manifest.tree) !== manifest.treeDigest) throw Error("Invalid catalog package tree")
  const item = accepted.item
  let files: Map<string, Uint8Array>
  if (item.payloadUrl !== undefined || item.payloadSha256 !== undefined || item.payloadBytes !== undefined) {
    if (!item.payloadUrl || !item.payloadSha256 || item.payloadBytes === undefined) throw Error("Incomplete ZIP payload metadata")
    const ref = { url: item.payloadUrl, bytes: item.payloadBytes, sha256: item.payloadSha256.slice(7) }
    const bytes = await (input.fetchAsset ?? fetchPackageAsset)(ref)
    if (bytes.length !== ref.bytes || sha256Hex(bytes) !== ref.sha256) throw Error("ZIP payload failed integrity verification")
    files = await packageFilesFromArchive(manifest, bytes)
  } else {
    // `#1889`: a package without a payload URL is one the app ships in its preinstall seed; its files come from the
    // committed seed ZIP, and only when the catalog manifest is byte-identical to the seed's.
    const root = input.resourcesRoot ?? resourcesRoot()
    const seeded = readPreinstallSeed(root).packages.find(seed => seed.id === manifest.id && manifestSha256Hex(seed.manifest) === manifestSha256Hex(manifest))
    files = seeded ? await seedPackageFiles(root, seeded) : await packageFilesFromArchive(manifest, undefined)
  }
  for (const entry of manifest.entries) if (entry.kind === "command") {
    try { new TextDecoder("utf-8", { fatal: true }).decode(files.get(entry.sourcePath)) }
    catch { throw Error("package admission: command template is not valid UTF-8") }
  }
  return { manifest, files, componentNames: exactComponentNames(manifest), view: accepted.view }
}

/**
 * A first install is on as soon as nothing is left to supply; an update keeps the user's switches.
 * `enabled` is the package switch after the commit.
 */
export async function commitCatalogPackage(userDataPath: string, prepared: Awaited<ReturnType<typeof prepareCatalogPackage>>, scope: PackageScope, activation: "automatic" | "manual", secrets?: ReadonlyMap<string, string>, grants?: readonly string[]) {
  if (prepared.manifest.risk.hostCode) throw Error("consent-required")
  const store = packagesStore(userDataPath)
  const target = packageScope(scope)
  const readFile = async (path: string) => prepared.files.get(path) ?? Promise.reject(Error("Package asset is missing"))
  const prior = store.read(db => db.prepare("SELECT desired_state FROM packages WHERE package_id = ? AND scope = ? AND scope_key = ?").get(prepared.manifest.id, target.scope, target.scopeKey))
  // `#1889`: a global install of a seed package is preinstalled, so removing it later leaves a tombstone.
  const preinstalled = target.scope === "global" && seedPackageIds(resourcesRoot()).has(prepared.manifest.id) ? true : undefined
  // DESIGN-v033-plugins-preview-office §4.7: the channel is recorded in the same commit as the package.
  const installMetadata = { installChannel: { kind: "catalog" as const, catalogId: prepared.manifest.id } }
  if (prior) {
    const result = await upgradePreservingPreferences(store, userDataPath, { manifest: prepared.manifest, scope, readFile, secrets, grants, preinstalled, installMetadata })
  if (result.skipped) throw Error("Package update was not applied")
    return { ...result, enabled: prior.desired_state === "enabled" }
  }
  const ready = isPackageReadyToEnable(prepared.manifest, secrets)
  const result = await installPackage(store, userDataPath, { manifest: prepared.manifest, componentStates: new Map(prepared.manifest.entries.map(entry => [entry.id, ready])), scope, componentNames: exactComponentNames(prepared.manifest), readFile, secrets, grants, preinstalled, installMetadata, desiredState: ready ? "enabled" : "disabled" })
  return { ...result, enabled: ready }
}
export async function fetchPackageAsset(ref: PackageAssetRef, fetchImpl: typeof fetch = mainOutboundFetch) {
  const url = new URL(ref.url)
  if (url.protocol !== "https:" || url.username || url.password) throw Error("Package asset URL must use HTTPS without credentials")
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), PACKAGE_FETCH_TIMEOUT_MS)
  try {
    const response = await fetchImpl(url, { redirect: "error", signal: controller.signal })
    if (!response.ok) throw Error("Package asset could not be downloaded")
    if (response.url) {
      const final = new URL(response.url)
      if (final.protocol !== "https:" || final.username || final.password) throw Error("Package asset redirected outside HTTPS")
    }
    if (!response.body) return new Uint8Array()
    const reader = response.body.getReader()
    const chunks: Uint8Array[] = []
    let total = 0
    try { for (;;) { const chunk = await reader.read(); if (chunk.done) break; total += chunk.value.length; if (total > ref.bytes) { await reader.cancel(); throw Error("Package asset exceeds its declared size") }; chunks.push(chunk.value) } } finally { reader.releaseLock() }
    const bytes = new Uint8Array(total)
    let offset = 0
    for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length }
    return bytes
  } finally { clearTimeout(timer) }
}
