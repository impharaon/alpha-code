// `#1856` —— `scripts/docs-gates.sh` 里 `docs_gate_links`(全量门 [8/14] 与 bin/check-light 共用)的**行为闸**。
//
// 这道门守的是什么(大白话):它判「这次改过的 Markdown 里有没有坏的相对链接」。修复前两处会让它在该红时报绿:
//   · 拿不到基准 `origin/alpha` 时,列文件的 git 报错被 `2>/dev/null || true` 吞掉 ⇒ 列表为空 ⇒
//     「no Markdown changed — no-op ✓」;
//   · 文件列表不加引号地展开 ⇒ 带空格的路径被拆成几段(非 ASCII 的被 git 转义成带引号的八进制),
//     而 `check-doc-links.py` 对不存在的路径静默跳过 ⇒ 那个文件里的坏链接从没被检查过。
//
// 判据:在临时 git 仓里 `source` **生产的那份脚本**、调 `docs_gate_links`,用真的 `check-doc-links.py`;
// 上游父由一个桩 `scripts/north-star-guard.sh` 给出(它自己的判据在 north-star-guard.test.ts)。每条红向用例都
// 配一个绿向对照(同一形状、链接没坏 / 基准在),一个恒红的实现过不了。
//
// 删掉本文件会失去什么:吞错与拆路径被改回去时,没有任何东西变红 —— 那一步只会安静地报绿。

import { copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { describe, expect, test } from "bun:test"

const REPO_ROOT = resolve(import.meta.dir, "..", "..", "..", "..")
const DOCS_GATES = resolve(REPO_ROOT, "scripts/docs-gates.sh")
const CHECK_LINKS = resolve(REPO_ROOT, "scripts/check-doc-links.py")

/** 带空格、非 ASCII 的文件名 —— 修复前两种都到不了 check-doc-links.py。 */
const SPACED = "docs/会议 记录.md"

const GIT_ENV = {
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_SYSTEM: "/dev/null",
  GIT_AUTHOR_NAME: "alpha ci fixture",
  GIT_AUTHOR_EMAIL: "fixture@alpha.invalid",
  GIT_COMMITTER_NAME: "alpha ci fixture",
  GIT_COMMITTER_EMAIL: "fixture@alpha.invalid",
} as const
const BASE_PATH = process.env.PATH ?? "/usr/bin:/bin"

const GUARD_STUB = `#!/usr/bin/env bash
[ "\${1:-}" = "--print-upstream-parent" ] || exit 3
printf '%s\\n' "\${STUB_UPSTREAM_PARENT:-}"
`

function git(cwd: string, args: string[]): string {
  const r = Bun.spawnSync(["git", ...args], { cwd, env: { PATH: BASE_PATH, ...GIT_ENV } })
  if (r.exitCode !== 0) throw new Error(`git ${args.join(" ")} 失败:${r.stderr.toString()}`)
  return r.stdout.toString().trim()
}

function write(repo: string, path: string, body: string) {
  mkdirSync(dirname(join(repo, path)), { recursive: true })
  writeFileSync(join(repo, path), body)
}

/** alpha 上一个基点(= origin/alpha),当前分支在它之上提交了 `files`。 */
function fixture(files: Record<string, string>) {
  const repo = mkdtempSync(join(tmpdir(), "codepuppy-docs-gates-"))
  git(repo, ["init", "-q", "-b", "alpha"])
  write(repo, "README.md", "# readme\n")
  mkdirSync(join(repo, "scripts"))
  copyFileSync(CHECK_LINKS, join(repo, "scripts/check-doc-links.py"))
  write(repo, "scripts/north-star-guard.sh", GUARD_STUB)
  git(repo, ["add", "-A"])
  git(repo, ["commit", "-q", "-m", "base"])
  const base = git(repo, ["rev-parse", "HEAD"])
  git(repo, ["update-ref", "refs/remotes/origin/alpha", base])
  git(repo, ["checkout", "-q", "-b", "lane"])
  for (const [path, body] of Object.entries(files)) write(repo, path, body)
  git(repo, ["add", "-A"])
  git(repo, ["commit", "-q", "--allow-empty", "-m", "lane docs"])
  return { repo, base }
}

function docsGateLinks(repo: string, env: Record<string, string> = {}) {
  const r = Bun.spawnSync(["bash", "-c", 'source "$1" && docs_gate_links', "_", DOCS_GATES], {
    cwd: repo,
    env: { PATH: BASE_PATH, ...GIT_ENV, ...env },
  })
  return { exitCode: r.exitCode ?? -1, output: `${r.stdout.toString()}${r.stderr.toString()}` }
}

describe("#1856 docs_gate_links 不吞错、不拆路径", () => {
  test("拿不到 origin/alpha ⇒ 非零且说清楚(不是 no-op);对照:基准在、没有 Markdown 改动 ⇒ no-op 绿", () => {
    const { repo } = fixture({ [SPACED]: "[x](./missing.md)\n" })
    git(repo, ["checkout", "-q", "-b", "no-docs", "origin/alpha"])
    git(repo, ["commit", "-q", "--allow-empty", "-m", "no docs"])
    const noop = docsGateLinks(repo)
    expect(noop.exitCode, noop.output).toBe(0)
    expect(noop.output).toContain("no Markdown changed")

    git(repo, ["update-ref", "-d", "refs/remotes/origin/alpha"])
    const r = docsGateLinks(repo)
    expect(r.exitCode, `拿不到基准却报绿:\n${r.output}`).not.toBe(0)
    expect(r.output).toContain("拿不到 origin/alpha...HEAD 的改动")
    expect(r.output).not.toContain("no Markdown changed")
  })

  test("带空格、非 ASCII 的文件名里有坏链接 ⇒ 非零并点名它;对照:同名文件链接没坏 ⇒ 绿且数到 1 个", () => {
    const bad = docsGateLinks(fixture({ [SPACED]: "[x](./missing.md)\n" }).repo)
    expect(bad.exitCode, `坏链接没被检查到:\n${bad.output}`).not.toBe(0)
    expect(bad.output).toContain(`${SPACED}: [./missing.md]`)

    const ok = docsGateLinks(fixture({ [SPACED]: "[r](../README.md)\n" }).repo)
    expect(ok.exitCode, ok.output).toBe(0)
    expect(ok.output).toContain("docs links (1 个 Markdown)")
  })

  test("上游父分支(只判与上游父不同的 Markdown)同样不拆路径:带空格的新文件有坏链接 ⇒ 非零", () => {
    const { repo, base } = fixture({ [SPACED]: "[x](./missing.md)\n" })
    const r = docsGateLinks(repo, { STUB_UPSTREAM_PARENT: base })
    expect(r.exitCode, `上游父那一支把带空格的文件过滤掉了:\n${r.output}`).not.toBe(0)
    expect(r.output).toContain(`上游父 ${base.slice(0, 10)}`)
    expect(r.output).toContain(`${SPACED}: [./missing.md]`)
  })
})
