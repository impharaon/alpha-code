// The only release-source check (beforePack and `release-manifest.ts produce` both call it). R-08 (design §4.8): the
// source must be a clean tree whose HEAD is reachable from the main line (`merge-base --is-ancestor <sourceCommit>
// origin/alpha`), so a normal concurrent merge does not cancel a valid release; rewritten history (not an ancestor) or a
// HEAD that moved away from the frozen build source (CODEPUPPY_RELEASE_SOURCE_COMMIT, set by release:cut) is refused.
import { spawnSync } from "node:child_process"
import { ReleaseError } from "./release-version"

/** release:cut freezes the build source here so beforePack and manifest produce check the same commit. */
export const RELEASE_SOURCE_COMMIT_ENV = "CODEPUPPY_RELEASE_SOURCE_COMMIT"

export function assertReleaseSource(cwd: string, frozen: string | undefined = process.env[RELEASE_SOURCE_COMMIT_ENV]): string {
  const next = "同步到最新主线 origin/alpha 后重新打包。"
  const run = (...args: string[]) => spawnSync("git", args, { cwd, encoding: "utf8" })
  const git = (...args: string[]) => {
    const result = run(...args)
    if (result.status !== 0)
      throw new ReleaseError(
        "release-source-git",
        `拒绝发布: git ${args.join(" ")} 失败: ${result.error?.message ?? result.stderr.trim()}\n${next}`,
      )
    return result.stdout.trimEnd()
  }

  git("fetch", "origin", "alpha")
  const status = git("status", "--porcelain")
  if (status)
    throw new ReleaseError(
      "release-source-dirty",
      `拒绝发布: 工作区有未提交改动(前 20 行):\n${status.split("\n").slice(0, 20).join("\n")}\n${next}`,
    )

  const head = git("rev-parse", "HEAD")
  if (frozen && head !== frozen)
    throw new ReleaseError("release-source-changed", `拒绝发布: HEAD ${head} 不等于冻结的发布源 ${frozen}(构建途中检出被改动)\n${next}`)
  const ancestor = run("merge-base", "--is-ancestor", head, "origin/alpha")
  if (ancestor.status === 1)
    throw new ReleaseError(
      "release-source-not-ancestor",
      `拒绝发布: HEAD ${head} 不在主线 origin/alpha 上\n` +
        `本地独有 origin/alpha..HEAD(前 20 条):\n${git("log", "--oneline", "-20", "origin/alpha..HEAD") || "(无)"}\n${next}`,
    )
  if (ancestor.status !== 0)
    throw new ReleaseError("release-source-git", `拒绝发布: git merge-base --is-ancestor 失败: ${ancestor.stderr.trim()}\n${next}`)
  return head
}
