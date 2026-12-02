import { existsSync, realpathSync } from "node:fs"
import { dirname } from "node:path"
import { resolveDesktopResources, type DesktopResourceSource, type DesktopResources } from "../shared/desktop-resources"
import { resourcesRoot } from "./runtime-resources"

// One fork's desktop resources (moved out of server.ts for #1891 so the signed G0 harness forks with the same
// resolution and launcher verification as spawnLocalServer, without loading the server module graph).

/** #1882 R-04:`CODEPUPPY_TEST_BUILD_OUTPUTS` 只接受 0|1;未设 = 不是普通测试(真实 dev / packaged 照常)。 */
export function testBuildOutputsFlag(env: NodeJS.ProcessEnv = process.env): boolean | undefined {
  const raw = env.CODEPUPPY_TEST_BUILD_OUTPUTS
  if (raw === undefined) return undefined
  if (raw !== "0" && raw !== "1") throw new Error(`CODEPUPPY_TEST_BUILD_OUTPUTS must be 0 or 1, got ${JSON.stringify(raw)}`)
  return raw === "1"
}

/** #1882 R-04:省略 options.resources 时的默认来源(只由显式状态决定,不探测目录)。 */
export function defaultDesktopResourceSource(input: { packaged: boolean; env?: NodeJS.ProcessEnv }): DesktopResourceSource {
  if (input.packaged) return { kind: "packaged", resourcesRoot: resourcesRoot() }
  const packageDir = dirname(resourcesRoot())
  return testBuildOutputsFlag(input.env) === false ? { kind: "source-only", packageDir } : { kind: "development-build", packageDir }
}

/** This generation's resources, under the root's realpath (the write policy compares realpaths); a dev tree that has not
 *  assembled yet keeps the literal path and its assets are simply absent. */
export function forkDesktopResources(source: DesktopResourceSource): DesktopResources {
  const target = process.platform === "win32" ? { platform: "win32" as const, arch: "x64" as const } : { platform: "darwin" as const, arch: "arm64" as const }
  const resolved = resolveDesktopResources({ source, target })
  if (!existsSync(resolved.resourcesRoot)) return resolved
  const root = realpathSync(resolved.resourcesRoot)
  if (source.kind === "source-only") return { resourcesRoot: root }
  // Same packaged layout under the real root.
  return resolveDesktopResources({ source: { kind: "fixture", resourcesRoot: root }, target })
}
