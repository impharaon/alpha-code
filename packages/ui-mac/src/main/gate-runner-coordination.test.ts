// `#2042` —— `.gate-tests` 的 "parallel": 3 之下,兄弟 runner 之间的协调(scripts/bun-test-ui-mac.sh)。
//
// 守的是什么:affected-tests 一次至多同时起三个 runner。非引擎工作(各包;ui-mac 的 parallel / browser 组)应当重叠跑;
// 两段工作必须独占 —— ui-mac 的真引擎组(serial,与别组抢 CPU 会超时变红)与打包门(packaging-gate,要求树干净、不被打扰)。
// 独占的意思是:开始前所有兄弟 runner 的非引擎工作与 bootstrap 探针(CODEPUPPY_TEST_PROBE_PIDS)都已结束,
// 独占期间新开工的兄弟也要等它做完;两段独占彼此也不重叠;整套不死锁。
//
// 怎么测:临时 git 仓里放**生产的** runner 脚本、bun-test-floor.sh、junit 拆层脚本、已知红判官与 `.gate-tests`,
// 命令行与工作目录取自 `.gate-tests` 本身(按 step 名查),只把 PATH 上的 `bun` 换成一个假的:它不跑测试,
// 只记下「我这一组何时在跑」,并在跑的整段时间里每 50ms 看一眼还有谁在跑 —— 独占组看见任何别人、
// 非引擎组看见独占组,都记一条 VIOLATION。非引擎组之间还有一道栅栏:三组必须同时在场才放行,
// 证明它们真的是并行的(串行的话栅栏会超时,同样记 VIOLATION)。
// 控制臂:把生产脚本复制一份、只把锁关掉,同一场景必须记出重叠 —— 证明夹具测得出这个已知的坏。
//
// 删掉本文件会失去什么:「独占」只剩脚本注释里的一句话;把锁写坏、漏掉打包门、或忘了等探针,都不会有任何东西变红。

import { afterAll, describe, expect, test } from "bun:test"
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"

const REPO_ROOT = resolve(import.meta.dir, "..", "..", "..", "..")
const RUNNER = "scripts/bun-test-ui-mac.sh"
const COPIED = [RUNNER, "scripts/bun-test-floor.sh", "scripts/junit-split-layers.py", "scripts/known-fails-compare.py", ".gate-tests"]
/** 生产脚本里打开锁的那一行;控制臂把它换成空,等于没有锁。 */
// 控制臂在这一行前面插一句 runner_lock_file="",两种定位(有无 GATE_REPORT_DIR)下锁都关掉。
const LOCK_OFF_ANCHOR = "runner_unlock() { exec 9>&-; }"

type GateRunner = { step?: string; root: string; command: string[] }
const GATE_TESTS = JSON.parse(readFileSync(resolve(REPO_ROOT, ".gate-tests"), "utf8")) as { parallel?: number; runners: GateRunner[] }

/** 假 bun:记录每一组的在场区间,在场期间轮询别人;非引擎组先过栅栏。不跑任何测试,只产出 bun-test-floor 认的总结与 junit。 */
const FAKE_BUN = `#!/usr/bin/env bash
set -u
[ "\${1:-}" = test ] || { echo "fake bun: only 'bun test' is simulated: $*" >&2; exit 2; }
shift
report=""; files=()
while [ "$#" -gt 0 ]; do
  case "$1" in
    --timeout) shift ;;
    --reporter-outfile=*) report="\${1#*=}" ;;
    -*) ;;
    *) files+=("\${1#./}") ;;
  esac
  shift
done
kind=shared
case " \${files[*]}" in *real-engine*|*packaging*) kind=exclusive ;; esac
name="\${PWD##*/packages/}:\${files[*]}"
me="$SIM/active/$kind.$$"
log() { echo "$1" >> "$SIM/events"; }
: > "$me"
log "start $kind $name"
if [ "$kind" = exclusive ]; then
  for p in \${SIM_PROBE_PIDS:-}; do kill -0 "$p" 2>/dev/null && log "VIOLATION $name started while probe $p was alive"; done
  ticks=20
else
  : > "$SIM/arrived/$$"
  i=0
  until [ "$(ls "$SIM/arrived" | wc -l)" -ge "$SIM_SHARED_N" ]; do
    i=$((i + 1))
    [ "$i" -le 600 ] || { log "VIOLATION $name: barrier never opened (shared groups did not run together)"; break; }
    sleep 0.05
  done
  log "barrier-open $name"
  ticks=$SIM_SHARED_TICKS
fi
i=0
while [ "$i" -lt "$ticks" ]; do
  for other in "$SIM"/active/*; do
    [ -e "$other" ] && [ "$other" != "$me" ] || continue
    case "$kind:\${other##*/}" in exclusive:*|shared:exclusive.*) log "VIOLATION $name overlapped \${other##*/}" ;; esac
  done
  i=$((i + 1))
  sleep 0.05
done
rm -f "$me"
log "end $kind $name"
n=\${#files[@]}
if [ -n "$report" ]; then
  {
    printf '<?xml version="1.0" encoding="UTF-8"?>\\n<testsuites name="bun test" tests="%s" failures="0" skipped="0" time="0.1">\\n' "$n"
    for f in "\${files[@]}"; do
      printf '<testsuite name="%s" file="%s" tests="1" failures="0" skipped="0" time="0.1"><testcase name="ran" classname="%s" time="0.1" file="%s"/></testsuite>\\n' "$f" "$f" "$f" "$f"
    done
    printf '</testsuites>\\n'
  } > "$report"
fi
printf ' %s pass\\n 0 fail\\nRan %s tests across %s files. [0.10s]\\n' "$n" "$n" "$n"
`

