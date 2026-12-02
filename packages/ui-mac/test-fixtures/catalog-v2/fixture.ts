// Real producer output: impharaon/alpha-web@45f53ab, scripts/build-catalog.mjs (2026-12-01).
import producer from "./producer.json"
import { decodePluginCatalogV2, type PluginPackageV2 } from "@codepuppy/kernel"
export function catalogFixture() {
  const decoded = decodePluginCatalogV2(structuredClone(producer))
  if (!decoded.ok) throw Error(decoded.errors.map(error => error.detail).join("; "))
  return decoded
}
/**
 * `#1889`: the signed producer fixture predates the bundled DBHub recipe. The current recipe differs only in its frozen KR=4
 * command (the package's own bundle on Code Puppy's Node); everything else — tree, ZIP pin, secret — stays the producer's.
 */
export function withDbhubRecipeV2(manifest: PluginPackageV2): PluginPackageV2 {
  return {
    ...manifest,
    requires: { ...manifest.requires, kernelRevision: Math.max(manifest.requires.kernelRevision, 4) },
    entries: manifest.entries.map(entry => entry.kind === "mcp" && entry.transport === "stdio" && entry.officialRecipe === "dbhub-readonly-v1"
      ? { ...entry, officialRecipe: "dbhub-readonly-v2" as const, command: [[{ binding: "bundledNode" as const }], [{ binding: "pluginRoot" as const }, "/dist/dbhub-stdio.mjs"], ["--transport"], ["stdio"]] }
      : entry),
  }
}
/** The producer catalog with every official recipe at its current revision. */
export function catalogWithCurrentRecipes() {
  const catalog = catalogFixture()
  return { ...catalog, usable: catalog.usable.map(item => ({ ...item, manifest: withDbhubRecipeV2(item.manifest) })) }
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
  // `#1889`: the app's own first-party packages are the preinstall seed it ships (no bundled-packages bypass any more).
  const { readPreinstallSeed } = await import("../../src/main/first-party-seed")
  const catalog = catalogFixture()
  const seed = readPreinstallSeed(new URL("../../resources", import.meta.url).pathname).packages.map(item => item.manifest)
  const manifests = [...catalog.usable.map(item => item.manifest), ...seed.filter(manifest => !catalog.usable.some(item => item.manifest.id === manifest.id))]
  const { catalogEntryViews } = await import("../../src/renderer/extensions/catalog-entry-views")
  const entries = catalogEntryViews(manifests)
  return { version: catalog.version, entries } as unknown as import("../../src/renderer/extensions/catalog-types").Catalog
}
