---
title: design tokens reference
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-12-04
review_after: 2027-01-16
---

# Design tokens

Every token is a CSS custom property named `--a-<category>-<role>`, declared in
exactly one file:
[`design-system/tokens.css`](../../../packages/ui-mac/src/renderer/design-system/tokens.css)
(ADR-057 决定 1). `codepuppy-ui/tokens.css` only `@import`s it. This page is the
index; colors are detailed in [`color.md`](color.md).

The file has two layers while the shell is being replaced (DESIGN-desktop-ux-standardization §4.5):

- **Transitional layer** on `:root` (light, `data-color-scheme="dark"`, follow-OS) —
  the values today's `codepuppy-ui/` surfaces and their contrast ratchets use. The
  tables below describe this layer. Slice 3A deletes it when the new shell mounts
  `.ui-root` at the app root.
- **V2 layer** on `.ui-root` (same three blocks) — the values approved with the
  [2026-12-04 UX V2 samples](../2026-12-04-ux-v2-samples/tokens.css) (owner U-05).
  Design-system components and every new surface sit inside `.ui-root`. See
  [V2 layer](#v2-layer-2026-12-04) below.

**Rule:** components style with `var(--a-*)` only. A value that isn't a token yet
gets **added to `design-system/tokens.css`** in the layer that uses it (all three
theme blocks if it is a color) — never inlined at the call site. Declaring `--a-*`
anywhere else, or writing a color literal in component CSS or inline styles, is
rejected by the frontend design-system gate (`scripts/assert-frontend-design-system.ts`,
local gate `[6/14]`).

| Category | Tokens | Scale / notes |
| --- | --- | --- |
| **Color** | `--a-bg-*`, `--a-surface*`, `--a-scrim`, `--a-border*`, `--a-text*`, `--a-accent*`, `--a-send*`, `--a-overlay-*`, `--a-success/warning/error/info(-subtle)`, `--a-perm-*`, `--a-user-bubble*` | see [`color.md`](color.md); light + dark |
| **Font** | `--a-font-sans`, `--a-font-mono`, `--a-font-display` | system stack; `sans` = `-apple-system`/SF Pro; no webfonts |
| **Text size** | `--a-text-2xs … 3xl` | `10.5, 11.5, 12.5, 13(base), 14(md), 16, 19, 23, 30`px |
| **Leading** | `--a-leading-tight/snug/normal` | `1.2 / 1.4 / 1.55` |
| **Tracking** | `--a-tracking-tight/normal/wide` | `-0.014em / 0 / 0.04em` (wide = overline labels) |
| **Weight** | `--a-weight-normal/medium/semibold/bold` | `400 / 500 / 600 / 680` |
| **Space** | `--a-space-1 … 16` | 4px base: `4,8,12,16,20,24,32,40,48,64`px |
| **Radius** | `--a-radius-xs … 2xl`, `--a-radius-full` | `4,6,8,11,14,18`px, pill |
| **Shadow** | `--a-shadow-xs/sm/md/lg/overlay`, `--a-ring-focus` | soft, low-spread, cool; deeper in dark |
| **Premium** | `--a-edge-light`, `--a-glow-accent`, `--a-grain` | 1px glass top-highlight; ≤4% accent wash; faint fractal grain — depth without color |
| **Motion** | `--a-dur-instant/fast/base/slow`, `--a-ease-out/in-out/spring` | `80/130/190/280`ms; `prefers-reduced-motion` → all 0 |
| **Z-index** | `--a-z-base/sticky/dropdown/overlay/modal/toast` | `0/100/400/800/900/1000` |

## On-subtle text colors (in `tokens.css`)

Text colors for a tone sitting on its own `-subtle` tint. From the risk tag draft
[`2026-11-13-1314-risk-tag/`](../2026-11-13-1314-risk-tag/frame.html); in all three
theme blocks of `tokens.css` and in the tinted-text table of
`contrast-ratchet.test.ts`. Amber and green text on their own `-subtle` tint reach
only 2.80:1 and 2.88:1 in light; red already had `--a-error-on-subtle` for the same
pairing, these are the missing two.

| Token | Light | Dark | Use | Contrast (light / dark, on the tint over `--a-surface-raised`) |
| --- | --- | --- | --- | --- |
| `--a-warning-on-subtle` | `#92400e` | `#fbbf24` (= `--a-warning`) | text on `--a-warning-subtle`: 「高风险」 risk tag, capability 「新增」 | 6.24:1 / 7.90:1 |
| `--a-success-on-subtle` | `#166534` (= `--a-perm-readonly`) | `#4ade80` (= `--a-success`) | text on `--a-success-subtle`: 「低风险」 risk tag, capability 「将收回」 | 6.24:1 / 7.66:1 |

## Media overlay tokens (in `tokens.css`)

`--a-media-scrim` (the translucent backing behind a label or icon laid **over an
image**: 「查看大图」 hover chip, attachment route badge, 「+N」 overflow tile) and
`--a-text-on-media` (text and icons on it) were proposed by the 2026-10-30 drafts
and now live in both layers of `tokens.css`. Drafts:
[`2026-10-30-req236-image-card/`](../2026-10-30-req236-image-card/frame.html),
[`2026-10-30-req236-attachments/`](../2026-10-30-req236-attachments/frame.html).

## V2 layer (2026-12-04)

Approved with the UX V2 samples; values are in the `.ui-root` blocks of
`design-system/tokens.css` and rendered in
[`gallery.html`](../2026-12-04-ux-v2-samples/gallery.html). New families and the
geometry the shell depends on:

| Family | Tokens | Notes |
| --- | --- | --- |
| **Shell geometry** | `--a-rail-w`, `--a-sidebar-w`, `--a-topbar-h`, `--a-frame-gap`, `--a-rightrail-*` | `48px` rail, `248px` sidebar, `44px` top bar, `4px` frame gap |
| **Surfaces** | `--a-bg-*`, `--a-surface*`, `--a-paper*`, `--a-primary*`, `--a-on-*` | ink primary (no indigo accent fill); paper tones for documents |
| **Charts** | `--a-chart-1 … 6`, `--a-chart-grid` | the only colors a chart may use; series cycle 1→6 |
| **Code and diff** | `--a-code-*`, `--a-syntax-*`, `--a-diff-*` | five syntax classes; added / removed line tints |
| **Terminal and media** | `--a-term-*`, `--a-media-*` | dark stage in both themes |
| **Focus and overlays** | `--a-focus`, `--a-tooltip-*`, `--a-overlay-*`, `--a-z-*` | `--a-focus` is the single focus ring |

## Theming

Dark is keyed off `document.documentElement.dataset.colorScheme`
(`data-color-scheme`) for both layers, so the V2 layer follows the same light/dark
toggle as the transitional one. `prefers-color-scheme` applies only when the app
hasn't pinned a scheme. Do not add a parallel dark mechanism.
