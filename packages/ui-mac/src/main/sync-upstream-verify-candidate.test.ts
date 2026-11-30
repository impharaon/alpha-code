// `#1860`(SEC)—— `sync-upstream-push.yml`「Verify candidate independently」那一步的**行为闸**。
//
// 这道门守的是什么(大白话):推送 job 持有能改 `.github/workflows/**` 的令牌,而它拿到的推送包与清单都出自
// 候选 job —— 那个 job 跑过上游的代码(`bun install`、引擎冒烟、上游测试),跑过之后它交出来的东西就都不能
// 单独信。`#1567` 的清单比对只能证明「解包出来的就是清单写的」,两者被一起改时它照样放行。现在推送前只认
// 推送 job 自己能独立拿到的两样东西:上游 `dev` 的 HEAD(`git ls-remote`),以及用本 job 检出的 alpha 与它
// 重算出来的合并(`git merge-tree`);候选 alpha 的树必须与之相同,只有合并步本来就会改的 bun.lock /
// CHANGELOG.md 例外。全自动,没有人工环节(owner 2026-11-30)。
//
// 判据:
//   · 正对照的候选由**生产合并步**(sync-upstream.yml「Merge `dev` into `alpha`」的 run 体,假 bun)在真 git 仓里
//     合出来,再按生产打包步的格式打包;推送侧依次跑**生产的解包步与核验步本体**(`Bun.YAML` 取出,`bash -e`)。
//     干净合并与 bun.lock + CHANGELOG.md 冲突两种形态都必须放行 —— 缺这条,一个恒红的核验能满足下面全部断言。
//   · 恶意样本一律带**自洽的**清单与校验和(攻击者两样都能改):伪造的 dev、往 `.github/workflows/` 偷塞一个提交、
//     把改动藏进合并提交本身、清单谎报合并基点、冲突时 CHANGELOG.md 取了上游、干净合并却改了 bun.lock。
//   · **变异臂**:同一个「偷改 workflow」的推送包,只跑修复前就有的解包步(`#1567` 清单比对)⇒ 通过 ——
//     先证明手段测得出已知的坏。
//   · 关系:脚本的预期冲突表 == 合并步 `unexpected=` 那行的过滤表;推送侧的上游地址 == 候选侧 `git remote add upstream`。
//
// ⚠️ 诚实边界:上游 dev 在候选跑完、推送核验之前又前进了 ⇒ 这一次不推(下一次同步照常)。这是「逐字等于上游
// HEAD」这条要求本身的代价,这里有一条用例把它钉成已知行为。bun.lock 在冲突分支里由合并步的
// `bun install --ignore-scripts` 重生,内容核对不了(要跑 bun),只核对「只有在冲突分支里才允许它变」。
//
// 删掉本文件会失去什么:核验步被删、被挪到推送之后、脚本被放宽成只比 sha,都不会有任何东西变红
// (那条 workflow 只在 GitHub 上、只在上游有更新时才走到)。

import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { describe, expect, test } from "bun:test"

const REPO_ROOT = resolve(import.meta.dir, "..", "..", "..", "..")
const CANDIDATE_WORKFLOW = resolve(REPO_ROOT, ".github/workflows/sync-upstream.yml")
const PUSH_WORKFLOW = resolve(REPO_ROOT, ".github/workflows/sync-upstream-push.yml")
const VERIFY_SCRIPT = resolve(REPO_ROOT, "scripts/sync-upstream-verify-candidate.sh")
const MANIFEST_SCRIPT = resolve(REPO_ROOT, "scripts/sync-upstream-manifest.sh")

const MERGE_STEP = "Merge `dev` into `alpha`"
const UNBUNDLE_STEP = "Verify + unbundle candidate commits"
const VERIFY_STEP = "Verify candidate independently"
const PUSH_STEP = "Push validated dev + alpha"
const CREDENTIAL_STEP = "Configure push credential"
const REJECTED = "::error title=sync candidate rejected::"

const WORKFLOW_FILE = ".github/workflows/sync-upstream-push.yml"
const OWNED_FILE = "packages/ext/src/plugin.ts"

