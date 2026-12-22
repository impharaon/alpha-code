# CodePuppy in alpha-code

Work against `alpha` or `origin/alpha`. Keep `dev` a read-only upstream mirror. Never submit upstream PRs. Check the actual revision, local edits and the instructions along each target path. Use [GOALS](GOALS.md) for product scope, [docs](docs/README.md) for local evidence and [alpha-work](https://github.com/impharaon/alpha-work/blob/main/governance/agent-entry.md) for shared work. Issues and Alpha Delivery own live status.

## Effective architecture decisions (G11)

Read [ADR-062](docs/decisions/ADR-062-decision-lifecycle.md) for authority and follow the [decision index](docs/decisions/DECISIONS.md) on ambiguity. Use `python3 scripts/adr.py --scope native` for desktop work, adding `--scope engine` when relevant. Require exact active keys for partial decisions. Check successors and approved specs. History, trials, proposals, old implementations and the takeover ledger grant no new permission. Regenerate [the registry](docs/decisions/adr-registry.json) with `python3 scripts/adr.py --write`. Run `python3 scripts/adr.py --check`.

## CodePuppy native desktop boundaries

Read [native instructions](codepuppy-desktop/AGENTS.md) before touching Rust or its boundaries. Match the task to [module owners](docs/architecture/modules.md), [constraints](docs/architecture/constraints.md), the applicable spec and checks. Report evidence per affected boundary.

## Other work and verification

- For upstream, TypeScript or legacy UI, follow [package conventions](docs/runbooks/upstream-development.md). Use official seams first. Check ADR-048#sovereignty and `scripts/north-star-guard.sh` before changing takeovers. A production engine generation switch requires its own Issue, ADR, PR and behavioral gate under ADR-037.
- Preserve knowledge, decisions, designs, audits and runtime instructions. Get explicit authority for each relocation, rewrite, deletion or consolidation. Keep `.remember/` local, uncommitted and non-authoritative. Preserve user memory.
- Use conventional commits and PR titles. Run focused tests and `bin/check --static` before handoff and after each merge. This is the only bin/check mode for lanes. Static checks cannot establish runtime behavior.
