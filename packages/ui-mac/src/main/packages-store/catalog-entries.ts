import { canonicalJsonBytes, convertPluginTree, KERNEL_REVISION, pluginText, pluginTreeDigest, sha256Hex, type EntryV2, type PluginPackageV2, type SecretNeed, type Text, type TreeNode } from "@codepuppy/kernel"
import { readFileSync, realpathSync } from "node:fs"
import { dirname, isAbsolute, join, relative } from "node:path"
import type { CatalogEntry, McpInstallSpec } from "../../renderer/extensions/catalog-types"
import type { VerifiedCatalogEntry, InstallGrants } from "../ext-install-planner"
import { CN_MIRROR_ENV } from "../../shared/cn-mirrors"
import { CODEPUPPY_OFFICE_CONNECTORS, WORKSPACE_MARKER, codepuppyOfficeInstallCommand } from "../../shared/office-advisories"
import { applyMcpWritePolicy } from "../ext-mcp-policy"
import { decodeEntryCuration, isReviewExpired } from "../../shared/catalog-curation"
import { initialDesiredState } from "../../shared/ext-install-policy"
import { capabilitiesForCatalogEntry } from "../../shared/ext-capability-authorization"
import { createPluginSources, pluginSourceIdentity } from "../plugin-sources"
import { resourcesRoot } from "../runtime-resources"
import type { PackageAssetRefV1 } from "./catalog"

