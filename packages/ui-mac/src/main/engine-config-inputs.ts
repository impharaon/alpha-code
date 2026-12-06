import type { EnginePurpose } from "../shared/host-code"
import { extname } from "node:path"
import { layoutPaths } from "./user-data-layout"

// Read-only sidecar inputs; the main projection writer stays outside this import graph.
export function explicitConfigPath(userDataPath: string, purpose: EnginePurpose = "interactive"): string {
  const file = layoutPaths(userDataPath).engineConfig
  return purpose === "interactive" ? file : file.slice(0, -extname(file).length) + "-automation" + extname(file)
}

export function engineModelsPath(userDataPath: string): string {
  return layoutPaths(userDataPath).engineModels
}

