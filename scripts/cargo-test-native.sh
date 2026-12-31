#!/usr/bin/env bash
# Run the native Rust desktop tests the shared selector picked (.gate-tests runner "codepuppy-desktop").
#   bash ../scripts/cargo-test-native.sh codepuppy-desktop ./tests/<layer>/<stem>.rs ...
# Every crate's unit tests (--lib --bins) always run; each selected file adds its own `--test <stem>`
# target (the [[test]] targets in apps/desktop/Cargo.toml are named after the file stem).
#
#   bash ../../scripts/cargo-test-native.sh codepuppy-engine-native+rust src/call.rs
# Runs the unit tests of the Rust AI SDK module of the managed engine, a workspace of its own with its own compiler.
set -uo pipefail
ROOT="$(git rev-parse --show-toplevel)"
step="${1:-}"; shift || true
case "$step" in
  codepuppy-desktop) WORKDIR=codepuppy-desktop ;;
  codepuppy-engine-native+rust) WORKDIR=packages/codepuppy-engine-native ;;
  *) echo "::error::cargo-test-native: unknown step '$step'" >&2; exit 1 ;;
esac
[ "$#" -gt 0 ] || { echo "::error::runner needs selected files" >&2; exit 1; }

prefix="${PWD#"$ROOT/$WORKDIR"}"; prefix="${prefix#/}"
targets=()
for f in "$@"; do
  rel="${prefix:+$prefix/}${f#./}"
  case "$step:$rel" in
    codepuppy-engine-native+rust:src/*.rs) [ -f "$ROOT/$WORKDIR/$rel" ] && continue ;;
    codepuppy-desktop:tests/contracts/*.rs | codepuppy-desktop:tests/integration/*.rs | codepuppy-desktop:tests/scenarios/*.rs) ;;
    *) echo "::error::cargo-test-native: '$f' is not a native test target" >&2; exit 1 ;;
  esac
  [ -f "$ROOT/$WORKDIR/$rel" ] || { echo "::error::cargo-test-native: '$rel' does not exist" >&2; exit 1; }
  stem="${rel##*/}"; stem="${stem%.rs}"
  targets+=(--test "$stem")
done

cargo_bin="$(command -v cargo 2>/dev/null || true)"
if [ -z "$cargo_bin" ]; then
  for candidate in "${CARGO_HOME:-}/bin/cargo" "$HOME/.cargo/bin/cargo"; do
    if [ -x "$candidate" ]; then cargo_bin="$candidate"; break; fi
  done
fi
[ -n "$cargo_bin" ] || { echo "::error::cargo-test-native: cargo not found (PATH, \$CARGO_HOME/bin, ~/.cargo/bin)" >&2; exit 1; }

# Sibling runner coordination: same lock as scripts/bun-test-ui-mac.sh. These tests are not engine work,
# so they hold the shared side and wait while a sibling holds the exclusive side.
if [ -n "${GATE_REPORT_DIR:-}" ]; then
  runner_lock_file="$GATE_REPORT_DIR/.active-runners/lock"
else
  runner_lock_tmp="${TMPDIR:-/tmp}"
  runner_lock_file="${runner_lock_tmp%/}/codepuppy-gate-lock-$PPID/lock"
fi
mkdir -p "${runner_lock_file%/*}" &&
  exec 9>>"$runner_lock_file" &&
  perl -MFcntl=:flock -e 'open(my $fh, ">&=", 9) or die "fd 9: $!\n"; flock($fh, LOCK_SH) or die "flock: $!\n"' ||
  { echo "::error::runner lock: 拿不到 shared 锁($runner_lock_file),本 runner 不跑" >&2; exit 1; }

cd "$ROOT/$WORKDIR" || exit 1
run=("$cargo_bin" test --workspace --lib --bins ${targets[@]+"${targets[@]}"})
[ "$step" = codepuppy-desktop ] || run=("$cargo_bin" test --locked --lib)
[ -n "${GATE_REPORT_DIR:-}" ] || { "${run[@]}" 9>&-; exit; }
# The gate adds the tests up and drops this output. What became of each one stays beside its reports, for whoever has to prove a case.
"${run[@]}" 9>&- 2>&1 | tee "$GATE_REPORT_DIR/$step.log"
exit "${PIPESTATUS[0]}"
