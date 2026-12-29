#!/usr/bin/env bash
# Run only the shared selector's file list. Real engines own their test-group slot;
# browser processes use separate Vite caches.
set -uo pipefail
ROOT="$(git rev-parse --show-toplevel)"
step="$1"; WORKDIR="$2"; floor="$3"; shift 3
prefix="${PWD#"$ROOT/$WORKDIR"}"; prefix="${prefix#/}"
flags=()
if [ "${1:-}" = --parallel ]; then flags=(--parallel); shift; fi
files=()
for f in "$@"; do files+=("./${prefix:+$prefix/}${f#./}"); done
cd "$ROOT"
[ "${#files[@]}" -gt 0 ] || { echo "::error::runner needs selected files" >&2; exit 1; }
[ "${CODEPUPPY_TEST_FULL:-0}" = 1 ] || floor=0
work="$(mktemp -d)"
trap 'rm -f "$work"/*.xml; rmdir "$work"' EXIT

UI_MAC_ENGINE_PAT='engine-sandbox|engine-embed|in-process-engine|spawnLocalServer|startEngine'
ui_mac_is_engine() { # <相对 packages/ui-mac 的文件>
  local f="$1" c cf
  case "${f##*/}" in *engine*) return 0 ;; esac
  grep -qE "$UI_MAC_ENGINE_PAT" "packages/ui-mac/$f" && return 0
  for c in $(grep -oE '[A-Za-z0-9._-]+\.(cases|live-cases)\.ts' "packages/ui-mac/$f" | sort -u); do
    cf="packages/ui-mac/$(dirname "$f")/$c"
    if [ -f "$cf" ] && grep -qE "$UI_MAC_ENGINE_PAT" "$cf"; then return 0; fi
  done
  return 1
}

# <相对 packages/ui-mac 的文件> <层> → 它进哪一组:parallel / serial / browser。ui-mac 的分组只在这里定(门与测量都读它)。
#   serial  = 起真引擎的 integration / scenario 文件;组内 --parallel=3,组间串行以免别组抢 CPU 触发引擎超时。
#   browser = 真浏览器文件(*.browser.*):每个隔离进程起一台 vite + Chrome;test-visual/vite.config.ts 按 PID 隔离依赖缓存,
#             避免共用缓存触发整页重载(aa455979a3 上 composer-popover-gap 的 navigation 红);组内 --parallel=5。
#   parallel = 其余。
ui_mac_run_group() {
  case "${1##*/}" in *.fast.test.ts|*.fast.test.tsx) echo parallel; return 0 ;; esac
  case "${1##*/}" in *.browser.*) echo browser; return 0 ;; esac
  if ui_mac_is_engine "$1"; then echo serial; else echo parallel; fi
}

# ── 兄弟 runner 协调(`#2042`)──────────────────────────────────────────────────────────────
# .gate-tests 的 "parallel": 3 让至多三个 runner 同时跑。非引擎工作(各包,含单核的 ext;ui-mac 的 parallel / browser 组)
# 彼此重叠。两段工作必须独占:ui-mac 的真引擎组(serial,与别组抢 CPU 会超时)与打包门(packaging-gate,要求树干净、
# 不被打扰)—— 开始前等所有兄弟 runner 的非引擎工作与 bootstrap 探针结束,独占期间新开工的兄弟也要等它做完。
# 机制 = 同一次门运行共享的一把读写锁:$GATE_REPORT_DIR/.active-runners/lock 上的 flock(2)。非引擎工作持共享锁,
# 独占工作持排他锁。锁属于本 bash 进程打开的那个文件,进程退出(含 SIGKILL)时由内核释放 —— 没有 PID 文件,
# 也就没有要回收的过期锁、没有 PID 复用。子进程一律不继承锁 fd(run_group 带 9>&-),残留子进程不会替死掉的 runner 占锁。
# 无死锁:一个 runner 任一时刻至多持一把锁,从共享转独占时先放掉共享锁再等(不持有着等待);探针不持锁。
# 没设 GATE_REPORT_DIR(例如直接 `affected-tests run`)时兄弟 runner 照样并行:它们都是同一个 affected-tests 进程用
# Popen 直接起的子进程,共享 $PPID,锁按它放在 TMPDIR 下。那个父进程在全部 runner 退出前一直活着,它的 PID 不会被别的
# 进程同时占用;同号旧文件只是一个空文件,flock 状态不随文件保存,复用无害。这个文件不删:兄弟还在用时删掉,
# 新来的 runner 会建出另一个文件、拿到另一把锁,独占就失效了。手跑单个 runner 时它独自持锁,没有区别。
if [ -n "${GATE_REPORT_DIR:-}" ]; then
  runner_lock_file="$GATE_REPORT_DIR/.active-runners/lock"
else
  runner_lock_tmp="${TMPDIR:-/tmp}"
  runner_lock_file="${runner_lock_tmp%/}/codepuppy-gate-lock-$PPID/lock"
