// factory-skills — `#1889` §4.4 item 3: the factory-skill bypass is retired. First-party skills now ship only as
// preinstall seed packages (first-party-reconcile.ts) and live in packages.db like every other package.
//
// What remains is the idempotent cleanup of links earlier versions left behind:
//   REQ-036's direct links `~/.opencode/skill/<name>` → app resources, and
//   REQ-052's `<current-environment-root>/skills/<name>` → app resources.
// A link is ours only when it points at a same-named directory in an app resources layout; user content, real
// directories and foreign links are never touched.
import * as fs from "node:fs"
import { join, sep } from "node:path"
import { opencodeHomeDir } from "./codepuppy-bridge"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"

/** Ours: the target is the same-named skill directory under an app resources layout (tolerates the app moving). */
export function isCodePuppyFactoryLink(linkTo: string, name: string): boolean {
  const norm = linkTo.split(sep).join("/").replace(/\/+$/, "")
  return ["resources", "Resources"].some(root => ["skills", "factory-skills"].some(dir => norm.endsWith(`/${root}/${dir}/${name}`)))
}

export type LegacyFactoryCleanup = { removed: string[]; skipped: Array<{ path: string; reason: string }> }

/**
 * Removes every leftover factory link in `<codepuppyRoot>/skills` and `<opencodeHome>/skill`, then the directory itself
 * when it is left empty. Safe to call on every start; the REQ-059 escape hatches leave everything as it is.
 */
export function cleanupLegacyFactorySkillLinks(roots: { codepuppyRoot?: string; opencodeHome?: string } = {}): LegacyFactoryCleanup {
  const result: LegacyFactoryCleanup = { removed: [], skipped: [] }
  if (process.env.CODEPUPPY_JSONC_TRUTH_DISABLE === "1" || process.env.CODEPUPPY_LEGACY_INSTALL_ROOT === "1") return result
  const dirs = [join(roots.codepuppyRoot ?? codepuppyGlobalRoot(), "skills"), join(roots.opencodeHome ?? opencodeHomeDir(), "skill")]
  for (const dir of dirs) {
    let names: string[]
    try { names = fs.readdirSync(dir) } catch { continue }
    let removedHere = false
    for (const name of names) {
      const path = join(dir, name)
      let target: string
      try { target = fs.readlinkSync(path) } catch { continue } // not a link: user or installed content
      if (!isCodePuppyFactoryLink(target, name)) continue
      try {
        fs.rmSync(path)
        result.removed.push(path)
        removedHere = true
      } catch (error) {
        result.skipped.push({ path, reason: error instanceof Error ? error.message : String(error) })
      }
    }
    try {
      const stat = fs.lstatSync(dir)
      if (removedHere && stat.isDirectory() && !stat.isSymbolicLink() && fs.readdirSync(dir).length === 0) fs.rmdirSync(dir)
    } catch {
      // Best effort: an empty directory left behind is harmless.
    }
  }
  return result
}