/** V1 catalog declarations retain their policy and wire identity while their installed bytes live in the single ledger. */
export async function prepareCatalogEntries(verified: VerifiedCatalogEntry, resolved: readonly VerifiedCatalogEntry[], grants: InstallGrants, fetchAsset: (ref: PackageAssetRefV1) => Promise<Uint8Array>) {
  const files = new Map<string, Uint8Array>()
  const modes = new Map<string, number>()
  const entries: EntryV2[] = [], secrets: SecretNeed[] = []
  const values = new Map<string, string>(), names = new Map<string, string>(), states = new Map<string, boolean>()
  const declared = new Set(resolved.flatMap(item => item.entry.installSpec?.kind === "mcp" ? item.entry.installSpec.requiredEnvVars ?? [] : []))
  for (const variable of Object.keys({ ...grants.env, ...grants.secrets })) if (!declared.has(variable)) throw Error(`grant "${variable}" not declared by the catalog entry`)
  for (const item of resolved) {
    const entry = item.entry
    if (entry.type === "bundle") continue
    if (entry.type === "plugin") throw Error(`entry ${entry.id} installs an engine plugin — Code Puppy no longer installs executable plugins into the engine (ADR-040)`)
    const curation = decodeEntryCuration(entry)
    if (curation.kind === "curated" && curation.curation.review.upstreamStatus === "archived") throw Error("Upstream is archived; new installations are unavailable")
    states.set(entry.id, initialDesiredState({ origin: "catalog", source: entry.source, kind: entry.type, ...(curation.kind === "curated" ? { activationPolicy: curation.curation.activationPolicy, reviewExpired: isReviewExpired(curation.curation, new Date().toISOString()) } : {}) }) === "enabled")
    names.set(entry.id, entry.name)
    const sourcePath = "components/" + entry.name + "/definition.json"
    if (entry.installSpec?.kind === "mcp") {
      const spec = entry.installSpec
      const ids = new Map((spec.requiredEnvVars ?? []).map(variable => [variable, entry.id + "#secret:" + variable]))
      for (const [variable, id] of ids) {
        secrets.push({ id, componentId: entry.id, label: variable, targets: [] })
        const value = grants.secrets?.[variable] ?? grants.env?.[variable]
        if (value !== undefined) {
          if (/\{(file|env):/.test(value)) throw Error("Credential contains config substitution syntax")
          values.set(id, value)
        }
      }
      const text = (value: string): Text => {
        const parts: Text[number][] = []
        let offset = 0
        for (const match of value.matchAll(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g)) {
          const id = ids.get(match[1]!)
          if (!id) continue
          if (match.index! > offset) parts.push(value.slice(offset, match.index))
          parts.push({ secret: id }); offset = match.index! + match[0].length
        }
        if (offset < value.length) parts.push(...pluginText(value.slice(offset)))
        return parts.length ? parts : pluginText(value)
      }
      const office = CODEPUPPY_OFFICE_CONNECTORS.find(connector => connector.catalogId === entry.id)
      const config: Record<string, unknown> = spec.mcpType === "remote" ? { type: "remote", url: spec.url, headers: spec.headersTemplate } : { type: "local", command: office ? codepuppyOfficeInstallCommand(office.format) : spec.command }
      const policy = applyMcpWritePolicy(entry.name, config)
      if (!policy.ok) throw Error(policy.reason)
      if (spec.mcpType === "remote") {
        if (typeof config.url !== "string") throw Error("Catalog connector has no URL")
        entries.push({ id: entry.id, sourceName: entry.name, sourcePath, kind: "mcp", transport: "http", url: text(config.url), headers: Object.fromEntries(Object.entries(spec.headersTemplate ?? {}).map(([key, value]) => [key, text(value)])) })
      } else {
        if (!Array.isArray(config.command) || !config.command.every((part): part is string => typeof part === "string") || !config.command.length) throw Error("Catalog connector has no command")
        entries.push({ id: entry.id, sourceName: entry.name, sourcePath, kind: "mcp", transport: "stdio", command: config.command.map(value => !office && value === WORKSPACE_MARKER ? [{ binding: "projectDir" }] : pluginText(value)), environment: { ...(grants.cnMirror && !office ? Object.fromEntries(Object.entries(CN_MIRROR_ENV).map(([key, value]) => [key, pluginText(value)])) : {}), ...Object.fromEntries([...ids].map(([variable, id]) => [variable, [{ secret: id }]])) } })
      }
      files.set(sourcePath, canonicalJsonBytes(entries.at(-1)))
      continue
    }
    if (entry.installSpec?.kind === "cloud") {
      entries.push({ id: entry.id, sourceName: entry.name, sourcePath, kind: "cloud", behavior: { pipelineKind: entry.installSpec.pipelineKind, inputContract: entry.installSpec.inputContract, budgetDefaults: entry.installSpec.budgetDefaults, budgetLimits: entry.installSpec.budgetLimits, tier: entry.installSpec.tier, upstreamData: entry.installSpec.upstreamData } })
      files.set(sourcePath, canonicalJsonBytes(entries.at(-1)))
      continue
    }
    const spec = entry.installSpec
    if (!spec || spec.kind !== "skill" && spec.kind !== "agent") throw Error("Catalog entry has no supported installation declaration")
    let captured: Awaited<ReturnType<ReturnType<typeof createPluginSources>["captureFolder"]>>
    if (spec.source === "builtin") {
      if (!spec.builtinAssetKey) throw Error("Bundled asset is unavailable")
      const resources = realpathSync(resourcesRoot())
      const file = realpathSync(join(resources, spec.builtinAssetKey))
      const rel = relative(resources, file)
      if (isAbsolute(rel) || rel === ".." || rel.startsWith("../")) throw Error("Bundled asset escaped application resources")
      if (spec.kind === "skill") captured = await createPluginSources({ catalog: async () => [] }).captureFolder(file)
      else {
        const bytes = readFileSync(file), path = "agents/" + entry.name + ".md"
        captured = { source: { kind: "listing", locator: entry.id }, materialization: "copy", nodes: [{ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }], readFile: async () => bytes }
      }
    } else {
      if (!entry.remoteAsset?.files.length) throw Error("Catalog asset manifest is unavailable")
      const assets = new Map<string, Uint8Array>()
      for (const ref of entry.remoteAsset.files) {
        const bytes = await fetchAsset(ref)
        if (bytes.length !== ref.bytes || sha256Hex(bytes) !== ref.sha256) throw Error("Catalog asset failed verification")
        const path = spec.kind === "skill" ? "skills/" + entry.name + "/" + ref.path : "agents/" + entry.name + ".md"
        if (assets.has(path)) throw Error("Catalog assets repeat a path")
        assets.set(path, bytes)
      }
      captured = { source: { kind: "listing", locator: entry.id }, materialization: "copy", nodes: [...assets].map(([path, bytes]): TreeNode => ({ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const })), readFile: async path => assets.get(path)! }
    }
    const converted = await convertPluginTree(captured, pluginSourceIdentity(captured.source))
    const component = converted.package.entries.find(component => component.kind === spec.kind)
    if (!component || captured.materialization !== "copy") throw Error("Catalog instruction cannot be decoded")
    entries.push({ ...component, id: entry.id, sourceName: entry.name })
    for (const node of converted.package.materialization === "copy" ? converted.package.tree : []) if (node.kind === "file") { files.set(node.path, converted.replacements.get(node.path) ?? await captured.readFile(node.path)); modes.set(node.path, node.mode ?? 0o644) }
  }
  const tree: TreeNode[] = [...files].map(([path, bytes]) => ({ kind: "file", path, mode: modes.get(path) ?? 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }))
  const root = verified.entry
  const manifest: PluginPackageV2 = { schema: "codepuppy.plugin-package.v2", id: root.id, provider: "bundled", name: root.name, version: root.version ?? verified.catalogVersion, description: root.description, presentation: { displayName: root.displayName }, source: { kind: "listing", locator: root.id, integrity: `sha256:${sha256Hex(canonicalJsonBytes(resolved.map(item => item.entry)))}` }, entries, secrets, diagnostics: [], ownership: { authored: root.source, curated: true, distributed: verified.channel === "bundled" ? "codepuppy" : "third-party", supportTier: root.source === "codepuppy" ? "first-party" : "curated" }, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) }
  return { manifest, files, names, states, values, capabilities: [...new Set(resolved.flatMap(item => capabilitiesForCatalogEntry(item.entry)))] }
}
