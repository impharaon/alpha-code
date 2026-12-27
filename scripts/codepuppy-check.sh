#!/usr/bin/env bash
# codepuppy-check — run the exact gates codepuppy-ci enforces, LOCALLY, before you push.
#
# Standard: local-first (see docs/runbooks/ci.md). CI is the enforcing backstop, not the place
# you first discover a failure.
#
#   bash scripts/codepuppy-check.sh
#
# Exit 0 = safe to push (CI will mirror this). Non-zero = fix before pushing.
#
# ── 「与 codepuppy-ci 1:1」是一条**可检查的断言**,不是一句自我介绍(`#777`)────────────
# 这句话此前写在三处(本文件抬头、CLAUDE.md、docs/runbooks/ci.md),而实际只跑了
# codepuppy-ci 十二个代码步里的九个,其中三个还是降级档(裸 `bun test`:跑 0 条照样 exit 0,
# 正是 `#647` 在 CI 上修掉的那个假绿形态)。「本地绿 ⇒ 可以合」这条铁律的全部依据就是
# 这句 1:1 —— 它是散文的时候,那条铁律没有地基。
#
# 现在:下面的 CI_STEPS 是本脚本对 codepuppy-ci 的**逐步对照表**,脚本结束时会把它打出来;
# packages/ui-mac/src/main/local-gate-parity.test.ts 反过来从 .github/workflows/codepuppy-ci.yml
# 里枚举出全部代码步,与这张表比对 —— CI 新增一步而这里没登记,即红。
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"

# PR 门只跑共享 affected-tests 选中的 fast / integration;--full 包含 scenario;
# --static 只跑确定性静态步与跨包普查测试(lane 交回前、整合器每合一路后,见下方 static_check)。
full=0
static=0
for arg in "$@"; do
  case "$arg" in
    --full) full=1 ;;
    --static) static=1 ;;
    *) echo "usage: bin/check [--full | --static]" >&2; exit 2 ;;
  esac
done
[ $((full + static)) -le 1 ] || { echo "usage: bin/check [--full | --static]" >&2; exit 2; }
export CODEPUPPY_TEST_FULL="$full"

# [9/14] 的输入(I-06):「新建的 worktree 能不能跑出可信 typecheck」只随这几样变 —— bootstrap 与它的判据脚本、依赖清单与锁、
# 模块解析配置(任何深度的 tsconfig*.json / bunfig.toml / .npmrc、patches/)、husky,以及判据拿来当探针的东西:围栏 addon 的
# 两个 C 源与构建脚本、它跑的三个围栏测试与发出缺 addon 那句话的 process-fence-apply.ts、反向 typecheck 的那个测试文件。
# PR 门只在本分支碰到其中之一时跑它(约 4~5 分钟);`--full`(夜间)总跑 —— registry、bun 版本这类环境漂移不随分支变,归夜间抓。
# package.json / bun.lock 只改了自身 "version" 行(发版)不算:装出来的依赖图不变。改动集与 docs gate 同口径:相对 origin/alpha
# 分叉点的提交与未提交改动 ∪ 未跟踪文件,`--no-renames`(rename 的源路径也算);量不出分叉点 ⇒ 当作碰到了,照跑。
WORKTREE_BOOTSTRAP_INPUTS='^(scripts/(assert-worktree-bootstrap|worktree-bootstrap|worktree-probe-sweep|native-prepare)\.sh|(.+/)?(bunfig\.toml|\.npmrc|tsconfig[^/]*\.json)|patches/.+|\.husky/.+|packages/ext/(native/codepuppy-fence/[^/]+\.c|scripts/build-fence-addon\.ts|host/main/process-fence-apply\.ts)|packages/ui-mac/src/main/(network-egress-fence\.test|process-fence-apply\.test|process-fence-wiring\.test|worktree-probe-sweep\.scenario\.test)\.ts)$'
WORKTREE_BOOTSTRAP_MANIFESTS='^(bun\.lock|(.+/)?package\.json)$'
worktree_bootstrap_inputs_changed() {
  local base names manifests diff
  base="$(git merge-base origin/alpha HEAD 2>/dev/null)" || return 0
  names="$(git diff --name-only --no-renames "$base" 2>/dev/null)" || return 0
  names="$(printf '%s\n%s\n' "$names" "$(git ls-files --others --exclude-standard 2>/dev/null)")"
  grep -qE "$WORKTREE_BOOTSTRAP_INPUTS" <<<"$names" && return 0
  manifests="$(grep -E "$WORKTREE_BOOTSTRAP_MANIFESTS" <<<"$names")" || return 1
  # shellcheck disable=SC2086
  [ -z "$(git ls-files --others --exclude-standard -- $manifests 2>/dev/null)" ] || return 0
  # shellcheck disable=SC2086
  diff="$(git diff -U0 --no-renames "$base" -- $manifests 2>/dev/null)" || return 0
  awk '/^(\+\+\+|---) /{next} /^[+-]/ && !/^[+-][[:space:]]*"version":/{found=1} END{exit !found}' <<<"$diff"
}
bootstrap_probe=1
if [ "$static" -eq 1 ] || { [ "$full" -eq 0 ] && ! worktree_bootstrap_inputs_changed; }; then
  bootstrap_probe=0
fi

# 每行:<codepuppy-ci job>|<codepuppy-ci step name>|<本地档位>
# 档位只有三种:MIRRORED(跑同一条命令)、SUPERSET(本地还多验了东西)、
# DEGRADED:<理由>(跑不了/跑的是降级档 —— 必须写清降级了什么)。没有第四种。
CI_STEPS=(
  # `#895`:四个 required job 各自的第一步 —— 证明 codepuppy-ci 的分类步 detect 真的给出了结论。
  # 本地没有这个状态可言:codepuppy-check 一律跑全部十步,没有 docs-only 快路径、没有分类步,
  # 所以「分类步失败 ⇒ 闸门集体静默跳过」在本地结构上到不了 —— 本地严格更强,故 SUPERSET。
  "upstream-guard|Assert detect classified this diff (#895)|SUPERSET:本地无条件跑全部闸门,不存在分类步 ⇒ 无「分类失败则闸门静默跳过」这一状态"
  "typecheck|Assert detect classified this diff (#895)|SUPERSET:同上"
  "test|Assert detect classified this diff (#895)|SUPERSET:同上"
  "docs-gate|Assert detect classified this diff (#895)|SUPERSET:同上"
  "upstream-guard|No literal NUL bytes in version-controlled files|MIRRORED"
  "upstream-guard|Fail on any modification to upstream package files|SUPERSET:committed delta ∪ 未提交工作树改动"
  "typecheck|typecheck @codepuppy/contracts-consumer|MIRRORED"
  "typecheck|typecheck @codepuppy/ext|MIRRORED"
  "typecheck|typecheck ui-mac|MIRRORED"
  "typecheck|typecheck plugin (alpha 自有判据住在上游包里)|MIRRORED"
  "typecheck|typecheck core (alpha 自有判据住在上游包里)|MIRRORED"
  "typecheck|typecheck schema (alpha 自有判据住在上游包里)|MIRRORED"
  "test|G12 evidence controls|MIRRORED"
  "test|verify immutable Code Puppy contract vendor lock|SUPERSET:开发机有兄弟仓 ⇒ 跑的是 provenance 已验档,CI 是降级档(#769)"
  "test|bun test (contracts consumer fixtures)|MIRRORED"
  "test|bun test (ext)|MIRRORED"
  "test|bun test (ui-mac)|MIRRORED"
  "seed-assets|Assert seed/vendored resources present (B7)|MIRRORED"
  "docs-gate|G11 effective architecture decisions|MIRRORED"
  "docs-gate|Relative-link validity in changed Markdown|MIRRORED"
)

