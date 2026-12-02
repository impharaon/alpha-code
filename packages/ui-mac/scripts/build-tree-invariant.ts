// #1882 R-04 补 1(DESIGN desktop-build-and-delivery-tiers §4.4):构建不得改动工作树。Node 安全(只用 Node 内建 + git)。
// preserve:公共 build / ship:mac —— 已有的开发改动原样保留,但构建前后路径集合、状态、内容与 index 必须逐项相等;
// require-clean:发布 cut 与 clean-tree PR 包装 —— 前后都必须是空树。两者都不恢复、不 stage、不动态补 ignore。
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { lstatSync, readFileSync, readlinkSync } from "node:fs"
import { join } from "node:path"

export type BuildTreePolicy = "preserve" | "require-clean"
export interface BuildTreeSnapshot {
  /** git status --porcelain -z --untracked-files=all,保留 NUL 分隔。 */
  porcelainZ: string
  dirtyPaths: readonly {
    path: string
    kind: "file" | "symlink" | "absent"
    /** 文件真实内容;symlink 则 hash 链接目标字节,不跟随。 */
    sha256?: string
    mode?: number
    index: readonly { stage: number; objectId: string; mode: string }[]
  }[]
}
export interface BuildTreeReceipt {
  operation: "build" | "unsigned-package" | "release-package"
  policy: BuildTreePolicy
  before: BuildTreeSnapshot
  after: BuildTreeSnapshot
}
export type BuildTreeErrorCode = "build-mutated-working-tree" | "build-tree-not-clean" | "build-tree-status"

export class BuildTreeError extends Error {
  constructor(
    readonly code: BuildTreeErrorCode,
    message: string,
    readonly tree?: { before: BuildTreeSnapshot; after?: BuildTreeSnapshot },
    options?: { cause?: unknown },
  ) {
    super(`${code}: ${message}`, options)
  }
}

function git(repoRoot: string, args: string[]) {
  const result = spawnSync("git", ["-C", repoRoot, ...args], { encoding: "buffer", maxBuffer: 1 << 30 })
  if (result.status !== 0)
    throw new BuildTreeError("build-tree-status", `git ${args.find((arg) => !arg.startsWith("-"))} failed (${result.status ?? result.signal}): ${result.stderr?.toString().trim() || result.error?.message || ""}`)
  return result.stdout.toString("utf8")
}

/** NUL 分隔的 porcelain 条目;重命名/复制条目把源路径并进同一条(两端都要记录)。 */
function porcelainEntries(porcelainZ: string) {
  const parts = porcelainZ.split("\0").filter((part) => part !== "")
  const entries: { status: string; paths: string[] }[] = []
  for (let index = 0; index < parts.length; index++) {
    const part = parts[index]!
    const status = part.slice(0, 2)
    const paths = [part.slice(3)]
    if (/[RC]/.test(status)) paths.push(parts[++index]!)
    entries.push({ status, paths })
  }
  return entries
}

function pathRecord(repoRoot: string, path: string, index: BuildTreeSnapshot["dirtyPaths"][number]["index"]): BuildTreeSnapshot["dirtyPaths"][number] {
  const file = join(repoRoot, path)
  let stat
  try {
    stat = lstatSync(file)
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT" || (error as NodeJS.ErrnoException).code === "ENOTDIR") return { path, kind: "absent", index }
    throw new BuildTreeError("build-tree-status", `cannot read ${path}: ${(error as Error).message}`)
  }
  const sha256 = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex")
  if (stat.isSymbolicLink()) return { path, kind: "symlink", sha256: sha256(readlinkSync(file, { encoding: "buffer" })), mode: stat.mode, index }
  // A dirty directory entry (e.g. a submodule) records its mode only.
  return { path, kind: "file", ...(stat.isFile() ? { sha256: sha256(readFileSync(file)) } : {}), mode: stat.mode, index }
}

export function captureBuildTree(repoRoot: string, extraPaths: readonly string[] = []): BuildTreeSnapshot {
  const porcelainZ = git(repoRoot, ["status", "--porcelain", "-z", "--untracked-files=all"])
  const paths = [...new Set([...porcelainEntries(porcelainZ).flatMap((entry) => entry.paths), ...extraPaths])].sort()
  const index = new Map<string, { stage: number; objectId: string; mode: string }[]>()
  if (paths.length) {
    let staged = ""
    for (let start = 0; start < paths.length; start += 500)
      staged += git(repoRoot, ["--literal-pathspecs", "ls-files", "--stage", "-z", "--", ...paths.slice(start, start + 500)])
    for (const line of staged.split("\0").filter(Boolean)) {
      const [meta, path] = [line.slice(0, line.indexOf("\t")), line.slice(line.indexOf("\t") + 1)]
      const [mode, objectId, stage] = meta.split(" ")
      index.set(path, [...(index.get(path) ?? []), { stage: Number(stage), objectId: objectId!, mode: mode! }])
    }
  }
  return { porcelainZ, dirtyPaths: paths.map((path) => pathRecord(repoRoot, path, (index.get(path) ?? []).sort((a, b) => a.stage - b.stage))) }
}

/** 两份快照的差异(空 = 相等)。porcelain 按条目排序后比较,再逐路径比较种类、内容、模式与 index。 */
export function buildTreeDifferences(before: BuildTreeSnapshot, after: BuildTreeSnapshot): string[] {
  const normalized = (snapshot: BuildTreeSnapshot) => porcelainEntries(snapshot.porcelainZ).map((entry) => `${entry.status} ${entry.paths.join(" <- ")}`).sort()
  const was = new Set(normalized(before))
  const now = new Set(normalized(after))
  const differences = [...[...now].filter((entry) => !was.has(entry)).map((entry) => `appeared: ${entry}`), ...[...was].filter((entry) => !now.has(entry)).map((entry) => `disappeared: ${entry}`)]
  const afterByPath = new Map(after.dirtyPaths.map((record) => [record.path, record]))
  for (const record of before.dirtyPaths) {
    const later = afterByPath.get(record.path)
    if (JSON.stringify(later) !== JSON.stringify(record)) differences.push(`changed: ${record.path}`)
  }
  return differences
}

export async function withBuildTreeInvariant<T>(input: {
  repoRoot: string
  operation: BuildTreeReceipt["operation"]
  policy: BuildTreePolicy
  run: () => Promise<T>
}): Promise<{ value: T; tree: BuildTreeReceipt }> {
  const before = captureBuildTree(input.repoRoot)
  if (input.policy === "require-clean" && before.porcelainZ !== "")
    throw new BuildTreeError("build-tree-not-clean", `${input.operation} needs a clean working tree; ${before.dirtyPaths.length} path(s) are dirty: ${before.dirtyPaths.slice(0, 10).map((record) => record.path).join(", ")}`, { before })
  let value: T | undefined
  let failure: { error: unknown } | undefined
  try {
    value = await input.run()
  } catch (error) {
    failure = { error }
  }
  const after = captureBuildTree(input.repoRoot, before.dirtyPaths.map((record) => record.path))
  const differences = buildTreeDifferences(before, after)
  if (differences.length)
    throw new BuildTreeError(
      "build-mutated-working-tree",
      `${input.operation} changed the working tree (nothing was restored):\n  - ${differences.join("\n  - ")}`,
      { before, after },
      failure ? { cause: failure.error } : undefined,
    )
  if (failure) throw failure.error
  return { value: value as T, tree: { operation: input.operation, policy: input.policy, before, after } }
}
