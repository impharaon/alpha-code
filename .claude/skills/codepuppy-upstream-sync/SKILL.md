---
name: codepuppy-upstream-sync
description: Sync opencode upstream into the Code Puppy fork and re-validate Code Puppy's prompt/agent overrides against the refreshed base. Use when pulling upstream, after `git merge dev`, or before shipping a build that includes an upstream bump.
---

# Upstream sync + override re-validation (Code Puppy)

Code Puppy (repo `alpha-code`) is a fork of opencode with a zero-edit discipline: own code is *added*, upstream files
are never modified. The North Star is "conflict files = 0" after every sync. This skill walks the
sync and the one check CI cannot do for you.

## 1. Pull upstream into the mirror, then merge
- `gh repo sync impharaon/alpha-code --branch dev` — fast-forward the read-only `dev` mirror.
- `git checkout alpha && git merge dev` — bring it into the product branch.
- If git reports a conflict inside any upstream `packages/**` file outside `scripts/north-star-guard.sh`'s
  owned-package and takeover lists (e.g. `packages/core/**`), STOP: an upstream file was
  edited locally at some point, which breaks the fork discipline. Fix it by moving the local change
  to a seam (a new file, a plugin, config), not by editing upstream.

## 2. Review the contract diff
A legitimate upgrade only touches two contracts. Diff them across the bump and adapt Code Puppy consumers
only where they changed:
- `git diff <old-dev>..<new-dev> -- packages/sdk/openapi.json packages/plugin/src/index.ts`

## 3. Re-validate prompt/agent overrides — the silent-drift check (ADR-015)
Code Puppy layers behavior on top of opencode's base prompt via *new* files (`codepuppy-behavior.md`,
`codepuppy-identity.ts`, the agent prompts in `packages/ui-mac/src/main/codepuppy-agents.ts`). Drift here produces NO git conflict, so the file-diff
guard is blind to it. Run:
- `git diff <old-dev>..<new-dev> -- packages/core/src/session/system-prompt.ts packages/core/src/session/prompt.ts packages/core/src/agent.ts`

If the base prompt or any upstream agent prompt changed, open Code Puppy's override files and reconcile by
hand: does any override now contradict, duplicate, or fight the new base? Tighten or drop it.

## 4. Typecheck + record
- `bun turbo typecheck`
- Record adapted lines and override-reconciliation evidence in the owning PR
  and GitHub Issue.

## Done when
`git diff` of `alpha` vs `dev` contains only added files (plus `bun.lock`); typecheck is green; the
overrides were reconciled against the new base and the outcome is logged.
