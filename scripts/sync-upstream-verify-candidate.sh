#!/usr/bin/env bash
# `#1860`(SEC):`sync-upstream-push.yml` 推送前的**独立核验** —— 不信任候选 artifact 里的任何东西。
#
# 候选阶段(`sync-upstream.yml`)要跑上游的代码(`bun install`、引擎冒烟、上游测试),同一台机器上跑过
# 上游代码之后,那个 job 产出的推送包与清单就都可能被改过。推送 job 持有能改 `.github/workflows/**`
# 的令牌,所以它在推送前只认两样它自己能独立拿到的东西:
#   ① 上游 `dev` 的 HEAD —— 用 `git ls-remote` 直接问上游,候选的 new_dev 必须逐字等于它;
#   ② 合并结果 —— 用 `git merge-tree` 把「推送 job 自己检出的 alpha」与 ① 重新合并一遍,候选 alpha 的树
#      必须与它逐字节相同。唯一的例外就是合并步本来就会改的那两条(见下面 EXPECTED_CONFLICTS):
#      冲突时 CHANGELOG.md 必须是我方原样,bun.lock 是合并步 `bun install --ignore-scripts` 重生的。
# 两条都是纯 git:不读工作树、不跑任何脚本、不执行候选里的任何内容。任何一条不成立 ⇒ 非零退出,不推。
#
# 用法:bash scripts/sync-upstream-verify-candidate.sh <upstream-url> <trusted-alpha> <old-alpha> <new-dev> <new-alpha>
#   trusted-alpha  推送 job 自己检出的 alpha(`git rev-parse HEAD`);old-alpha / new-dev / new-alpha 来自清单。
#
# 报错只打印我们自己算出来的 sha 与 git 加了引号的路径,且每行不以 `::` 开头 —— 候选树里的文件名是不可信内容,
# 原样起头打进 Actions 日志会被当作工作流命令解释。
set -euo pipefail

if [ "$#" -ne 5 ]; then
  echo "用法:$0 <upstream-url> <trusted-alpha> <old-alpha> <new-dev> <new-alpha>" >&2
  exit 2
fi
upstream_url="$1"
trusted_alpha="$2"
old_alpha="$3"
new_dev="$4"
new_alpha="$5"

# 合并步(`sync-upstream.yml`「Merge `dev` into `alpha`」那行 `unexpected=` 的 `grep -v`)放行的预期冲突。
# 两处相同由 packages/ui-mac/src/main/sync-upstream-verify-candidate.test.ts 判。
EXPECTED_CONFLICTS="bun.lock CHANGELOG.md"
# 预期冲突分支里合并步结束合并后会跑一次 `bun install --ignore-scripts`,它可能改写 lockfile。
REGENERATED="bun.lock"

fail() {
  echo "::error title=sync candidate rejected::$1" >&2
  exit 1
}
is_sha() { [[ "$1" =~ ^[0-9a-f]{40}$ ]]; }
# 路径是不可信内容,只能逐字比较:在空格拼起来的名单里找子串,名字里带空格的路径(`CHANGELOG.md bun.lock`)会冒充名单成员。
# 名单本身只有我们的常量(下面只把逐字等于 EXPECTED_CONFLICTS 成员的路径放进 allowed),按空格拆开是安全的。
listed() {
  local needle="$1" item
  shift
  for item in "$@"; do
    [ "$item" = "$needle" ] && return 0
  done
  return 1
}

for v in "$trusted_alpha" "$old_alpha" "$new_dev" "$new_alpha"; do
  is_sha "$v" || fail "参数不是 40 位小写十六进制 sha —— 无从核对,不推。"
done

# ① alpha 基点:清单里的 old_alpha 必须就是推送 job 自己检出的 alpha。否则候选可以在一个伪造的「基点」上合并,
#    重算出来的合并结果会把伪造内容一起算进去。
[ "$old_alpha" = "$trusted_alpha" ] ||
  fail "清单里的 old_alpha($old_alpha)不是推送 job 检出的 alpha($trusted_alpha)—— 候选的合并基点不可信,不推。"

