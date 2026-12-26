// #1882 R-04(DESIGN desktop-build-and-delivery-tiers §4.4):desktop 资源根的唯一解析。纯路径派生:不 import scripts、
// Electron 或测试库,不探测文件系统,不在一种来源缺件时回退到另一种来源。组装由 scripts/desktop-resources.ts 负责。
import { join } from "node:path"
import type { DesktopTarget } from "../../../ext/host/shared/desktop-target.ts"
export type { DesktopTarget }

/** Generated / staged resource tree, relative to packages/ui-mac (ignored; mirrors the packaged Resources layout). */
export const GENERATED_RESOURCES_DIR = join("out", "generated-resources")
/** Where build nodes write generated declarations (tools.json, DB declaration, metainfo) before assembly copies them in. */
export const GENERATED_INPUTS_DIR = join("out", "generated-inputs")

export type DesktopResourceSource =
  | { kind: "source-only"; packageDir: string }
  | { kind: "development-build"; packageDir: string }
  | { kind: "packaged"; resourcesRoot: string }
  | { kind: "fixture"; resourcesRoot: string }

export interface DesktopResources {
  resourcesRoot: string
  /** source-only may lack it; package mode must have generated it. */
  officeMcpManifest?: string
  generatedAssets?: {
    documentAssets?: string
    officeRuntime?: string
    connectorLaunchers?: string
  }
}

export function resolveDesktopResources(input: { source: DesktopResourceSource; target: DesktopTarget }): DesktopResources {
  const { source } = input
  if (input.target.platform !== "darwin" && input.target.platform !== "win32") throw new Error(`no desktop resources for ${String((input.target as { platform: unknown }).platform)}`)
  // Tracked inputs only: no generated descriptor, so document/launcher bootstraps never reach native/*/build.
  if (source.kind === "source-only") return { resourcesRoot: join(source.packageDir, "../ext/resources") }
  const root = source.kind === "development-build" ? join(source.packageDir, GENERATED_RESOURCES_DIR) : source.resourcesRoot
  return {
    resourcesRoot: root,
    officeMcpManifest: join(root, "office-mcp", "tools.json"),
    generatedAssets: {
      documentAssets: join(root, "document-assets"),
      officeRuntime: join(root, "office-runtime"),
      connectorLaunchers: join(root, "connector-launchers"),
    },
  }
}

/** Whether missing generated assets are a failure (packaged / explicit fixture) or the dev "not built" diagnosis. */
export function desktopResourcesRequired(source: DesktopResourceSource) {
  return source.kind === "packaged" || source.kind === "fixture"
}
