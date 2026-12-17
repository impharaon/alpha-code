---
title: alpha-code deprecated documentation ledger
kind: audit
status: frozen
owners:
  - alpha-code maintainers
last_reviewed: 2026-07-13
---

# Deprecated documentation

This is the only searchable record of retired alpha-code developer prose.
Active delivery is in [GitHub Issues](https://github.com/impharaon/alpha-code/issues)
and [Alpha Delivery](https://github.com/users/impharaon/projects/2). Original
content is recoverable at commit
[`3024732c1e8cbc541df67abeea1f5d7693867023`](https://github.com/impharaon/alpha-code/tree/3024732c1e8cbc541df67abeea1f5d7693867023/docs).

| 旧 ID | 旧路径 | 废弃理由 | 替代 | 固定恢复链接 |
| --- | --- | --- | --- | --- |
| `ARCH-legacy-shell-sandbox-seam` | `docs/architecture/2026-08-23-shell-sandbox-seam.md` | C1 已由整进程围栏替代；[原件](assets/architecture/2026-08-23-shell-sandbox-seam.md)保留，原路径只作证据导航 | `ARCH-alpha-code-2026-09-09-req159-process-fence` | [原件固定版本](https://github.com/impharaon/alpha-code/blob/e56ae0c03603a6540cd01043d64d590c6f7e2930/docs/architecture/2026-08-23-shell-sandbox-seam.md) |
| `PLAN-1662-opencode2-parity` | `docs/specs/1662-opencode2/plan-parity.md` | specs/<slug>/ 只允许一份 plan.md；正文原样并入为一段 | `PLAN-1662-opencode2`（`docs/specs/1662-opencode2/plan.md` 的 Parity 段） | [8a30f7606e](https://github.com/impharaon/alpha-code/blob/8a30f7606e2fc7d9be3b67a1bc7bc33d117f1600/docs/specs/1662-opencode2/plan-parity.md) |
| `PLAN-1662-opencode2-project-config` | `docs/specs/1662-opencode2/plan-project-config.md` | specs/<slug>/ 只允许一份 plan.md；正文原样并入为一段 | `PLAN-1662-opencode2`（`docs/specs/1662-opencode2/plan.md` 的 Project config 段） | [b9b1127e0f](https://github.com/impharaon/alpha-code/blob/b9b1127e0ff6463ae8491b6814ca61b122b3fbc3/docs/specs/1662-opencode2/plan-project-config.md) |
| `PLAN-upstream-upgrade-readiness-i08` | `docs/specs/upstream-upgrade-readiness/plan-i08.md` | specs/<slug>/ 只允许一份 plan.md；正文原样并入为一段 | `PLAN-upstream-upgrade-readiness`（I-08 段） | [8eea3d3ebe](https://github.com/impharaon/alpha-code/blob/8eea3d3ebe75bd65e79d3801392f926d5e076f2e/docs/specs/upstream-upgrade-readiness/plan-i08.md) |
| `PLAN-upstream-upgrade-readiness-i09` | `docs/specs/upstream-upgrade-readiness/plan-i09.md` | specs/<slug>/ 只允许一份 plan.md；正文原样并入为一段 | `PLAN-upstream-upgrade-readiness`（I-09 段） | [486881bf70](https://github.com/impharaon/alpha-code/blob/486881bf70d3ff90b88cc52cc63d7d14f22527cb/docs/specs/upstream-upgrade-readiness/plan-i09.md) |

| Former path or namespace | Class | Disposition | Promoted authority |
| --- | --- | --- | --- |
| `docs/BACKLOG.md`, `docs/harness-extension-backlog.md` | delivery | removed after Issue migration | GitHub Issues and Alpha Delivery |
| `docs/requirements/**`, `docs/sprints/**`, `docs/plans/**` | delivery | removed; no local status mirror remains | GitHub Issues, fixed verification in `docs/audits/` |
| `docs/PROCESS.md` | historical process | retired pre-GitHub workflow | root `AGENTS.md`, portfolio delivery and documentation standards |
| `docs/CHANGELOG.md` | release history | promoted out of `docs/` | root `CHANGELOG.md` |
| `docs/CI.md` | runbook | normalized without loss | `docs/runbooks/ci.md` |
| `docs/DISTRIBUTION.md` | runbook | normalized without loss | `docs/runbooks/distribution.md` |
| `docs/UNINSTALL.md` | runbook | normalized without loss | `docs/runbooks/uninstall.md` |
| `docs/UNDERSTANDING.md` | architecture | normalized without loss | `docs/architecture/understanding.md` |
| `docs/platform-integration.md` | contract | reconciled against current code and producer contracts | `docs/contracts/platform-integration.md` |
| `docs/platform-endpoint-discovery-contract.md` | contract | reconciled against current endpoint producers, consumers, and defaults | `docs/contracts/platform-endpoint-discovery.md` |
| `docs/archive/2026-06/*.md` | historical implementation prose | consolidated here; originals remain at the recovery revision | `docs/architecture/`, `docs/contracts/`, and current code |
| former `designs`, `diagrams`, `qa`, `retros`, `debates`, and `spikes` roots | role aliases | normalized without deleting assets | `design/`, `architecture/diagrams/`, `verification/`, `retrospectives/`, and `audits/` |
| implementation `build.md`, `dev-plan.md`, and `tasks.md` embedded in design packages | historical delivery prose | retained unchanged as protected source material, but removed from current design authority | `docs/archive/assets/design-program/`; GitHub Issues own active work |
| timeline-overhaul `audit.md` embedded in a design package | verification evidence | normalized without content deletion | `docs/audits/2026-06-28-timeline-overhaul.md` |
| `docs/contracts/env-migration-rollback-reconcile.md` | retired compatibility contract | removed with the retired-root importer; no migration, rollback reconciliation, dual-read, marker, or receipt remains | `docs/contracts/extension-cas-seed.md` §1; recovery revision `cb486c70` |

No item in this ledger owns current status, priority, assignee, or Sprint
membership. Protected design, decision, audit, verification, retrospective,
and runtime-rule assets retain their original content in canonical role paths.
