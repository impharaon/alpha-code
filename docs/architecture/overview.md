---
id: ARCH-alpha-code-overview
summary: "Code Puppy architecture overview"
title: Code Puppy architecture overview
kind: architecture
status: active
owners:
  - alpha-code maintainers
last_reviewed: 2026-12-22
review_after: 2027-06-22
---

# Architecture overview

## Ownership

`alpha-code` owns the installed desktop application and local trust boundary.
It does not own the cloud gateway, public account/billing surface, or external
Claude Code distribution.

| Surface | Owner |
|---|---|
| Electron main process, preload, and the whole desktop renderer (`design-system` → `services` + `stores` → `features` → `shell`, ADR-056; stable production maintenance host during native convergence) | `packages/ui-mac` |
| Rust + Rune native desktop candidate workspace (`1` desktop host + `7` features + `15` core crates, ADR-059..ADR-063; verified through `C1–C6` & `G1–G11`, awaiting `T26` replacement prerequisites before cutover) | `codepuppy-desktop` |
| Code Puppy extension seams | `packages/ext` |
| Plugin package grammar and shared validator | `packages/codepuppy-kernel` (`@codepuppy/kernel`) |
| Pinned cross-repository contract consumer | `packages/codepuppy-contracts-consumer` (`@codepuppy/contracts-consumer`) |
| Local engine and synchronized upstream packages | governed fork integration |
| Upstream `packages/app`, `packages/ui` | unused upstream mirrors; Code Puppy neither imports nor ships them |
| Model gateway, cloud jobs, metering | `alpha-platform` |
| Public identity/account/billing UX | `alpha-web` |
| First-party plugin packages, L3 bundling, and Claude Code marketplace | `codepuppy-plugins` |

## Runtime boundary

The Electron main process starts and supervises the local engine, mediates
privileged filesystem/credential operations, and exposes narrow preload/IPC
surfaces to the renderer. The renderer must not gain direct Node, shell, secret,
or unrestricted filesystem access.

Code Puppy cloud calls cross explicit authenticated contracts owned by
`alpha-platform`; public account and identity flows cross contracts owned by
`alpha-web`. Credentials stay in their owning trust domain and must not be
placed in tracked documentation.

## Sources of truth

- Actual package/runtime behavior: current code, tests, schemas, and workflows (native candidate readiness & platform gaps: [`docs/verification/2026-12-22-c6-t24-t25-t26-readiness/README.md`](../verification/2026-12-22-c6-t24-t25-t26-readiness/README.md)).
- Frontend route and non-route composition:
  [`frontend-surfaces.md`](frontend-surfaces.md).
- Upstream ownership and synchronization: [`upstream-integration.md`](upstream-integration.md).
- Durable decisions: `docs/decisions/` indexed by
  [`docs/decisions/DECISIONS.md`](../../docs/decisions/DECISIONS.md).
- Active delivery: GitHub Issues and Alpha Delivery.
