- To regenerate the legacy JavaScript SDK, run `./packages/sdk/js/script/build.ts`.
- After changing the public Protocol or Server `HttpApi`, run `bun run generate` from `packages/client`. Do not edit `src/generated` or `src/generated-effect` directly.
- Keep runtime dependencies directed from Schema to Core and Protocol, then from Core and Protocol to Server. Client runtime code may depend on Schema and Protocol but never Core or Server; `sdk-next` composes Client, Core, and Server.
- The default branch in this repo is `alpha`.
- Local `main` ref may not exist; use `alpha` or `origin/alpha` for diffs.
- Before handing work back (lanes) and after each merge (integrator), run `bin/check --static` in addition to the related tests. It runs the deterministic static gates (north-star guard against the local origin refs without fetching, NUL bytes, typecheck, contract lock, frontend design system, seed assets, docs links, context-injection inventory, module size) and the cross-package census tests (authority registry, execution file sites, old-name scan, north-star guard) in about 20 seconds, with no engine, browser or network. It is the only `bin/check` spelling lanes run.
- GitHub Issues and Alpha Delivery are the only live delivery state.
- `docs/README.md` is the current documentation entry point. Keep current
  architecture, contracts, runbooks, selected audits, and release history;
  delete superseded plans and trackers from the default branch.
- Knowledge, design, audit, decision, and runtime-rule corpora are protected
  assets. Documentation maintenance may index and validate them, but must not
  delete, rewrite, relocate, archive, or deduplicate them without explicit
  owner approval for that exact mutation.
- Runtime-loaded `.claude/rules/` is an execution asset, not ordinary docs.
  Report conflicts with code/contracts; do not silently rewrite the rules.
- Repointing any production path from one engine generation's API to another
  (v1 `session.*` ↔ v2 `v2.session.*`, config channels, permission events, and
  the rest) is its own Issue, its own PR, its own ADR, and its own behavioral
  gate — never a rider on a feature change. Rules and per-clause PR checks:
  [`.claude/rules/adrs/ADR-037-engine-generation-switch-is-its-own-change.md`](.claude/rules/adrs/ADR-037-engine-generation-switch-is-its-own-change.md).
- `.remember/` is ignored local state with zero authority and must not be
  committed. Do not delete a user's local memory unless explicitly requested.

## Effective architecture decisions (G11)

Read [ADR-062](.claude/rules/adrs/ADR-062-decision-lifecycle.md) and the [decision table](.claude/rules/DECISIONS.md) before imposing a constraint. Use `python3 scripts/adr.py --scope native` for Rust + Rune and also check `--scope engine` for engine work. The takeover ledger records provenance only. Verify authority against ADR-048#sovereignty and the approved generation spec. The [registry](docs/decisions/adr-registry.json) is generated. Cite only active clauses within scope. Partial decisions require the exact live key. Never enforce proposals, expired clauses, retired decisions, or old UI and v1 mechanisms outside their scope. Trial rules need explicit trial authorization. Follow successors and verify the approved spec before resolving ambiguity. Report only the affected gap. Historical links and implementation evidence confer no approval.

## CodePuppy native desktop boundaries

