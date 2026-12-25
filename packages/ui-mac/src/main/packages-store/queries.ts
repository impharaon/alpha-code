import type { InstallRecordV2 } from "../../shared/installed-package-view"
import { packageScope } from "./packages"
import { packageInstallChannel, readInstallMetadata } from "../../../../ext/host/shared/package-install-metadata"
import { pluginInstructionDefinition, decodePluginPackageV2, type PluginPackageV2 } from "@codepuppy/kernel"
import { dirname, join } from "node:path"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { desktopUserDataPath } from "../../../../ext/host/main/user-data-path"
import { packagesStore, packagesStoreForRead, packagesStoreDegradedReason } from "./service"
import { PackagesStoreError, type PackagesStore, type Reader } from "./index"


type PackageLedgerCache = { mutation: number; dataVersion: number; rows: InstalledRow[]; graphs: Map<string, PluginPackageV2> }
const packageLedgerCache = new WeakMap<PackagesStore, PackageLedgerCache>()

/** Local commits and SQLite's external-connection version jointly own cache freshness. */
export function installedPackages(userDataPath = desktopUserDataPath()): InstalledRow[] {
  const store = packagesStoreForRead(userDataPath)
  if (!store) return []
  return store.read(db => {
    const dataVersion = Number(db.prepare("PRAGMA data_version").get()?.data_version)
    const cached = packageLedgerCache.get(store)
    if (cached?.mutation === store.mutationVersion && cached.dataVersion === dataVersion) return cached.rows
    const graphs = new Map<string, PluginPackageV2>()
    const rows = readInstalledPackages(db, userDataPath, graphs)
    packageLedgerCache.set(store, { mutation: store.mutationVersion, dataVersion, rows, graphs })
    return rows
  })
}

function readInstalledPackages(db: Reader, userDataPath: string, graphs: Map<string, PluginPackageV2>) {
  return db.prepare("SELECT * FROM packages ORDER BY pkg").all().map(row => {
    const key = `${row.package_id}\0${row.manifest_digest}\0${row.content_digest}`
    const cached = graphs.get(key)
    const decoded = cached ? { ok: true as const, value: cached } : decodePluginPackageV2(JSON.parse(String(row.manifest_json)))
    if (!decoded.ok) throw new PackagesStoreError("integrity", "Installed package definition cannot be read")
    const manifest = decoded.value
    graphs.set(key, manifest)
    const components = db.prepare("SELECT * FROM components WHERE pkg = ?").all(row.pkg!)
    const grants = db.prepare("SELECT capability FROM grants WHERE pkg = ? AND manifest_digest = ? AND (capability <> 'host-code' OR source_key = ?)").all(row.pkg!, row.manifest_digest!, row.source_key!).map(item => String(item.capability))
    return { pkg: Number(row.pkg), metadata: readInstallMetadata(row.install_metadata_json), manifest, digest: String(row.manifest_digest), generation: Number(row.generation),
      scope: row.scope === "global" ? "global" as const : { project: String(row.project_path) }, scopeKey: String(row.scope_key), grants,
      root: manifest.materialization === "copy" ? join(layoutPaths(userDataPath).packages, String(row.content_digest).slice(7)) : String(row.link_root),
      // A platform package's identity is its installed (merged) tree, recorded at install; the common treeDigest skips its binaries.
      contentDigest: String(row.content_digest),
      enabled: row.desired_state === "enabled", installedAt: String(row.installed_at), updatedAt: String(row.updated_at),
      entries: manifest.entries.map(entry => ({ entry, hostName: String(components.find(component => component.entry_id === entry.id)?.name),
        enabled: components.find(component => component.entry_id === entry.id)?.enabled === 1 })),
    }
  })
}

type InstalledRow = ReturnType<typeof readInstalledPackages>[number]

