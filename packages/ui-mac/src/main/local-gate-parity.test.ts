// `#777` —— 「本地门与 codepuppy-ci 1:1」的**可检查断言**。
//
// 为什么存在:`CLAUDE.md` 的铁律是「合并门在本地验证,本地绿 ⇒ 直接合」。这条铁律的全部
// 依据,是 `scripts/codepuppy-check.sh` 抬头那句「This mirrors codepuppy-ci's jobs 1:1」。
// 2026-08-03 实读:那句话是**散文**,而实际本地只跑了 CI 十二个代码步里的九个,其中三个
// 还是降级档(裸 `bun test`,跑 0 条照样 exit 0)。
//
// 一句没人核对的「1:1」比没有这句话更坏:它让「本地绿」被当成「CI 会绿」的证据。
// 所以这里把它变成断言:
//   ①  codepuppy-ci 的每一个代码步,都必须登记在 codepuppy-check.sh 的 CI_STEPS 对照表里(反之亦然);
//   ②  登记的档位只能是 MIRRORED / SUPERSET:<理由> / DEGRADED:<理由> —— 没有「静默不跑」这一档;
//   ③  UPSTREAM_PATHS 与 ADR-033 收编白名单**只有一处**:CI 与本地都调用
//       `scripts/north-star-guard.sh`,workflow 里不得再出现第二份副本(`#637` 退出条件 3 的
//       升级版 —— 当时是两份内联清单靠逐行比对维持,ADR-033 落地时只同步了 paths、白名单漏了,
//       本地 north-star 在干净 alpha 上恒假红、人人 `--no-verify`;`#889` 把那一类漂移从结构上消掉);
//   ③′ (`#889`)守卫的比较基准 = 这个 workflow 服务的那条分支,且 fetch 与 diff 用同一条 ref
//       —— 守卫的**行为**判据不在本文件,在 packages/ui-mac/src/main/north-star-guard.test.ts;
//   ④  (已退役,INT-test-suite-health I-13:`assert gate files` 步骤随登记簿一起删除。)
//   ⑤  (`#717`)`alpha` 分支保护要求的每个 context,都必须等于 codepuppy-ci 某个 job 的 `name:`,
//       或等于本地门签下的 commit status(docs/runbooks/ci.md 写明的 `check`);
//       反过来每个 job 要么在那份记录里、要么在本文件里显式写明「不必需」。
//   ⑥  (`#895`)每个必需 job 都必须在 `detect` 没给出结论时**照跑并变红**,而不是被 `needs`
//       折成 skipped —— GitHub 把 skipped 记成「已满足」(实测,见下);
//   ⑦  (`#890`)⑤ 比的是**手抄件**与 workflow;真源在仓外。scripts/assert-required-contexts.sh
//       去问 GitHub 那份真的,三档结局(一致 / 漂移 / 未比对)各自可判 —— 判据在下面,
//       用假的 `gh`(PATH 注入)驱动生产脚本本体,不断言它的源码文本。
//
// 删掉本文件会失去什么:上面七条全部退回「靠人记得」。CI 改一个 job/步骤名、加一步、
// 或者有人把 codepuppy-check 的某一步删掉,都不再有任何东西变红。

import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { describe, expect, test } from "bun:test"

const REPO_ROOT = resolve(import.meta.dir, "..", "..", "..", "..")
const WORKFLOW = readFileSync(resolve(REPO_ROOT, ".github/workflows/codepuppy-ci.yml"), "utf8")
const SCRIPT = readFileSync(resolve(REPO_ROOT, "scripts/codepuppy-check.sh"), "utf8")
/** docs gate / NUL 闸的函数体:codepuppy-check.sh 与 bin/check-light 共用的那一份。 */
const DOCS_GATES_LIB = readFileSync(resolve(REPO_ROOT, "scripts/docs-gates.sh"), "utf8")
/** `#889`:north-star 守卫本体 —— CI 与本地跑的是同一份字节。 */
const NORTH_STAR_GUARD = "scripts/north-star-guard.sh"
const GUARD_SCRIPT = readFileSync(resolve(REPO_ROOT, NORTH_STAR_GUARD), "utf8")
const REQUIRED_CONTEXTS_FILE = readFileSync(resolve(REPO_ROOT, ".github/required-contexts.txt"), "utf8")
/** 本地门(`gate`)签在被推送提交上的 commit status 名 —— 分支保护要求的就是它;仓内只有 runbook 这句话。 */
const CI_RUNBOOK = readFileSync(resolve(REPO_ROOT, "docs/runbooks/ci.md"), "utf8")
const GATE_STATUS_CONTEXTS = [...CI_RUNBOOK.matchAll(/并签 `([^`]+)`/g)].map((m) => m[1])
/** `#895` 的判据本体 —— 四个必需 job 的第一步跑的就是这个文件。 */
const DETECT_CLASSIFIED_SCRIPT = "scripts/assert-detect-classified.sh"
/** `#890` 的判据本体 —— codepuppy-check.sh 第 [8/8] 步跑的就是这个文件。 */
const REQUIRED_CONTEXTS_SCRIPT = "scripts/assert-required-contexts.sh"

/**
 * codepuppy-ci.yml 里「有名字、且真的执行一条命令」的步骤。
 * 刻意不引 YAML 库:本仓无 yaml 依赖,而这份文件的缩进是自己写的、稳定的。
 */
type CiStep = { job: string; name: string; condition: string }

function parseWorkflowSteps(yaml: string): CiStep[] {
  const out: CiStep[] = []
  let job = ""
  let cur: { name?: string; run?: boolean; condition?: string } | null = null
  const flush = () => {
    if (cur?.name && cur.run) out.push({ job, name: cur.name, condition: cur.condition ?? "" })
    cur = null
  }
  for (const line of yaml.split("\n")) {
    const jobHeader = /^ {2}([a-z][a-z0-9-]*):\s*$/.exec(line)
    if (jobHeader) {
      flush()
      job = jobHeader[1]
      continue
    }
    const stepStart = /^ {6}- (.*)$/.exec(line)
    if (stepStart) {
      flush()
      cur = {}
      line2prop(stepStart[1], cur)
      continue
    }
    const prop = /^ {8}(\S.*)$/.exec(line)
    if (prop && cur) line2prop(prop[1], cur)
  }
  flush()
  return out
}

function line2prop(text: string, cur: { name?: string; run?: boolean; condition?: string }) {
  const m = /^([a-z]+):\s*(.*)$/.exec(text)
  if (!m) return
  if (m[1] === "name") cur.name = m[2].trim()
  else if (m[1] === "run") cur.run = true
  else if (m[1] === "if") cur.condition = m[2].trim()
}

/**
 * 不是门的步骤:它们把环境准备好,不判任何东西。**显式登记**,新加一个就必须在这里表态 ——
 * 否则默认被当成门,少一条对照即红(咽喉对新成员默认拒绝)。
 */
const NON_GATE_STEPS = new Set(["detect|Classify diff (code vs docs-only)", "upstream-guard|Ensure origin/alpha is available"])

/**
 * codepuppy-ci.yml 里每个 job 的 `name:` —— 也就是 GitHub 上那一格 check 的**显示名**,
 * 分支保护的 required context 用的就是这个字符串。job `name:` 恒在 4 空格缩进,
 * step 的 `- name:` 在 6 空格,两者不会混。
 */
