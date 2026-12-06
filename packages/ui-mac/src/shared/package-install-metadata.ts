import { validPluginTree, type TreeNode } from "@codepuppy/kernel"
import type { CommandSourceBinding } from "./installed-plugin-package"
import { validSource, type PackageSourceV1 } from "./plugin-install"

/** DESIGN-v033-plugins-preview-office §4.7: how this row was installed, independent of the upstream the manifest names. */
export type PackageInstallChannel =
  | { kind: "catalog"; catalogId: string } // installed through /catalog/v2
  | { kind: "source"; source: PackageSourceV1 } // installed through source search / a local folder

/** Main's private installation facts; credential values belong only in credential files. */
export type PackageInstallMetadata = {
  commandSource?: CommandSourceBinding
  mcpVersions?: Record<string, string>
  linkView?: TreeNode[]
  installChannel?: PackageInstallChannel
}

export function validMcpVersions(value: unknown): value is Record<string, string> {
  return record(value) && Object.values(value).every(item => typeof item === "string")
}

export function validPackageInstallMetadata(value: unknown): value is PackageInstallMetadata {
  if (!record(value) || Object.keys(value).some(key => !["commandSource", "mcpVersions", "linkView", "installChannel"].includes(key))) return false
  if (value.installChannel !== undefined && !validInstallChannel(value.installChannel)) return false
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

function validInstallChannel(value: unknown): value is PackageInstallChannel {
  if (!record(value)) return false
  if (value.kind === "catalog") return Object.keys(value).every(key => key === "kind" || key === "catalogId") && typeof value.catalogId === "string" && value.catalogId !== ""
  return value.kind === "source" && Object.keys(value).every(key => key === "kind" || key === "source") && validSource(value.source)
}

/**
 * The channel a row was installed through. A row written before channels were recorded is classified on read (never
 * rewritten): a manifest whose source is a catalog listing counts as catalog; anything else keeps the earlier derivation.
 */
export function packageInstallChannel(metadata: PackageInstallMetadata, manifestSource: { kind: string }): PackageInstallChannel["kind"] | undefined {
  if (metadata.installChannel) return metadata.installChannel.kind
  return manifestSource.kind === "listing" ? "catalog" : undefined
}

/** Merges new installation facts over the stored ones key by key; a catalog channel drops the facts of a source checkout. */
export function mergeInstallMetadata(stored: PackageInstallMetadata, next: PackageInstallMetadata | undefined): PackageInstallMetadata {
  const merged: PackageInstallMetadata = { ...stored, ...next }
  if (next?.installChannel?.kind === "catalog") {
    delete merged.commandSource
    delete merged.linkView
  }
  return merged
}

function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
