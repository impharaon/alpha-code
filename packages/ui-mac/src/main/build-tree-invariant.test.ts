// #1882 R-04 补 1:构建树不变量。真 git 仓(tmp)、真改动,断言 withBuildTreeInvariant 的结果 —— 每条「该红」的用例都配一条
// 同一把尺子下「该绿」的对照,证明它量得出已知的坏。
import { afterEach, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { BuildTreeError, withBuildTreeInvariant } from "../../scripts/build-tree-invariant"

const roots: string[] = []
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})

function git(repo: string, ...args: string[]) {
  const result = spawnSync("git", ["-C", repo, "-c", "user.email=t@example.invalid", "-c", "user.name=t", "-c", "commit.gpgsign=false", ...args], { encoding: "utf8" })
  if (result.status !== 0) throw new Error(result.stderr)
}

function repo() {
  const root = mkdtempSync(join(tmpdir(), "build-tree-")); roots.push(root)
  git(root, "init", "-q")
  writeFileSync(join(root, "a.txt"), "a\n")
  writeFileSync(join(root, ".gitignore"), "out/\n")
  symlinkSync("a.txt", join(root, "link"))
  git(root, "add", "-A")
  git(root, "commit", "-q", "-m", "init")
  return root
}

async function failure(promise: Promise<unknown>) {
  try {
    await promise
  } catch (error) {
    return error as BuildTreeError
  }
  throw new Error("expected the guard to refuse")
}

test("clean tree, preserve: a build that only writes ignored output passes and both snapshots are empty", async () => {
  const root = repo()
  const { value, tree } = await withBuildTreeInvariant({ repoRoot: root, operation: "build", policy: "preserve", run: async () => {
    mkdirSync(join(root, "out"), { recursive: true })
    writeFileSync(join(root, "out", "x"), "built")
    return 7
  } })
  expect(value).toBe(7)
  expect([tree.before.porcelainZ, tree.after.porcelainZ]).toEqual(["", ""])
})

test("preserve keeps an existing M file as-is; rewriting that same M file is build-mutated-working-tree", async () => {
  const root = repo()
  writeFileSync(join(root, "a.txt"), "mine\n")
  // Control: an untouched dirty file passes (no build-tree-dirty-before under preserve).
  const ok = await withBuildTreeInvariant({ repoRoot: root, operation: "build", policy: "preserve", run: async () => undefined })
  expect(ok.tree.before.dirtyPaths.map((record) => record.path)).toEqual(["a.txt"])
  // Same porcelain (" M a.txt") before and after: only the content hash can see it.
  const error = await failure(withBuildTreeInvariant({ repoRoot: root, operation: "build", policy: "preserve", run: async () => writeFileSync(join(root, "a.txt"), "rewritten\n") }))
  expect(error.code).toBe("build-mutated-working-tree")
  expect(error.message).toContain("changed: a.txt")
})

test("a new untracked file, a deleted tracked file and a retargeted symlink are each reported; the run's own error is kept as cause", async () => {
  const root = repo()
  const boom = new Error("vite failed")
  const error = await failure(withBuildTreeInvariant({ repoRoot: root, operation: "build", policy: "preserve", run: async () => {
    writeFileSync(join(root, "stray.json"), "{}")
    throw boom
  } }))
  expect(error.code).toBe("build-mutated-working-tree")
  expect(error.message).toContain("appeared: ?? stray.json")
  expect(error.cause).toBe(boom)
  expect(error.tree?.after).toBeDefined()

  const deleted = repo()
  const gone = await failure(withBuildTreeInvariant({ repoRoot: deleted, operation: "build", policy: "preserve", run: async () => unlinkSync(join(deleted, "a.txt")) }))
  expect(gone.message).toContain("appeared:  D a.txt")

  const linked = repo()
  unlinkSync(join(linked, "link")); symlinkSync("elsewhere", join(linked, "link"))
  const retarget = await failure(withBuildTreeInvariant({ repoRoot: linked, operation: "build", policy: "preserve", run: async () => {
    unlinkSync(join(linked, "link")); symlinkSync("somewhere-else", join(linked, "link"))
  } }))
  expect(retarget.message).toContain("changed: link")
})

test("a failing run with an unchanged tree rethrows its own error untouched", async () => {
  const root = repo()
  const boom = new Error("prebuild failed")
  expect(await failure(withBuildTreeInvariant({ repoRoot: root, operation: "build", policy: "preserve", run: async () => { throw boom } }))).toBe(boom)
})

test("require-clean refuses a dirty tree before running; a clean tree that the run dirties is still build-mutated-working-tree", async () => {
  const root = repo()
  writeFileSync(join(root, "a.txt"), "dirty\n")
  let ran = false
  const refused = await failure(withBuildTreeInvariant({ repoRoot: root, operation: "release-package", policy: "require-clean", run: async () => { ran = true } }))
  expect([refused.code, ran]).toEqual(["build-tree-not-clean", false])

  const clean = repo()
  const ok = await withBuildTreeInvariant({ repoRoot: clean, operation: "release-package", policy: "require-clean", run: async () => "packed" })
  expect(ok.value).toBe("packed")
  const dirtied = await failure(withBuildTreeInvariant({ repoRoot: clean, operation: "release-package", policy: "require-clean", run: async () => writeFileSync(join(clean, "new.txt"), "x") }))
  expect(dirtied.code).toBe("build-mutated-working-tree")
})

test("a path git cannot read is build-tree-status, never treated as an empty tree", async () => {
  const notRepo = mkdtempSync(join(tmpdir(), "build-tree-norepo-")); roots.push(notRepo)
  let ran = false
  const error = await failure(withBuildTreeInvariant({ repoRoot: notRepo, operation: "build", policy: "preserve", run: async () => { ran = true } }))
  expect([error.code, ran]).toEqual(["build-tree-status", false])
})