# REQ-015 self-heal(2026-07-05):husky 的 prepare 在每次 `bun install` 后把 core.hooksPath
# 重置回 .husky/_(其全量 turbo typecheck 在 ADR-020 冻结偏斜下因 session-ui 恒红)。
# 此处仅在值偏离时重挂 alpha 门,使 .githooks/pre-push(= 本脚本)成为默认 push 门,同时
# 让一次健康的 pre-push 连共享 .git/config 的文件身份都不改。逃生:CODEPUPPY_HOOKS_DISABLE=1。
if [ "${CODEPUPPY_HOOKS_DISABLE:-}" != "1" ]; then
  current_codepuppy_hooks_path="$(git config --local --get core.hooksPath 2>/dev/null || true)"
  if [ "$current_codepuppy_hooks_path" != ".githooks" ]; then
    git config --local core.hooksPath .githooks 2>/dev/null || true
  fi
  unset current_codepuppy_hooks_path
fi

echo "▶ [preflight] bun on PATH == package.json packageManager"
# `#1662`:下面每一步都用 PATH 上的 `bun`。仓库钉 bun 的地方只有一处 —— 根 package.json 的
# `packageManager`;换代后它是 bun@1.4.4,而开发机 PATH 上可能还是旧版(实测 1.3.14),那一次
# 旧版 bun 藏住了一处真红。版本不对时后面十四步的结论全都不可信,所以这里不记 fail 接着跑,
# 而是当场停下。判据:packages/ui-mac/src/main/local-gate-parity.test.ts(PATH 注入一个报别的
# 版本号的假 bun,跑本脚本本体)。
pinned_bun="$(sed -n 's/^[[:space:]]*"packageManager":[[:space:]]*"bun@\([^"]*\)".*/\1/p' package.json | head -1)"
actual_bun="$(bun --version 2>/dev/null || true)"
if [ -z "$pinned_bun" ]; then
  echo "    ✗ package.json 里读不出 \"packageManager\": \"bun@<版本>\" —— 不知道该用哪个 bun,本次运行作废"
  exit 1
fi
if [ "$actual_bun" != "$pinned_bun" ]; then
  echo "    ✗ PATH 上的 bun 是 ${actual_bun:-<没有>}($(command -v bun || echo '不在 PATH 上')),仓库钉的是 bun@${pinned_bun}(package.json packageManager)"
  echo "      版本不对时后面的门会给出不可信的结论(真红被藏住或冒出假红),所以一步都没跑。"
  echo "      修法:把 bun ${pinned_bun} 的 bin 目录放到 PATH 最前面再重跑;本机没有就先装:"
  echo "        curl -fsSL https://bun.sh/install | bash -s \"bun-v${pinned_bun}\""
  exit 1
fi
echo "    ✓ bun ${actual_bun}"
unset pinned_bun actual_bun

# shellcheck source=scripts/docs-gates.sh
source scripts/docs-gates.sh

fail=0
# `#890`:「本次没能比对真源」是**第三种**结局,不是绿也不是红 —— 见第 [10/14] 步。
unverified=0
# `#1289`:「量到了,而且闸响了,但按票面裁决**不拦**」是**第四种**结局。它与 unverified 不是
# 一回事,所以不许共用一个变量:unverified 说的是「这一步这次没验成」,warned 说的是「验成了,
# 结果不好看」。把后者塞进前者会让总结行说出一句假话(「没检查」vs「检查了,超了」)。
warned=0

terminate_probe() {
  local pid="$1" child
  # probe 函数 → bash 脚本 → bun 可以有多层;只沿本次探针的子进程树从叶子收起。
  for child in $(pgrep -P "$pid" 2>/dev/null); do terminate_probe "$child"; done
  pkill -TERM -P "$pid" 2>/dev/null || true
  kill -TERM "$pid" 2>/dev/null || true
}

# [4/14] 的命令表:全量门与 --static 共用这一份。
# REQ-027:flag 必须在 `run` 之后 —— `bun --cwd X run Y` 在 bun 1.3.x 打印 usage 后静默退出 0(不执行脚本)。
# `#2042`:六个包同时跑,每包输出各写一个文件,全部结束后按下面的固定顺序整块打印(日志不交错),失败的包逐个点名,
# 任一包红 ⇒ 返回 1。六个包互不写同一个 tsbuildinfo(只有 core 用 -b,写在它自己的 node_modules/.ts-dist)。
# 内存:2026-12-21 实测(Apple M4,bun 1.4.4)单包峰值 RSS ui-mac 1.8G / ext 1.1G / core 0.9G / plugin 0.4G /
# schema 0.2G / contracts-consumer 0.1G;六个同时跑,进程树 RSS 采样的总峰值约 3.5G,在 [5/14] 测试 worker 起来之前就已退出。
# 同一台机满载下(load ~16)墙钟:串行约 5.7s → 并行约 4.2s(编译器自己也多线程,收益有限但不为零)。
# 作业在**主 shell** 里起、在主 shell 里 `wait`(`#2042` R1):TERM/INT 只发给顶层 PID(`bin/check` 是 exec,同一个 PID)时,
# 主 shell 正等着的若是一个前台子 shell,trap 要等那个子 shell 结束才执行 —— 六个作业就成了孤儿。`wait` 内建会被已设 trap 的
# 信号打断,handler 立即沿子进程树收掉作业(非交互 bash 的后台作业忽略 SIGINT,不收就留下孤儿 tsc)、删输出目录,
# 再以同一信号结束本进程,调用方照常按中断退出。INT/TERM trap 只在等待期间挂:脚本级 trap 会让其他前台步骤
# (例如几分钟的测试)收到 TERM 后也拖到那一步跑完才退。正常结束与任何退出路径下的 EXIT trap 都走同一个 typecheck_reap。
typecheck_pids=()
typecheck_out=""
typecheck_labels=()
typecheck_reap() { # 幂等:终止仍在跑的作业、收尸、删输出目录
  local pid
  for pid in ${typecheck_pids[@]+"${typecheck_pids[@]}"}; do terminate_probe "$pid"; done
  for pid in ${typecheck_pids[@]+"${typecheck_pids[@]}"}; do wait "$pid" 2>/dev/null; done
  typecheck_pids=()
  if [ -n "$typecheck_out" ]; then rm -rf "$typecheck_out"; fi
  typecheck_out=""
}
# 全量门的 cleanup 与 static_check 会换掉这个 EXIT trap;它们各自先调 typecheck_reap。
trap typecheck_reap EXIT
typecheck_job() { # <标签> <命令…>:后台跑,输出写 $typecheck_out/<序号>.log,退出码与耗时写 $typecheck_out/<序号>.rc
  local n="${#typecheck_labels[@]}"
  typecheck_labels+=("$1")
  shift
  ( t0="$(static_now)"; rc=0; "$@" >"$typecheck_out/$n.log" 2>&1 || rc=$?; echo "$rc $(static_since "$t0")" >"$typecheck_out/$n.rc" ) &
  typecheck_pids+=("$!")
}
typecheck_packages() {
  local i rc secs saved_traps failed=()
  typecheck_reap
  typecheck_out="$(mktemp -d "${TMPDIR:-/tmp}/codepuppy-typecheck.XXXXXX")" || return 1
  typecheck_labels=()
  saved_traps="$(trap -p INT TERM)"
  trap 'typecheck_reap; trap - INT; kill -INT $$' INT
  trap 'typecheck_reap; trap - TERM; kill -TERM $$' TERM
  typecheck_job contracts-consumer bun run --cwd packages/codepuppy-contracts-consumer typecheck
  typecheck_job ext bun run --cwd packages/ext typecheck
  typecheck_job ui-mac bun run --cwd packages/ui-mac typecheck
  typecheck_job plugin bun run --cwd packages/plugin typecheck
  typecheck_job core bun run --cwd packages/core typecheck
  typecheck_job schema bun run --cwd packages/schema typecheck
  wait "${typecheck_pids[@]}"
  typecheck_pids=() # 已全部退出;清掉,免得之后按可能被复用的 PID 去终止别的进程
  trap - INT TERM
  eval "$saved_traps"
  for i in "${!typecheck_labels[@]}"; do
    rc=1 secs="?" # 作业没留下退出码 ⇒ 按红算,不当成通过
    [ -f "$typecheck_out/$i.rc" ] && read -r rc secs <"$typecheck_out/$i.rc"
    echo "  ── typecheck ${typecheck_labels[$i]} (exit ${rc}, ${secs}s)"
    cat "$typecheck_out/$i.log" 2>/dev/null
    [ "$rc" = 0 ] || failed+=("${typecheck_labels[$i]}")
  done
  typecheck_reap
  if [ "${#failed[@]}" -gt 0 ]; then
    echo "    ✗ typecheck 红的包:${failed[*]}(诊断在上面各自那一段)"
    return 1
  fi
}

# [14/14] 的三档退出码(说明见该步):0 在基准内 / 2 闸响了不拦(记 warned)/ 其余 = 登记簿或度量作废。
module_size_gate() {
  local rc=0
  bash scripts/assert-module-size.sh || rc=$?
  case "$rc" in
  0) echo "    ✓ 模块体积:棘轮全部在基线内,本分支改动里没有超阈值的文件" ;;
  2) warned=1 ;; # 脚本自己点名了;不拦 push,但总结行不许再说「全绿」
  *) echo "    ✗ 模块体积登记簿/度量作废 —— 登记的路径不存在、行格式非法、数不出行数,或**登记只做了一半**(抬了 tree 行却没改树下那个 file 行,#1435)。逐条点名在上面"; return 1 ;;
  esac
}

