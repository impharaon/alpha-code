---
id: UI-component-library
summary: "Code Puppy component sources, variants and states"
title: component library
kind: design
status: active
owners:
  - alpha-code product and design maintainers
last_reviewed: 2026-12-13
review_after: 2027-01-16
---

# Component library

The component library is
[`packages/ui-mac/src/renderer/design-system/`](../../../packages/ui-mac/src/renderer/design-system/index.ts)
(ADR-056 layer 1, ADR-057). Its single public entry is `index.ts`; styles are
`components.css`, which imports the one token source `tokens.css`. Components are
headless (Kobalte, corvu drawer, solid-sonner, tanstack virtual) and consume only
`--a-*` tokens. The **rendered** authority for every unit, in light and dark, is
the approved [UX V2 gallery](../2026-12-04-ux-v2-samples/gallery.html) (owner
U-05, 2026-12-04); page compositions are in
[`frames.html`](../2026-12-04-ux-v2-samples/frames.html). Exact behavior is in the
source and its tests (`design-system.test.ts`, `ratchet-gate.test.ts`,
`test-component/design-system.cases.ts`).

## Cross-cutting contracts

| Unit | Source | Contract |
| --- | --- | --- |
| **StatusIndicator** | `cross-cutting.tsx`, `contracts.ts` | closed set `idle · pending · running · success · warning · error · cancelled`; a value outside the set renders as failed with the raw value; variants dot / pill / only |
| **AsyncBoundary** | `cross-cutting.tsx` | `loading · empty · error · ready`; loading stays quiet for 300 ms before the skeleton; error shows the reason and an optional retry |
| **DisabledReason** | `primitives/tooltip.tsx` | a disabled control stays focusable; the same reason is shown on hover and keyboard focus and linked by `aria-describedby`; no native `title` |
| **Icon / BrandIcon** | `icons.tsx`, `icon-paths.ts` | lucide line icons (12/14/16/18/20) and real brand marks |

## Tier 1 · primitives (`primitives/`)

Button / IconButton · Input / Textarea / SearchInput · InlineEdit · Switch ·
Checkbox · RadioGroup (list, card) · Select / Combobox · SegmentedControl (filters
one data set) / Tabs (heterogeneous panels, never top-level routes) · Slider /
NumberStepper · Dialog / AlertDialog · Popover / HoverCard · DropdownMenu /
ContextMenu · Tooltip / Toaster / `toast` · Badge / RiskTag · Kbd / ShortcutRecorder ·
DropZone (no size limit).

## Tier 2 · spatial skeleton (`spatial/`)

AppShell (48 px rail, 248 px contextual sidebar, rounded canvas, keep-alive page
slots, optional resizable right rail) · ContextualSidebar (Header, SearchTrigger
「搜索… ⌘K」, Filter, Section, Item, Footer) · PageScaffold (fluid 1040 / centered
720) · Breadcrumb · SplitPane / ResizableRail (360–720 px, keyboard resizable) ·
Sheet (drawer) · Tree (roving focus, arrow keys) · VirtualList / ScrollArea.

The 2026-11-18 pending rows that used to be listed here (window chrome, working
surface, 64 px rail, stepped slider, composer tray) are superseded by AppShell,
Slider and ComposerTray as approved in V2; their drafts stay as history under
`docs/design/2026-11-18-ui-refresh/`.

## Tier 3 · patterns without a domain (`patterns/`)

SettingGroup / SettingRow (inline `idle · saving · saved · error` with retry; no
save button) · FormField / Fieldset / SchemaForm (flat JSON Schema: string, number,
integer, boolean, enum; per-field validation; for MCP elicitation) · CatalogCard /
DirectoryRow · EntityDetailHeader / KeyValueCard / KeyValueList · FilterBar /
FilterChip · InlineNotice / Banner · EmptyState · Skeleton · StepProcessRow /
CollapsibleGroup · ApprovalDockCard (non-blocking, docked above the composer) ·
ConsentDialog (blocking, explicit consent only). The two approval units are not
interchangeable.

## Tier 4 · data, code and rich media (`rich/`)