/** §4.5 / R8:一个已安装包的能力视图,只读账本;没有这一行、或账本读不出(`PackagesStoreError`)时为 null。 */
export function installedPackageCapabilities(packageId: string, scope: "global" | { project: string }): InstalledPackageCapabilitiesV1 | null {
  let rows: InstalledRow[]
  try { rows = installedPackages() }
  catch (cause) { if (cause instanceof PackagesStoreError) return null; throw cause }
  const row = rows.find(item => item.manifest.id === packageId && (scope === "global" ? item.scope === "global" : item.scope !== "global" && item.scope.project === scope.project))
  if (!row) return null
  const manifest = row.manifest
  return {
    packageId,
    scope: row.scope,
    presentation: { displayName: manifest.presentation?.displayName ?? manifest.name, ...(manifest.description ? { description: manifest.description } : {}), version: manifest.version ?? "", ...(manifest.presentation?.license ? { license: manifest.presentation.license } : {}) },
    components: row.entries.flatMap(({ entry, hostName }) => {
      if (entry.kind !== "skill" && entry.kind !== "agent" && entry.kind !== "command" && entry.kind !== "mcp" && entry.kind !== "cloud") return []
      const shortDescription = entry.display?.shortDescription ?? (entry.kind === "agent" || entry.kind === "command" ? pluginInstructionDefinition(entry.instruction).description : undefined)
      return [{ componentId: entry.id, kind: entry.kind, name: hostName, ...(entry.display?.displayName ? { displayName: entry.display.displayName } : {}), ...(shortDescription ? { shortDescription } : {}) }]
    }),
    cloudEntries: manifest.entries.flatMap(entry => entry.kind === "cloud" ? [{ id: entry.id, behavior: entry.behavior }] : []),
    secretNeeds: manifest.secrets.map(need => ({ needId: need.id, label: need.label, componentId: need.componentId, ...(need.optional === undefined ? {} : { optional: need.optional }) })),
  }
}
// DESIGN-v033-plugins-preview-office §4.7 / R10: origin and source follow the install channel; a catalog channel is
// catalog whatever ownership.curated says. Rows without a channel keep the earlier derivation (read side only).
const channelOf = (item: InstalledRow) => packageInstallChannel(item.metadata, item.manifest.source)
function originOf(item: InstalledRow) {
  const channel = channelOf(item)
  if (channel === "catalog") return "catalog" as const
  if (channel === undefined && (item.manifest.ownership.curated || item.manifest.source.kind === "bundled")) return "catalog" as const
  return item.manifest.source.kind === "created" ? "created" as const : item.manifest.provider === "claude-code" ? "imported-claude" as const : "imported" as const
}

const catalogSourced = (item: InstalledRow) => channelOf(item) === "catalog" || channelOf(item) === undefined && item.manifest.ownership.curated
/** §4.7: the upstream a catalog package came from before the catalog (the manifest's source), for display only. A listing,
 *  bundled or created source is the catalog's own packaging and has no upstream. */
function upstreamOriginOf(item: InstalledRow, publisher: Parameters<typeof sourceOf>[1]) {
  const source = item.manifest.source
  return source.kind === "listing" || source.kind === "bundled" || source.kind === "created" ? {} : { upstreamOrigin: sourceOf({ source }, publisher) }
}

