// Package-owned MCP tool limits (`_codepuppy_foreign_tool_filter` in ExtensionRuntimeSnapshotV1, U-37):
// read directly from the published runtime snapshot so limits apply under every account and tier,
// never touch user tool-policy files, yield to the signed-in user's explicit choices, and fail closed
// when a connector's package limits cannot be read.
import type { ToolPolicySubject } from "../../../schema/src/codepuppy-tool-policy"
import { runtimeSnapshotCache, runtimeSnapshotFailed } from "../../host/shared/extension-runtime-snapshot-read"
import type { PackageToolLimitVerdict, ToolPolicyPackageLayer } from "./resolver"

export function createPackageToolLimitsReader(
  globalRoot: string,
  projectDirectory: () => string | undefined,
): () => { readonly revision: string; readonly judge: ToolPolicyPackageLayer } {
  const seenMcp = new Set<string>()
  return () => {
    const index = runtimeSnapshotCache().get(globalRoot)
    const failed = runtimeSnapshotFailed(globalRoot)
    const projectPath = projectDirectory()
    if (index) {
      for (const pkg of index.packagesList) {
        for (const item of pkg.entries) {
          if (item.entry.kind === "mcp" && item.hostName) seenMcp.add(item.hostName)
        }
      }
      for (const name of index.withheldMcp) seenMcp.add(name)
    }
    const revision = index ? `pkg:${index.revision}` : failed ? "pkg:failed" : "pkg:absent"
    const judge: ToolPolicyPackageLayer = (subject: ToolPolicySubject): PackageToolLimitVerdict => {
      if (subject.identity.source !== "mcp") return "allow"
      const origin = subject.identity.origin
      if (!index) {
        return failed || seenMcp.has(origin) ? "unreadable" : "allow"
      }
      const owned = index.packagesList.some((pkg) =>
        pkg.entries.some((item) => item.entry.kind === "mcp" && item.hostName === origin),
      )
      if (!owned && (index.withheldMcp.has(origin) || (index.withheldUnnamed && seenMcp.has(origin)))) {
        return "unreadable"
      }
      const filter =
        (projectPath !== undefined
          ? index.mcpToolFilters.find((item) => item.name === origin && item.projectPath === projectPath)
          : undefined) ?? index.mcpToolFilters.find((item) => item.name === origin && item.projectPath === undefined)
      if (!filter) return "allow"
      if (filter.disabledTools.has(subject.identity.name)) return "disabled"
      if (filter.enabledTools !== undefined && !filter.enabledTools.has(subject.identity.name)) return "disabled"
      return "allow"
    }
    return { revision, judge }
  }
}