function parseWorkflowJobNames(yaml: string): string[] {
  return [...yaml.matchAll(/^ {4}name: (.+)$/gm)].map((m) => m[1].trim())
}

/**
 * job 级属性 —— `parseWorkflowSteps` 只认 6 空格的 step 与 8 空格的属性,对 **4 空格的 job 级
 * `if:`** 结构性失明。`#895` 要判的恰恰是 job 级条件,所以这里单独解析一层。
 * 只从 `jobs:` 之后开始扫:`on:` 那一段里的 `  push:` / `  pull_request:` 与 job key 同缩进。
 */
type CiJob = { key: string; name: string; condition: string; body: string }

function parseWorkflowJobs(yaml: string): CiJob[] {
  const jobsAt = yaml.indexOf("\njobs:\n")
  if (jobsAt < 0) throw new Error("codepuppy-ci.yml 里找不到 `jobs:`")
  const lines = yaml.slice(jobsAt + "\njobs:\n".length).split("\n")
  const out: CiJob[] = []
  let key = ""
  let buf: string[] = []
  const flush = () => {
    if (!key) return
    const body = buf.join("\n")
    out.push({
      key,
      name: /^ {4}name: (.+)$/m.exec(body)?.[1].trim() ?? "",
      condition: /^ {4}if: (.+)$/m.exec(body)?.[1].trim() ?? "",
      body,
    })
  }
  for (const line of lines) {
    const header = /^ {2}([a-z][a-z0-9-]*):\s*$/.exec(line)
    if (header) {
      flush()
      key = header[1]
      buf = []
      continue
    }
    if (key) buf.push(line)
  }
  flush()
  return out
}

/** `.github/required-contexts.txt`:分支保护要求的 context 的仓内手抄快照。 */
function parseRequiredContexts(text: string): string[] {
  return text
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("#"))
}

// ── `#890` 的夹具:用假的 `gh` 驱动生产脚本本体 ────────────────────────────────
// 刻意**不**在生产脚本里做「真源从哪来」的开关(env / 参数)。那种开关自己就是绕过口:
// 在 codepuppy-check 里给它喂一份合意的清单,这道门就永远绿。改用 PATH 注入 —— 被测的是
// 生产脚本原样的那条路径,连它怎么拼 `gh` 的参数、怎么解析输出都一起验到。

/** 假 `gh` 的 stdout:与 2026-08-11 实测的三种形状同构(见脚本抬头)。 */
function fakeGhStdout(contexts: string[], enabled = "true"): string {
  const lines = [`enabled=${enabled}`, ...contexts.map((c) => `context=${c}`)]
  return `cat <<'CODEPUPPY_FAKE_GH'\n${lines.join("\n")}\nCODEPUPPY_FAKE_GH`
}

type RequiredContextsRun = { exitCode: number; out: string; argv: string[] }

/** 跑 `scripts/assert-required-contexts.sh`(默认跑仓内那份生产脚本),`gh` 换成 `behaviour`。 */
function runRequiredContexts(behaviour: string, root: string = REPO_ROOT): RequiredContextsRun {
  const binDir = mkdtempSync(join(tmpdir(), "codepuppy-890-gh-"))
  const argvFile = join(binDir, "argv.txt")
  const shim = join(binDir, "gh")
  writeFileSync(shim, `#!/usr/bin/env bash\nprintf '%s\\n' "$@" > ${JSON.stringify(argvFile)}\n${behaviour}\n`)
  chmodSync(shim, 0o755)
  try {
    const r = Bun.spawnSync(["bash", resolve(root, REQUIRED_CONTEXTS_SCRIPT)], {
      env: { PATH: `${binDir}:${process.env.PATH ?? "/usr/bin:/bin"}` },
    })
    const recorded = existsSync(argvFile) ? readFileSync(argvFile, "utf8").replace(/\n$/, "") : ""
    const argv = recorded.length > 0 ? recorded.split("\n") : []
    return { exitCode: r.exitCode ?? -1, out: `${r.stdout.toString()}${r.stderr.toString()}`, argv }
  } finally {
    rmSync(binDir, { recursive: true, force: true })
  }
}

/** 把生产脚本原样复制到一棵临时树里,只换掉手抄件 —— 脚本按自己的位置解析仓根,故会读那一份。 */
function sandboxWithSnapshot(snapshot: string): string {
  const root = mkdtempSync(join(tmpdir(), "codepuppy-890-root-"))
  mkdirSync(join(root, "scripts"), { recursive: true })
  mkdirSync(join(root, ".github"), { recursive: true })
  copyFileSync(resolve(REPO_ROOT, REQUIRED_CONTEXTS_SCRIPT), join(root, REQUIRED_CONTEXTS_SCRIPT))
  writeFileSync(join(root, ".github/required-contexts.txt"), snapshot)
  return root
}

/**
 * **不**必需的 job —— 每个都必须在这里显式表态,理由写清楚。
 * 默认拒:新加一个 job 而不表态,下面那条断言当场红(咽喉对新成员默认拒绝)。
 */
const NOT_REQUIRED_JOBS: Record<string, string> = {
  // `#895` 更正:这条理由原文写的是「它红了下游全部 job 会因 needs 失败而拿不到结论,合并照样
  // 进不去」——**两半都与实测相反**。2026-08-11 在 PR #908 上真跑了一次 detect 硬失败:
  // 下游拿到的结论叫 **skipped**(不是「拿不到结论」),而 GitHub 把 skipped 记成「已满足」⇒
  // 四格 required 全 skipped、mergeable=true、mergeStateStatus=**UNSTABLE**(合并进得去)。
  // 也就是说仓里曾经有一条测试在为一个假闸门背书。修法不是把 detect 提成必需(那要改仓外的
  // 分支保护,CI 够不着),而是让四个必需 job 在 detect 没结论时**照跑并各自变红** ——
  // 见下面 `#895` 那两条断言与 scripts/assert-detect-classified.sh。
  // 证据:docs/verification/2026-08-11-detect-failure-required-checks.md
  "detect changes":
    "分类步。它的产物(code/md)决定别的 job 跑不跑,但它自己不判任何东西。它红了不再等于「合并进不去」——`#895` 实测 skipped 被 GitHub 当成满足;真正拦住合并的是四个必需 job 各自的 Assert detect classified this diff 那一步(下面两条断言钉住它)。行为闸在 packages/ui-mac/src/main/ci-diff-scope.test.ts。",
  // 分支保护改成只要求本地门签的 `check` 之后,下面四个原先的必需 job 不再是必需 context:
  // codepuppy-ci 已停用,它们的判据由本地 codepuppy-check.sh 的同名步骤承担,通过后签 `check`。
  // 仍保留它们的 !cancelled() + assert-detect-classified.sh 接线(`#895` 两条断言):workflow
  // 若重新启用、这些 job 又被记回必需 context,那两条断言会立即重新覆盖它们。
  "north-star guard (zero upstream edits)":
    "本地门 `[1/14]` 承担(scripts/north-star-guard.sh);必需的是本地门签的 `check`,不再是这个 job 名。",
  "typecheck (alpha packages)": "本地门 `[4/14]` 承担;必需的是本地门签的 `check`,不再是这个 job 名。",
  "unit tests (alpha packages)": "本地门 `[5/14]` 承担;必需的是本地门签的 `check`,不再是这个 job 名。",
  "docs gate": "本地门 `[8/14]` 承担;必需的是本地门签的 `check`,不再是这个 job 名。",
  "seed assets present": "B7 随包资源在位闸：验证 appResources 的技能、助手与签名 V2 快照；不是 required context。",
}