# ── `bin/check --static`(owner 2026-12-09「三条都做，现在就做」)────────────────────────────
# lane 交回前、整合器每合一路后跑的快门:只跑确定性、离线、不起引擎、不开浏览器的那几步(命令与全量门同一份),
# 外加跨包普查测试。0.3.6 集成期 9 处逃逸里有 5 处它在 lane 上就能拦下:守卫在测试选择器之外;权威登记簿
# (ext 里,管全仓测试标题)、执行文件读点登记(ui-mac 里,管 ext/core 源码)与旧名扫描(ui-mac 里,管全仓第一方路径)
# 住在一个包里、管的是别的包,按包挑测试的 lane 恰好漏掉它们。
# 不跑 affected-tests、不跑 [9]/[10]/[11]/[13] 探针、不 fetch(守卫比对本地 origin/alpha 与 origin/dev)。
# 每步打印耗时,末尾一张汇总;任何一步红 ⇒ 非零退出并点名。全量门(无参数 / --full)不受本段影响。
STATIC_CENSUS_EXT=(src/policy/authority-registry.test.ts)
STATIC_CENSUS_UI_MAC=(src/main/execution-file-sites.test.ts src/main/old-name-scan.test.ts src/main/north-star-guard.test.ts)
census_tests() {
  local rc=0
  bash scripts/bun-test-floor.sh "${#STATIC_CENSUS_EXT[@]}" packages/ext "${STATIC_CENSUS_EXT[@]}" || rc=1
  bash scripts/bun-test-floor.sh "${#STATIC_CENSUS_UI_MAC[@]}" packages/ui-mac --parallel "${STATIC_CENSUS_UI_MAC[@]}" || rc=1
  return "$rc"
}
static_now() { perl -MTime::HiRes=time -e 'printf "%.2f", time'; }
static_since() { perl -e 'printf "%.1f", $ARGV[1] - $ARGV[0]' "$1" "$(static_now)"; }
static_summary=()
# <标记> <秒> <标签>:记进末尾汇总;✗ ⇒ fail=1。
static_record() {
  [ "$1" = ✓ ] || fail=1
  echo "    $1 ${2}s"
  static_summary+=("$(printf '%s %6ss  %s' "$1" "$2" "$3")")
}
# <标签> <命令…>:打印标签、跑命令、按退出码与耗时记一行。
static_step() {
  local label="$1" t0 rc=0
  shift
  echo "▶ $label"
  t0="$(static_now)"
  "$@" || rc=$?
  if [ "$rc" -eq 0 ]; then static_record ✓ "$(static_since "$t0")" "$label"; else static_record ✗ "$(static_since "$t0")" "$label"; fi
}
static_check() {
  local started census_label census_rc=0 census_secs
  started="$(static_now)"
  # 普查测试是最慢的一段(north-star-guard.test.ts 起几十个临时 git 仓,单文件约 17s),与下面的串行步重叠跑;
  # 输出写进临时文件,在汇合处整块打印,耗时记的是它自己的墙钟。中途退出时沿子进程树收掉它。
  census_label="[static] cross-package census tests (authority registry, execution file sites, old names, north-star guard)"
  # 退出时 trap 还要用它们 ⇒ 全局变量(函数的 local 到那时已经没了)。
  static_census_log="$(mktemp)"
  ( t0="$(static_now)"; rc=0; census_tests || rc=$?; static_since "$t0" >"$static_census_log.secs"; exit "$rc" ) >"$static_census_log" 2>&1 &
  static_census_pid=$!
  trap 'typecheck_reap; terminate_probe "$static_census_pid"; wait "$static_census_pid" 2>/dev/null; rm -f "$static_census_log" "$static_census_log.secs"' EXIT
  static_step "[1/14] north-star guard (zero upstream edits; local origin refs, no fetch)" bash scripts/north-star-guard.sh --no-fetch
  static_step "[native] desktop architecture G1-G4" bun scripts/native-architecture/check.ts
  static_step "[isolation] tests that load the engine's data folder run behind the isolation preload" bun scripts/test-isolation/check-packages.ts
  static_step "[3/14] no literal NUL bytes in version-controlled files" docs_gate_nul
  static_step "[4/14] typecheck (contracts-consumer + ext + ui-mac + plugin + core + schema)" typecheck_packages
  static_step "[5/14] contract vendor lock (contracts-consumer check:vendor)" bun run --cwd packages/codepuppy-contracts-consumer check:vendor
  static_step "[6/14] frontend design-system gate" bun scripts/assert-frontend-design-system.ts
  static_step "[7/14] seed assets present" bash scripts/assert-seed-assets.sh
  static_step "[G11] effective architecture decisions" docs_gate_adr
  static_step "[8/14] docs gate (relative-link validity in changed Markdown)" docs_gate_links
  static_step "[12/14] context-injection inventory --check" bun packages/ext/scripts/context-injection-inventory.ts --check
  static_step "[14/14] module size ratchet" module_size_gate
  echo "▶ $census_label(与上面各步同时跑)"
  wait "$static_census_pid" || census_rc=$?
  cat "$static_census_log"
  census_secs="$(cat "$static_census_log.secs" 2>/dev/null)"
  if [ "$census_rc" -eq 0 ]; then static_record ✓ "${census_secs:-?}" "$census_label"; else static_record ✗ "${census_secs:-?}" "$census_label"; fi
  echo
  echo "── bin/check --static: $(static_since "$started")s ──"
  printf '   %s\n' "${static_summary[@]}"
  if [ "$fail" -ne 0 ]; then
    echo "❌ static check failed — 上面标 ✗ 的步骤红了。"
    return 1
  fi
  if [ "$warned" -ne 0 ]; then
    echo "⚠️  static check passed, but [14/14] 闸响了(模块体积超基线/超阈值,逐条点名在上面)。"
  else
    echo "✅ static check green — 这不是 PR 门:affected-tests 与探针没有跑。"
  fi
}
if [ "$static" -eq 1 ]; then
  static_check
  exit $?
