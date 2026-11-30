import { pluginDataDirectory, publicPluginOption } from "../../ui-mac/src/shared/installed-plugin-settings"
import { packageKey } from "../../ui-mac/src/shared/package-key"
import { readRuntimeSnapshot } from "../../ui-mac/src/shared/extension-runtime-snapshot-read"
import { join } from "node:path"

export const PLUGIN_STORE_KEY = /^bundle--[a-f0-9]{32}$/

export function allInstalledPluginPackages(root: string) {
  return (readRuntimeSnapshot(root)?.packages ?? []).filter(pkg => pkg.entries.some(item => item.enabled && !item.tripped)).map(pkg => ({
    key: "bundle--" + packageKey(pkg.scope === "global" ? "global" : "project", pkg.scope === "global" ? "" : pkg.scope.scopeKey, pkg.packageId),
    pluginRoot: pkg.packageRoot, manifestDigest: pkg.manifestDigest, scope: pkg.scope,
    description: { id: pkg.packageId, provider: pkg.provider, name: pkg.name, entries: pkg.entries.filter(item => item.enabled && !item.tripped).map(item => item.entry), secrets: pkg.secrets, options: pkg.optionDefs, defaults: pkg.defaults },
    hostNames: Object.fromEntries(pkg.entries.flatMap(item => item.hostName ? [[item.entry.id, item.hostName]] : [])),
    settings: { packageId: pkg.packageId, dataHome: pkg.pluginData, values: pkg.options, secretRefs: pkg.secretRefs, versions: {}, mcpVersions: pkg.mcpVersions ?? {} },
  }))
}
export function installedPluginPackage(root: string, key: string) {
  return allInstalledPluginPackages(root).find(pkg => pkg.key === key)
}
export function allInstalledPluginInstructions(root: string) {
  return allInstalledPluginPackages(root).flatMap(installed => installed.description.entries.flatMap(entry => {
    const name = installed.hostNames[entry.id]
    return name && (entry.kind === "skill" || entry.kind === "command" || entry.kind === "agent") ? [{ installed, entry, name }] : []
  }))
}
export function installedPluginSkills(root: string, key: string) {
  const installed = installedPluginPackage(root, key)
  if (!installed) return []
  return installed.description.entries.flatMap(entry => {
    const name = installed.hostNames[entry.id]
    return entry.kind === "skill" && name ? [{ entry, key: "skill--" + name, name,
      path: join(installed.pluginRoot, entry.sourcePath), directory: join(installed.pluginRoot, entry.directory), pluginRoot: installed.pluginRoot,
      pluginData: pluginDataDirectory(installed.settings.dataHome, installed.settings.packageId),
      resolveOption: (key: string) => publicPluginOption(installed.description, installed.settings, key),
    }] : []
  })
}
export function installedPluginSkill(path: string, root: string) { return allInstalledPluginSkills(root).find(skill => skill.path === path) }
export function allInstalledPluginSkills(root: string) { return allInstalledPluginPackages(root).flatMap(pkg => installedPluginSkills(root, pkg.key)) }