function parseLedger(script: string): Array<{ job: string; name: string; status: string }> {
  const block = /^CI_STEPS=\(\n([\s\S]*?)^\)$/m.exec(script)
  if (!block) throw new Error("scripts/codepuppy-check.sh 里找不到 CI_STEPS=( … ) 对照表")
  return block[1]
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l.startsWith('"'))
    .map((l) => {
      const [job, name, status] = l.replace(/^"|"$/g, "").split("|")
      return { job, name, status }
    })
}

function bashArrayItems(script: string, varName: string): string[] {
  const block = new RegExp(`^${varName}=\\(\\n([\\s\\S]*?)^\\)$`, "m").exec(script)
  if (!block) throw new Error(`找不到 ${varName}=( … )`)
  return [...block[1].matchAll(/'([^']+)'/g)].map((m) => m[1])
}

describe("#777 本地门与 codepuppy-ci 的对照表", () => {
  test("codepuppy-ci 的每个代码步都登记在 codepuppy-check.sh 的 CI_STEPS 里", () => {
    const ciSteps = parseWorkflowSteps(WORKFLOW).filter((s) => !NON_GATE_STEPS.has(`${s.job}|${s.name}`))
    const ledger = parseLedger(SCRIPT)
    // 先证明解析手段本身没瞎:一份跑不出步骤的解析器会让下面每条断言都空对空地绿。
    expect(ciSteps.length).toBeGreaterThanOrEqual(12)
    const missing = ciSteps.filter((s) => !ledger.some((l) => l.job === s.job && l.name === s.name))
    expect(
      missing.map((s) => `${s.job}|${s.name}`),
      "codepuppy-ci 有这些代码步,而 scripts/codepuppy-check.sh 的 CI_STEPS 没有登记 —— 「1:1」这句话当场变成假话",
    ).toEqual([])
  })

  test("CI_STEPS 里的每一行都对得上 codepuppy-ci 的一个真实步骤(改名即红)", () => {
    const ciSteps = parseWorkflowSteps(WORKFLOW)
    const ledger = parseLedger(SCRIPT)
    expect(ledger.length).toBeGreaterThanOrEqual(12)
    const stale = ledger.filter((l) => !ciSteps.some((s) => s.job === l.job && s.name === l.name))
    expect(stale.map((l) => `${l.job}|${l.name}`), "CI_STEPS 登记了 codepuppy-ci 里不存在的步骤(改名或删除后没同步)").toEqual([])
  })

  test("每一行的档位只能是 MIRRORED / SUPERSET:<理由> / DEGRADED:<理由>", () => {
    for (const { job, name, status } of parseLedger(SCRIPT)) {
      const where = `${job}|${name}`
      if (status === "MIRRORED") continue
      expect(status.startsWith("SUPERSET:") || status.startsWith("DEGRADED:"), `${where} 的档位非法:${status}`).toBe(true)
      // 降级/超集必须说清是什么。「静默不跑」不是一个合法档位 —— 那是把恒红换成假绿。
      expect(status.split(":").slice(1).join(":").trim().length, `${where} 的档位缺理由`).toBeGreaterThan(0)
    }
  })

  // ── `#1134`:`MIRRORED` 到目前为止只是一句**登记**,不是一条断言 ────────────────────
  // 上面三条比的全是**步骤名**:CI 有没有这一步、对照表登没登记、档位合不合法。没有任何一条
  // 问过最要紧的那句 ——「codepuppy-check.sh 真的跑那条命令吗」。
  // 实测(2026-08-26,`#1134` 的变异实验 B3):把第 [4/10] 步里 `bun run --cwd packages/opencode
  // typecheck` 那一行删掉,CI 那一步与 `MIRRORED` 登记都原样留着 —— 本文件 **15 pass / 0 fail**,
  // 而本地那半道门已经不存在了。这在本 portfolio 里格外贵:合并路径是「本地判绿 ⇒ --admin 合」,
  // CI 那一格恰恰是被绕过的那一道 ⇒ 假绿的是**真正在用**的那一半。
  // 同形态已有前例:frontend-patch-roundtrip.test.ts 的第十四条(失效形态⑧)。
  // 诚实边界:只覆盖 typecheck 这一类 —— 它们形状统一(`bun run --cwd <pkg> typecheck`),能从
  // workflow 里无歧义解析出来。别的步骤本地或是脚本、或带 env 前缀、或登记成超集/降级档,
  // 本条**不**覆盖它们(那是另一张票,不是在这里顺手扩)。
  test("`#1134`:codepuppy-ci 的每条 typecheck 命令,codepuppy-check.sh 里必须真的有那一行", () => {
    const commands = [...WORKFLOW.matchAll(/^ {8}run: (bun run --cwd \S+ typecheck)$/gm)].map((m) => m[1])
    // 解析自检:一份解析不出命令的正则会让下面那条断言空对空地绿(本文件已有四条同类自检)。
    expect(commands.length, "codepuppy-ci 里没解析到 typecheck 命令 —— 本次测量作废,不是通过").toBeGreaterThanOrEqual(4)
    expect(
      commands.filter((c) => !SCRIPT.includes(c)),
      "codepuppy-ci 跑了这些 typecheck,而 scripts/codepuppy-check.sh 里找不到那一行 —— 登记的 MIRRORED 是假的,本地那半道门不存在",
    ).toEqual([])
  })

  // ── `#637` → `#889`:从「两处逐条相同」升级成「只有一处」──────────────────────
  // `#637` 的原判据是逐行比对 CI 内联 shell 与 codepuppy-check.sh 里**两份** UPSTREAM_PATHS +
  // ADR-033 收编白名单。那是枚举比对 —— 对新成员默认放行,只在两边都被解析到时才成立。
  // `#889` 把守卫本体收进 scripts/north-star-guard.sh,CI 与本地跑同一份字节 ⇒ 那一类漂移
  // 在结构上不存在。本条改为守住这个前提:workflow 必须**调用**它,且不得留第二份副本。
  test("#889:CI 的 north-star 步跑的是共用脚本本体,workflow 里没有第二份清单", () => {
    const guardStep = parseWorkflowSteps(WORKFLOW).find((s) => s.name === "Fail on any modification to upstream package files")
    expect(guardStep, "codepuppy-ci.yml 里找不到 north-star 守卫步").toBeDefined()
    expect(
      WORKFLOW.includes(`run: bash ${NORTH_STAR_GUARD}`),
      `codepuppy-ci 的守卫步没有调用 ${NORTH_STAR_GUARD} —— 它又长回了一份自己的副本`,
    ).toBe(true)

    // 第二份真源默认拒:workflow 里再出现 `:(exclude)` 或 UPSTREAM_PATHS 定义,就是有人把
    // 清单抄了回去(`#637` 咬人的那个形状:抄回去之后两边可以各自漂移,而没有任何东西变红)。
    expect([...WORKFLOW.matchAll(/':\(exclude\)([^']+)'/g)].map((m) => m[1]), "workflow 里又出现了收编白名单副本").toEqual([])
    expect(/UPSTREAM_PATHS\s*[:=]/.test(WORKFLOW), "workflow 里又出现了 UPSTREAM_PATHS 定义").toBe(false)

    // 清单本身必须真的在脚本里(解析自检:脚本被清空时上面两条会空对空地绿)。
    // `#1247`/ADR-044:辖区不再是一张枚举(枚举对上游**新增的包默认放行** —— 实测 8 个包
    // 对 32 个包,22 个零机制),而是「整棵 packages/ 减显式 carve-out」。所以这里钉的
    // 不再是「枚举有多长」,而是**两样东西都在**:辖区就是 `packages`、自有包 carve-out 解析
    // 得到(`#1668` 撤掉了第二张 roundtrip carve-out)。谁把辖区改回一张枚举,这一条当场红。
    expect(/^UPSTREAM_PATHS="([^"]+)"/m.exec(GUARD_SCRIPT)?.[1], "守卫辖区不再是整棵 packages/ —— 上游新增的包又变回默认放行").toBe(
      "packages",
    )
    expect(
      /^CODEPUPPY_OWNED_PACKAGES="([^"]+)"/m.exec(GUARD_SCRIPT)?.[1].trim().split(/\s+/).length,
      "守卫脚本里没解析到 CODEPUPPY_OWNED_PACKAGES",
    ).toBeGreaterThanOrEqual(3)
    expect(/^CODEPUPPY_OWNED_PACKAGES="([^"]+)"/m.exec(GUARD_SCRIPT)?.[1].trim().split(/\s+/)).toContain("codepuppy-kernel")
    // `#1664`:过渡清单 15 条,下限随数据从 20 改到 10;`#1666` 换代后的精确接管面 6 条,下限改到 3 —— 它只防解析退化。
    expect(bashArrayItems(GUARD_SCRIPT, "UPSTREAM_EXCLUDES")).toContain(":(exclude)packages/core/src/environment/environment.ts")
    for (const file of ["plugin/supervisor.ts", "plugin/module.ts", "plugin.ts"]) expect(bashArrayItems(GUARD_SCRIPT, "UPSTREAM_EXCLUDES")).toContain(":(exclude)packages/core/src/" + file)
    expect(bashArrayItems(GUARD_SCRIPT, "UPSTREAM_EXCLUDES").length, "守卫脚本里的 ADR-033 收编白名单没解析到").toBeGreaterThanOrEqual(3)
  })

  // ── `#889`:比较基准只有一个家 ────────────────────────────────────────────────
  // 缺陷形态:守卫的基准写死 `origin/dev`(上游纯镜像),而这道门要回答的是「**这个 PR
  // 自己**改了上游文件吗」—— 基准只能是它的目标分支。同一个 codepuppy-check.sh 里 docs gate
  // 用的却是 `origin/alpha`:同一个脚本,两套基准。
  // 这一条是**防漂**断言,不是守卫的行为判据(行为判据在 north-star-guard.test.ts,它造一个
  // 只落在 dev 窗口里的上游改动,断言守卫不点名它)。锚点刻意取 workflow 自己的触发分支 ——
  // 不是把两个可以一起改错的值互相比对(自指等价链)。
  test("#889:守卫基准 = 这个 workflow 服务的分支,且 fetch 与 diff 是同一条 ref", () => {
    const triggerBranches = [...WORKFLOW.matchAll(/^ {4}branches: \[([^\]]+)\]$/gm)].map((m) => m[1].trim())
    expect(triggerBranches.length, "codepuppy-ci.yml 里没解析到 on: push/pull_request 的 branches").toBeGreaterThanOrEqual(2)
    expect(new Set(triggerBranches).size, `codepuppy-ci 服务多条分支,守卫基准该取哪条需要一个裁决:${triggerBranches}`).toBe(1)
    const target = triggerBranches[0]

    const guardBaseline = /--diff-filter=DMR --name-only (\S+)\.\.\.HEAD/.exec(GUARD_SCRIPT)?.[1]
    expect(guardBaseline, "守卫脚本里没解析到 `<ref>...HEAD` 的比较基准").toBeDefined()
    expect(guardBaseline, `守卫基准不是 codepuppy-ci 服务的那条分支(origin/${target})—— 它量的就不是「这个 PR 改了什么」`).toBe(
      `origin/${target}`,
    )

    // 连带的 fetch/ensure 步:取回来的 ref 与用来 diff 的 ref 必须同一条,否则 CI 上那一步
    // 在给一条根本不参与判断的 ref 做准备,而真正的基准可能压根没被取回。
    const guardFetch = /git fetch --no-tags origin (\S+)/.exec(GUARD_SCRIPT)?.[1]
    expect(guardFetch, "守卫脚本里没解析到 git fetch").toBe(target)
    const ciFetch = /run: git fetch --no-tags origin (\S+)/.exec(WORKFLOW)?.[1]
    expect(ciFetch, "codepuppy-ci 的 `Ensure origin/… is available` 步取的不是守卫要用的那条 ref").toBe(target)

    // 同一个 codepuppy-check.sh 内部也不许再有第二套基准(`#889` 票面点名的那句「同一脚本两套基准」)。
    // docs gate 的函数体搬进了 scripts/docs-gates.sh(与 bin/check-light 共用),基准就在那里 —— 且 codepuppy-check.sh
    // 自己不许另写一条。
    const docsBaseline = /--diff-filter=d (\S+)\.\.\.HEAD/.exec(DOCS_GATES_LIB)?.[1]
    expect(docsBaseline, "scripts/docs-gates.sh 的 docs gate 里没解析到比较基准").toBe(`origin/${target}`)
    expect(/--diff-filter=d (\S+)\.\.\.HEAD/.test(SCRIPT), "codepuppy-check.sh 里又出现了第二套 docs gate 基准").toBe(false)
  })

  // ── `#717`:required context 名的防漂 ──────────────────────────────────────
  // 这个值有两个家 —— 仓外的 GitHub 分支保护设置,和仓内 codepuppy-ci.yml 的 job `name:` ——
  // 而两边都没声明自己是真源。2026-07-22 `ebd29cda` 把 job 改名成
  // `unit tests (alpha packages)`,分支保护那侧没跟,GitHub 从此再没见过旧名字 ⇒ 每个 PR
  // 都在那一格永久 pending,人人 --admin。改名当天没有任何东西变红。
  //
  // ⚠️ 诚实边界:真源在仓外,CI 够不着(fork PR 拿不到 secrets)。`.github/required-contexts.txt`
  //    是**手抄快照**,抓得住 workflow 侧改名(咬过我们的那一类),抓不住「只改 GitHub 设置」
  //    或「两侧一起改错」。这是减速带,不是闸门 —— 文件抬头把这条也写着。
  test("#717:分支保护记录里的每个 context 都对应 codepuppy-ci 的一个 job name(改名即红)", () => {
    const jobNames = parseWorkflowJobNames(WORKFLOW)
    const required = parseRequiredContexts(REQUIRED_CONTEXTS_FILE)
    // 解析自检:任一侧解析退化成空,下面的比对就会空对空地绿。
    expect(jobNames.length, "codepuppy-ci.yml 里一个 job name 都没解析到 —— 解析器坏了").toBeGreaterThanOrEqual(6)
    expect(required.length, ".github/required-contexts.txt 一条都没解析到 —— 记录被清空或解析器坏了").toBeGreaterThanOrEqual(1)
    // 本地门签名的锚点取自 runbook 那句「并签 `check`」,不是本文件里的常量(那是自指)。
    expect(GATE_STATUS_CONTEXTS.length, "docs/runbooks/ci.md 里找不到(或有多处)「并签 `…`」—— 本地门签名名没有锚点").toBe(1)
    const orphaned = required.filter((context) => !jobNames.includes(context) && !GATE_STATUS_CONTEXTS.includes(context))
    expect(
      orphaned,
      "分支保护要求的 context 既不是 codepuppy-ci 的某个 job 名、也不是 runbook 写明的本地门签名 —— GitHub 永远等不到它,每个 PR 都在那一格永久 pending(`ebd29cda` 那一类)",
    ).toEqual([])
  })

  test("#717:codepuppy-ci 的每个 job 要么是必需 context,要么显式登记为不必需(默认拒)", () => {
    const jobNames = parseWorkflowJobNames(WORKFLOW)
    const required = parseRequiredContexts(REQUIRED_CONTEXTS_FILE)
    expect(jobNames.length).toBeGreaterThanOrEqual(6)
    const unclassified = jobNames.filter((name) => !required.includes(name) && !(name in NOT_REQUIRED_JOBS))
    expect(
      unclassified,
      "新 job 既不在 .github/required-contexts.txt 里,也没在 NOT_REQUIRED_JOBS 里写明为什么不必需 —— 一道没人表态的门等于没有门",
    ).toEqual([])
    // 反向:登记为「不必需」的 job 必须真的存在,且必须真的不在必需列表里(自相矛盾即红)。
    for (const [name, reason] of Object.entries(NOT_REQUIRED_JOBS)) {
      expect(jobNames, `NOT_REQUIRED_JOBS 登记了 codepuppy-ci 里不存在的 job:${name}`).toContain(name)
      expect(required, `${name} 同时被登记为「不必需」和分支保护必需 —— 两处矛盾`).not.toContain(name)
      expect(reason.trim().length, `${name} 的「不必需」理由为空`).toBeGreaterThan(0)
    }
  })

  // ── `#890`:手抄件 ↔ **仓外真源** 的漂移判据 ────────────────────────────────
  // 上面两条 `#717` 只把手抄件与 codepuppy-ci 的 job 名对齐 —— 两边一起错就一起自洽,而真正
  // 决定「PR 能不能合」的那份清单在 GitHub 的分支保护设置里,没有任何东西比对它。
  // 漏一条的后果是安静的:那道检查从此不再必需(红着也能合),仓内测试**全绿**;而且
  // `#895` 那两条遍历的也是这份手抄件 ⇒ 漏掉的那条连 `!cancelled()` 的保护都没有。
  //
  // 真源只在**有鉴权**的地方够得着(CI 里够不着:fork PR 结构上拿不到 secrets),所以门落在
  // scripts/codepuppy-check.sh 第 [8/8] 步。下面五条驱动**生产脚本本体**,`gh` 用 PATH 注入换掉:
  // 生产代码里没有「真源从哪来」的开关(那种开关自己就是绕过口)。
  test("`#890`:真源与记录逐条相同时绿 —— 先证明这个手段测得出「好」", () => {
    const required = parseRequiredContexts(REQUIRED_CONTEXTS_FILE)
    expect(required.length, ".github/required-contexts.txt 一条都没解析到").toBeGreaterThanOrEqual(1)
    // 顺序打乱 + 首尾空白:GitHub 不保证顺序(文件抬头也这么写)。一个「顺序不同就报漂移」的
    // 实现会天天假红,进而被 --no-verify 掉 —— 恒红的门等于没有门。
    const noisy = [...required].reverse().map((c, i) => (i === 0 ? `  ${c}  ` : c))
    const r = runRequiredContexts(fakeGhStdout(noisy))
    expect(r.exitCode, `一致时不该拦(输出:${r.out})`).toBe(0)
    expect(r.out).toContain("逐条相同")
    expect(r.out).not.toContain("未比对")
    // 跨解析器交叉验证:脚本自己数出来的条数,必须与本文件的 parseRequiredContexts 一致。
    // 两处口径漂开(比如一边把行内 `#` 当注释)会让这道门比的是另一份清单。
    expect(r.out, "脚本数出的条数与本文件的解析对不上 —— 两个解析器已经在读不同的东西").toContain(
      `记录 ${required.length} 条`,
    )
  })

  test("`#890`:真源与记录有差时必须红(退出码恰好 1),并点名差在哪条", () => {
    const required = parseRequiredContexts(REQUIRED_CONTEXTS_FILE)
    const dropped = required[0]
    const extra = "bogus check nobody registered"
    const cases: Array<[string, string, string[]]> = [
      // 真源少一条 = 仓里以为它必需,其实不必需 ⇒ 它红着的 PR 照样能合。
      ["真源少了一条", fakeGhStdout(required.filter((c) => c !== dropped)), [dropped]],
      // 真源多一条 = 一道真必需的检查在仓内没登记 ⇒ #717/#895 的保护都盖不到它。
      ["真源多了一条", fakeGhStdout([...required, extra]), [extra]],
      // 保护还开着但一条 required 都没有 —— 与「读不到」必须分得开,所以判 1 不判 2。
      ["真源一条都没有", fakeGhStdout([]), required],
      // 分支保护被整个关掉。这是最该红的一刻:`branches/<b>/protection` 那个端点在这种状态下
      // 回 404(实测),退出码与网络不通一样 ⇒ 会被伪装成「未比对」,所以生产脚本问的是
      // `branches/<b>` —— 它回 200 + enabled=false。
      ["分支保护被关掉", fakeGhStdout([], "false"), ["关的"]],
    ]
    for (const [label, behaviour, mustName] of cases) {
      const r = runRequiredContexts(behaviour)
      // 判**恰好 1**:退出码 2(未比对)也是非零,只断「非零」会让「漂移被报成读不到」全绿。
      expect(r.exitCode, `${label}:必须判成漂移(1),实际 ${r.exitCode}。输出:${r.out}`).toBe(1)
      for (const name of mustName) {
        expect(r.out, `${label}:输出没点名 ${name} —— 只说「不一致」等于让人自己去猜`).toContain(name)
      }
    }
  })

  test("`#890`:真源读不到时必须说「未比对」,且不得报成绿", () => {
    // 缺这一条,「catch 住所有错误然后返回成功」这个错误实现能满足上面两条。
    const cases: Array<[string, string]> = [
      ["网络不通(本机代理实测的那条错)", `echo 'Get "https://api.github.com/repos/…": EOF' >&2; exit 1`],
      ["没装 gh", `echo 'bash: gh: command not found' >&2; exit 127`],
      ["没登录 / 令牌无权限", `echo 'gh: Requires authentication (HTTP 401)' >&2; exit 1`],
      // 退出 0 但 JSON 里没有 protection 字段(实测:repos/<repo> 就是这个形状)。
      ["读到的 JSON 没有 protection", fakeGhStdout([], "null")],
      // 退出 0 却什么都没输出 —— 一个「反正返回成功」的假 gh 长这样。
      ["退出 0 却零输出", "exit 0"],
    ]
    for (const [label, behaviour] of cases) {
      const r = runRequiredContexts(behaviour)
      expect(r.exitCode, `${label}:未比对必须是自己的一档(2),不能与「一致」同码。输出:${r.out}`).toBe(2)
      expect(r.out, `${label}:输出里必须出现「未比对」,静默跳过就是又一个看起来在测的假门`).toContain("未比对")
      expect(r.out, `${label}:没读到真源却宣称一致`).not.toContain("逐条相同")
    }
  })

  test("`#890`:跑的就是文件抬头写着的那条命令,且问的是 codepuppy-ci 服务的那条分支", () => {
    // 锚点取两处**独立**的东西:命令取自手抄件抬头(人手对真源时照抄的就是那一条),
    // 分支名取自 workflow 的触发分支(`#889` 同款)。不拿脚本自己的常量当期望值 —— 那是自指。
    const documented = [...REQUIRED_CONTEXTS_FILE.matchAll(/^#\s+(gh api \S+ --jq '[^']*')\s*$/gm)].map((m) => m[1])
    expect(documented.length, ".github/required-contexts.txt 抬头没有(或有多条)可解析的 gh api 命令").toBe(1)

    const triggerBranches = [...WORKFLOW.matchAll(/^ {4}branches: \[([^\]]+)\]$/gm)].map((m) => m[1].trim())
    expect(new Set(triggerBranches).size, `codepuppy-ci 服务多条分支:${triggerBranches}`).toBe(1)
    expect(
      documented[0],
      `抬头那条命令问的不是 codepuppy-ci 服务的分支(origin/${triggerBranches[0]})—— 比的就不是这条线上的保护`,
    ).toContain(`/branches/${triggerBranches[0]} --jq`)

    const r = runRequiredContexts(fakeGhStdout(parseRequiredContexts(REQUIRED_CONTEXTS_FILE)))
    const quote = (t: string) => (/^[A-Za-z0-9._/=:-]+$/.test(t) ? t : `'${t}'`)
    expect(
      `gh ${r.argv.map(quote).join(" ")}`,
      "本地门实际发出的 gh 调用与文件抬头写着的那条不一致 —— 文档说的和门跑的不是一回事",
    ).toBe(documented[0])
  })

  test("`#890`:比的是那个文件里的内容 —— 换掉手抄件,判决必须跟着变", () => {
    // 少了这一条,一个把清单**写死在脚本里**的实现能满足上面全部断言(它今天恰好也是四条),
    // 而那时 .github/required-contexts.txt 已经是摆设:改它不影响任何判断。
    const custom = ["codepuppy-only check A", "codepuppy-only check B"]
    const root = sandboxWithSnapshot(`# 抄件(夹具)\n\n${custom.join("\n")}\n`)
    try {
      const same = runRequiredContexts(fakeGhStdout(custom), root)
      expect(same.exitCode, `换掉的手抄件与真源一致却判红:${same.out}`).toBe(0)
      expect(same.out).toContain("记录 2 条")

      const drift = runRequiredContexts(fakeGhStdout([custom[0]]), root)
      expect(drift.exitCode, `换掉的手抄件与真源有差却没判红:${drift.out}`).toBe(1)
      expect(drift.out, "点名的不是这份手抄件里的条目 —— 脚本读的是别的东西").toContain(custom[1])
    } finally {
      rmSync(root, { recursive: true, force: true })
    }

    // 空清单与任何真源比都恒「一致」。它必须自己红,而不是安静地变成一句空话。
    const emptyRoot = sandboxWithSnapshot("# 只剩注释\n#\n\n")
    try {
      const r = runRequiredContexts(fakeGhStdout(custom), emptyRoot)
      expect(r.exitCode, `手抄件被清空却没红:${r.out}`).toBe(1)
      expect(r.out).toContain("0 条")
    } finally {
      rmSync(emptyRoot, { recursive: true, force: true })
    }
  })

  // ── `#895`:detect 没结论时,四道必需检查不得被折成「skipped = 通过」───────────────
  // 实测(PR #908,2026-08-11,不是读官方文档):让 detect 硬失败 ⇒
  //   detect changes = failure;north-star / typecheck / unit tests / docs gate = **全 skipped**;
  //   PR mergeable=true、mergeStateStatus=**UNSTABLE** —— 分支保护那侧没拦。
  //   同一个 commit,四格还没上报时是 BLOCKED,变成 skipped 之后转 UNSTABLE ⇒ GitHub 把
  //   **skipped 记成「已满足」**。全文:docs/verification/2026-08-11-detect-failure-required-checks.md
  test("`#895`:scripts/assert-detect-classified.sh 在 detect 没给出可用分类时必须非零退出", () => {
    const script = resolve(REPO_ROOT, DETECT_CLASSIFIED_SCRIPT)
    const run = (env: Record<string, string>) =>
      Bun.spawnSync(["bash", script], { env: { PATH: process.env.PATH ?? "/usr/bin:/bin", ...env } })
    // 先证明这个手段能测出「好」——一个恒非零的脚本会让下面每条负向断言空对空地绿。
    for (const code of ["true", "false"]) {
      const ok = run({ DETECT_RESULT: "success", DETECT_CODE: code })
      expect(ok.exitCode, `detect 成功且 code=${code} 时不该拦(stderr: ${ok.stderr.toString()})`).toBe(0)
    }
    // 负向:每一种「拿不到可用分类」的真实形状都必须红。
    // 注意 failure + code=true 这一条:job 失败时 outputs 是否仍然可读由 GitHub 决定,
    // 不由我们决定 —— 所以判据钉在 result 上,而不是「反正 code 会是空的」。
    const bad: Array<[string, Record<string, string>]> = [
      ["detect 失败(outputs 仍可读)", { DETECT_RESULT: "failure", DETECT_CODE: "true" }],
      ["detect 失败(outputs 为空)", { DETECT_RESULT: "failure", DETECT_CODE: "" }],
      ["detect 被跳过", { DETECT_RESULT: "skipped", DETECT_CODE: "" }],
      ["detect 被取消", { DETECT_RESULT: "cancelled", DETECT_CODE: "" }],
      ["detect 退出 0 却没写 code", { DETECT_RESULT: "success", DETECT_CODE: "" }],
      ["code 是别的字符串", { DETECT_RESULT: "success", DETECT_CODE: "maybe" }],
      ["result 本身没传进来", { DETECT_CODE: "true" }],
    ]
    for (const [label, env] of bad) {
      const r = run(env)
      expect(r.exitCode, `${label}:这一步必须红,否则本 job 会零步骤报绿`).not.toBe(0)
    }
  })

  test("`#895`:每个必需 job 都带 !cancelled() 且第一步就跑 assert-detect-classified.sh", () => {
    // ⚠️ 诚实边界:这一条断言的是 YAML 文本,按本仓定义是**减速带**,不是闸门 ——
    //    「GitHub 上真的会红吗」只有一次真实 PR 量得出来(证据文档里那次)。它抓的是
    //    「有人把接线拆掉」,而上一条抓的是「判据本身被改坏」。两条缺一不可。
    const jobs = parseWorkflowJobs(WORKFLOW)
    const required = parseRequiredContexts(REQUIRED_CONTEXTS_FILE)
    // 解析自检:任一侧退化成空,下面的循环就一次都不跑,空对空地绿。
    expect(jobs.length, "codepuppy-ci.yml 一个 job 都没解析到 —— 解析器坏了").toBeGreaterThanOrEqual(6)
    expect(required.length, ".github/required-contexts.txt 一条都没解析到").toBeGreaterThanOrEqual(1)
    // 本地门签名(`check`)不是 CI job,没有 detect → needs 的结构,不在这条的范围里;
    // 其余必需 context 必须有同名 job —— 缺了就是上一条 `#717` 该红的情形,这里不替它放行。
    for (const context of required.filter((c) => !GATE_STATUS_CONTEXTS.includes(c))) {
      const job = jobs.find((j) => j.name === context)
      expect(job, `必需 context「${context}」在 codepuppy-ci.yml 里没有同名 job`).toBeDefined()
      expect(
        job!.condition,
        `必需 job「${context}」缺 job 级 !cancelled() —— detect 一失败它就被 needs 折成 skipped,而 GitHub 把 skipped 当成满足(#895 实测:四格全 skipped ⇒ mergeStateStatus=UNSTABLE ⇒ 可合)`,
      ).toContain("!cancelled()")
      expect(
        job!.body,
        `必需 job「${context}」没有跑 ${DETECT_CLASSIFIED_SCRIPT} —— 光有 !cancelled() 更坏:detect 失败时 needs.detect.outputs.code 是空串,挂在 == 'true' 上的步骤仍然一步不跑,这一格会从灰色 skipped 变成**绿色 success**`,
      ).toContain(DETECT_CLASSIFIED_SCRIPT)
    }
  })
})

