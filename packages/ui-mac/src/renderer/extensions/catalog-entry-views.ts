import type { PluginPackageV2, Text } from "@codepuppy/kernel"
import type { CatalogEntry } from "./catalog-types"

const CLOUD_PIPELINE_METADATA: Record<string, { name: string; displayName: string; description: string }> = {
  "cloud:code-review": {
    name: "code-review",
    displayName: "云端代码审查",
    description: "将 Git 代码改动交给云端检查正确性、安全、性能和风格；必要时会联网查证依赖库行为和已知漏洞（CVE）。只发送代码改动，不上传整个仓库。",
  },
  "cloud:research": {
    name: "research",
    displayName: "云端深度调研",
    description: "提供调研问题，云端会分解问题、联网检索，并整理带来源的回答。",
  },
  "cloud:docs": {
    name: "docs",
    displayName: "云端开发文档生成",
    description: "提供代码片段，让云端先拟大纲，再生成 README、API 说明等文档。",
  },
}

/** Browse-only DTOs from kernel-decoded manifests; main owns install authorization. */
export function catalogEntryViews(manifests: PluginPackageV2[]): CatalogEntry[] {
  return manifests.flatMap((manifest): CatalogEntry[] => {
    if (manifest.entries.length > 1 && manifest.entries.every(item => item.kind === "cloud")) {
      return manifest.entries.flatMap((item): CatalogEntry[] => {
        if (item.kind !== "cloud" || !("inputContract" in item.behavior)) return []
        const meta = CLOUD_PIPELINE_METADATA[item.id]
        return [{
          id: item.id,
          name: meta?.name ?? item.sourceName,
          type: "cloud",
          displayName: meta?.displayName ?? item.sourceName,
          description: meta?.description ?? manifest.description ?? "",
          version: manifest.version,
          source: manifest.ownership.distributed === "codepuppy" ? "codepuppy" : "community",
          category: manifest.presentation?.category ?? "cloud",
          installSpec: { kind: "cloud", ...item.behavior },
        }]
      })
    }
    const entry = manifest.entries[0]!
    const text = (value: Text) => value.map(part => typeof part === "string" ? part : "secret" in part ? `{env:${part.secret}}` : "executable" in part ? "${executable:" + part.executable + "}" : "{workspace}").join("")
    const installSpec: CatalogEntry["installSpec"] = entry.kind === "mcp" ? entry.transport === "stdio"
      ? { kind: "mcp", mcpType: "local", command: entry.command.map(text), requiredEnvVars: manifest.secrets.filter(need => need.componentId === entry.id).map(need => need.id), runtimeDep: manifest.presentation?.runtimeDep?.split(/[,\s]+/).filter(Boolean) }
      : { kind: "mcp", mcpType: "remote", url: text(entry.url), headersTemplate: Object.fromEntries(Object.entries(entry.headers).map(([key,value]) => [key,text(value)])) }
      : entry.kind === "cloud" && "inputContract" in entry.behavior ? { kind: "cloud", ...entry.behavior }
      : entry.kind === "skill" ? { kind: "skill", source: manifest.source.kind === "bundled" ? "builtin" : "remote", targetDir: "codepuppy-skills", ...(manifest.source.kind === "bundled" ? { builtinAssetKey: entry.directory } : {}) }
      : entry.kind === "agent" ? { kind: "agent", source: manifest.source.kind === "bundled" ? "builtin" : "remote", ...(manifest.source.kind === "bundled" ? { builtinAssetKey: entry.sourcePath } : {}) }
      : undefined
    return [{ id: manifest.id, name: manifest.name,
      type: manifest.entries.length > 1 ? "bundle" : entry.kind === "mcp" || entry.kind === "skill" || entry.kind === "agent" || entry.kind === "cloud" ? entry.kind : "plugin",
      displayName: manifest.presentation?.displayName ?? manifest.name, description: manifest.description ?? "", version: manifest.version,
      ...(manifest.presentation?.locales ? { locales: manifest.presentation.locales } : {}),
      source: manifest.ownership.distributed === "codepuppy" ? "codepuppy" : "community", category: manifest.presentation?.category ?? "", installSpec,
      ...(manifest.entries.length > 1 ? { bundleItems: manifest.entries.map(item => ({ catalogEntryId: item.id, optional: false, installOrder: 1 })) } : {}) }]
  })
}