const FIXTURE_FILES = [
  "packages/ext/src/ext-a.test.ts",
  "packages/core/test/codepuppy-x.test.ts",
  "packages/core/test/mcp.test.ts",
  "packages/ui-mac/src/main/plain.test.ts",
  "packages/ui-mac/src/main/real-engine.test.ts",
  "packages/ui-mac/packaging-gate/packaging.test.ts",
]

const temps: string[] = []
afterAll(() => {
  for (const dir of temps) rmSync(dir, { recursive: true, force: true })
})

function makeRepo(opts: { lock: boolean }) {
  const root = mkdtempSync(join(tmpdir(), "gate-runner-coordination-"))
  temps.push(root)
  for (const rel of COPIED) {
    mkdirSync(dirname(join(root, rel)), { recursive: true })
    copyFileSync(resolve(REPO_ROOT, rel), join(root, rel))
  }
  if (!opts.lock) {
    const runner = readFileSync(join(root, RUNNER), "utf8")
    expect(runner.includes(LOCK_OFF_ANCHOR), `${RUNNER} 里找不到 ${LOCK_OFF_ANCHOR} —— 控制臂会变成空对空`).toBe(true)
    writeFileSync(join(root, RUNNER), runner.replace(LOCK_OFF_ANCHOR, `runner_lock_file=""\n${LOCK_OFF_ANCHOR}`))
  }
  writeFileSync(join(root, "scripts/known-fails.tsv"), "# empty: the fixture's fake bun reports no failures\n")
  for (const rel of FIXTURE_FILES) {
    mkdirSync(dirname(join(root, rel)), { recursive: true })
    writeFileSync(join(root, rel), "// fixture: never executed, the fake bun only records when its group ran\n")
  }
  const bin = join(root, ".fake-bin")
  mkdirSync(bin)
  writeFileSync(join(bin, "bun"), FAKE_BUN)
  chmodSync(join(bin, "bun"), 0o755)
  const sim = join(root, ".sim")
  for (const d of ["active", "arrived"]) mkdirSync(join(sim, d), { recursive: true })
  const reports = join(root, ".reports")
  mkdirSync(reports)
  const tmp = join(root, ".tmp") // runner 的 TMPDIR:没设 GATE_REPORT_DIR 时锁落在这里,各场景互不相干
  mkdirSync(tmp)
  const init = Bun.spawnSync(["git", "init", "-q"], { cwd: root, env: cleanEnv() })
  expect(init.exitCode).toBe(0)
  return { root, bin, sim, reports, tmp }
}

/** 父进程(本仓的门)可能带着自己的报告目录、探针、git 钩子变量 —— 一个都不许漏进夹具。 */
function cleanEnv(): Record<string, string> {
  const env: Record<string, string> = {}
  for (const [k, v] of Object.entries(process.env)) {
    if (v === undefined || k.startsWith("GIT_")) continue
    if (["GATE_REPORT_DIR", "CODEPUPPY_TEST_PROBE_PIDS", "CODEPUPPY_KNOWN_FAILS_FILE", "CODEPUPPY_JUNIT_FILE", "CODEPUPPY_TEST_COUNT_FILE", "CODEPUPPY_TEST_FULL"].includes(k)) continue
    env[k] = v
  }
  return env
}

