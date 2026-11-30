import { readRuntimeSnapshot } from "../../ui-mac/src/shared/extension-runtime-snapshot-read"
import { allInstalledPluginPackages } from "./plugin-package-skills"
import type { PackageAllowSetV3 } from "./package-scope"

/** In-memory membership derived from the same snapshot as runtime definitions. */
export function readPackageAllowSet(root: string): PackageAllowSetV3 | undefined {
  if (!readRuntimeSnapshot(root)) return
  const packages = allInstalledPluginPackages(root)
  return {
    v: 3,
    keys: packages.filter(pkg => pkg.scope === "global").flatMap(pkg => [pkg.key, ...pkg.description.entries.flatMap(entry => ["skill", "agent", "command"].includes(entry.kind) ? [entry.kind + "--" + pkg.hostNames[entry.id]] : [])]),
    scoped: packages.flatMap(pkg => pkg.scope === "global" ? [] : [{ kind: "bundle" as const, name: pkg.key.slice(8), projectPath: pkg.scope.projectPath }, ...pkg.description.entries.flatMap(entry => entry.kind === "skill" || entry.kind === "agent" || entry.kind === "command" || entry.kind === "mcp" ? [{ kind: entry.kind, name: pkg.hostNames[entry.id]!, projectPath: pkg.scope === "global" ? "" : pkg.scope.projectPath }] : [])]),
    mcp: readRuntimeSnapshot(root)!.packages.filter(pkg => pkg.scope === "global").flatMap(pkg => pkg.entries.flatMap(item => item.entry.kind === "mcp" && item.hostName ? [{ name: item.hostName, enabled: item.enabled && !item.tripped }] : [])),
  }
}
export function skillGenerationLiveDirs(root: string): string[] { return [...new Set(readRuntimeSnapshot(root)?.enabledSkillDirs.map(entry => entry.dir) ?? [])].sort() }
export function injectSkillGenerationPaths(cfg: Record<string, unknown>, root: string | undefined): string[] {
  if (!root) return []
  const dirs = skillGenerationLiveDirs(root)
  const skills = cfg.skills && typeof cfg.skills === "object" && !Array.isArray(cfg.skills) ? cfg.skills as Record<string, unknown> : (cfg.skills = {}) as Record<string, unknown>
  const paths = Array.isArray(skills.paths) ? skills.paths as unknown[] : (skills.paths = []) as unknown[]
  const added = dirs.filter(dir => !paths.includes(dir))
  paths.push(...added)
  return added
}