fi

# 串行 [1]–[3]:短静态守卫按顺序打印诊断,在昂贵的编译/测试前给出树与输入的结论。
echo "▶ [1/14] north-star guard (zero upstream edits)"
# `#889`:守卫本体住在 scripts/north-star-guard.sh —— 内联时它一个判据都没有(断言 shell
# 源码文本按本仓定义是假闸门:守卫被整段注释掉时那种断言照样绿)。真判据 =
# packages/ui-mac/src/main/north-star-guard.test.ts,它起真 git 仓、造真的上游改动、跑
# **那个脚本本体**,断言它真的点名了那个文件。UPSTREAM_PATHS 与 ADR-033 收编白名单也随之
# 搬过去,与 codepuppy-ci.yml 两处逐条相同仍由 local-gate-parity.test.ts 判(`#637`)。
if bash scripts/north-star-guard.sh; then
  echo "    ✓ zero upstream package edits"
else
  fail=1
fi

echo "▶ [native] desktop architecture G1-G4"
bun scripts/native-architecture/check.ts || fail=1

echo "▶ [isolation] tests that load the engine's data folder run behind the isolation preload"
bun scripts/test-isolation/check-packages.ts || fail=1

# [2/14] 已退役:冻结前端的 pin + 补丁 round-trip 随 ADR-056(#1911)删除;编号保留,文档与测试的引用不漂移。
echo "▶ [3/14] no literal NUL bytes in version-controlled files"
# #760:字面 NUL 不会让运行时出错,它坏的是**验证手段** —— BSD grep / rg / file(1) 看到 NUL 就把
# 整个文件判成二进制并静默返回空,于是「我 grep 过了,没有」变成假话。本仓 CLAUDE.md 要求
# 「大文件 Edit 后 grep + git show 双验」,而在这些文件上 grep 会安静地说「没有」。
# 已实证四次(#737 枚举被修正两次、#704 一轮两个实例、建 #760 时命令又混进一个、
# alpha-web#109 差点据零命中断定「测试被删了」)。枚举对新成员默认放行,所以这里立的是咽喉。
# 函数体在 scripts/docs-gates.sh —— 与 bin/check-light 共用同一份,不各抄一遍。
docs_gate_nul || fail=1