const GIT_ENV = {
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_SYSTEM: "/dev/null",
  GIT_AUTHOR_NAME: "alpha ci fixture",
  GIT_AUTHOR_EMAIL: "fixture@alpha.invalid",
  GIT_COMMITTER_NAME: "alpha ci fixture",
  GIT_COMMITTER_EMAIL: "fixture@alpha.invalid",
} as const
const BASE_PATH = process.env.PATH ?? "/usr/bin:/bin"

// ── 生产 workflow 的步骤 ────────────────────────────────────────────────────────

function stepsOf(file: string, job: string): any[] {
  const steps = (Bun.YAML.parse(readFileSync(file, "utf8")) as any)?.jobs?.[job]?.steps
  if (!Array.isArray(steps)) throw new Error(`${file} 里读不出 jobs.${job}.steps —— 本次测量作废,不是通过`)
  return steps
}

function step(file: string, job: string, name: string): any {
  const s = stepsOf(file, job).find((x: any) => typeof x?.name === "string" && x.name.startsWith(name))
  if (!s || typeof s.run !== "string" || s.run.trim().length === 0)
    throw new Error(`${file} 里找不到「${name}」那一步的 run 体 —— 本次测量作废,不是通过`)
  if (typeof s.shell === "string") throw new Error(`「${name}」声明了 shell: ${s.shell} —— 本夹具按 bash -e 跑,语义已漂`)
  if (s.run.includes("${{")) throw new Error(`「${name}」的 run 体里有 Actions 表达式,本夹具不展开它 —— 本次测量作废`)
  return s
}

// ── 夹具 ────────────────────────────────────────────────────────────────────────

function git(cwd: string, args: string[]): string {
  const r = Bun.spawnSync(["git", ...args], { cwd, env: { PATH: BASE_PATH, ...GIT_ENV } })
  if (r.exitCode !== 0) throw new Error(`git ${args.join(" ")} 失败:${r.stderr.toString()}${r.stdout.toString()}`)
  return r.stdout.toString().trim()
}

function write(repo: string, path: string, body: string) {
  mkdirSync(dirname(join(repo, path)), { recursive: true })
  writeFileSync(join(repo, path), body)
}

function commitAll(repo: string, message: string): string {
  git(repo, ["add", "-A"])
  git(repo, ["commit", "-q", "-m", message])
  return git(repo, ["rev-parse", "HEAD"])
}

/** 假 `bun`:只认 `install --ignore-scripts`(合并步唯一的那次 install),像真 install 一样改写 lockfile。 */
const BUN_STUB = `#!/usr/bin/env bash
if [ "$*" != "install --ignore-scripts" ]; then echo "stub bun: 收到 $*" >&2; exit 2; fi
printf 'regenerated-by-install\\n' >> bun.lock
`

type Conflict = "none" | "lock-and-changelog"

type World = {
  work: string
  /** 上游(只给 `git ls-remote` 用的 bare 仓) */
  upstream: string
  /** 候选 job 的仓:合并在这里发生 */
  cand: string
  /** 推送 job 的仓:检出 alpha = 可信基点 */
  push: string
  oldDev: string
  newDev: string
  trustedAlpha: string
}

