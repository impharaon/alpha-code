#!/usr/bin/env bash
# Judge this tree against OpenCode 2.6.7 with the rule scripts/north-star-guard.sh uses on a branch that holds an audited
# upstream merge: every difference under packages/ must be a registered takeover or a Code Puppy file. This branch took the
# 2.6.7 tree in without a merge commit, so the guard itself still compares with origin/alpha and reports the whole import.
# Jurisdiction and takeover list come from the guard's own print modes. Exit 1 when an unregistered difference is left.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
upstream="${1:-adc701182843aa571988547015c31c3117d3b82f}"
jurisdiction="$(bash scripts/north-star-guard.sh --print-jurisdiction)"
field() { printf '%s\n' "$jurisdiction" | awk -F'\t' -v key="$1" '$1 == key { print $2 }'; }
pathspecs=()
for path in $(field UPSTREAM_PATHS); do pathspecs+=("$path"); done
for name in $(field CODEPUPPY_OWNED_PACKAGES); do pathspecs+=(":(exclude)packages/$name"); done
takeovers=()
while IFS= read -r path; do [ -z "$path" ] || takeovers+=("$path"); done < <(bash scripts/north-star-guard.sh --print-takeover)
for path in "${takeovers[@]}"; do pathspecs+=(":(exclude)$path"); done

unregistered=0
owned=0
while IFS= read -r path; do
  [ -n "$path" ] || continue
  if ! git cat-file -e "$upstream:$path" 2>/dev/null; then
    case "${path##*/}" in codepuppy-*) owned=$((owned + 1)); continue ;; esac
    if [ -f "$path" ] && grep -qF 'north-star:codepuppy-owned' "$path"; then owned=$((owned + 1)); continue; fi
    echo "unregistered (added)      $path"
  elif [ -e "$path" ]; then
    echo "unregistered (modified)   $path"
  else
    echo "unregistered (deleted)    $path"
  fi
  unregistered=$((unregistered + 1))
done < <({ git diff --no-renames --name-only "$upstream" -- "${pathspecs[@]}"; git ls-files --others --exclude-standard -- "${pathspecs[@]}"; } | sort -u)

changed=0
for path in "${takeovers[@]}"; do
  if ! git cat-file -e "$upstream:$path" 2>/dev/null; then
    if [ -e "$path" ]; then echo "takeover not in upstream  $path"; else echo "takeover path gone        $path"; fi
  elif git diff --quiet "$upstream" -- "$path"; then
    echo "takeover equals upstream  $path"
  else
    changed=$((changed + 1))
  fi
done
echo "upstream=$upstream takeovers=${#takeovers[@]} changed=$changed owned=$owned unregistered=$unregistered"
[ "$unregistered" -eq 0 ]
