import { createHash } from "node:crypto"
import { isAbsolute } from "node:path"
import type { PluginOption, PluginPackageV2 } from "@codepuppy/kernel"
import { readRuntimeSnapshot } from "./extension-runtime-snapshot-read"
import type { ExtensionRuntimeSnapshotV1 } from "./extension-runtime-snapshot"
import { packageKey } from "./package-key"
import { join } from "node:path"

export type PluginOptionValues = Record<string, string | number | boolean | { secret: string }>
export type InstalledPluginSettingsV1 = { packageId: string; dataHome: string; values: PluginOptionValues; secretRefs: Record<string, string>; versions: Record<string, string>; mcpVersions: Record<string, string> }
export const INSTALLED_PLUGIN_SETTINGS_FILE = "package-settings.json"

export function validInstalledPluginSettings(value: unknown): value is InstalledPluginSettingsV1 {
  if (!object(value) || Object.keys(value).some(key => !["packageId", "dataHome", "values", "secretRefs", "versions", "mcpVersions"].includes(key)) || typeof value.packageId !== "string" || typeof value.dataHome !== "string" || !object(value.values) || !object(value.secretRefs) || !object(value.versions) || !object(value.mcpVersions)) return false
  return Object.values(value.values).every(value => typeof value === "string" || typeof value === "boolean" || typeof value === "number" && Number.isFinite(value) || object(value) && Object.keys(value).length === 1 && typeof value.secret === "string") && Object.values(value.secretRefs).every(value => typeof value === "string" && /^\{file:[^}]+\}$/.test(value)) && Object.values(value.versions).every(value => typeof value === "string") && Object.values(value.mcpVersions).every(value => typeof value === "string")
}

/** One settings view from the main-owned runtime snapshot, shared by main and ext. */
export function readInstalledPluginSettings(root: string, storeKey: string): InstalledPluginSettingsV1 | undefined {
  const pkg = readRuntimeSnapshot(root)?.packages.find(pkg => "bundle--" + packageKey(pkg.scope === "global" ? "global" : "project", pkg.scope === "global" ? "" : pkg.scope.scopeKey, pkg.packageId) === storeKey)
  return pkg && runtimePackageSettings(pkg)
}

export function runtimePackageSettings(pkg: ExtensionRuntimeSnapshotV1["packages"][number]): InstalledPluginSettingsV1 {
  return { packageId: pkg.packageId, dataHome: pkg.pluginData, values: pkg.options, secretRefs: pkg.secretRefs, versions: {}, mcpVersions: pkg.mcpVersions ?? {} }
}

function object(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }

export function pluginDataDirectory(home: string, packageId: string): string {
  if (!isAbsolute(home)) throw Error("Plugin data root must be absolute")
  return join(home, "opencode", "plugin-data", createHash("sha256").update(packageId).digest("hex"))
}
export function pluginOptionValue(option: PluginOption, value: PluginOptionValues[string] | undefined) {
  return value === undefined ? option.default : value
}
/** Model-facing text has access to ordinary values only. */
export function publicPluginOption(description: Pick<PluginPackageV2, "options">, settings: InstalledPluginSettingsV1 | undefined, key: string) {
  const option = description.options?.[key]
  if (!option || option.sensitive) return
  const value = pluginOptionValue(option, storedPluginOption(settings, key))
  return typeof value === "object" ? undefined : value
}

export function storedPluginOption(settings: InstalledPluginSettingsV1 | undefined, key: string) {
  return settings && Object.hasOwn(settings.values, key) ? settings.values[key] : undefined
}