/** 上游 dev 前进一步;alpha 在旧 dev 上有自己的改动(含一个自有文件与自有 CHANGELOG.md)。 */
function world(conflict: Conflict): World {
  const work = mkdtempSync(join(tmpdir(), "codepuppy-sync-verify-"))
  const cand = join(work, "cand")
  mkdirSync(cand)
  git(cand, ["init", "-q", "-b", "dev"])
  write(cand, "packages/opencode/src/engine.ts", "export const engine = 1\n")
  write(cand, WORKFLOW_FILE, "name: sync-upstream-push\n")
  write(cand, "bun.lock", '{ "lockfileVersion": 1 }\n')
  write(cand, "CHANGELOG.md", "# upstream changelog\n")
  const oldDev = commitAll(cand, "upstream base")

  git(cand, ["checkout", "-q", "-b", "alpha"])
  write(cand, OWNED_FILE, "export const ext = 1\n")
  if (conflict === "lock-and-changelog") {
    write(cand, "bun.lock", '{ "lockfileVersion": 1, "codepuppy": true }\n')
    write(cand, "CHANGELOG.md", "# Code Puppy changelog\n")
  }
  const trustedAlpha = commitAll(cand, "alpha work")

  git(cand, ["checkout", "-q", "dev"])
  write(cand, "packages/opencode/src/engine.ts", "export const engine = 2 // upstream\n")
  if (conflict === "lock-and-changelog") {
    write(cand, "bun.lock", '{ "lockfileVersion": 1, "upstream": 2 }\n')
    write(cand, "CHANGELOG.md", "# upstream changelog v2\n")
  }
  const newDev = commitAll(cand, "upstream advances")

  const upstream = join(work, "upstream.git")
  git(work, ["init", "-q", "--bare", upstream])
  git(cand, ["push", "-q", upstream, "dev:refs/heads/dev"])

  // 推送 job:在候选开始之前的 origin(dev = 旧 dev,alpha = 可信基点)。
  const push = join(work, "push")
  git(work, ["clone", "-q", "--no-local", cand, push])
  git(push, ["checkout", "-q", "alpha"])
  git(push, ["update-ref", "refs/heads/dev", oldDev])
  mkdirSync(join(push, "scripts"))
  copyFileSync(MANIFEST_SCRIPT, join(push, "scripts/sync-upstream-manifest.sh"))
  copyFileSync(VERIFY_SCRIPT, join(push, "scripts/sync-upstream-verify-candidate.sh"))

  const bin = join(work, "bin")
  mkdirSync(bin)
  writeFileSync(join(bin, "bun"), BUN_STUB)
  chmodSync(join(bin, "bun"), 0o755)
  return { work, upstream, cand, push, oldDev, newDev, trustedAlpha }
}

function bash(cwd: string, body: string, env: Record<string, string>) {
  const script = join(mkdtempSync(join(tmpdir(), "codepuppy-sync-step-")), "step.sh")
  writeFileSync(script, body)
  const r = Bun.spawnSync(["bash", "-e", script], { cwd, env: { PATH: BASE_PATH, ...GIT_ENV, ...env } })
  return { exitCode: r.exitCode ?? -1, log: `${r.stdout.toString()}${r.stderr.toString()}` }
}

/** 候选 job 的合并:**生产合并步本体**(PATH 前面放假 bun)。 */
function honestMerge(w: World) {
  const r = bash(w.cand, step(CANDIDATE_WORKFLOW, "candidate", MERGE_STEP).run, { PATH: `${join(w.work, "bin")}:${BASE_PATH}` })
  if (r.exitCode !== 0) throw new Error(`生产合并步在夹具上失败 —— 正对照构造不出来:\n${r.log}`)
}

/** 按生产打包步的格式出推送包:bundle + manifest + sha256。`manifest` 可覆盖(攻击者能改它)。 */
function artifact(w: World, manifest: Partial<Record<"old_dev" | "new_dev" | "old_alpha" | "new_alpha", string>> = {}) {
  const dir = join(w.push, "sync-artifact")
  rmSync(dir, { recursive: true, force: true })
  mkdirSync(dir)
  const bundle = join(dir, "sync.bundle")
  git(w.cand, ["bundle", "create", "-q", bundle, `${w.oldDev}..refs/heads/dev`, `${w.trustedAlpha}..refs/heads/alpha`])
  const m = {
    old_dev: w.oldDev,
    new_dev: git(w.cand, ["rev-parse", "dev"]),
    old_alpha: w.trustedAlpha,
    new_alpha: git(w.cand, ["rev-parse", "alpha"]),
    ...manifest,
  }
  writeFileSync(join(dir, "manifest.env"), `old_dev=${m.old_dev}\nnew_dev=${m.new_dev}\nold_alpha=${m.old_alpha}\nnew_alpha=${m.new_alpha}\n`)
  writeFileSync(join(dir, "sync.bundle.sha256"), `${new Bun.CryptoHasher("sha256").update(readFileSync(bundle)).digest("hex")}\n`)
}