# [4] 自身六包并行(`#2042`,峰值内存见 typecheck_packages),整步仍排在测试之前:全部编译器退出后再让测试 worker 占用机器。
echo "▶ [4/14] typecheck (alpha packages: contracts-consumer + ext + ui-mac + plugin + core + schema)"
# 命令表在上面的 typecheck_packages(与 --static 共用)。
# `#1134`:opencode 也在这里。它是上游包,但 alpha 自有的判据文件(ADR-043 谓词:不在 origin/dev
# 里 ∧ 自报家门)住在它的 test/ 下,而该包的 tsconfig **不排除** *.test.ts / *.cases.ts ⇒ 那些文件
# 是被 typecheck 的;此前没有任何门跑这个包的 typecheck,于是 15 条真红在 alpha 上活了一整天,
# 还让别的 lane 误以为是自己引入的。口径与实测见 docs/architecture/quality-gate-environments.md §3.11。
# `#1222`:同一形态又发生在 core(与 schema 一起补进来)。`packages/sdk/js` **刻意不加** ——
# 实测它的 tsconfig 是 `"include": ["src"]`,alpha 自有的 test/ 结构性不在 program 里,
# 加进来是安慰剂闸;缺口具名留在 `#1222`。
# `#1664`:OpenCode 2 没有 packages/opencode,它的位置换成 packages/plugin —— ext 与 ui-mac 编译依赖
# `@opencode/plugin`,接口冻结 I6 把一个 Code Puppy 自有的契约模块放在它的 src/ 下;往那个文件注入
# 已知类型错误,该包 typecheck 当场红(TS2322),不是安慰剂。
if typecheck_packages; then
  echo "    ✓ typecheck"
else
  echo "    ✗ typecheck failed"; fail=1
fi

echo "▶ [5/14] contract lock + unit tests (contracts-consumer + ext + ui-mac)"
# REQ-062:ext 测试入门 —— 其中 prompt-rebrand drift 锁逐条断言转写子串仍在上游底座原文,
# 上游 sync 改写底座即红(ADR-015 合并验证的机械化)。
#
# `#777`:三条测试从裸 `bun test` 换成 scripts/bun-test-floor.sh —— 与 CI 同一条命令、
# 同一个下界。裸 `bun test` 对「文件被清空 / 用例被条件注册成零条 / 指定文件不存在」都会
# 打印 `Ran 0 tests` 并**退出 0**(`#647` 已实测)。CI 早在 #647 就修掉了这个假绿,
# 而本地这道门原样留着 —— 于是「本地绿」在闸门被清空时也成立。
# `#1086`:ui-mac 全量带 base fail-set 棘轮 —— scripts/known-fails.tsv(静态、人手维护、
# 逐测试点名)里的已知红放行,**清单外的红拦住并点名**,无法逐测试归因的失败一律拦住
# (判官 = scripts/known-fails-compare.py;junit 为权威、console 双轴交叉,轴打架即测量作废)。
# 此前这里对「基线既有红」一票否决 ⇒ 每条 lane 只能手工重导基线,不导的默认动作是
# `--no-verify`(一次关掉全部十道门,#754 演过)。与 CI 的 `bun test (ui-mac)` 同一条命令、
# 同一份清单。注意清单只罩这一条全量。
# 并行(owner 2026-11-23:门控不许单核;实测 2026-11-23,bun 1.3.14,10 核):`bun test --parallel[=N]` = worker 进程、
# 隐含 --isolate,汇总行/junit/条数判据与串行同形(bun-test-floor.sh 原样适用)。
#   · contracts-consumer:--parallel(默认核数),65 条不变,7s → 4s。
#   · ui-mac:scripts/bun-test-ui-mac.sh 分三组 —— 非引擎 `--parallel`、浏览器独立 Vite 缓存 `--parallel=5`、
#     真引擎独占测试组时段 `--parallel=3`(各自过 bun-test-floor.sh 的下界与已知红棘轮)。真引擎用例与别的测试组
#     抢 CPU 会超时变红(实测:10 worker 多出 7 行红;5 worker 在负载 ~14 的整门里仍红 4 个真引擎文件)。
#   · ext 普通组**保持串行**:src/policy 下 10 个测试文件共享 policy-host.cases.ts(顶层 await 加载引擎、
#     设计上跨文件共享同一模块实例),在 --isolate 下导入方先于它初始化完成,报
#     `Cannot access 'E' before initialization`(单文件 `bun test --isolate` 同样复现)。共享的是模块,不是环境:
#     每个用它的文件在自己的用例前装上宿主的 HOME / XDG 与启动文档、用例后还原,所以按任何文件顺序都互不干扰。
#     不导入该宿主的预期红例另组 --parallel=3,按上游文件和 shell 行为拆开等待。
#   · runner 之间(`#2042`):.gate-tests 的 "parallel": 3 让至多三个 runner 同时跑 —— 单核的 ext 与最长的 ui-mac/src 先起,
#     各快包在第三格依次跑、与它们重叠;
#     ui-mac 真引擎组与打包门仍独占 —— 由 scripts/bun-test-ui-mac.sh 的 runner 读写锁等兄弟与探针结束后才开跑。
#   CI 的同名步骤(codepuppy-ci.yml,已停用)仍是串行命令,故这些步骤的档位不变(MIRRORED = 同一脚本、同一下界、同一已知红清单)。
# 选择与层校验只在共享工具;runner 保留包内分组与每层 JUnit 报告。
unit_tests() {
  local rc=0
  # 串行先验 vendor 的不可变来源,再跑依赖该快照的测试,使 provenance 失守先于其衍生红例显示。
  bun run --cwd packages/codepuppy-contracts-consumer check:vendor || rc=1
  if [ "$full" -eq 1 ]; then
    affected-tests run --full || rc=1
  else
    affected-tests run || rc=1
  fi
  return $rc
}
# 每次 bun 调用的 junit 都写进 $GATE_REPORT_DIR;gate 没设(本地手跑)就用一个临时目录。
temporary_reports=0
if [ -z "${GATE_REPORT_DIR:-}" ]; then
  GATE_REPORT_DIR="$(mktemp -d)"
  temporary_reports=1