// ── `#1662`:本地门先核对 bun 版本 ────────────────────────────────────────────────
// 仓库钉 bun 的唯一一处是根 package.json 的 `packageManager`(换代后 bun@1.4.4)。门此前用 PATH 上
// 碰巧是哪个 bun 就跑哪个 —— 本机是 1.3.14,它藏住过一处真红。scripts/codepuppy-check.sh 的
// [preflight] 步在版本不符时当场停下、两个版本都点名。下面跑的是**那个脚本本体**:复制进一棵临时
// git 仓,`bun` 用 PATH 注入换成一个报指定版本号的假 bun(生产脚本里没有「用哪个 bun」的开关)。
describe("`#1662` 本地门的 bun 版本前置步", () => {
  function runCheck(opts: { bunVersion: string | null; packageManager?: string }) {
    const root = mkdtempSync(join(tmpdir(), "codepuppy-bun-preflight-"))
    const bin = join(root, ".fake-bin")
    const calls = join(root, "bun-calls.txt")
    try {
      mkdirSync(join(root, "scripts"), { recursive: true })
      mkdirSync(bin, { recursive: true })
      copyFileSync(resolve(REPO_ROOT, "scripts/codepuppy-check.sh"), join(root, "scripts/codepuppy-check.sh"))
      const pkg = opts.packageManager === undefined ? readFileSync(resolve(REPO_ROOT, "package.json"), "utf8") : opts.packageManager
      writeFileSync(join(root, "package.json"), pkg)
      if (opts.bunVersion !== null) {
        // 只认 --version;其余调用记账后失败 —— 「版本不对时一步都没跑」由账本判。
        writeFileSync(
          join(bin, "bun"),
          `#!/bin/sh\nif [ "$1" = "--version" ]; then echo ${opts.bunVersion}; exit 0; fi\necho "$*" >> ${JSON.stringify(calls)}\nexit 1\n`,
        )
        chmodSync(join(bin, "bun"), 0o755)
      }
      const env = { PATH: `${bin}:/usr/bin:/bin`, HOME: root, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_SYSTEM: "/dev/null" }
      expect(Bun.spawnSync(["git", "init", "-q"], { cwd: root, env }).exitCode).toBe(0)
      const r = Bun.spawnSync(["bash", "scripts/codepuppy-check.sh"], { cwd: root, env: { ...env, CODEPUPPY_HOOKS_DISABLE: "1" } })
      return {
        exitCode: r.exitCode ?? -1,
        out: `${r.stdout.toString()}${r.stderr.toString()}`,
        otherBunCalls: existsSync(calls) ? readFileSync(calls, "utf8") : "",
      }
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  }
  const PINNED = /^bun@(.+)$/.exec(JSON.parse(readFileSync(resolve(REPO_ROOT, "package.json"), "utf8")).packageManager ?? "")?.[1]

  test("PATH 上的 bun 与 packageManager 不符 ⇒ 当场停、两个版本都点名、后面一步都不跑;相符 ⇒ 放行", () => {
    expect(PINNED, "根 package.json 没有 packageManager: bun@<版本> —— 本次测量作废").toBeTruthy()
    // 已知的坏:本机实测的那个旧版本。
    const bad = runCheck({ bunVersion: "1.3.14" })
    expect(bad.exitCode, bad.out).toBe(1)
    expect(bad.out).toContain("1.3.14")
    expect(bad.out).toContain(`bun@${PINNED}`)
    expect(bad.out, "版本不对却继续跑了后面的门").not.toContain("[1/14]")
    expect(bad.otherBunCalls, "版本不对却用这个 bun 跑了别的命令").toBe("")
    // 控制组:同一夹具、版本相符 ⇒ 前置步放行,走进 [1/14](后面的门在空夹具里各自失败,与本条无关)。
    // 期望值取自本文件对真 package.json 的 JSON 解析 —— 脚本用 sed 读同一个字段,两个解析器必须一致。
    const good = runCheck({ bunVersion: PINNED! })
    expect(good.out, good.out).toContain(`✓ bun ${PINNED}`)
    expect(good.out).toContain("[1/14]")
  })

  test("钉的版本取自 package.json,不是脚本里的常量", () => {
    const r = runCheck({ bunVersion: PINNED!, packageManager: '{\n  "packageManager": "bun@9.9.9"\n}\n' })
    expect(r.exitCode, r.out).toBe(1)
    expect(r.out).toContain("bun@9.9.9")
    expect(r.out).not.toContain("[1/14]")
  })

  test("PATH 上没有 bun、或 package.json 读不出钉的版本 ⇒ 同样当场停", () => {
    const missing = runCheck({ bunVersion: null })
    expect(missing.exitCode, missing.out).toBe(1)
    expect(missing.out).toContain("不在 PATH 上")
    expect(missing.out).not.toContain("[1/14]")
    const unpinned = runCheck({ bunVersion: PINNED!, packageManager: '{\n  "name": "x"\n}\n' })
    expect(unpinned.exitCode, unpinned.out).toBe(1)
    expect(unpinned.out).toContain("读不出")
    expect(unpinned.out).not.toContain("[1/14]")
  })
})

// ── `#2042` R1:中断顶层进程时 [4/14] 的六个 typecheck 作业一起收掉 ────────────────────────────────
// `bin/check` 是 exec,顶层 PID 就是本脚本。中断只发给这个 PID(而不是整个进程组)时,此前的实现把六个作业放在一个前台
// 子 shell 里:主 shell 的 trap 要等那个子 shell 跑完才执行,而子 shell 自己收不到信号 —— TERM 下顶层当场退出、六个 tsc
// 成了孤儿、输出目录留在 TMPDIR;INT 下顶层一直等到作业自己跑完。下面跑**脚本本体**(--static,经 [1]/[native]/[3] 走到
// [4]):假 bun 的 typecheck 记下自己的 PID 后 sleep 60,六个都起来之后只对顶层 PID 发信号。
describe("`#2042` 中断顶层进程时 [4/14] 的六个 typecheck 作业一起收掉", () => {
  const PINNED_BUN = /^bun@(.+)$/.exec(JSON.parse(readFileSync(resolve(REPO_ROOT, "package.json"), "utf8")).packageManager ?? "")?.[1]
  const OUT_DIR_PREFIX = "codepuppy-typecheck."

  // <typecheck 分支的 sh 片段>:其余 bun 调用(--version 除外)一律失败,让 [native] 等步骤快速结束。
  function fixture(typecheck: (files: { pids: string; seen: string }) => string) {
    const root = mkdtempSync(join(tmpdir(), "codepuppy-typecheck-signal-"))
    const bin = join(root, ".fake-bin")
    const tmp = join(root, "tmp")
    const files = { pids: join(root, "typecheck-pids"), seen: join(root, "tmpdir-during-typecheck") }
    for (const dir of [join(root, "scripts"), bin, tmp]) mkdirSync(dir, { recursive: true })
    for (const f of ["scripts/codepuppy-check.sh", "scripts/docs-gates.sh", "package.json"]) {
      copyFileSync(resolve(REPO_ROOT, f), join(root, f))
    }
    writeFileSync(
      join(bin, "bun"),
      `#!/bin/sh\nif [ "$1" = "--version" ]; then echo ${PINNED_BUN}; exit 0; fi\ncase "$*" in *" typecheck") ${typecheck(files)} ;; esac\nexit 1\n`,
    )
    chmodSync(join(bin, "bun"), 0o755)
    const env = {
      PATH: `${bin}:/usr/bin:/bin`,
      HOME: root,
      TMPDIR: tmp,
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_CONFIG_SYSTEM: "/dev/null",
      CODEPUPPY_HOOKS_DISABLE: "1",
    }
    expect(Bun.spawnSync(["git", "init", "-q"], { cwd: root, env }).exitCode).toBe(0)
    return { root, tmp, env, ...files }
  }
  const outDirs = (tmp: string) => readdirSync(tmp).filter((n) => n.startsWith(OUT_DIR_PREFIX))
  const alive = (pid: number) => {
    try {
      process.kill(pid, 0)
      return true
    } catch {
      return false
    }
  }
  async function poll(cond: () => boolean, ms: number) {
    const deadline = Date.now() + ms
    while (!cond()) {
      if (Date.now() > deadline) return false
      await Bun.sleep(25)
    }
    return true
  }

  test.each(["SIGTERM", "SIGINT"] as const)(
    "%s 只发给顶层 PID ⇒ 顶层按该信号退出、六个作业一个不剩、输出目录删掉",
    async (signal) => {
      expect(PINNED_BUN, "根 package.json 没有 packageManager: bun@<版本> —— 本次测量作废").toBeTruthy()
      const fx = fixture(({ pids }) => `echo $$ >> ${JSON.stringify(pids)}; exec sleep 60`)
      // 输出写文件而不是管道:没收掉的作业会继承并占住管道,读管道就要等到它们自己退出。
      const log = join(fx.root, "check.log")
      const proc = Bun.spawn(["bash", "scripts/codepuppy-check.sh", "--static"], {
        cwd: fx.root,
        env: fx.env,
        stdout: Bun.file(log),
        stderr: Bun.file(`${log}.err`),
      })
      let jobs: number[] = []
      try {
        const started = await poll(() => {
          jobs = existsSync(fx.pids) ? readFileSync(fx.pids, "utf8").split("\n").filter(Boolean).map(Number) : []
          return jobs.length >= 6
        }, 20_000)
        expect(started, `六个假 typecheck 没都起来(${jobs.length}/6)—— 夹具没走到 [4/14],本次测量作废`).toBe(true)
        const dirsWhileRunning = outDirs(fx.tmp)
        proc.kill(signal)
        const exited = await Promise.race([proc.exited.then(() => true), Bun.sleep(10_000).then(() => false)])
        expect(exited, `顶层收到 ${signal} 后没有退出 —— 它在等六个作业自己跑完`).toBe(true)
        // 作业 exec 成了 sleep;被终止后若一时成了孤儿僵尸,由 launchd 收,给它一点时间。
        await poll(() => !jobs.some(alive), 3_000)
        expect(jobs.filter(alive), "顶层退出后仍活着的 typecheck 作业").toEqual([])
        expect(proc.signalCode, readFileSync(log, "utf8") + readFileSync(`${log}.err`, "utf8")).toBe(signal)
        expect(dirsWhileRunning, "跑的时候 TMPDIR 下没有 typecheck 输出目录 —— 下一条断言测不到东西").toHaveLength(1)
        expect(outDirs(fx.tmp), "中断后留下的 typecheck 输出目录").toEqual([])
      } finally {
        proc.kill("SIGKILL")
        for (const pid of jobs) {
          try {
            process.kill(pid, "SIGKILL")
          } catch {}
        }
        rmSync(fx.root, { recursive: true, force: true })
      }
    },
    60_000,
  )

  test("控制组:正常跑完 ⇒ 每包一段、红的包逐个点名、输出目录在跑时存在、结束后删掉", () => {
    expect(PINNED_BUN).toBeTruthy()
    const fx = fixture(
      ({ seen }) =>
        `ls "$TMPDIR" >> ${JSON.stringify(seen)}; case "$3" in packages/ext|packages/core) echo "planted error in $3"; exit 2 ;; esac; exit 0`,
    )
    try {
      const r = Bun.spawnSync(["bash", "scripts/codepuppy-check.sh", "--static"], { cwd: fx.root, env: fx.env })
      const out = `${r.stdout.toString()}${r.stderr.toString()}`
      expect(r.exitCode, out).toBe(1)
      expect(out).toContain("── typecheck ext (exit 2,")
      expect(out).toContain("planted error in packages/ext")
      expect(out).toContain("── typecheck schema (exit 0,")
      expect(out).toContain("✗ typecheck 红的包:ext core")
      expect(readFileSync(fx.seen, "utf8"), "typecheck 跑的时候输出目录不在 TMPDIR 下").toContain(OUT_DIR_PREFIX)
      expect(outDirs(fx.tmp), "跑完留下的 typecheck 输出目录").toEqual([])
    } finally {
      rmSync(fx.root, { recursive: true, force: true })
    }
  }, 60_000)
})
