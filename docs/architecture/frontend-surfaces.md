---
id: ARCH-alpha-code-frontend-surfaces
summary: "Frontend surface composition"
title: Frontend surface composition
kind: architecture
status: active
owners:
  - alpha-code maintainers
last_reviewed: 2026-12-05
review_after: 2027-01-18
---

# Frontend surface composition

## Authority

[`frontend-surface-manifest.ts`](../../packages/ui-mac/src/shared/frontend-surface-manifest.ts)
is the descriptive ledger for top-level frontend composition boundaries. It
records lineage, target, mount, and source facts, but it does not register or
decode routes. It covers URL pages and non-URL surfaces because the Code Puppy
renderer mounts both:

- `route`: a page or compatibility redirect owned by the in-app router;
- `overlay`: a full-page workspace, modal, or transient layer above the current route;
- `inline`: a shell or route slot such as sidebar, composer, or timeline;
- `boot`: a recovery host that runs before or while the renderer starts.

The manifest records durable implementation facts only. Requirement status,
priority, ownership assignment, and planned delivery remain in GitHub Issues and
Alpha Delivery.

[`route-manifest.ts`](../../packages/ui-mac/src/shared/route-manifest.ts) is the
separate executable authority for formal route identity, parameter schemas,
path/query encoding, and the single leaf-or-redirect composition seam. It is
data and a contract, not a copy of the upstream Router runtime or page tree.

## Classification

Each entry separates two facts that must not be conflated:

- `lineage` describes the implementation composition: `alpha`, `opencode`, or
  `hybrid`;
- `releaseSurface` optionally links a route leaf to the startup resolver, whose
  effective `alpha` or `legacy` mode and reason can vary by release default,
  environment override, or pin. Surface crash diagnostics never change composition.

A Code Puppy-looking takeover that still depends on an upstream DOM anchor is
`hybrid`, not a completed Code Puppy replacement. A runtime `legacy` result does not
rewrite the static lineage; it selects the upstream leaf for that renderer
lifetime.

## Window shell (ADR-056..058, shipped in `v0.3.2`)

The renderer has no upstream application host. `RootShell`
(`packages/ui-mac/src/renderer/shell/root.tsx`) owns the provider stack in
dependency order — platform host → theme → commands → dialogs → tabs/layout →
engine server and its sync store (`stores/` + `services/`) → engine connection
gate — and `AppShell` (`shell/app-shell.tsx`) composes the window:

- **Four modes** — 对话 / 定制中心 / 自动化 / 设置 (`shell/mode.ts` is the single
  writer). Settings is a dedicated mode rendered by `features/settings`, not an
  overlay above another page. Only 对话 is kept alive: leaving it hides it with
  `display: none`, so drafts, reading position, and terminals survive the switch.
- **Command palette** (`features/command-palette`, `⌘K`) collects sessions,
  files, settings sections, extensions, and commands from `shell/palette-sources.ts`.
- **Session right rail** (`features/preview/session-right-rail.tsx`) has three
  permanent tabs 审查 | 文件 | 终端 plus at most one dynamic 预览 tab; there is no
  separate artifacts tab. Native `WebContentsView` previews and MCP app views are
  shown, hidden, and positioned only by the main-process `NativeViewCoordinator`
  (`packages/ui-mac/src/main/native-view-coordinator.ts`), which reads the
  current mode and modal state, so leaving 对话 or opening a modal hides them.
- **Approvals** — non-blocking task and MCP requests dock above the composer as
  `ApprovalDockCard` (`features/session-dock`), so the conversation stays
  readable; cases that require explicit agreement use the blocking
  `ConsentDialog`. Both come from `design-system/patterns/approval.tsx`.

Recovery has two lifecycle slots under one Code Puppy owner: a dedicated renderer
window before the product window for DbSafety decisions, and one runtime overlay
host for engine and surface incidents.

The manifest still records Settings as `overlay.settings` with an `app-root`
host; its durable Settings authority is excluded from the generic renderer store
bridge and is reachable only through the typed Settings adapter, which serializes
reads and writes and rebases field-level changes on the current authority instead
of persisting a stale full-store snapshot. The Settings page receives the active
workspace directory from the shell. Surfaces outside a session subtree, such as
定制中心, read the project through the `CodePuppySessionIdentity` channel
(`codepuppy-ui/active-session-directory.ts`, resolved by
`codepuppy-ui/settings-directory.ts`): the session surface publishes the identity
it has resolved, and the resolver reads the sidebar project list first and falls
back to that channel, because the sidebar list is filtered
(`sidebar/worktree-filter.ts`). A miss means *no* directory — those sections stay
fail-closed and never fall back to a default project.

The inventory is intentionally limited to top-level ownership boundaries. Tabs,
popovers, controls, and render helpers belong to their enclosing surface unless
they acquire an independent host or navigation lifecycle.

Permission confirmation is a Code Puppy-owned overlay mounted once inside the active
session provider tree. Its narrow surface client reuses that session's current
server/directory SDK and existing event emitter for pending-request list, asked/replied
events, and atomic replies; it does not create a parallel SDK client or SSE stream.

## Route contract

The versioned route manifest is the only Code Puppy codec for the current application
URL vocabulary. Its parser, href builder, and navigation targets all consume the
same path/query descriptors:

```text
/                                      home
/:dir                                 compatibility redirect
/:dir/session?prompt=...              draft admission
/new-session?draftId=...              draft page
/:dir/session/:sessionId              durable session
```

Settings, Dialog, and Recovery also have unique manifest identities and empty
parameter schemas, but remain non-URL system surfaces. Invalid directory data,
missing parameters, unknown routes, unsupported manifest or route versions, and
corrupt links select the Recovery identity with a deterministic error code.

The Electron renderer uses `MemoryRouter`, so the application route and the
shell document path may differ. Code that decides product navigation reads the
router location; shell diagnostics may read `window.location` but must not treat
`/index.html` as the current product page.

Router providers, layouts, and route registration are Code Puppy-owned (ADR-056)
and are not duplicated by this contract: `ShellRoutes`
(`packages/ui-mac/src/renderer/shell/root.tsx`) mounts one `MemoryRouter` whose
only parser is `route-manifest.ts` via `shell/routes.ts`. A primary workspace that
needs deep links and navigation history belongs on a route; a transient
confirmation or contextual picker remains an overlay.

## Development inspector

Development builds derive the Frontend Surface Map from the canonical manifest.
Open it with the `MAP` control or `Cmd/Ctrl + Shift + M`. It provides:

- lineage and mount filters;
- current router and shell locations;
- route transitions generated from manifest edges;
- resolved Code Puppy/Legacy mode and resolution reason;
- current mount highlights, source paths, owners, entrypoints, and fallbacks.

The inspector is dynamically imported only when `import.meta.env.DEV` is true.
It is not a product route and is absent from production builds.

## Change discipline

Any change that adds, removes, replaces, or relocates a top-level surface must
update the manifest in the same change. The manifest tests enforce unique IDs,
valid internal transition targets, real source files, canonical route-identity
mapping, and coverage of every mount kind. Route-manifest tests separately
enforce route/version uniqueness, path/query round trips, and fail-closed
recovery. Runtime mount tests remain responsible for the stronger XOR claim that
a Code Puppy leaf and its upstream fallback are never active as competing owners at
the same seam.
