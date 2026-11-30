// `#1856` —— `bin/setup` 在全新克隆上挂好 pre-push 门的**行为闸**。
//
// 这道门守的是什么(大白话):本仓的 pre-push 门(`.githooks/pre-push` → gate)只在 `core.hooksPath` 指着
// `.githooks` 时才跑。跑门时 `scripts/codepuppy-check.sh` 会自愈重挂,可全新克隆在第一次 push 之前没人跑过门 ——
// 修复前那一次 push 直接不经过任何门。
//
// 判据:真 `git clone` 出一份(全新克隆没有 core.hooksPath),放进**生产的 bin/setup**,`bun` 与
// `scripts/native-prepare.sh` 换成桩(它们装依赖、下 Electron,与这条判据无关,也不许在测试里真跑),
// 跑完读克隆自己的 `.git/config`。逃生开关 `CODEPUPPY_HOOKS_DISABLE=1` 与 codepuppy-check.sh 同义,一并钉住。
//
// 删掉本文件会失去什么:那几行被删掉,没有任何东西变红 —— 全新克隆的第一次 push 又不经过门。

import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { describe, expect, test } from "bun:test"

const REPO_ROOT = resolve(import.meta.dir, "..", "..", "..", "..")
const SETUP = resolve(REPO_ROOT, "bin/setup")

const GIT_ENV = {
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_SYSTEM: "/dev/null",
  GIT_AUTHOR_NAME: "alpha ci fixture",
  GIT_AUTHOR_EMAIL: "fixture@alpha.invalid",
  GIT_COMMITTER_NAME: "alpha ci fixture",
  GIT_COMMITTER_EMAIL: "fixture@alpha.invalid",
} as const
const BASE_PATH = process.env.PATH ?? "/usr/bin:/bin"

function git(cwd: string, args: string[]) {
  return Bun.spawnSync(["git", ...args], { cwd, env: { PATH: BASE_PATH, ...GIT_ENV } })
}

/** 一个全新克隆,里面是生产 bin/setup + 桩 native-prepare.sh;另给一个桩 bun 的 PATH 目录。 */
function freshClone() {
  const work = mkdtempSync(join(tmpdir(), "codepuppy-bin-setup-"))
  const source = join(work, "source")
  mkdirSync(join(source, "bin"), { recursive: true })
  mkdirSync(join(source, "scripts"))
  copyFileSync(SETUP, join(source, "bin/setup"))
  writeFileSync(join(source, "scripts/native-prepare.sh"), "exit 0\n")
  git(work, ["init", "-q", "-b", "alpha", source])
  git(source, ["add", "-A"])
  git(source, ["commit", "-q", "-m", "fixture"])
  const clone = join(work, "clone")
  if (git(work, ["clone", "-q", source, clone]).exitCode !== 0) throw new Error("夹具克隆失败 —— 本次测量作废")
  const bin = join(work, "stub-bin")
  mkdirSync(bin)
  writeFileSync(join(bin, "bun"), "#!/usr/bin/env bash\nexit 0\n")
  chmodSync(join(bin, "bun"), 0o755)
  return { clone, bin }
}

function runSetup(fx: { clone: string; bin: string }, env: Record<string, string> = {}) {
  const r = Bun.spawnSync(["bash", "bin/setup"], { cwd: fx.clone, env: { PATH: `${fx.bin}:${BASE_PATH}`, ...GIT_ENV, ...env } })
  const hooks = git(fx.clone, ["config", "--local", "--get", "core.hooksPath"]).stdout.toString().trim()
  return { exitCode: r.exitCode ?? -1, output: `${r.stdout.toString()}${r.stderr.toString()}`, hooks }
}

describe("#1856 bin/setup 在全新克隆上挂好 pre-push 门", () => {
  test("全新克隆(没有 core.hooksPath)跑完 bin/setup ⇒ core.hooksPath = .githooks", () => {
    const fx = freshClone()
    expect(git(fx.clone, ["config", "--local", "--get", "core.hooksPath"]).exitCode, "夹具不是全新克隆 —— 本次测量作废").not.toBe(0)
    const r = runSetup(fx)
    expect(r.exitCode, r.output).toBe(0)
    expect(r.hooks, `跑完 bin/setup 门仍没挂上:\n${r.output}`).toBe(".githooks")
  })

  test("CODEPUPPY_HOOKS_DISABLE=1(与 codepuppy-check.sh 同一个逃生开关)⇒ 不动 core.hooksPath", () => {
    const fx = freshClone()
    const r = runSetup(fx, { CODEPUPPY_HOOKS_DISABLE: "1" })
    expect(r.exitCode, r.output).toBe(0)
    expect(r.hooks).toBe("")
  })
})
