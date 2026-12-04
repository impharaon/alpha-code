---
id: UI-design-contributing
summary: 自有前端设计贡献规则，对齐 ADR-056～058 与统一规格和样张。
title: contributing to design (process)
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-12-04
review_after: 2027-01-16
---

# Contributing to design

> 2026-12-04：[ADR-056](../../../.claude/rules/adrs/ADR-056-frontend-sovereignty-and-module-graph.md)、[ADR-057](../../../.claude/rules/adrs/ADR-057-headless-design-system-and-ratchet-gate.md)、[ADR-058](../../../.claude/rules/adrs/ADR-058-native-view-coordinator-and-rich-blocks.md) 是现行前端架构权威；[统一规格 draft v0](../../specs/desktop-ux-standardization/spec.md) 与 Claude Opus 并行样张一起审批。下述 incumbent 优化要求不禁止 owner 已授权的绿地布局；旧 patterns/replacing-opencode 的 seam-only 描述不能覆盖新 ADR。

Two rules are mandatory. They exist so design is always an informed **edit** of a
known surface, produced with the right tool — never a blind, from-scratch redraw.

## R1 — Start from the entry point; optimize the incumbent

Before you design or change any surface, you MUST load its context first:

1. **[`../PAGE-MAP.md`](../PAGE-MAP.md)** — find the surface, its alpha/opencode
   status, its **code entry file**, and its current design.
2. **The current design** — `../current/<page>/design.html` (the living draft)
   and the surface's dated history if you need the rationale.
3. **The design system** — [`principles.md`](principles.md),
   [`color.md`](color.md), [`tokens.md`](tokens.md), [`components.md`](components.md),
   [`patterns.md`](patterns.md).
4. **The real code** — open the entry file(s) so the design targets what actually
   ships.

Then design the **existing** surface forward. Evolve the existing route and surface manifests; do not invent a parallel
routing authority, and do not restyle outside the token system. Every new
draft must open with a **"关系 / relationship to previous draft"** block stating
what it inherits from the last approved draft and the current implementation, and
what it changes. A draft with no such block is incomplete.

## R2 — Produce it with the `frontend-design` skill

All interface **production** — new or updated design mocks/HTML, and the
component gallery — goes through Claude Code's **`frontend-design`** skill. Do not
hand-roll interface HTML outside it. (Authoring these markdown docs from existing
code is documentation, not the skill's job; producing a *rendered interface* is.)

## Token & accessibility discipline

- Style with `var(--a-*)` only. The target sole definition source is
  `packages/ui-mac/src/renderer/design-system/tokens.css`; other CSS consumes it.
  Reconcile existing drifting values there; never create another token authority.
- Build Code Puppy owned DOM and headless-backed components under ADR-057.
  Retire the seam/overlay/reskin-only requirement; upstream source guard boundaries
  still apply. Legacy `codepuppy-ui/` remains transitional until Layer 2–5 land.
- Use ADR-057's four tiers and StatusIndicator / AsyncBoundary / DisabledReason;
  use SegmentedControl for views of one dataset, Tabs for heterogeneous panels,
  never Tabs for top-level routing. Preserve the visible sidebar search trigger.
- New directories obey JSX AST and CSS parser rules with no baseline exemptions;
  legacy allowlist only shrinks. These are gate specifications until implemented.
- Light + dark, WCAG contrast (body ≥4.5:1, secondary ≥3:1), visible focus
  (`--a-ring-focus`), `prefers-reduced-motion` honored.
- No developer jargon in UI copy or inside a mock frame.

## Where the work lands

- For this authorized redesign use the frozen anchor contract in the unified spec;
  companion samples live in `docs/design/2026-12-04-ux-v2-samples/` and are owned
  by the UX lane. Other incumbent work iterates in **`../current/<page>/design.html`**.
- On approval / ship: cut a dated snapshot `../2026-…-<name>/` to freeze the
  approved state, and update the surface's row in `../PAGE-MAP.md`.
- Keep status/owner/priority in GitHub Issues, not in these files.

The two-layer model (current vs frozen history) is in [`../README.md`](../README.md).