Use the [native architecture checks](scripts/native-architecture/README.md) and the [decision registry](docs/architecture/codepuppy-authority-registry.json) before changing the desktop boundary. The [phase-one criteria](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/spec.md#第一阶段架构验收) apply together. Owner ruling [U-15](https://github.com/impharaon/alpha-work/blob/main/docs/intents/originals/INT-codepuppy-native-upgrade.chat.md#u-15) authorizes phase one `T00–T05`: the 23-crate native Rust workspace in `codepuppy-desktop/` and the models/settings vertical slice. It assumes zero existing users, so native first launch initializes only the clean four-layer channel `U/` layout (`settings.json`, `config.jsonc`, `credentials/`, `state/`, `cache/`, `runtimes/`) with no legacy user data migration and no `default.dat` or `state/ui` dual-read. `packages/ui-mac` stays in maintenance-only mode without pure SolidJS directory reshuffling or legacy IPC consolidation. `T10+` feature rollout stays gated on `T05` passing G1–G4 verification.

- **G1 Unified configuration.** Derive all 68 channel paths from `codepuppy-storage` layout (`state/ui` is retired in native; pending cloud runs and archive cursor live under `state/cloud/`). Route authorized preference and user JSONC edits through `codepuppy-settings` with zero-side-effect reads. Keep preferences, user JSONC, credentials and durable state separate, isolate `EngineStoragePaths` whenever `U` is isolated, and never write a derived engine projection back to user files or share projections across engine purposes.
- **G2 Single decision authority.** Preserve all 10 OpenCode vs CodePuppy sole-authority boundaries and all 88 active registry takeovers across upstream updates. OpenCode owns Rune rendering primitives, agent turns, model wire protocol, engine model registration facts, tool execution, generic MCP runtime, plugin API, engine history/migrations, engine config interpretation and engine-side automation turn execution; CodePuppy owns all product UI/interactions (zero upstream brand/billing strings in `ui`/`feature`), product entry rules, routing/credentials, model catalog/defaults/verdicts, tool identity/policy/approvals (persist rule before sending `once`), MCP onboarding/OAuth/takeovers, package admission/SQLite ledger/JS supervisor, message projection/drafts/cards, config precedence/writes, and local schedules/recovery. The platform service owns settlement.
- **G3 Typed contracts.** Centralize shared zero-I/O entity IDs, 8 foundational primitives (`Sha256Digest`, `UtcTimestamp`, `MoneyMinor`, `RevisionToken`, `Redacted`, `EpochFence`, `MutationFailure`, `ResourceLease`) and cross-module models in `codepuppy-contracts` without `serde_json::Value` holes or unredacted secret `String` fields. Keep 100% parity with `CONTRACT_ROOTS`, `LAYER_LAYOUT`, `packages.db` tables and all 4 exhaustive recovery tables (`SelectedVerdict`, `PreflightBlockReason`, `PromptAdmission`, `SettingsWriteResult`). Never turn an ambiguous send into an automatic retry.
- **G4 Dependency direction & robustness.** Compose in `apps/desktop` across the 6-layer 23-crate DAG (`application`, `ui`, `feature`, `domain`, `adapter`, `contract`). Features depend only on `codepuppy-ui` and `codepuppy-contracts`; domains depend only on `codepuppy-contracts` with zero cross-domain edges; `codepuppy-ui` depends only on brand-free `anomalyco/rune` crates pinned to one Git URL/rev (`opencode-kit`, `opencode-runtime`, `opencode-platform`, `opencode-servers` and `rune-theme-opencode` are banned from `ui`/`feature` closures, and `opencode-ai` stays engine-process-only). Keep external I/O crates and `std/tokio::{fs,net,process}` in adapters, confine `#[cfg(target_os)]` and `WebSurfaceCarrier` to `codepuppy-platform`, inject `ClockPort` instead of ambient clocks/env in domains, and forbid `unsafe` and production `unwrap/expect/panic!` outside adapters.

Run `bun scripts/native-architecture/check.ts` for the focused check, then the applicable tests and `bin/check --static`. Once `codepuppy-desktop/Cargo.toml` exists, the check fails unless all 23 registered crates are present, and `native-architecture.fast.test.ts` runs the positive check and every mutation category against the real tree. Report the evidence for each affected boundary. A passing policy check alone cannot certify a native build or behavior.

## Branch Names

Use a short branch name of at most three words, separated by hyphens. Do not use slashes or type prefixes such as `feat/` or `fix/`.

Examples: `session-recovery`, `fix-scroll-state`, `regenerate-sdk`.

## Commits and PR Titles

Use conventional commit-style messages and PR titles: `type(scope): summary`.

Valid types are `feat`, `fix`, `docs`, `chore`, `refactor`, and `test`. Scopes are optional; use the affected package or area when helpful, e.g. `core`, `opencode`, `tui`, `app`, `desktop`, `sdk`, or `plugin`.

Examples: `fix(tui): simplify thinking toggle styling`, `docs: update contributing guide`, `chore(sdk): regenerate types`.

## Style Guide

### General Principles

- Keep things in one function unless composable or reusable
- Do not extract single-use helpers preemptively. Inline the logic at the call site unless the helper is reused, hides a genuinely complex boundary, or has a clear independent name that improves the caller.
- Avoid `try`/`catch` where possible
- Avoid using the `any` type
- Use Bun APIs when possible, like `Bun.file()`
- Rely on type inference when possible; avoid explicit type annotations or interfaces unless necessary for exports or clarity
- Prefer functional array methods (flatMap, filter, map) over for loops; use type guards on filter to maintain type inference downstream
- In `src/config`, follow the existing self-export pattern at the top of the file (for example `export * as ConfigAgent from "./agent"`) when adding a new config module.
- In Effect generators, bind services to named variables before calling methods. Do not use nested service yields such as `yield* (yield* Foo.Service).bar()`.

Reduce total variable count by inlining when a value is only used once.

```ts
// Good
const journal = await Bun.file(path.join(dir, "journal.json")).json()

// Bad
const journalPath = path.join(dir, "journal.json")
const journal = await Bun.file(journalPath).json()
```

### Destructuring

Avoid unnecessary destructuring. Use dot notation to preserve context.

```ts
// Good
obj.a
obj.b

// Bad
const { a, b } = obj
```

### Imports

- Never alias imports. Do not use `import { foo as bar } from "..."` or renamed imports like `resolve as pathResolve`.
- Never use star imports. Do not use `import * as Foo from "..."` or `import type * as Foo from "..."`.
- If a namespace-style value is needed, import the module's own exported namespace by name, for example `import { Project } from "@opencode-ai/core/project"`, then reference `Project.ID`.
- Prefer dynamic imports for heavy modules that are only needed in selected code paths, especially in startup-sensitive entrypoints. Destructure dynamic import bindings near the top of the narrowest scope that needs them so they read like normal imports. Avoid inline chains such as `await import("./module").then((mod) => mod.value())` or `(await import("./module")).value()`. Keep branch-specific imports inside the branch that needs them to preserve lazy loading.

### Variables

Prefer `const` over `let`. Use ternaries or early returns instead of reassignment.

```ts
// Good
const foo = condition ? 1 : 2

// Bad
let foo
if (condition) foo = 1
else foo = 2
```

### Control Flow

Avoid `else` statements. Prefer early returns.

```ts
// Good
function foo() {
  if (condition) return 1
  return 2
}

// Bad
function foo() {
  if (condition) return 1
  else return 2
}
```

### Complex Logic

When a function has several validation branches or supporting details, make the main function read as the happy path and move supporting details into small helpers below it.

```ts
// Good
export function loadThing(input: unknown) {
  const config = requireConfig(input)
  const metadata = readMetadata(input)
  return createThing({ config, metadata })
}

function requireConfig(input: unknown) {
  ...
}
```

- Keep helpers close to the code they support, below the main export when that improves readability.
- Do not over-abstract simple expressions into many single-use helpers; extract only when it names a real concept like `requireConfig` or `readMetadata`.
- Do not return `Effect` from helpers unless they actually perform effectful work. Synchronous parsing, validation, and option building should stay synchronous.
- Prefer Effect schema helpers such as `Schema.UnknownFromJsonString` and `Schema.decodeUnknownOption` over manual `JSON.parse` wrapped in `Effect.try` when parsing untrusted JSON strings.
- Add comments for non-obvious constraints and surprising behavior, not for obvious assignments or control flow.

### Schema Definitions (Drizzle)

Use snake_case for field names so column names don't need to be redefined as strings.

```ts
// Good
const table = sqliteTable("session", {
  id: text().primaryKey(),
  project_id: text().notNull(),
  created_at: integer().notNull(),
})

// Bad
const table = sqliteTable("session", {
  id: text("id").primaryKey(),
  projectID: text("project_id").notNull(),
  createdAt: integer("created_at").notNull(),
})
```

## Testing

- Avoid mocks as much as possible, you shouldn't be using globalThis.\* at all unless it's the only option.
- Test actual implementation, do not duplicate logic into tests
- Tests cannot run from repo root (guard: `do-not-run-tests-from-root`); run from package dirs like `packages/opencode`.

## Type Checking

- Always run `bun typecheck` from package directories (e.g., `packages/opencode`), never `tsc` directly.

## V2 Session Core

- Keep durable prompt admission separate from model execution. `SessionV2.prompt(...)` admits one durable `session_input` row before scheduling advisory `SessionExecution.wake(sessionID)` unless `resume: false` requests admit-only behavior. The serialized runner promotes admitted inputs into visible user messages at safe boundaries.
- Reusing a Session ID adopts the existing Session. Reusing a prompt message ID reconciles an exact retry only when Session, prompt, and delivery mode match; conflicting reuse fails. Historical projected prompts lazily synthesize promoted inbox records during exact retry.
- Keep `SessionExecution` process-global and Session-ID based. Its local implementation owns the process-local Session coordinator and discovers placement through `SessionStore` plus `LocationServiceMap.get(session.location)` only when a drain starts; no layer should take a Session ID. V2 interruption targets the active process-local ownership chain for that Session; idle or missing interruption is a no-op.
- Keep `SessionRunner`, model resolution, tool registry, permissions, and filesystem Location-scoped. Omitted `Location.workspaceID` means implicit-local placement; explicit workspace identity remains reserved for future placement semantics.
- Preserve one explicit `llm.stream(request)` call per provider turn and reload projected history before durable continuation. Do not bridge through legacy `SessionPrompt.loop(...)` or delegate orchestration to an in-memory tool loop.
- Keep local Session drains process-local until clustering is implemented. `SessionRunCoordinator` joins explicit same-Session resumes, coalesces prompt wakeups, and allows different Sessions to run concurrently. Advisory wakes drain eligible durable inbox rows only; post-crash continuation recovery requires a separate explicit design before it may retry provider work. A drain has no durable identity or transcript boundary.
- Keep delivery vocabulary explicit. Prompts steer by default and promote at the next safe provider-turn boundary while the current drain requires continuation. An explicit `queue` input remains pending until the Session would otherwise become idle; promote one queued input at that boundary, then reevaluate continuation before promoting another. Promoting any new user input resets the selected agent's provider-turn allowance; a batch of steers resets it once.
- Keep EventV2 replay owner claims separate from clustered Session execution ownership.
- Keep the System Context algebra, registry, and built-ins in `src/system-context`; keep Context Source producers with their observed domains, and keep Session History selection plus Context Epoch persistence Session-owned.
