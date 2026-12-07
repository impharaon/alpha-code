import { pluginDataDirectory, publicPluginOption, runtimePackageSettings } from "../../ui-mac/src/shared/installed-plugin-settings"
import { runtimeSnapshotCache, type SnapshotIndex } from "../../ui-mac/src/shared/extension-runtime-snapshot-read"

export const PLUGIN_STORE_KEY = /^bundle--[a-f0-9]{32}$/

type Installed = ReturnType<typeof installedPackage>
type InstalledSkill = ReturnType<typeof installedSkills>[number]
type Derived = { packages: Installed[]; byKey: Map<string, Installed>; skills: InstalledSkill[]; byPath: Map<string, InstalledSkill>; skillsByKey: Map<string, InstalledSkill[]> }
// Built once per snapshot index (DESIGN-desktop-sole-authority-and-ux §4.2.2): lookups below are O(1), never a nested scan.
const derived = new WeakMap<SnapshotIndex, Derived>()

function installedPackage(key: string, pkg: SnapshotIndex["packagesList"][number]) {
  return {
    key: "bundle--" + key,
    pluginRoot: pkg.packageRoot, manifestDigest: pkg.manifestDigest, scope: pkg.scope,
    description: { id: pkg.packageId, provider: pkg.provider, name: pkg.name, entries: pkg.entries.filter(item => item.enabled && !item.tripped).map(item => item.entry), secrets: pkg.secrets, options: pkg.optionDefs, defaults: pkg.defaults },
    hostNames: Object.fromEntries(pkg.entries.flatMap(item => item.hostName ? [[item.entry.id, item.hostName]] : [])),
    settings: runtimePackageSettings(pkg),
  }
}

function installedSkills(indexed: ReadonlyMap<string, SnapshotIndex["allSkills"][number]>, installed: Installed) {
  return installed.description.entries.flatMap(entry => {
    const name = installed.hostNames[entry.id]
    const skill = entry.kind === "skill" ? indexed.get(installed.key.slice("bundle--".length) + "\0" + entry.id) : undefined
    return entry.kind === "skill" && name && skill ? [{ entry, key: "skill--" + name, name,
      path: skill.path, directory: skill.directory, pluginRoot: installed.pluginRoot,
      pluginData: pluginDataDirectory(installed.settings.dataHome, installed.settings.packageId),
      resolveOption: (key: string) => publicPluginOption(installed.description, installed.settings, key),
    }] : []
  })
}

function derive(index: SnapshotIndex | undefined): Derived {
  if (!index) return { packages: [], byKey: new Map(), skills: [], byPath: new Map(), skillsByKey: new Map() }
  const existing = derived.get(index)
  if (existing) return existing
  const packages = [...index.packageByKey].filter(([, pkg]) => pkg.entries.length === 0 || pkg.entries.some(item => item.enabled && !item.tripped)).map(([key, pkg]) => installedPackage(key, pkg))
  const indexed = new Map(index.allSkills.map(skill => [skill.packageKey + "\0" + skill.entry.id, skill]))
  const skillsByKey = new Map(packages.map(pkg => [pkg.key, installedSkills(indexed, pkg)]))
  const skills = [...skillsByKey.values()].flat()
  const value = { packages, byKey: new Map(packages.map(pkg => [pkg.key, pkg])), skills, byPath: new Map(skills.map(skill => [skill.path, skill])), skillsByKey }
  derived.set(index, value)
  return value
}

export function allInstalledPluginPackages(root: string, index = runtimeSnapshotCache().get(root)) {
  return derive(index).packages
}
export function installedPluginPackage(root: string, key: string) {
  return derive(runtimeSnapshotCache().get(root)).byKey.get(key)
}
export function allInstalledPluginInstructions(root: string) {
  return allInstalledPluginPackages(root).flatMap(installed => installed.description.entries.flatMap(entry => {
    const name = installed.hostNames[entry.id]
    return name && (entry.kind === "skill" || entry.kind === "command" || entry.kind === "agent") ? [{ installed, entry, name }] : []
  }))
}
export function installedPluginSkills(root: string, key: string) {
  return derive(runtimeSnapshotCache().get(root)).skillsByKey.get(key) ?? []
}
export function installedPluginSkill(path: string, root: string, index = runtimeSnapshotCache().get(root)) { return derive(index).byPath.get(path) }
export function allInstalledPluginSkills(root: string, index = runtimeSnapshotCache().get(root)) { return derive(index).skills }