DataTable (sortable columns, numeric right-aligned tabular figures, optional row
expand, CSV export with formula guard) · Chart (SVG bar / line / area / donut on
`--a-chart-1…6`, hidden data table for screen readers) / QuotaMeter (bar, ring) ·
CodeBlock / DiffViewer (five syntax classes, copy) · DiagramFrame (zoom, copy
source, open in preview) · DocumentPreviewFrame (history, zoom and page,
Quick Look, save copy, open externally, isolated badge) · MediaPlayer (chapters,
`seekTo`) / Timestamp · ToolCallCard (provenance badge, status, collapsible output)
· TerminalView · Callout · ComposerSurface / AttachmentChip (upload ring) /
QueuedInputsBar / ComposerTray.

## 0.3.7 additions (owner approved 2026-12-11 / 2026-12-13)

From the approved [0.3.7 frames](../2026-12-10-037-ux-frames/self-check.md); the
rendered authority for these units is that frames file.

| Unit | Source | Frame | Contract |
| --- | --- | --- | --- |
| **StartupScreen** (spatial) | [`spatial/startup.tsx`](../../../packages/ui-mac/src/renderer/design-system/spatial/startup.tsx) | [`#startup-screen`](../2026-12-10-037-ux-frames/frames.html#startup-screen) · [`#startup-failed`](../2026-12-10-037-ux-frames/frames.html#startup-failed) | the one screen from launch to workbench; 44×44 brand mark with a slow hairline pulse, one status line, no fake progress; failed state swaps in a title, an optional detail line and actions |
| **CodeView** (rich, CodeBlock file variant) | [`rich/code.tsx`](../../../packages/ui-mac/src/renderer/design-system/rich/code.tsx) | [`#file-preview-code`](../2026-12-10-037-ux-frames/frames.html#file-preview-code) | fills its area; fixed unselectable line-number column; syntax classes (plain text when `language` is null); both-axis scroll, no wrap; floating copy button; renders only the lines near the viewport |
| **Badge `src`** (source badge) | [`components.css`](../../../packages/ui-mac/src/renderer/design-system/components.css) (`.ui-badge.src`) | [`#hub-skills-list`](../2026-12-10-037-ux-frames/frames.html#hub-skills-list) | outlined 18px badge naming where an entry comes from: 来自 包名 / 本机全局 / 当前项目 / 系统内置; never a raw path |
| **Rule cell** (read-only permission) | [`components.css`](../../../packages/ui-mac/src/renderer/design-system/components.css) (`.ui-rule`) | [`#hub-skill-detail`](../2026-12-10-037-ux-frames/frames.html#hub-skill-detail) | 128px read-only cell (`StatusIndicator` dot + 允许 / 每次询问 / 禁止), the same width and right edge as the pack detail's editable permission menu |

Pages composed from them: [`HubEntityDetail`](../../../packages/ui-mac/src/renderer/extensions/hub-entity-detail.tsx)
(skill / agent detail: `EntityDetailHeader` + `Tabs` + `DataTable` + the preview
feature's [`MarkdownProse`](../../../packages/ui-mac/src/renderer/features/preview/markdown-prose.tsx)) and
[`InstalledPackageDetail`](../../../packages/ui-mac/src/renderer/extensions/installed-package-detail.tsx); see
[`../PAGE-MAP.md`](../PAGE-MAP.md) for the surfaces.

## Transitional — `codepuppy-ui/` (until the Layer 2–5 migration)

Today's surfaces still render these components; they keep working on the
transitional token layer. New work does not add to them, and the design-system
gate ratchets their raw controls, native titles and color literals downward
(`scripts/frontend-design-ratchet.tsv`). Each row is deleted as its surface moves
onto the units above.

### Primitives (`codepuppy-ui/`)

| Component | Source (`codepuppy-ui/`) | Role | States |
| --- | --- | --- | --- |
| **Button** | `Button.tsx` + `button.css` | actions | default · hover · active · disabled · focus-ring; variants: neutral, accent-fill (`--a-accent-solid`), send (`--a-send`) |
| **Input** | `Input.tsx` + `input.css` | text entry | default · hover · focus-within (`--a-ring-focus`) · disabled · sm size · icon slot (no error/validation state yet) |
| **Dialog** | `Dialog.tsx` + `dialog.css` | modal | `--a-surface-raised` + `--a-scrim` + `--a-shadow-overlay`, `--a-z-modal` |
| **Toast** | `Toast.tsx` + `toast.css` | overlay notice (transient by default) | kinds: `info` / `success` / `error` (**no `warning`** — that's Banner-only); `ToastViewport`, `--a-z-toast`; auto-dismisses after 4 s unless `duration <= 0`, which pins it until the viewer closes it (`data-persistent`, `#771` — used by the extension IPC warning chokepoint) |
| **Tooltip** | `Tooltip.tsx` + `tooltip.css` | hover hint | positioned popover, four placements |
| **Banner** | `Banner.tsx` + `banner.css` | inline persistent notice | `info` / `success` / `warning` / `error`, with inline actions |
| **RiskTag** (风险标签) | `RiskTag.tsx` + `risk-tag.css` | read-only pill naming how risky an action or capability is; shared by the tool-approval panel header (`PermissionDialog.tsx`) and the capability-authorize rows (`extensions/ext-authz.tsx`); draft [`2026-11-13-1314-risk-tag/`](../2026-11-13-1314-risk-tag/frame.html) | `data-level` = `low` / `medium` / `high` / `critical` / `unknown`; one size; static only (not focusable, no hover); text is fixed to five words chosen by the component; tokens `--a-success/warning/error-subtle`, `--a-bg-muted`, `--a-text-tertiary`, `--a-text-secondary`, `--a-border-strong`, `--a-success/warning/error-on-subtle` |
| **Card** | `Card.tsx` + `card.css` | bounded block of read-only facts; no buttons inside — related actions go after it, right-aligned (same rule as `.a-dialog-footer`). Users: account popover balance card, cloud send boxes (#1686) | one variant: `--a-bg-subtle` fill, `--a-border-faint` 1px, `--a-radius-lg`, padding `--a-space-3`; no own margin; static only; optional `label` → `aria-label` |
| **KeyValueList** | `KeyValueList.tsx` + `key-value-list.css` | `<dl>` of rows, label left / value right, inside a Card | one size (`--a-text-sm`, `--a-leading-snug`, row padding `--a-space-1`); value states: value · pending「…」· unavailable「—」(`--a-text-tertiary`, `--a-text-xs`, screen-reader text for both glyphs) |
| **Base** | `base.css` | element resets / shared primitives for codepuppy-ui | — |

> Verify exact variants/states against the component CSS and `gallery.html`
> before relying on them — the table names the axes, the code is authoritative.

## Composition surfaces (page-level, not primitives)

`codepuppy-composer.tsx` + `codepuppy-composer.css` / `composer-shell.css` (the input
surface), `CodePuppyHome.tsx` + `home.css`, `CodePuppyOnboarding.tsx` + `onboarding.css`.
These compose the primitives above; see [`../PAGE-MAP.md`](../PAGE-MAP.md) for the
surface each belongs to.

## Reskin layers (partial surfaces — CSS over upstream DOM)

`composer-reskin.css` (the sole live reskin layer) re-skins **upstream opencode**
DOM with `--a-*` values without forking it. It is not a standalone component — it
retints an inherited surface. See the reskin pattern in
[`patterns.md`](patterns.md). Do not grow a reskin into a fork; if a surface
needs to become truly alpha, build it as an alpha surface behind the seam —
`settings-reskin.css`, `dialog-reskin.css`, and `timeline-reskin.css` were all
retired this way (REQ-090, REQ-125).

## Adding a component

1. Add it under the matching tier folder of `design-system/`, styled with `--a-*`
   only (add tokens to `design-system/tokens.css` first if needed), and export it
   from `index.ts`.
2. Light + dark, visible focus (`--a-focus`), `prefers-reduced-motion` respected;
   keyboard reachable, no native `title`.
3. Cover its behavior in `design-system.test.ts` (pure logic) or
   `test-component/design-system.cases.ts` (mounted), add a row here, and make sure
   it matches the approved gallery; a unit with no approved frame needs a design
   first.
