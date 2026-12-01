import { readBundledPackages } from "../bundled-packages"
import { canonicalJsonBytes, pluginRelativePath, pluginTreeDigest, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"
import { RETIRED_OFFICE_MCP_REASON } from "../ext-mcp-policy"
import { isRetiredOfficeMcp, retiredCommunityOfficeFor } from "../../shared/office-advisories"
import { isLocalPackageId, LOCAL_PACKAGE_ID_PREFIX } from "../../shared/local-package-namespace"
import { PACKAGE_FETCH_TIMEOUT_MS, evaluatePackageForHost, type PackageInstallabilityDeps } from "../package-installability"
import type { DecodedCatalog } from "../catalog-channels"
import { installPackage, packageScope, type PackageScope } from "./packages"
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
export async function prepareCatalogPackage(input: { catalog: DecodedCatalog; packageId: string; installability?: PackageInstallabilityDeps; fetchAsset?: (ref: PackageAssetRef) => Promise<Uint8Array> }) {
  const accepted = await acceptedCatalogPackage(input)
  const manifest = accepted.manifest
  if (manifest.materialization !== "copy") throw Error("Catalog packages must carry a copied tree")
  if (manifest.tree.some(node => node.kind === "symlink") || pluginTreeDigest(manifest.tree) !== manifest.treeDigest) throw Error("Invalid catalog package tree")
  const bundled = manifest.source.kind === "bundled" ? (await readBundledPackages()).find(item => item.manifest.id === manifest.id && sha256Hex(canonicalJsonBytes(item.manifest)) === sha256Hex(canonicalJsonBytes(manifest))) : undefined
  const files: Map<string, Uint8Array> = bundled?.files ?? new Map<string, Uint8Array>()
  const directories = new Set<string>()
  const item = accepted.item
  if (item.payloadUrl !== undefined || item.payloadSha256 !== undefined || item.payloadBytes !== undefined) {
    if (!item.payloadUrl || !item.payloadSha256 || item.payloadBytes === undefined) throw Error("Incomplete ZIP payload metadata")
    const ref = { url: item.payloadUrl, bytes: item.payloadBytes, sha256: item.payloadSha256.slice(7) }
    const bytes = await (input.fetchAsset ?? fetchPackageAsset)(ref)
    if (bytes.length !== ref.bytes || sha256Hex(bytes) !== ref.sha256) throw Error("ZIP payload failed integrity verification")
    const { ZipReader, Uint8ArrayReader, Uint8ArrayWriter } = await import("@zip.js/zip.js")
    const reader = new ZipReader(new Uint8ArrayReader(bytes), { useWebWorkers: false })
    const seen = new Set<string>()
    try {
      for (const entry of await reader.getEntries()) {
        const path = entry.directory ? entry.filename.replace(/\/$/, "") : entry.filename
        const mode = entry.externalFileAttributes >>> 16
        if (!pluginRelativePath(path) || path.includes("\\") || /^[A-Za-z]:/.test(path) || (mode & 0o170000) === 0o120000 || seen.has(path)) throw Error("Unsafe ZIP entry")
        seen.add(path)
        const node = manifest.tree.find(node => node.path === path)
        if (!node || (node.kind === "directory") !== entry.directory || node.kind === "symlink") throw Error("ZIP entry does not match the manifest tree")
        if (node.kind === "directory") { directories.add(path); continue }
        if (entry.uncompressedSize !== node.bytes || !entry.getData) throw Error("ZIP entry size differs from the manifest tree")
        const content = await entry.getData(new Uint8ArrayWriter(), { checkSignature: true, useWebWorkers: false })
        if (content.length !== node.bytes || "sha256:" + sha256Hex(content) !== node.digest) throw Error("ZIP entry digest differs from the manifest tree")
        files.set(path, content)
      }
    } finally { await reader.close() }
  }
  // Producer ZIPs omit directories; those are derived from the file paths, never extra files.
  const extractedTree = manifest.tree.filter(node => node.kind === "directory" ? directories.has(node.path) || [...files.keys()].some(path => path.startsWith(node.path + "/")) : files.has(node.path))
  if (extractedTree.length !== manifest.tree.length || pluginTreeDigest(extractedTree) !== manifest.treeDigest) throw Error("ZIP file set differs from the manifest tree")
  for (const entry of manifest.entries) if (entry.kind === "command") {
    try { new TextDecoder("utf-8", { fatal: true }).decode(files.get(entry.sourcePath)) }
    catch { throw Error("package admission: command template is not valid UTF-8") }
  }
  return { manifest, files, componentNames: new Map(manifest.entries.map(entry => [entry.id, entry.sourceName])), view: accepted.view }
}

export function commitCatalogPackage(userDataPath: string, prepared: Awaited<ReturnType<typeof prepareCatalogPackage>>, scope: PackageScope, activation: "automatic" | "manual", secrets?: ReadonlyMap<string, string>, grants?: readonly string[]) {
  const store = packagesStore(userDataPath)
  const prior = store.read(db => db.prepare("SELECT entry_id, enabled FROM components JOIN packages USING(pkg) WHERE package_id = ? AND packages.scope_key = ?").all(prepared.manifest.id, scope === "global" ? "" : packageScope(scope).scopeKey))
  const componentStates = new Map(prepared.manifest.entries.map(entry => [entry.id, prior.find(row => row.entry_id === entry.id)?.enabled === 1]))
  return installPackage(store, userDataPath, { manifest: prepared.manifest, componentStates, scope, componentNames: prepared.componentNames, readFile: async path => prepared.files.get(path) ?? Promise.reject(Error("Package asset is missing")), secrets, grants, desiredState: "disabled" })
}
export async function fetchPackageAsset(ref: PackageAssetRef, fetchImpl: typeof fetch = fetch) {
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