# ② dev:直接问上游。
remote="$(git ls-remote "$upstream_url" refs/heads/dev)" || fail "读不到上游的 dev(git ls-remote 失败)—— 无从核对,不推。"
upstream_dev="$(awk -F'\t' '$2 == "refs/heads/dev" { print $1 }' <<<"$remote")"
is_sha "$upstream_dev" || fail "上游没有给出唯一的 refs/heads/dev —— 无从核对,不推。"
[ "$new_dev" = "$upstream_dev" ] ||
  fail "候选的 new_dev($new_dev)不是上游 dev 现在的 HEAD($upstream_dev)—— 推送包里的 dev 不是上游原样(或上游在候选跑完后又前进了),不推。"

# ③ 候选 alpha 必须在这两者之上(推送本身不是 force,但这里先把两条祖先都核对掉,报错才说得清)。
git merge-base --is-ancestor "$trusted_alpha" "$new_alpha" ||
  fail "候选 alpha($new_alpha)不包含推送 job 检出的 alpha($trusted_alpha),不推。"
git merge-base --is-ancestor "$new_dev" "$new_alpha" ||
  fail "候选 alpha($new_alpha)没有合入上游 dev($new_dev),不推。"

# ④ 重算合并。exit 0 = 干净,1 = 有冲突(树里留冲突标记),其它 = git 自己出错。
if merge="$(git merge-tree --write-tree --no-messages --name-only "$trusted_alpha" "$new_dev")"; then
  status=0
else
  status=$?
fi
[ "$status" -le 1 ] || fail "git merge-tree 失败(exit $status)—— 无从核对,不推。"
expected_tree="$(head -n 1 <<<"$merge")"
is_sha "$expected_tree" || fail "git merge-tree 没给出合并树 —— 无从核对,不推。"

allowed=""
while IFS= read -r path; do
  [ -n "$path" ] || continue
  # shellcheck disable=SC2086 # 按空格拆常量名单
  listed "$path" $EXPECTED_CONFLICTS ||
    fail "重算合并在不是预期冲突的路径上冲突:$path —— 候选阶段本该在合并步中止,不推。"
  allowed="$allowed $path"
done <<<"$(tail -n +2 <<<"$merge")"
[ -z "$allowed" ] || allowed="$allowed $REGENERATED"

# 先整体取出再逐条比:放进 `< <(…)` 的 git 失败不会让脚本停下,会被读成「没有差异」。
changed="$(git diff --name-only --no-renames "$expected_tree" "$new_alpha^{tree}" --)"
extra=()
while IFS= read -r path; do
  [ -n "$path" ] || continue
  # shellcheck disable=SC2086 # allowed 只含 EXPECTED_CONFLICTS 的成员
  listed "$path" $allowed || extra+=("$path")
done <<<"$changed"
if [ "${#extra[@]}" -gt 0 ]; then
  echo "候选 alpha 与重算的合并结果($trusted_alpha + $new_dev)在这些路径上不同:" >&2
  for path in "${extra[@]}"; do printf '  differs: %s\n' "$path" >&2; done
  fail "候选 alpha 里有合并之外的改动(${#extra[@]} 条路径)—— 推送包被改过,不推。"
fi

# shellcheck disable=SC2086 # allowed 只含 EXPECTED_CONFLICTS 的成员
if listed CHANGELOG.md $allowed; then
  [ "$(git rev-parse "$new_alpha:CHANGELOG.md")" = "$(git rev-parse "$trusted_alpha:CHANGELOG.md")" ] ||
    fail "CHANGELOG.md 冲突时合并步取我方,候选里的却不是 $trusted_alpha 那份,不推。"
fi

echo "候选核对通过:dev = 上游 HEAD $new_dev;alpha $new_alpha = $trusted_alpha 合并 $new_dev${allowed:+(预期冲突:$allowed)}。"
