import type { PluginPackageV2, Text } from "@codepuppy/kernel"
import type { CatalogEntry } from "./catalog-types"

/** Browse-only DTOs from kernel-decoded manifests; main owns install authorization. */
export function catalogEntryViews(manifests: PluginPackageV2[]): CatalogEntry[] {
  return manifests.map((manifest): CatalogEntry => {
    const entry = manifest.entries[0]!
    const text = (value: Text) => value.map(part => typeof part === "string" ? part : "secret" in part ? `{env:${part.secret}}` : "{workspace}").join("")
    const installSpec: CatalogEntry["installSpec"] = entry.kind === "mcp" ? entry.transport === "stdio"
      ? { kind: "mcp", mcpType: "local", command: entry.command.map(text), requiredEnvVars: manifest.secrets.filter(need => need.componentId === entry.id).map(need => need.id), runtimeDep: manifest.presentation?.runtimeDep?.split(/[,\s]+/).filter(Boolean) }
      : { kind: "mcp", mcpType: "remote", url: text(entry.url), headersTemplate: Object.fromEntries(Object.entries(entry.headers).map(([key,value]) => [key,text(value)])) }
      : entry.kind === "cloud" && "inputContract" in entry.behavior ? { kind: "cloud", ...entry.behavior }
      : entry.kind === "skill" ? { kind: "skill", source: manifest.source.kind === "bundled" ? "builtin" : "remote", targetDir: "codepuppy-skills", ...(manifest.source.kind === "bundled" ? { builtinAssetKey: entry.directory } : {}) }
      : entry.kind === "agent" ? { kind: "agent", source: manifest.source.kind === "bundled" ? "builtin" : "remote", ...(manifest.source.kind === "bundled" ? { builtinAssetKey: entry.sourcePath } : {}) }
      : undefined
    return { id: manifest.id, name: manifest.name,
      type: manifest.entries.length > 1 ? "bundle" : entry.kind === "mcp" || entry.kind === "skill" || entry.kind === "agent" || entry.kind === "cloud" ? entry.kind : "plugin",
      displayName: manifest.presentation?.displayName ?? manifest.name, description: manifest.description ?? "", version: manifest.version,
      ...(manifest.presentation?.locales ? { locales: manifest.presentation.locales } : {}),
      source: manifest.ownership.distributed === "codepuppy" ? "codepuppy" : "community", category: manifest.presentation?.category ?? "", installSpec,
      ...(manifest.entries.length > 1 ? { bundleItems: manifest.entries.map(item => ({ catalogEntryId: item.id, optional: false, installOrder: 1 })) } : {}) }
  })
}