/** 按 step 名取 `.gate-tests` 里那条 runner 的真实命令与工作目录(根是 glob 时取其字面目录前缀,与 affected-tests 同口径)。 */
function declared(step: string, files: string[]) {
  const runner = GATE_TESTS.runners.find((r) => r.step === step)
  if (!runner) throw new Error(`.gate-tests 里没有 step=${step} 的 runner`)
  const glob = runner.root.search(/[*?[]/)
  const dir = glob < 0 ? runner.root : runner.root.slice(0, runner.root.lastIndexOf("/", glob))
  return { dir, argv: runner.command.flatMap((a) => (a === "{files}" ? files : [a])) }
}

type Repo = ReturnType<typeof makeRepo>
type Started = { step: string; proc: Bun.Subprocess<"ignore", "pipe", "pipe"> }

function start(repo: Repo, env: Record<string, string>, step: string, files: string[]): Started {
  const { dir, argv } = declared(step, files)
  const proc = Bun.spawn(argv, { cwd: join(repo.root, dir), env, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
  return { step, proc }
}

function events(repo: Repo) {
  const file = join(repo.sim, "events")
  return existsSync(file) ? readFileSync(file, "utf8") : ""
}

/** 轮询事件日志直到出现 pattern(最多约 60s);等不到即抛 —— 那多半是死锁。 */
async function eventually(repo: Repo, pattern: RegExp, what: string) {
  for (let i = 0; i < 1200; i++) {
    if (pattern.test(events(repo))) return
    await Bun.sleep(50)
  }
  throw new Error(`等不到 ${what}(死锁?)\n${events(repo)}`)
}

/** 等全部 runner 退出(每个最多约 60s);退不出 ⇒ 杀掉并报死锁。 */
async function finish(repo: Repo, runs: Started[]) {
  const results: { step: string; code: number | null; output: string }[] = []
  for (const run of runs) {
    const code = await Promise.race([run.proc.exited, Bun.sleep(60_000).then(() => null)])
    if (code === null) {
      for (const r of runs) r.proc.kill(9)
      throw new Error(`runner ${run.step} 60s 内没有退出(死锁?)\n${events(repo)}`)
    }
    const output = `${await new Response(run.proc.stdout).text()}${await new Response(run.proc.stderr).text()}`
    results.push({ step: run.step, code, output })
  }
  return results
}

function sleeper(seconds: number) {
  return Bun.spawn(["sleep", String(seconds)], { stdin: "ignore", stdout: "ignore", stderr: "ignore" })
}

/**
 * 主场景:ext / core / ui-mac(非引擎 + 真引擎)同时起;非引擎组过栅栏后起打包门;第一段独占开跑时再起一个晚到的兄弟。
 * reportDir=false:不设 GATE_REPORT_DIR(直接 `affected-tests run`)。runner 都由本测试进程直接起,与 affected-tests
 * 用 Popen 直接起它们一样,共享同一个父进程。
 */
async function scenario(repo: Repo, probeSeconds: number, opts: { reportDir: boolean } = { reportDir: true }) {
  const probe = sleeper(probeSeconds)
  const env = {
    ...cleanEnv(),
    PATH: `${repo.bin}:${process.env.PATH ?? ""}`,
    TMPDIR: repo.tmp,
    ...(opts.reportDir ? { GATE_REPORT_DIR: repo.reports } : {}),
    CODEPUPPY_TEST_FULL: "0",
    CODEPUPPY_TEST_PROBE_PIDS: String(probe.pid),
    SIM: repo.sim,
    SIM_PROBE_PIDS: String(probe.pid),
    SIM_SHARED_N: "3",
    SIM_SHARED_TICKS: "80",
  }
  const runs = [
    start(repo, env, "ext", ["./src/ext-a.test.ts"]),
    start(repo, env, "core", ["./codepuppy-x.test.ts"]),
    start(repo, env, "ui-mac", ["./main/plain.test.ts", "./main/real-engine.test.ts"]),
  ]
  await eventually(repo, /^barrier-open /m, "非引擎组的栅栏打开")
  runs.push(start(repo, env, "ui-mac+packaging", ["./packaging.test.ts"]))
  await eventually(repo, /^start exclusive /m, "第一段独占工作开始")
  runs.push(start(repo, env, "core+mcp", ["./mcp.test.ts"]))
  const results = await finish(repo, runs)
  probe.kill()
  return { results, log: events(repo) }
}

describe("#2042 兄弟 runner 协调(scripts/bun-test-ui-mac.sh)", () => {
  test("`.gate-tests`:至多三个 runner 同时跑,每条 runner 的 step 名与它交给 runner 脚本的组名相同(重排不改 step 名)", () => {
    expect(GATE_TESTS.parallel).toBe(3)
    for (const r of GATE_TESTS.runners) expect(r.step, `root=${r.root}`).toBe(r.command[2])
    expect(new Set(GATE_TESTS.runners.map((r) => r.step)).size).toBe(GATE_TESTS.runners.length)
  })

  test(
    "非引擎组同时在跑;真引擎组与打包门各自独占(等在跑的兄弟、互不重叠、晚到的兄弟也等它们);不死锁",
    { timeout: 180_000 },
    async () => {
      const repo = makeRepo({ lock: true })
      // 探针 1s,非引擎组在栅栏后还要跑 4s:独占组若开得早,撞上的是在跑的兄弟,只有锁能挡住。
      const { results, log } = await scenario(repo, 1)
      for (const r of results) expect(r.code, `${r.step} 退出码\n${r.output}\n${log}`).toBe(0)
      expect(log.split("\n").filter((l) => l.startsWith("VIOLATION")), log).toEqual([])
      const lines = log.split("\n")
      const startedExclusive = lines.findIndex((l) => l.startsWith("start exclusive "))
      expect(startedExclusive, log).toBeGreaterThanOrEqual(0)
      for (const group of ["ext:src/ext-a", "core:test/codepuppy-x", "ui-mac:src/main/plain"]) {
        // 三组都过了栅栏(同时在场),且都在第一段独占开始之前结束。
        expect(lines.some((l) => l.startsWith("barrier-open ") && l.includes(group)), `${group} 没过栅栏\n${log}`).toBe(true)
        const ended = lines.findIndex((l) => l.startsWith("end shared ") && l.includes(group))
        expect(ended, `${group} 没跑完\n${log}`).toBeGreaterThanOrEqual(0)
        expect(startedExclusive, `独占组必须在 ${group} 结束之后才开始\n${log}`).toBeGreaterThan(ended)
      }
      for (const group of ["ui-mac:src/main/real-engine", "ui-mac/packaging-gate:packaging", "core:test/mcp"]) {
        expect(lines.some((l) => l.startsWith("end ") && l.includes(group)), `${group} 没跑完\n${log}`).toBe(true)
      }
    },
  )

  test("独占工作等 bootstrap 探针全部退出才开始(真引擎组与打包门两段都等)", { timeout: 180_000 }, async () => {
    const repo = makeRepo({ lock: true })
    // 探针 6s,比整段非引擎工作更长:独占组若不等探针,开跑时探针还活着。
    const { results, log } = await scenario(repo, 6)
    for (const r of results) expect(r.code, `${r.step} 退出码\n${r.output}\n${log}`).toBe(0)
    expect(log.split("\n").filter((l) => l.startsWith("VIOLATION")), log).toEqual([])
    expect(log.match(/^start exclusive /gm)?.length, log).toBe(2)
  })

  test("没设 GATE_REPORT_DIR ⇒ 同一父进程起的兄弟 runner 仍共用一把锁,独占照样成立", { timeout: 180_000 }, async () => {
    const repo = makeRepo({ lock: true })
    const { results, log } = await scenario(repo, 1, { reportDir: false })
    for (const r of results) expect(r.code, `${r.step} 退出码\n${r.output}\n${log}`).toBe(0)
    expect(log.split("\n").filter((l) => l.startsWith("VIOLATION")), log).toEqual([])
    expect(log.match(/^start exclusive /gm)?.length, log).toBe(2)
    // 锁按父进程定位:runner 的 $PPID 就是本测试进程。
    expect(existsSync(join(repo.tmp, `codepuppy-gate-lock-${process.pid}`, "lock")), log).toBe(true)
    expect(readdirSync(repo.reports), "没设 GATE_REPORT_DIR 时不该往报告目录里写东西").toEqual([])
  })

  test("控制臂:同一场景、同一夹具,只把锁关掉 ⇒ 记出重叠(夹具测得出这个已知的坏)", { timeout: 180_000 }, async () => {
    const repo = makeRepo({ lock: false })
    const { log } = await scenario(repo, 1)
    expect(log.split("\n").filter((l) => l.startsWith("VIOLATION") && l.includes("overlapped")).length, log).toBeGreaterThan(0)
  })
})