fi
runner_unlock() { exec 9>&-; }
runner_lock() { # shared | exclusive:放掉手上的锁,再阻塞到拿到这一种
  runner_unlock
  [ -n "$runner_lock_file" ] || return 0
  mkdir -p "${runner_lock_file%/*}" || return 1
  exec 9>>"$runner_lock_file" || return 1
  perl -MFcntl=:flock -e 'open(my $fh, ">&=", 9) or die "fd 9: $!\n"; flock($fh, $ARGV[0] eq "exclusive" ? LOCK_EX : LOCK_SH) or die "flock: $!\n"' "$1"
}
# 拿不到锁就不跑:独占工作在没有独占保证时跑出来的红/绿都不可信,不静默降级。
runner_lock_or_exit() {
  runner_lock "$1" || { echo "::error::runner lock: 拿不到 $1 锁($runner_lock_file),本 runner 不跑" >&2; exit 1; }
}
# bootstrap 探针会安装依赖、typecheck、跑围栏;独占工作开始前等它们全部退出(探针不是 runner,不持锁)。
wait_probes() {
  local pid
  for pid in ${CODEPUPPY_TEST_PROBE_PIDS:-}; do
    while kill -0 "$pid" 2>/dev/null; do sleep 0.05; done
  done
}

# Reports use the declaration's layer globs; this runner does no selection.
run_group() {
  local name="$1" minimum="$2" rc=0
  shift 2
  CODEPUPPY_JUNIT_FILE="$work/$name.xml" \
    bash scripts/bun-test-floor.sh "$minimum" "$WORKDIR" "$@" 9>&- || rc=1
  if [ -n "${GATE_REPORT_DIR:-}" ]; then
    python3 scripts/junit-split-layers.py "$work/$name.xml" "$WORKDIR" "$GATE_REPORT_DIR" "$name" 9>&- || rc=1
  fi
  return "$rc"
}
if [ "$WORKDIR" = packages/ui-mac/packaging-gate ]; then
  wait_probes
  runner_lock_or_exit exclusive
  run_group "$step" "$floor" ${flags[@]+"${flags[@]}"} "${files[@]}"
  exit $?
fi
if [ "$WORKDIR" != packages/ui-mac ]; then
  runner_lock_or_exit shared
  if [ "$WORKDIR" = packages/ext ]; then
    ext_files=(); upstream_red_files=()
    for f in "${files[@]}"; do
      case "$f" in
        *-upstream-reds.scenario.test.ts) upstream_red_files+=("$f") ;;
        *) ext_files+=("$f") ;;
      esac
    done
    rc=0
    # 普通 ext 文件串行:policy-host 的顶层 await 共享模块不能被 --isolate 打断初始化。
    # 两组之间串行:普通组的真实 policy-host 引擎先结束,再让红例子进程并行加载 core/server,避免 CPU 竞争超时。
    [ "${#ext_files[@]}" -eq 0 ] || run_group "$step" "$floor" "${ext_files[@]}" || rc=1
    # 预期红例宿主不导入 policy-host;各自把上游文件放进子进程,可隔离并行。
    [ "${#upstream_red_files[@]}" -eq 0 ] || run_group "$step+upstream-reds" 0 --parallel=3 "${upstream_red_files[@]}" || rc=1
    exit "$rc"
  fi
  run_group "$step" "$floor" ${flags[@]+"${flags[@]}"} "${files[@]}"
  exit $?
fi
parallel_files=(); serial_files=(); browser_files=()
for f in "${files[@]}"; do
  case "$(ui_mac_run_group "${f#./}")" in
    serial) serial_files+=("$f") ;;
    browser) browser_files+=("$f") ;;
    *) parallel_files+=("$f") ;;
  esac
done
floor_parallel="$floor"; floor_serial="$floor"
# 整包地板只属于 src 那条 runner(step=ui-mac);engine 等小根保留各自声明的地板。
if [ "${CODEPUPPY_TEST_FULL:-0}" = 1 ] && [ "$step" = ui-mac ]; then floor_parallel=1600; floor_serial=305; fi
export CODEPUPPY_KNOWN_FAILS_FILE=scripts/known-fails.tsv
# 并行起停的 Chrome 不做临时副本,否则刚启动的那个会被指到正在删除的副本上(原因写在那个文件里)。
if [ "$(uname)" = Darwin ] && [ -z "${CHROMIUM_PATH:-}" ]; then export CHROMIUM_PATH="$ROOT/scripts/chrome-without-copy.sh"; fi
rc=0
# 组间串行:浏览器冷构建不与本 runner 的普通组叠加;两者(可与兄弟 runner 重叠)结束后才把测试组时段交给真引擎。
if [ "$((${#parallel_files[@]} + ${#browser_files[@]}))" -gt 0 ]; then
  runner_lock_or_exit shared
  [ "${#parallel_files[@]}" -eq 0 ] || run_group "$step" "$floor_parallel" --parallel "${parallel_files[@]}" || rc=1
  [ "${#browser_files[@]}" -eq 0 ] || run_group "$step+browser" 1 --parallel=5 "${browser_files[@]}" || rc=1
fi
if [ "${#serial_files[@]}" -gt 0 ]; then
  # 先放掉共享锁再等(不持有着等待):探针与兄弟 runner 的非引擎工作全部退出后,真引擎才独占 CPU。
  runner_unlock
  wait_probes
  runner_lock_or_exit exclusive
  run_group "$step+serial" "$floor_serial" --parallel=3 "${serial_files[@]}" || rc=1
fi
exit "$rc"
