import { validPluginTree, type TreeNode } from "@codepuppy/kernel"
import type { CommandSourceBinding } from "./installed-plugin-package"

/** Main's private installation facts; credential values belong only in credential files. */
export type PackageInstallMetadata = {
  commandSource?: CommandSourceBinding
  mcpVersions?: Record<string, string>
  linkView?: TreeNode[]
}

export function validMcpVersions(value: unknown): value is Record<string, string> {
  return record(value) && Object.values(value).every(item => typeof item === "string")
}

export function validPackageInstallMetadata(value: unknown): value is PackageInstallMetadata {
  if (!record(value) || Object.keys(value).some(key => !["commandSource", "mcpVersions", "linkView"].includes(key))) return false
  const source = value.commandSource
  if (source !== undefined && (!record(source) || Object.keys(source).some(key => !["command", "resolvedRoot", "mode", "identity"].includes(key)) || typeof source.command !== "string" || typeof source.resolvedRoot !== "string" || !["copy", "link"].includes(String(source.mode)) || typeof source.identity !== "string")) return false
  return (value.mcpVersions === undefined || validMcpVersions(value.mcpVersions)) && (value.linkView === undefined || validPluginTree(value.linkView))
}

export function readInstallMetadata(json: unknown): PackageInstallMetadata {
  if (json === null || json === undefined) return {}
  try {
    const value: unknown = JSON.parse(String(json))
    if (validPackageInstallMetadata(value)) return value
  } catch {}
  throw Error("Package installation metadata cannot be read")
}

function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