fi
export GATE_REPORT_DIR
probe_pids=()
cleanup() {
  # 非交互 bash 的后台作业忽略 SIGINT;父进程退出时显式终止每个探针及其直接子进程。
  typecheck_reap
  for pid in ${probe_pids[@]+"${probe_pids[@]}"}; do
    terminate_probe "$pid"
    wait "$pid" 2>/dev/null || true
  done
  if [ "$temporary_reports" -eq 1 ]; then
    rm -f "$GATE_REPORT_DIR"/*
    rm -rf "$GATE_REPORT_DIR/.active-runners" # runner 间的读写锁(scripts/bun-test-ui-mac.sh,#2042)
    rmdir "$GATE_REPORT_DIR"
  fi
}
trap cleanup EXIT
# [9]/[10]/[11]/[13] 不读测试报告,在独立子进程中与 [5] 重叠;输出留到汇合处逐步整块打印。
probe_9() {
  local fail=0 unverified=0
  echo "▶ [9/14] worktree bootstrap 能力(新建 worktree 自己就能跑出可信 typecheck)(#916)"
  # 这一步在 codepuppy-ci 里**没有对应**,所以它不进 CI_STEPS(那张表是 CI 步骤的对照表)——
  # 与第 [10/14] 步同为「只能落在本地」的门,但理由不同:CI 的每个 job 都是一次全新
  # `actions/checkout` + `bun install`,**结构上不存在 worktree**;这道门守的是本机多 lane
  # 并行时的那条能力。缺了它的世界长这样(`#916` 票面记录的实证):worktree 里拿不到真
  # typecheck ⇒ 每条 lane 为了下结论都得去动**共享**主 checkout ⇒ 谁先跑谁量到别人的树。
  # 那正是 2026-08-02 把一道**真闸门**误诊成「1/5 间歇性 flaky」的同一形态。
  #
  # 判据本体在 scripts/assert-worktree-bootstrap.sh —— 它**不**断言「脚本在」「软链在」
  # 「文件里写着 bun install」(按本仓定义那是假闸门),而是真建 worktree、真跑 typecheck,
  # 并且**先证明没 bootstrap 的树确实会红**,再用同一个探针判 bootstrap 过的树绿。
  # 代价:本机空闲实测 211s(2026-11-25,I-08 去掉嵌套自跑与第二遍围栏测试之前 241s;大头是两次 process-fence-wiring:反向 ~55s、新树里冷跑 ~84s);满载的 PR 门里 282s(I-08 之前),所以 PR 门只在
  # 本分支碰到它的输入时跑(I-06)。
  # 退出码三档(与第 [10/14] 步同形):0 已验证 / 1 真失守拦住 / 2 本次未验证不拦。
  # 第 2 档的理由(owner 裁决,`#916` R2):`bun install` **依赖网络**(实测:已装好的树指向
  # 不可达 registry 也会 `failed to resolve` / exit 1),而这一步在每次碰到它输入的 push 上都跑 ⇒ 不给豁免的话
  # 网络一抖就拦住 push,理由与本次改动无关 ⇒ 人会 `--no-verify` ⇒ **十道门一起关掉**。
  # 豁免不许变成万能挡箭牌:判别依据是**独立探一次 registry 可达性**(不解析 bun 的报错措辞),
  # 拿不准一律倒向「拦住」;而且脚本自己有两条判据钉着它 —— 非网络失败必须仍判 real(`[5/6]`)、
  # 判别依据必须双向可分且网络档不报绿(`[6/6]`)。
  # PR 门只在本分支碰到它的输入时跑(I-06,输入表与理由见脚本开头的 WORKTREE_BOOTSTRAP_INPUTS);`--full` 总跑。
  if [ "$bootstrap_probe" -eq 0 ]; then
    echo "    · PR 门:本分支没碰 bootstrap 的输入(依赖清单的非版本号改动、锁、模块解析配置、bootstrap 与判据脚本、围栏 addon 探针)—— 本步由 --full(夜间)跑"
  else
    bash scripts/assert-worktree-bootstrap.sh
    worktree_bootstrap_rc=$?
    case "$worktree_bootstrap_rc" in
    0) echo "    ✓ worktree bootstrap" ;;
    2) unverified=1 ;;  # 脚本自己打了「未验证」;不拦 push,但下面的总结行不许再说「全绿」
    *) echo "    ✗ worktree bootstrap 失守 —— 新建 worktree 仍然只能去共享主 checkout 才能跑真 typecheck"; fail=1 ;;
    esac
    unset worktree_bootstrap_rc
  fi
  [ "$fail" -eq 0 ] || return 1
  [ "$unverified" -eq 0 ] || return 2
}

probe_10() {
  local fail=0 unverified=0
  echo "▶ [10/14] required contexts vs GitHub 分支保护真源 (#890)"
  # 这一步在 codepuppy-ci 里**没有对应**,所以它不进 CI_STEPS(那张表是 CI 步骤的对照表)。
  # 理由:读分支保护要带令牌,而 codepuppy-ci 触发在 `pull_request` —— fork PR 结构上拿不到
  # secrets。有鉴权的地方是这台机器,所以这道门只能落在本地。与测试并行,网络往返不占测试 worker。
  bash scripts/assert-required-contexts.sh
  required_contexts_rc=$?
  case "$required_contexts_rc" in
  0) ;; # 脚本自己打了 ✓
  2)
    # 未比对:没装 gh / 没登录 / 令牌无权 / 网络不通。刻意**不**判红 —— 这台机器到
    # api.github.com 走的代理会间歇失败,让它拦 push 只会逼出 `--no-verify`,那会连带关掉
    # 上面七道真闸门(本仓已经栽过这个形态)。代价是下面的总结行不许再说「全绿」。
    unverified=1
    ;;
  *) fail=1 ;;
  esac
  unset required_contexts_rc
  [ "$fail" -eq 0 ] || return 1
  [ "$unverified" -eq 0 ] || return 2
}

probe_11() {
  local fail=0 unverified=0
  echo "▶ [11/14] BYOK 目录 id 上游还在不在 (#1281)"
  # 这一步在 codepuppy-ci 里**没有对应**(要 provider key,而 CI 结构上没有),与第 [9]/[10] 步同为
  # 「只能落在本地」的门,故不进 CI_STEPS。
  #
  # 它守的是 2026-09-07 靠**人肉网查**才发现的那件事:目录里的 `kimi-k2` 上游 2026-05-25 就停用了、
  # `moonshot-v1-128k` 2026-08-31 退役、调用返回 404,而它们躺在已发布的 0.1.11 里。带 Moonshot key
  # 的用户选中它拿到的不是「输出短一点」,是这个模型对他完全用不了 —— 而没有任何东西会发现,
  # 因为我们从不问上游「这个 id 你还认吗」。
  #
  # 退出码三档(与第 [9]/[10] 步同形):0 已验证 / 1 真失守拦住 / 2 本次未验证不拦。
  # 判据本体在 packages/ui-mac/scripts/verify-byok-catalog.ts,那里记着两条「宁可判未验证也不判红」
  # 的规则(非 2xx、响应形状不认识)与一条内建正样本自检(合成 id 必须判不在册)。
  # **部分验证是常态**(不可能持有全部五家 key),它按 **2 档**退出而不是 0 —— 目录 8 个 id 本机
  # 只验得了 2 个,若按 0 退出,末行会打「✅ all local gates green」,而那句话会把「没检查」读成
  # 「检查过了」:那正是 `#890` 立三档结局要消灭的形态,也正是 kimi-k2 在目录里躺了三个多月
  # 没人发现的形态。未验证的 provider 与其每个 id 逐条点名(不点名 = 安慰剂闸,`#92` 栽过一次)。
  bun packages/ui-mac/scripts/verify-byok-catalog.ts
  byok_catalog_rc=$?
  case "$byok_catalog_rc" in
  0) echo "    ✓ 有 key 的 provider,目录 id 全部在上游在册清单中" ;;
  2) unverified=1 ;;  # 有 provider 没验成(常态);脚本自己打了「这不是绿」
  *) echo "    ✗ BYOK 目录失守 —— 上面点名的 id 上游已经没有了,用户选中即报错(处置见 #1281)"; fail=1 ;;
  esac
  unset byok_catalog_rc
  [ "$fail" -eq 0 ] || return 1
  [ "$unverified" -eq 0 ] || return 2
}

probe_13() {
  local fail=0 unverified=0
  echo "▶ [13/14] north-star 漂移度量(收编面 / 上游漂移 / merge-base 年龄,#1288)"
  # 这一步在 codepuppy-ci 里**没有对应**(它不判任何东西,不该占一个 required context),与第
  # [9]/[10]/[11]/[12] 步同为「只落在本地」的那一类,故不进 CI_STEPS。
  #
  # 它补的是第 [1/14] 步结构上答不了的两个问题。守卫的基准是 `origin/alpha`(`#889` 的既定裁决,
  # 本步**不动**它),于是它只回答「**这个 PR 自己**有没有新增偏离」;而
  #   · 收编白名单里的每一条,守卫都按设计**放行** ⇒ 白名单背后那堆行数对它永远不可见;
  #   · 「上一次跟上游对齐是多久以前」它连问都没问过。
  # 后果是那种「每次只多一点点」的债:偏离一点一点长大,而没有任何一次 push 提示过。账在某一次
  # sync 时一次性付 —— 2026-08 那次积到四周 / 375 个提交,冲突面直接变成一张大票(`#1248`)。
  #
  # **只量,不拦**(先量后闸,`#1288` out of scope 明写不新设阈值闸)。退出码两档 + 一档坏:
  # 0 三个量都量到 / 2 上游镜像取不到 ⇒ **未测量**(不是 0,更不是「零漂移」)/ 1 脚本自己坏了。
  # 辖区与白名单长度由 `north-star-guard.sh --print-jurisdiction` 给出 —— 本步一个字都不解释,
  # 抄一份就是 `#637` 那个已经咬过我们一次的形状。
  # 判据本体:packages/ui-mac/src/main/north-star-drift-metrics.test.ts(起真 git 仓、造已知的
  # 漂移与已知的年龄,断言三个量各自**跟着树变**;每个量各带一个杀「印写死的数」的控制组)。
  bash scripts/north-star-drift-metrics.sh
  drift_metrics_rc=$?
  case "$drift_metrics_rc" in
  0) ;; # 脚本自己把三个量打出来了
  2) unverified=1 ;; # 脚本自己打了「未测量」;不拦 push,但总结行不许再说「全绿」
  *) echo "    ✗ 漂移度量作废 —— 守卫辖区读不出来或 git diff 算不出来(见上);这不是「零漂移」"; fail=1 ;;
  esac
  unset drift_metrics_rc
  [ "$fail" -eq 0 ] || return 1
  [ "$unverified" -eq 0 ] || return 2
}

probe_steps=(9 10 11 13)
for probe in "${probe_steps[@]}"; do
  "probe_$probe" > "$GATE_REPORT_DIR/probe-$probe.log" 2>&1 &
  probe_pids+=("$!")
done
# runner 可等这些探针结束;退出码仍由本进程的 wait 收取,不丢失失败/未验证状态。
export CODEPUPPY_TEST_PROBE_PIDS="${probe_pids[*]}"

if unit_tests; then
  echo "    ✓ tests"
else
  echo "    ✗ tests failed"; fail=1
fi

echo "▶ [6/14] frontend design-system gate (ADR-056 §3 / ADR-057 决定 4)"
# 原 [6/14]「assert gate files」已退役(INT-test-suite-health I-13),本位由前端设计系统门接用。
# 这一步在 codepuppy-ci 里**没有对应**,故不进 CI_STEPS。判据:TypeScript AST 查 renderer 生产源码里的原生控件、
# 冒充组件的 role、原生 title、内联颜色;CSS 声明级查颜色字面量与 --a-* 重声明;静态/动态 import 查四层单向图。
# 新五层(design-system/stores/services/features/shell)零容忍,存量路径按 scripts/frontend-design-ratchet.tsv
# 双向棘轮(多了红,少了而没降登记也红)。行为判据:packages/ui-mac/src/renderer/design-system/ratchet-gate.test.ts。
if bun scripts/assert-frontend-design-system.ts; then
  :
else
  echo "    ✗ frontend design-system gate failed"; fail=1
fi

# 串行 [7]/[8]/[12]/[14]:短静态检查与库存输出顺序打印;后台探针仍在运行,不占测试 worker。
echo "▶ [7/14] seed assets present (B7)"
if bash scripts/assert-seed-assets.sh; then
  echo "    ✓ seed assets"
else
  echo "    ✗ seed assets missing"; fail=1
fi

echo "▶ [8/14] docs gate (relative-link validity in changed Markdown)"
# CI 只查**这次改动过的** Markdown(detect job 收集)。本地口径同构:相对 origin/alpha 的
# 提交 delta ∪ 未提交工作树改动,再滤成 *.md。一个都没有 ⇒ 与 CI 一样是 no-op。
docs_gate_adr || fail=1
docs_gate_links || fail=1

echo "▶ [12/14] alpha 注入模型上下文的库存(REQ-157 #1284/#1296/#1299:ext 四处 + ui-mac 两份 instruction 文件 + ui-mac 三个 agent 的 prompt/description,每段实测字节 / 上限,与快照逐字节比对)"
# 这一步在 codepuppy-ci 里**没有对应的独立步**(判据本身 —— 快照测试与咽喉测试 —— 已在 `bun test (ext)`
# 与 `bun test (ui-mac)` 里跑,那两步是 MIRRORED 的),所以它不进 CI_STEPS。它存在的理由是 AC3 的后半句
# 「并随本地闸打印」:把「Code Puppy 今天往每次对话里塞了什么、各多大、上限多少」打在每次 push 前的屏幕上,
# 让「每加一段说明都在无声地吃掉用户的对话长度」这件事**有人看得见**。
#
# 库存是**一份**:packages/ext 的四处(`#1295`)、ui-mac 主进程经 cfg.instructions 写的
# codepuppy-identity.md(4 种能力形状各一行)/ codepuppy-behavior.md(`#1296`),以及 ui-mac 经 cfg.agent.* 写的
# 三个 alpha agent 的 prompt / description(`#1299`)—— 登记簿直接 import ui-mac 那三个零依赖的内容模块,
# ui-mac 侧的咽喉是一道、罩整份 config:packages/ui-mac/src/main/config-injection-throat.test.ts(`#1305`)。
#
# 两种红,都不是「跑过了都绿」能盖住的:① 登记簿在 import 时就抛(某片段超过声明上限,
# ContextBudgetError,消息里有 id / 实测 / 上限)—— 库存打不出来,退出码非零;② 库存与仓内快照
# 不一致(改了片段 / 上限而没重生快照)—— 打出逐行 diff,exit 1。已知的坏两种都实测过会红
# (`#1284` / `#1296` PR 正文;后者含 behavior 撑过 8 KiB 与生产多加一行 addInstruction 两个变异)。
# 判据本体:packages/ext/src/context-injection.ts 与它的 .test.ts;
# 快照:packages/ext/src/context-injection-inventory.snapshot.txt;重生:同一脚本加 --write。
if bun packages/ext/scripts/context-injection-inventory.ts --check; then
  echo "    ✓ context injection inventory matches snapshot"
else
  echo "    ✗ context injection inventory 失守 —— 某段 alpha 注入超过上限,或改了片段没重生快照(见上)"; fail=1
fi

echo "▶ [14/14] 模块体积棘轮 + 阈值告警 (#1289)"
# 这一步在 codepuppy-ci 里**没有对应**(它按裁决不拦,做成 required context 只会是一格永远绿的
# 装饰),故不进 CI_STEPS。
#
# 缺陷:2026-09-08 实测 packages/ui-mac/src/main 非测试 TS **53,539 行**,其中
# ext-install-planner.ts **3,525**、ext-transaction.ts **2,825** —— 而没有任何东西会在它们继续
# 变大时说一句话。这种债每次只多一点点,等到必须拆的时候,拆的成本已经比当初拦住它贵很多倍。
#
# 两半:① 棘轮 —— scripts/module-size-ratchet.tsv 点名的文件/目录只许降不许升(目录那一行是
# 关键:只钉单文件的话,把行搬进新文件就能全绿);② 阈值告警 —— 本分支新增/修改的非测试
# .ts/.tsx 超过 800 行(codex harness 口径)就点名,要求票面写理由。
#
# **不硬红**(`#1289` out of scope 明写)。今天全仓有 27 个非测试文件超过 800 行,做成硬红等于
# 开局恒红,而本仓已经演过一遍那个结局(`#754`:门红 ⇒ `--no-verify` ⇒ 十几道门一起关掉)。
# 棘轮的约束力不在退出码,在**登记簿是静态的**:没有 --update、没有运行时写回,抬高基线只能
# 发生在人手写的 diff 里(与 scripts/known-fails.tsv 同一条纪律)。
# 退出码:0 都在基线内 / 2 闸响了(不拦,但总结行换话)/ 1 登记簿或度量自己坏了 —— 含 `#1435` 的
# **登记只做了一半**:抬了 tree 行却没改树下那个 file 行(`#1381` 就这么漏了三个月)。
# 判据本体:packages/ui-mac/src/main/module-size-ratchet.test.ts(反向用例:把登记文件加长到
# 超基线,闸必须响并点名;每条都带控制组证明夹具测得出已知的坏)。
module_size_gate || fail=1

# 汇总必须等所有后台探针结束:任何真实失败仍拦门,未验证仍进入第三档,没有静默丢掉的状态。
for i in "${!probe_steps[@]}"; do
  probe_rc=0
  wait "${probe_pids[$i]}" || probe_rc=$?
  cat "$GATE_REPORT_DIR/probe-${probe_steps[$i]}.log"
  case "$probe_rc" in
    0) ;;
    2) unverified=1 ;;
    *) fail=1 ;;
  esac
done
probe_pids=()

# ── 覆盖自陈(`#777`)──────────────────────────────────────────────────────────
# 「和 CI 1:1」以前是散文。现在这张表由脚本自己打出来,并由
# packages/ui-mac/src/main/local-gate-parity.test.ts 反向核对(CI 加了步而这里没登记即红)。
echo
echo "── 本脚本对 codepuppy-ci 的覆盖(${#CI_STEPS[@]}/${#CI_STEPS[@]} 个代码步)──────────────────────"
for row in "${CI_STEPS[@]}"; do
  printf '   %-14s %-58s %s\n' "${row%%|*}" "$(echo "$row" | cut -d'|' -f2)" "${row##*|}"
done
echo "   注:MIRRORED = 同一条命令;SUPERSET = 本地还多验了;DEGRADED = 降级,理由在同一行。"

echo
if [ "$fail" -ne 0 ]; then
  echo "❌ local gates failed — fix before pushing (codepuppy-ci would fail the same way)."
elif [ "$unverified" -ne 0 ] || [ "$warned" -ne 0 ]; then
  # `#890`:门都绿了,但**有一步这次没验成**(第 [9/14] 的 registry 不可达,或第 [10/14] 的
  # 分支保护真源读不到)。说「全绿」会把
  # 「没检查」读成「检查过了」—— 那正是这道门要消掉的形态,所以这里换一句话。
  echo "⚠️  local gates passed, but **有一步这次没验成**(见上面标了「未验证 / 未比对」的那一步)。"
  echo "    可以 push;但本次运行不构成那一步的证据 —— 第 [9/14] 未验证 = worktree bootstrap 能力"
  echo "    这次没被验证(registry 不可达);第 [10/14] 未比对 = 仓内记录与 alpha 分支保护是否一致没读到真源;"
  echo "    第 [11/14] 未验证 = 有 BYOK provider 没 key,它那几个目录 id 上游还在不在这次没问到(逐条点名在上面)。"
  echo "    第 [13/14] 未测量 = 取不到上游镜像 origin/dev,收编面总量与 merge-base 年龄这次没算(不是 0)。"
  # `#1289`:第四种结局 —— 量成了,而且超了,但按裁决不拦。它与「没验成」必须分开说,否则
  # 总结行会把「检查了,超了」讲成「没检查」。
  if [ "$warned" -ne 0 ]; then
    echo "    第 [14/14] **闸响了**(不是没验成):模块体积超基线/超阈值,逐条点名在上面 ——"
    echo "    要么这一次拆小它,要么在票面写明理由并在同一个 PR 里人手改 scripts/module-size-ratchet.tsv。"
  fi
else
  echo "✅ all local gates green — safe to push (codepuppy-ci will mirror this)."
fi
exit $fail