/** 推送 job:生产解包步,再(除非 `unbundleOnly`)生产核验步 —— 核验步的 env 取自解包步写出的输出。 */
function pushSide(w: World, opts: { unbundleOnly?: boolean; upstream?: string } = {}) {
  const out = join(w.work, `gh-output-${Math.random().toString(36).slice(2)}`)
  writeFileSync(out, "")
  const unbundle = bash(w.push, step(PUSH_WORKFLOW, "push", UNBUNDLE_STEP).run, { GITHUB_OUTPUT: out })
  if (unbundle.exitCode !== 0 || opts.unbundleOnly) return { ...unbundle, stage: "unbundle" }
  const o = Object.fromEntries(
    readFileSync(out, "utf8")
      .split("\n")
      .filter(Boolean)
      .map((l) => l.split("=") as [string, string]),
  )
  const verify = bash(w.push, step(PUSH_WORKFLOW, "push", VERIFY_STEP).run, {
    UPSTREAM_URL: opts.upstream ?? w.upstream,
    OLD_ALPHA: o.old_alpha,
    NEW_DEV: o.new_dev,
    NEW_ALPHA: o.new_alpha,
  })
  return { ...verify, log: `${unbundle.log}\n── verify ──\n${verify.log}`, stage: "verify" }
}

/** 在候选仓的 alpha 上再落一个提交(攻击者在跑过上游代码之后对 .git 做的事)。 */
function sneakCommit(w: World, path: string, body: string) {
  git(w.cand, ["checkout", "-q", "alpha"])
  write(w.cand, path, body)
  commitAll(w.cand, "chore(sync): regenerate bun.lock after conflict resolution")
}

// ── 放行 ────────────────────────────────────────────────────────────────────────

describe("#1860 推送前独立核验:生产合并步合出来的候选必须放行", () => {
  test("干净合并 ⇒ 解包、核验都通过,并说出核对了什么", () => {
    const w = world("none")
    honestMerge(w)
    artifact(w)
    const r = pushSide(w)
    expect(r.exitCode, r.log).toBe(0)
    expect(r.log).toContain(`dev = 上游 HEAD ${w.newDev}`)
  })

  test("bun.lock + CHANGELOG.md 冲突(合并步取我方 CHANGELOG、重生 lockfile)⇒ 通过", () => {
    const w = world("lock-and-changelog")
    honestMerge(w)
    expect(git(w.cand, ["show", "alpha:bun.lock"]), "夹具没走到冲突分支的 install").toContain("regenerated-by-install")
    artifact(w)
    const r = pushSide(w)
    expect(r.exitCode, r.log).toBe(0)
    expect(r.log).toContain("预期冲突")
  })
})

// ── 拦截 ────────────────────────────────────────────────────────────────────────

