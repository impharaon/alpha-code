#!/usr/bin/env bun
// #1882 R-04(DESIGN desktop-build-and-delivery-tiers §4.4):Electron 包的资源树,组装进忽略目录 out/generated-resources/。组装与核对
// 在 packages/ext/scripts/bundled-resources.ts,两种包共用;这里只给出目录、本包自己的核对与运行期解析结果。
import path from "node:path"
import { stageBundledResources, type DesktopResourcesReadiness, type StagedResources, type StagingInput } from "../../ext/scripts/bundled-resources.ts"
import type { DesktopTarget } from "../../ext/scripts/bundled-runtimes.manifest.ts"
import { bundledRuntimes } from "./bundled-runtimes.manifest.ts"
import { GENERATED_RESOURCES_DIR, resolveDesktopResources, type DesktopResources } from "../src/shared/desktop-resources.ts"
import { electronChecks } from "./bundled-runtimes.ts"

export { DesktopResourcesError, type DesktopResourcesReadiness } from "../../ext/scripts/bundled-resources.ts"
export type DesktopResourcesAssembly = DesktopResources & StagedResources

export async function materializeDesktopResources(input: Pick<StagingInput, "manifest" | "target" | "packageDir" | "readiness">): Promise<DesktopResourcesAssembly> {
  const made = await stageBundledResources({ ...input, out: path.join(input.packageDir, GENERATED_RESOURCES_DIR), own: electronChecks })
  return { ...resolveDesktopResources({ source: { kind: "development-build", packageDir: input.packageDir }, target: input.target }), ...made }
}

export function currentDesktopTarget(): DesktopTarget {
  return process.platform === "win32" ? { platform: "win32", arch: "x64" } : { platform: "darwin", arch: "arm64" }
}

if (import.meta.main) {
  const readiness = process.argv[2]
  if (readiness !== "development" && readiness !== "package")
    throw new Error(`usage: bun ./scripts/desktop-resources.ts <development|package> (got ${readiness ?? "nothing"})`)
  const packageDir = path.resolve(import.meta.dir, "..")
  if (readiness === "development") {
    // 快速生成 DB 声明(只读 core 迁移表);其余生成物沿用已有输出,不在开发组装里编译。
    const { spawnSync } = await import("node:child_process")
    const result = spawnSync("bun", ["./scripts/gen-db-expected.ts"], { cwd: packageDir, stdio: "inherit" })
    if (result.status !== 0) throw new Error(`desktop-resources: gen-db-expected failed (exit ${result.status ?? result.signal})`)
  }
  const assembly = await materializeDesktopResources({ manifest: bundledRuntimes, target: currentDesktopTarget(), packageDir, readiness })
  console.log(`desktop-resources (${readiness}): ${assembly.staged.length} staged → ${assembly.resourcesRoot}`)
  for (const item of assembly.absent) console.log(`  · ${item.id} not built yet (${item.source}) — absent from this assembly`)
}
