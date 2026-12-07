import { runtimeSnapshotCache } from "../../ui-mac/src/shared/extension-runtime-snapshot-read"
import type { PackageAllowSetV3 } from "./package-scope"

/** In-memory membership derived once per snapshot index from the same validated packages as runtime definitions. */
export function readPackageAllowSet(root: string): PackageAllowSetV3 | undefined {
  return runtimeSnapshotCache().get(root)?.allowSet
}
/** Projection directories of live skills of packages that passed validation; a row naming no such package is not trusted. */
export function skillGenerationLiveDirs(root: string): string[] { return [...(runtimeSnapshotCache().get(root)?.liveSkillDirs ?? [])] }
export function injectSkillGenerationPaths(cfg: Record<string, unknown>, root: string | undefined): string[] {
  if (!root) return []
  const dirs = skillGenerationLiveDirs(root)
  const skills = cfg.skills && typeof cfg.skills === "object" && !Array.isArray(cfg.skills) ? cfg.skills as Record<string, unknown> : (cfg.skills = {}) as Record<string, unknown>
  const paths = Array.isArray(skills.paths) ? skills.paths as unknown[] : (skills.paths = []) as unknown[]
  const added = dirs.filter(dir => !paths.includes(dir))
  paths.push(...added)
  return added
}