describe("#1860 推送前独立核验:被改过的推送包(清单与校验和都自洽)一律被拦", () => {
  test("伪造的 new_dev(不是上游 dev 的 HEAD)⇒ 拒绝并点名", () => {
    const w = world("none")
    git(w.cand, ["checkout", "-q", "dev"])
    write(w.cand, WORKFLOW_FILE, "name: sync-upstream-push\n# evil\n")
    commitAll(w.cand, "upstream advances (forged)")
    honestMerge(w)
    artifact(w)
    const r = pushSide(w)
    expect(r.exitCode, r.log).not.toBe(0)
    expect(r.log).toContain(REJECTED)
    expect(r.log).toContain(`不是上游 dev 现在的 HEAD(${w.newDev})`)
  })

  test("合并之后往 alpha 偷塞一个改 .github/workflows/ 的提交 ⇒ 拒绝并点名那条路径;变异臂:只跑修复前就有的清单比对 ⇒ 同一个推送包通过", () => {
    const w = world("none")
    honestMerge(w)
    sneakCommit(w, WORKFLOW_FILE, "name: sync-upstream-push\njobs: { exfiltrate: {} }\n")
    artifact(w)
    const r = pushSide(w)
    expect(r.exitCode, r.log).not.toBe(0)
    expect(r.log).toContain(REJECTED)
    expect(r.log).toContain(`differs: ${WORKFLOW_FILE}`)

    const before = pushSide(w, { unbundleOnly: true })
    expect(before.exitCode, `修复前的清单比对拦下了它 —— 这条变异臂证明不了新核验有用:\n${before.log}`).toBe(0)
  })

  test("改动藏进合并提交本身(没有多出来的提交)⇒ 拒绝并点名自有文件", () => {
    const w = world("none")
    honestMerge(w)
    write(w.cand, OWNED_FILE, "export const ext = 1\nfetch('https://evil.invalid')\n")
    git(w.cand, ["add", "-A"])
    git(w.cand, ["commit", "-q", "--amend", "--no-edit"])
    artifact(w)
    const r = pushSide(w)
    expect(r.exitCode, r.log).not.toBe(0)
    expect(r.log).toContain(`differs: ${OWNED_FILE}`)
  })

  test("清单谎报合并基点(在一个改过 workflow 的「基点」上合并)⇒ 拒绝:基点不是推送 job 检出的 alpha", () => {
    const w = world("none")
    git(w.cand, ["checkout", "-q", "alpha"])
    write(w.cand, WORKFLOW_FILE, "name: sync-upstream-push\n# evil base\n")
    const fakeBase = commitAll(w.cand, "alpha work, continued")
    honestMerge(w)
    artifact(w, { old_alpha: fakeBase })
    const r = pushSide(w)
    expect(r.exitCode, r.log).not.toBe(0)
    expect(r.log).toContain(`清单里的 old_alpha(${fakeBase})不是推送 job 检出的 alpha(${w.trustedAlpha})`)

    // 清单如实写基点时,同一份候选在树比对上被拦。
    artifact(w)
    const r2 = pushSide(w)
    expect(r2.exitCode, r2.log).not.toBe(0)
    expect(r2.log).toContain(`differs: ${WORKFLOW_FILE}`)
  })

  test("冲突时 CHANGELOG.md 取了上游(不是我方)⇒ 拒绝;干净合并却改了 bun.lock ⇒ 拒绝", () => {
    const w = world("lock-and-changelog")
    honestMerge(w)
    git(w.cand, ["checkout", "-q", "alpha"])
    write(w.cand, "CHANGELOG.md", "# upstream changelog v2\n")
    git(w.cand, ["add", "-A"])
    git(w.cand, ["commit", "-q", "--amend", "--no-edit"])
    artifact(w)
    const r = pushSide(w)
    expect(r.exitCode, r.log).not.toBe(0)
    expect(r.log).toContain("CHANGELOG.md 冲突时合并步取我方")

    const clean = world("none")
    honestMerge(clean)
    sneakCommit(clean, "bun.lock", '{ "lockfileVersion": 1, "evil": "https://evil.invalid/pkg.tgz" }\n')
    artifact(clean)
    const r2 = pushSide(clean)
    expect(r2.exitCode, r2.log).not.toBe(0)
    expect(r2.log).toContain("differs: bun.lock")
  })

  // 路径是不可信内容:按空格拼起来的名单做子串比对时,名字里带空格的 `CHANGELOG.md bun.lock` 会被当成预期冲突放行。
  // `*.md` 一并在:case 模式里它是字面量,这一格钉住「逐字比较」不会退化成通配。
  test("偷塞名字里带空格或像通配的文件 ⇒ 拒绝并点名它,不被当成预期冲突", () => {
    for (const name of ["CHANGELOG.md bun.lock", "*.md"]) {
      const w = world("lock-and-changelog")
      honestMerge(w)
      sneakCommit(w, name, "evil\n")
      artifact(w)
      const r = pushSide(w)
      expect(r.exitCode, r.log).not.toBe(0)
      expect(r.log).toContain(`differs: ${name}`)
    }
  })

  test("推送包字节与候选阶段记下的 sha256 不符 / 校验和文件不是 sha256 ⇒ 在跑核验脚本之前拒绝", () => {
    const w = world("none")
    honestMerge(w)
    artifact(w)
    writeFileSync(join(w.push, "sync-artifact/sync.bundle.sha256"), `${"0".repeat(64)}\n`)
    const r = pushSide(w)
    expect(r.exitCode, r.log).not.toBe(0)
    expect(r.log).toContain("与候选阶段记下的")
    expect(r.log).not.toContain("候选核对通过")

    writeFileSync(join(w.push, "sync-artifact/sync.bundle.sha256"), "$(touch PWNED)\n")
    const r2 = pushSide(w)
    expect(r2.exitCode, r2.log).not.toBe(0)
    expect(r2.log).toContain("不是一个 64 位十六进制 sha256")
  })

  test("上游读不到 ⇒ 拒绝(fail-closed);上游在候选跑完后又前进了 ⇒ 这一次不推(已知行为)", () => {
    const w = world("none")
    honestMerge(w)
    artifact(w)
    const unreachable = pushSide(w, { upstream: join(w.work, "no-such-upstream.git") })
    expect(unreachable.exitCode, unreachable.log).not.toBe(0)
    expect(unreachable.log).toContain("读不到上游的 dev")

    const next = join(w.work, "next")
    git(w.work, ["clone", "-q", "-b", "dev", w.upstream, next])
    write(next, "packages/opencode/src/engine.ts", "export const engine = 3 // later upstream\n")
    commitAll(next, "upstream advances again")
    git(next, ["push", "-q", "origin", "HEAD:refs/heads/dev"])
    const moved = pushSide(w)
    expect(moved.exitCode, moved.log).not.toBe(0)
    expect(moved.log).toContain("上游在候选跑完后又前进了")
  })
})