/** Existing IPC presentation is derived; graphs and receipts are never persisted. */
export function packageView() {
  const rows = installedPackages()
  const native = (item: (typeof rows)[number]) => item.manifest.entries.length === 1 && item.manifest.entries[0]!.kind === "cloud" || item.manifest.provider === "bundled" && item.manifest.source.kind === "listing" && item.manifest.source.locator === item.manifest.id && item.manifest.entries.some(entry => entry.id === item.manifest.id) || item.manifest.source.kind === "created" && item.manifest.ownership.authored === "user"
  const componentId = (item: (typeof rows)[number], id: string) => native(item) ? id : packageComponentId(item.manifest.id, item.scopeKey, id)
  const records: InstallRecordV2[] = rows.flatMap(item => {
    const common = { schemaVersion: 2 as const, environment: environmentFromMutableRoot(layoutPaths(desktopUserDataPath()).engine)!.environment, scope: item.scope === "global" ? { kind: "global" as const } : { kind: "project" as const, projectPath: item.scope.project, projectPathHash: item.scopeKey },
      version: item.manifest.version, manifestDigest: item.digest, desiredState: item.enabled ? "enabled" as const : "disabled" as const, generation: item.generation,
      origin: originOf(item), installedAt: item.installedAt, updatedAt: item.updatedAt }
    return [...(native(item) ? [] : [{ ...common, id: item.manifest.id, kind: "bundle" as const, name: packageKey(item.scope === "global" ? "global" : "project", item.scopeKey, item.manifest.id), files: [item.root] }]),
      ...item.entries.flatMap(({ entry, hostName, enabled }) => entry.kind === "skill" || entry.kind === "mcp" || entry.kind === "agent" || entry.kind === "command" || entry.kind === "cloud" ? [{ ...common, id: componentId(item, entry.id), kind: entry.kind, name: hostName, ...(["mcp", "agent", "command"].includes(entry.kind) ? { configKey: entry.kind + "." + hostName } : {}), desiredState: item.enabled && enabled ? "enabled" as const : "disabled" as const, files: [join(item.root, entry.sourcePath)] }] : [])]
  })
  const packageGraphs: PackageGraphV1[] = rows.map(item => {
    const key = packageKey(item.scope === "global" ? "global" : "project", item.scopeKey, item.manifest.id)
    const bundle = { componentId: item.manifest.id, kind: "bundle" as const, name: key, required: true, manifestDigest: item.digest }
    const nodes = item.entries.flatMap(({ entry, hostName }) => entry.kind === "skill" || entry.kind === "mcp" || entry.kind === "agent" || entry.kind === "command" || entry.kind === "cloud" ? [{ componentId: componentId(item, entry.id), kind: entry.kind, name: hostName, required: true, manifestDigest: item.digest }] : [])
    const root = native(item) && nodes.length ? nodes[0]! : bundle
    const children = native(item) && nodes.length ? nodes.slice(1) : nodes
    const publisher = item.manifest.ownership.authored.startsWith("github:") ? { kind: "github" as const, account: item.manifest.ownership.authored.slice(7) } : { kind: "domain" as const, domain: item.manifest.ownership.authored.replace(/^domain:/, "") }
    const notRunning = [...diagnosticNotRunning(item.manifest.diagnostics), ...item.manifest.entries.flatMap(entry => entry.kind === "opencode-plugin" && !item.grants.includes("host-code") ? [{ kind: "plugin" as const, sourceName: entry.sourceName, reason: "native-js-plugin" as const }] : [])]
    return { packageId: item.manifest.id, envelopeDigest: item.digest, installedGraphDigest: item.digest, displayName: item.manifest.presentation?.displayName ?? item.manifest.name, ...(item.manifest.description ? { description: item.manifest.description } : {}), root, children,
      ...(item.manifest.materialization === "copy" ? { pluginTree: { treeDigest: item.manifest.platformTrees === undefined ? item.manifest.treeDigest : item.contentDigest, storeKey: "bundle--" + key } } : { pluginLink: { bindingId: item.manifest.link.bindingId, storeKey: "bundle--" + key } }),
      ...(native(item) ? {} : catalogSourced(item) ? { source: { kind: "catalog" as const }, ...upstreamOriginOf(item, publisher) } : { source: sourceOf({ source: item.manifest.source }, publisher) }), ...(item.scope === "global" ? {} : { effect: { kind: "project" as const, projectPath: item.scope.project, projectPathHash: item.scopeKey } }),
      ...(notRunning.length ? { notRunning } : {}),
      declarations: item.entries.flatMap(({ entry, hostName }): PackageDeclarationV1[] => entry.kind === "mcp" || entry.kind === "skill" || entry.kind === "agent" || entry.kind === "command" ? [{ componentId: componentId(item, entry.id), kind: entry.kind, hostName, sourceName: entry.sourceName,
        ...(entry.kind === "mcp" ? { mcp: pluginMcpConfig(entry) } : {}), secretNeeds: item.manifest.secrets.filter(need => need.componentId === entry.id).map(need => ({ needId: need.id, label: need.label })),
      }] : []),
    }
  })
  const claims = packageGraphs.flatMap(graph => [graph.root, ...graph.children].filter(node => node.kind !== "bundle").map(node => ({ kind: node.kind, name: node.name, owners: [`bundle:${graph.packageId}@${graph.envelopeDigest}`] })))
  return { ok: true as const, records, packageGraphs, claims, recordKeys: new Set(records.map(record => record.kind + "\0" + record.name)) }
}

