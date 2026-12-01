// Real producer output: impharaon/alpha-web@45f53ab, scripts/build-catalog.mjs (2026-12-01).
import producer from "./producer.json"
import { decodePluginCatalogV2, type PluginPackageV2 } from "@codepuppy/kernel"
export function catalogFixture() {
  const decoded = decodePluginCatalogV2(structuredClone(producer))
  if (!decoded.ok) throw Error(decoded.errors.map(error => error.detail).join("; "))
  return decoded
}
export const agentZip = () => Bun.file(new URL("./agent.zip", import.meta.url)).bytes()
export async function producerArchive(ref: { url: string; bytes: number; sha256: string }) {
  const { sha256Hex } = await import("@codepuppy/kernel")
  const bytes = await Bun.file(new URL("./archives/" + ref.sha256 + ".zip", import.meta.url)).bytes()
  if (bytes.length !== ref.bytes || sha256Hex(bytes) !== ref.sha256) throw Error("Producer archive fixture integrity mismatch")
  return bytes
}

export function catalogWithPackages(...manifests: PluginPackageV2[]) {
  const catalog = catalogFixture()
  return { ...catalog, usable: manifests.map(manifest => ({ ...catalog.usable.find(item => item.manifest.id === manifest.id), manifest })), needsNewerApp: [] }
}
export async function packageArchive(packageId: string) {
  const item = catalogFixture().usable.find(item => item.manifest.id === packageId)
  if (!item?.payloadUrl || !item.payloadSha256 || item.payloadBytes === undefined) throw Error("Package fixture has no archive")
  return producerArchive({ url: item.payloadUrl, sha256: item.payloadSha256.slice(7), bytes: item.payloadBytes })
}

/** Owned renderer DTOs derived from real V2 manifests, never a second wire catalog. */
export async function rendererCatalogFixture() {
  const { readBundledPackages } = await import("../../src/main/bundled-packages")
  const catalog = catalogFixture()
  const manifests = [...catalog.usable.map(item => item.manifest), ...(await readBundledPackages()).map(item => item.manifest)]
  const entries = manifests.map(manifest => {
    const entry = manifest.entries[0]!
    const text = (value: import("@codepuppy/kernel").Text) => value.map(part => typeof part === "string" ? part : "secret" in part ? `{env:${part.secret}}` : "{workspace}").join("")
    const installSpec = entry.kind === "mcp" ? entry.transport === "stdio"
      ? { kind: "mcp", mcpType: "local", command: entry.command.map(text), env: Object.fromEntries(Object.entries(entry.environment).map(([key,value]) => [key,text(value)])), runtimeDep: manifest.presentation?.runtimeDep?.split(/[,\s]+/).filter(Boolean) }
      : { kind: "mcp", mcpType: "remote", url: text(entry.url), headers: Object.fromEntries(Object.entries(entry.headers).map(([key,value]) => [key,text(value)])) }
      : entry.kind === "cloud" ? { kind: "cloud", ...entry.behavior }
      : { kind: entry.kind, source: manifest.source.kind === "bundled" ? "builtin" : "remote", ...(manifest.source.kind === "bundled" ? { builtinAssetKey: entry.kind === "skill" ? entry.directory : entry.sourcePath } : {}) }
    return { id: manifest.id, name: manifest.name, type: manifest.entries.length === 1 ? entry.kind : "bundle", displayName: manifest.presentation?.displayName ?? manifest.name, description: manifest.description ?? "", version: manifest.version, source: manifest.ownership.distributed === "codepuppy" ? "codepuppy" : "community", category: manifest.presentation?.category ?? "", installSpec,
      ...(manifest.entries.length > 1 ? { bundleItems: manifest.entries.map(item => ({ catalogEntryId: item.id, optional: false, installOrder: 1 })) } : {}) }
  })
  return { version: catalog.version, entries } as unknown as import("../../src/renderer/extensions/catalog-types").Catalog
}