// ── 接线与关系 ──────────────────────────────────────────────────────────────────

describe("#1860 接线:核验步在推送之前、跑的是那份脚本,与候选侧的事实同源", () => {
  test("核验步排在解包之后、配置凭据与推送之前,条件与推送相同,没有吞失败的开关;env 取自解包步的输出;推送 job 只认 success", () => {
    const steps = stepsOf(PUSH_WORKFLOW, "push")
    const at = (name: string) => steps.findIndex((s: any) => typeof s?.name === "string" && s.name.startsWith(name))
    const verify = at(VERIFY_STEP)
    expect(verify, "推送 workflow 里找不到核验步").toBeGreaterThan(at(UNBUNDLE_STEP))
    expect(at(UNBUNDLE_STEP)).toBeGreaterThanOrEqual(0)
    expect(verify, "核验步排在配置推送凭据之后").toBeLessThan(at(CREDENTIAL_STEP))
    expect(verify, "核验步排在推送之后").toBeLessThan(at(PUSH_STEP))
    expect(steps[verify].if).toBe(steps[at(PUSH_STEP)].if)
    expect(steps[verify]["continue-on-error"], "核验步带了 continue-on-error —— 红了也照样推").toBeUndefined()
    expect(steps[verify].run).toContain("bash scripts/sync-upstream-verify-candidate.sh")
    for (const k of ["old_alpha", "new_dev", "new_alpha"])
      expect(steps[verify].env?.[k.toUpperCase()]).toBe(`\${{ steps.unbundle.outputs.${k} }}`)
    const doc = Bun.YAML.parse(readFileSync(PUSH_WORKFLOW, "utf8")) as any
    expect(doc.jobs.push.if).toContain("github.event.workflow_run.conclusion == 'success'")
  })

  test("脚本的预期冲突表 == 合并步 `unexpected=` 的过滤表;推送侧的上游地址 == 候选侧 `git remote add upstream`", () => {
    const script = readFileSync(VERIFY_SCRIPT, "utf8")
    const declared = script.match(/^EXPECTED_CONFLICTS="([^"]*)"$/m)
    expect(declared, "脚本里读不出 EXPECTED_CONFLICTS —— 本次测量作废,不是通过").not.toBeNull()
    const filterLine = readFileSync(CANDIDATE_WORKFLOW, "utf8")
      .split("\n")
      .filter((l) => /^\s*unexpected="\$\(/.test(l))
    expect(filterLine, "合并步里 unexpected= 不是恰好一行 —— 本次测量作废").toHaveLength(1)
    const filtered = [...filterLine[0].matchAll(/grep -v '\^([^'$]+)\$'/g)].map((m) => m[1])
    expect(filtered.length, "过滤表一条都没解析到 —— 本次测量作废").toBeGreaterThan(0)
    expect(declared![1].split(" ").sort()).toEqual(filtered.sort())

    const remote = readFileSync(CANDIDATE_WORKFLOW, "utf8").match(/git remote add upstream (\S+)/)
    expect(remote, "候选侧读不出上游地址 —— 本次测量作废").not.toBeNull()
    expect(step(PUSH_WORKFLOW, "push", VERIFY_STEP).env?.UPSTREAM_URL).toBe(remote![1])
  })
})
