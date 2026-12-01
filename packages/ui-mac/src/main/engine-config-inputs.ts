import { layoutPaths } from "./user-data-layout"
import { readRuntimeSnapshot } from "../shared/extension-runtime-snapshot-read"

// Read-only sidecar inputs; the main projection writer stays outside this import graph.
export function explicitConfigPath(userDataPath: string): string {
  return layoutPaths(userDataPath).engineConfig
}

export function engineModelsPath(userDataPath: string): string {
  return layoutPaths(userDataPath).engineModels
}

export function disabledPackageComponents(root: string) {
  return (readRuntimeSnapshot(root)?.packages ?? []).filter(pkg => pkg.scope === "global").flatMap(pkg => pkg.entries.filter(item => !item.enabled || item.tripped).map(item => ({ kind: item.entry.kind, name: item.hostName ?? item.entry.sourceName })))
}
