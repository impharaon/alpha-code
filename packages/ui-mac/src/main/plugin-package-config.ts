import { existsSync } from "node:fs"
import { suggestPluginVersion } from "./plugin-sources"
import { pluginOptionValue, storedPluginOption, readInstalledPluginSettings } from "../../../ext/host/shared/installed-plugin-settings"
import { entrySecretNeeds, optionSecretNeed, type TreeNode } from "@codepuppy/kernel"
import type { PackageAuthorizationItemV1 } from "../shared/package-admission"
import { pluginPackageStoreKey, type PackageGraphV1 } from "../shared/installed-package-view"
import { installedPackages } from "./packages-store/queries"
import { packageKey } from "./packages-store/names"
import { savePackageConfiguration } from "./packages-store/configuration"

export function missingLinkedPluginSource(view: readonly TreeNode[]) {
  const target = view.find(node => node.kind === "symlink" && !existsSync(node.target))
  return target?.kind === "symlink" ? "Linked plugin source is missing: " + target.target : undefined
}
export function installedPluginDescription(_root: string, graph: PackageGraphV1) {
  const key = pluginPackageStoreKey(graph)
  const installed = installedPackages().find(item => item.manifest.id === graph.packageId && "bundle--" + packageKey(item.scope === "global" ? "global" : "project", item.scopeKey, item.manifest.id) === key)
  return installed && { description: installed.manifest, hostNames: Object.fromEntries(installed.entries.map(item => [item.entry.id, item.hostName])), pluginRoot: installed.root, view: installed.metadata.linkView, commandSource: installed.metadata.commandSource }
}
export function linkedPluginSourceGap(root: string, graph: PackageGraphV1) {
  const installed = graph.pluginLink ? installedPluginDescription(root, graph) : undefined
  return installed?.view ? missingLinkedPluginSource(installed.view) : installed && !existsSync(installed.pluginRoot) ? "Linked plugin source is missing: " + installed.pluginRoot : undefined
}
export function pluginOptionAuthorization(root: string, graph: PackageGraphV1): PackageAuthorizationItemV1[] {
  const installed = installedPluginDescription(root, graph)
  const settings = pluginPackageStoreKey(graph) && readInstalledPluginSettings(root, pluginPackageStoreKey(graph)!)
  if (!installed || !settings) return []
  return Object.entries(installed.description.options ?? {}).map(([key, option]) => {
    const value = pluginOptionValue(option, storedPluginOption(settings, key))
    const configured = typeof value === "object" ? !!settings.secretRefs[value.secret] && existsSync(settings.secretRefs[value.secret]!.slice(6, -1)) : value !== undefined
    const need = option.sensitive ? optionSecretNeed(installed.description, key) : undefined
    const consumers = need ? installed.description.entries.filter(entry => entrySecretNeeds(installed.description, entry).some(item => item.id === need.id)) : []
    const consumer = consumers.length === 1 ? graph.declarations?.find(item => item.hostName === installed.hostNames[consumers[0]!.id]) : undefined
    return { kind: "option", componentId: consumer?.componentId ?? graph.root.componentId!, prerequisiteId: need?.id ?? graph.packageId + "#option:" + key, serviceName: consumer?.hostName ?? graph.root.name, label: need && need.label !== key ? need.label : option.title,
      key, type: option.type, description: need?.description ?? option.description, required: need?.optional === true ? false : option.required, sensitive: option.sensitive, configured,
      ...(need?.helpUrl ? { helpUrl: need.helpUrl } : {}),
      ...(!option.sensitive && value !== undefined && typeof value !== "object" ? { value } : {}),
    }
  })
}

const versionHints = new WeakMap<typeof suggestPluginVersion, Map<string, string | undefined>>()

export async function pluginVersionAuthorization(root: string, graph: PackageGraphV1, suggestion = suggestPluginVersion): Promise<PackageAuthorizationItemV1[]> {
  const installed = installedPluginDescription(root, graph)
  const settings = pluginPackageStoreKey(graph) && readInstalledPluginSettings(root, pluginPackageStoreKey(graph)!)
  if (!installed || !settings) return []
  const hints = versionHints.get(suggestion) ?? new Map<string, string | undefined>()
  versionHints.set(suggestion, hints)
  return installed.description.entries.flatMap(entry => {
    const hostName = installed.hostNames[entry.id]
    const declaration = graph.declarations?.find(item => item.kind === "mcp" && item.hostName === hostName)
    if (entry.kind !== "mcp" || entry.transport !== "stdio" || !entry.floatingVersion || !declaration) return []
    const key = JSON.stringify([root, graph.packageId, graph.installedGraphDigest, entry.id])
    if (settings.mcpVersions[entry.id] === undefined && !hints.has(key)) {
      hints.set(key, undefined)
      // Optional metadata never joins authorization's critical path; a later read sees the settled hint.
      void suggestion(entry).then(value => { if (value === undefined) hints.delete(key); else hints.set(key, value) }, () => hints.delete(key))
    }
    const suggested = settings.mcpVersions[entry.id] === undefined ? hints.get(key) : undefined
    return [{ kind: "mcp-version", componentId: declaration.componentId, prerequisiteId: graph.packageId + "#version:" + entry.id, serviceName: hostName, label: entry.sourceName, key: entry.id,
      token: entry.floatingVersion.token, value: settings.mcpVersions[entry.id] ?? suggested ?? "", ...(suggested ? { suggestion: suggested } : {}),
    }]
  })
}


export async function savePluginOptions(graph: PackageGraphV1, options: unknown, deps: { userDataPath: string }, mcpVersions?: unknown) {
  try {
    await savePackageConfiguration(deps.userDataPath, { packageId: graph.packageId, scope: graph.effect ? { project: graph.effect.projectPath } : "global", options, mcpVersions })
    return { ok: true as const }
  } catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : String(cause) } }
}
