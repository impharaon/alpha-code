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
  const { resolve } = await import("node:path")
  const { readPreinstallSeed } = await import("../../src/main/first-party-seed")
  const { resolveDesktopResources } = await import("../../src/shared/desktop-resources")
  const catalog = catalogFixture()
  const { resourcesRoot } = resolveDesktopResources({
    source: { kind: "source-only", packageDir: resolve(import.meta.dir, "../..") },
    target: { platform: "darwin", arch: "arm64" },
  })
  const seed = readPreinstallSeed(resourcesRoot).packages.map(item => item.manifest)
  const manifests = [...catalog.usable.map(item => item.manifest), ...seed.filter(manifest => !catalog.usable.some(item => item.manifest.id === manifest.id))]
  const { catalogEntryViews } = await import("../../src/renderer/extensions/catalog-entry-views")
  const entries = catalogEntryViews(manifests)
  return { version: catalog.version, entries } as unknown as import("../../src/renderer/extensions/catalog-types").Catalog
}

/**
 * KR 5: a first-party package whose stdio connector is a per-platform native executable (darwin-arm64 and win32-x64 builds),
 * published as the catalog publisher does (§4.8): one ZIP per platform, a content-addressed platform payload index, and a catalog item
 * whose single payload triple points at that index. `tamperIndex` edits the index after the manifest digest is taken.
 */
export async function nativePackageFixture(options: { binary?: string; tamperIndex?: (index: Record<string, unknown>) => Record<string, unknown> } = {}) {
  const { ZipWriter, Uint8ArrayReader, Uint8ArrayWriter } = await import("@zip.js/zip.js")
  const { canonicalJsonBytes, pluginTreeDigest, sha256Hex } = await import("@codepuppy/kernel")
  const bytes = (text: string) => new TextEncoder().encode(text)
  const file = (path: string, content: Uint8Array, mode: number) => ({ kind: "file" as const, path, mode, bytes: content.length, digest: `sha256:${sha256Hex(content)}` as const })
  const readme = bytes("# dbtool\n")
  const builds = { "darwin-arm64": "bin/darwin-arm64/dbtool", "win32-x64": "bin/win32-x64/dbtool.exe" } as const
  const binaries = Object.fromEntries(Object.entries(builds).map(([platform, path]) => [platform, { path, content: bytes((options.binary ?? "native") + ":" + platform) }]))
  const tree = [file("README.md", readme, 0o644)]
  const platformTrees = Object.fromEntries(Object.entries(binaries).map(([platform, binary]) => {
    const overlay = [file(binary.path, binary.content, 0o755)]
    return [platform, { tree: overlay, treeDigest: pluginTreeDigest(overlay), executables: { dbtool: binary.path } }]
  }))
  const manifest = { schema: "codepuppy.plugin-package.v2", id: "package:dbtool", provider: "bundled", name: "dbtool", version: "1.0.0",
    source: { kind: "listing", locator: "package:dbtool" },
    entries: [{ id: "dbtool", sourceName: "dbtool", sourcePath: "README.md", kind: "mcp", transport: "stdio", command: [[{ executable: "dbtool" }], ["--transport"], ["stdio"]], environment: {} }],
    secrets: [], diagnostics: [], ownership: { authored: "codepuppy", curated: true, distributed: "codepuppy", supportTier: "first-party" },
    requires: { kernelRevision: 5 }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree), platformTrees } as unknown as PluginPackageV2
  const base = "https://catalog.test/v2/packages/package.dbtool/"
  const assets = new Map<string, Uint8Array>()
  const platforms: Record<string, { payloadUrl: string; payloadSha256: string; payloadBytes: number }> = {}
  for (const [platform, binary] of Object.entries(binaries)) {
    const writer = new ZipWriter(new Uint8ArrayWriter())
    for (const [path, content] of [["README.md", readme], [binary.path, binary.content]] as const) await writer.add(path, new Uint8ArrayReader(content), { useWebWorkers: false })
    const zip = await writer.close()
    const payloadUrl = base + sha256Hex(zip) + ".zip"
    assets.set(payloadUrl, zip)
    platforms[platform] = { payloadUrl, payloadSha256: "sha256:" + sha256Hex(zip), payloadBytes: zip.length }
  }
  const index = (options.tamperIndex ?? (value => value))({ schema: "codepuppy.platform-payloads.v1", id: manifest.id, version: manifest.version, manifestSha256Hex: sha256Hex(canonicalJsonBytes(manifest)), platforms })
  const indexBytes = canonicalJsonBytes(index)
  const indexUrl = base + sha256Hex(indexBytes) + ".platforms.json"
  assets.set(indexUrl, indexBytes)
  const catalog = decodePluginCatalogV2({ schema: "codepuppy.plugin-catalog.v2", version: "native-fixture", generatedAt: "2026-12-07T00:00:00.000Z", kernelRevision: 5,
    packages: [{ id: manifest.id, minKernelRevision: 5, manifest, payloadUrl: indexUrl, payloadSha256: "sha256:" + sha256Hex(indexBytes), payloadBytes: indexBytes.length }] })
  if (!catalog.ok) throw Error(catalog.errors.map(error => error.path + " " + error.detail).join("; "))
  const requests: string[] = []
  const fetchAsset = async (ref: { url: string }) => {
    requests.push(ref.url)
    const asset = assets.get(ref.url)
    if (!asset) throw Error("Package asset could not be downloaded")
    return asset
  }
  return { manifest, catalog, indexUrl, platforms, binaries, readme, requests, fetchAsset }
}