export function readPackageLedgerStateV1(_root: string, _options?: { sideEffectFree?: boolean }) {
  try { const degraded = packagesStoreDegradedReason(); if (degraded) throw degraded; return packageView() }
  catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : String(cause) } }
}
export function readLedgerV2(root: string, _options?: { sideEffectFree?: boolean }) {
  const global = root === layoutPaths(desktopUserDataPath()).engine
  return { records: packageView().records.filter(record => global ? record.scope.kind === "global" : record.scope.kind === "project" && record.scope.projectPath === dirname(root)), v1Only: [], warnings: packagesStoreDegradedReason() ? ["扩展记录无法读取"] : [], hasExcludedRecords: false }
}
export function findRecordV2(root: string, kind: string, name: string) { return readLedgerV2(root).records.find(record => record.kind === kind && record.name === name) ?? null }

import { environmentFromMutableRoot } from "../../../../ext/host/main/codepuppy-environment"
import { packageKey, packageComponentId } from "./names"
import type { PackageGraphV1 } from "../../shared/installed-package-view"
import type { InstalledPackageCapabilitiesV1 } from "../../shared/catalog-package-view"
import { sourceOf } from "../package-source"
import { diagnosticNotRunning, type PackageDeclarationV1 } from "../../../../ext/host/shared/plugin-install"
import { pluginMcpConfig } from "../../../../ext/host/shared/plugin-mcp-config"

export function projectScopeIdentity(projectDir: string) {
  try { const scope = packageScope({ project: projectDir }); return { ok: true as const, scope: { kind: "project" as const, projectPath: scope.projectPath!, projectPathHash: scope.scopeKey } } }
  catch { return { ok: false as const, reason: "Project directory identity cannot be confirmed" } }
}

export function listInstalls(projectDir?: string) {
  const records = packageView().records
  const receipt = (record: InstallRecordV2) => ({ id: record.id, type: record.kind, name: record.name, version: record.version, origin: record.origin, scope: record.scope.kind, installedAt: record.installedAt, files: record.files, configKey: record.configKey })
  return { global: records.filter(record => record.scope.kind === "global").map(receipt), project: projectDir === undefined ? [] : records.filter(record => record.scope.kind === "project" && record.scope.projectPath === projectDir).map(receipt), warnings: packagesStoreDegradedReason() ? ["扩展记录无法读取"] : [] as string[] }
}

export function packageNodeRecord(graph: PackageGraphV1, node: Pick<PackageGraphV1["root"], "kind" | "name">, records: readonly InstallRecordV2[]) {
  return records.find(record => record.kind === node.kind && record.name === node.name && (graph.effect?.kind === "project" ? record.scope.kind === "project" && record.scope.projectPath === graph.effect.projectPath : record.scope.kind === "global"))
}
export function packageVersionFromRecordsV1(graph: PackageGraphV1, records: readonly InstallRecordV2[]) {
  return packageNodeRecord(graph, graph.root, records)?.version ?? null
}

export function installedMcpDestinations(userDataPath = desktopUserDataPath()) {
  return installedPackages(userDataPath).flatMap(pkg => pkg.entries.flatMap(item => {
    if (item.entry.kind !== "mcp" || item.entry.transport === "stdio") return []
    const config = pluginMcpConfig(item.entry)
    return config.type === "remote" ? [{ name: item.hostName, url: config.url }] : []
  }))
}
