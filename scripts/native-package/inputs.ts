// What a candidate, and every run on it, is made from. A record says something of the product only as long as all of this is what it was,
// and git's ids of the content say so in every clone: a squash leaves the commit of a candidate behind, and the ids as they are.
import { execFileSync } from "node:child_process"

/** The product and its test programs, the patches and versions of what it takes from others, and the scripts that build, guard and try it. */
export const INPUTS = [
  "codepuppy-desktop",
  "packages",
  "patches",
  "scripts/native-package",
  "scripts/native-architecture/baseline",
  "scripts/north-star-guard.sh",
  "scripts/test-isolation",
  "bun.lock",
  "package.json",
] as const

const git = (folder: string, ...args: string[]) =>
  execFileSync("git", args, { cwd: folder, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })

/** The ids of `INPUTS` at `commit` of the repository `folder`, by path. */
export const inputsAt = (folder: string, commit: string): Record<string, string> =>
  Object.fromEntries(INPUTS.map((path) => [path, git(folder, "rev-parse", "--verify", `${commit}:${path}`).trim()]))

/** The files of `paths` that do not lie in `folder` as `commit` has them. */
export const changedInputs = (folder: string, commit: string, paths: readonly string[] = INPUTS) =>
  [git(folder, "diff", "--name-only", commit, "--", ...paths), git(folder, "ls-files", "--others", "--exclude-standard", "--", ...paths)]
    .flatMap((files) => files.split("\n"))
    .filter(Boolean)

/** The ids of `INPUTS` as they lie in `folder`, or null while a file of them is in no commit: no candidate was built from that. */
export const inputsHere = (folder: string) => (changedInputs(folder, "HEAD").length > 0 ? null : inputsAt(folder, "HEAD"))
