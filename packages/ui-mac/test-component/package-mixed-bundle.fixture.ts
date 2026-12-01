// Produced by alpha-web@45f53ab plugin-catalog-core.mjs from its input.bundle.valid.json
// and the existing compiler corpus's agent/skill/command assets. Public V2 bytes are retained.
import { decodePluginCatalogV2, KERNEL_REVISION, pluginTreeDigest, sha256Hex } from "@codepuppy/kernel"
import producer from "../test-fixtures/catalog-v2/bundle.json"
import { ZipReader, Uint8ArrayReader, Uint8ArrayWriter, ZipWriter } from "@zip.js/zip.js"

export const MIXED_BUNDLE_PACKAGE_ID = "package:generic-bundle"
export const MIXED_BUNDLE_VERSION = "1.0.0"
export const ROOT_AGENT_ID = "agent:agents/generic-bundle-agent.md"
export const LEAF_SKILL_ID = "skill:skills/generic-bundle-skill/SKILL.md"
export const LEAF_MCP_ID = "mcp:generic-bundle-remote"
export const LEAF_COMMAND_ID = "command:commands/generic-bundle-command.md"
export const MCP_SECRET_PREREQUISITE_ID = "C_TOKEN"
export const SKILL_FILE_PATHS = ["SKILL.md", "reference/guide.md", "scripts/run.sh"] as const
export type MixedBundleFixture = Awaited<ReturnType<typeof mixedBundleFixture>>

export async function mixedBundleFixture(options?: { singleFileSkill?: boolean; escapingSkillPath?: boolean }) {
  const decoded = decodePluginCatalogV2(structuredClone(producer))
  if (!decoded.ok) throw Error("Invalid producer bundle fixture")
  const item = decoded.usable[0]!
  const manifest = item.manifest
  if (manifest.materialization !== "copy") throw Error("Copied fixture required")
  const original = await Bun.file(new URL("../test-fixtures/catalog-v2/bundle.zip", import.meta.url)).bytes()
  const reader = new ZipReader(new Uint8ArrayReader(original), { useWebWorkers: false })
  const files = new Map<string, Uint8Array>()
  try { for (const entry of await reader.getEntries()) if (!entry.directory && entry.getData) files.set(entry.filename, await entry.getData(new Uint8ArrayWriter())) } finally { await reader.close() }
  if (options?.singleFileSkill) {
    for (const path of files.keys()) if (path.startsWith("skills/") && !path.endsWith("/SKILL.md")) files.delete(path)
    manifest.tree = manifest.tree.filter(node => node.kind === "directory" ? [...files.keys()].some(path => path.startsWith(node.path + "/")) : files.has(node.path))
    if (manifest.materialization !== "copy") throw Error("Copied fixture required")
    manifest.treeDigest = pluginTreeDigest(manifest.tree)
  }
  const archive = await (async () => {
    if (!options?.singleFileSkill) return original
    const writer = new ZipWriter(new Uint8ArrayWriter())
    for (const [path, bytes] of files) await writer.add(path, new Uint8ArrayReader(bytes), { useWebWorkers: false })
    return writer.close()
  })()
  item.payloadSha256 = `sha256:${sha256Hex(archive)}`
  item.payloadBytes = archive.length
  if (options?.escapingSkillPath && manifest.materialization === "copy") {
    manifest.tree[0]!.path = "../evil.md"
    manifest.treeDigest = pluginTreeDigest(manifest.tree)
  }
  const skillFiles = [...files].filter(([path]) => path.startsWith("skills/generic-bundle-skill/")).map(([path, data]) => ({ path: path.slice("skills/generic-bundle-skill/".length), data }))
  return { manifest, catalog: decoded, archive, files, skillFiles, fetchAsset: async () => archive }
}

/** Mutations of the real fixture use an actual ZIP, preserving every file and mode. */
export async function archiveFixture(manifest: import("@codepuppy/kernel").PluginPackageV2, files: ReadonlyMap<string, Uint8Array>) {
  if (manifest.materialization !== "copy") throw Error("Copied fixture required")
  const nodes = new Map<string, import("@codepuppy/kernel").TreeNode>()
  for (const [path, bytes] of files) {
    const parts = path.split("/")
    for (let index = 1; index < parts.length; index++) {
      const directory = parts.slice(0, index).join("/")
      nodes.set(directory, { kind: "directory", path: directory, mode: 0o755 })
    }
    const previous = manifest.tree.find(node => node.path === path)
    nodes.set(path, { kind: "file", path, mode: previous?.kind === "file" ? previous.mode : 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` })
  }
  manifest.tree = [...nodes.values()].sort((left, right) => left.path.localeCompare(right.path))
  manifest.treeDigest = pluginTreeDigest(manifest.tree)
  const writer = new ZipWriter(new Uint8ArrayWriter())
  for (const [path, bytes] of files) await writer.add(path, new Uint8ArrayReader(bytes), { useWebWorkers: false })
  const archive = await writer.close()
  return { manifest, files, archive, fetchAsset: async () => archive,
    catalog: { ok: true as const, version: "fixture-v2", generatedAt: "2026-12-01T00:00:00.000Z", kernelRevision: KERNEL_REVISION, needsNewerApp: [], usable: [{ manifest, payloadUrl: "https://fixtures.test/catalog/v2/package.zip", payloadSha256: `sha256:${sha256Hex(archive)}` as const, payloadBytes: archive.length }] } }
}
