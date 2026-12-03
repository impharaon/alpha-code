---
id: CONTRACT-alpha-code-platform-integration
summary: "Code Puppy platform integration"
title: Code Puppy platform integration
kind: contract
status: active
owners:
  - Code Puppy maintainers
last_reviewed: 2026-07-24
review_after: 2026-10-13
---

# Code Puppy platform integration

This contract describes the desktop side of the Code Puppy web and Code Puppy platform
integration. Service wire formats remain owned by their producer repositories.

## Ownership and authority

| Surface                                                          | Owner                            | Desktop seam                                 |
| ---------------------------------------------------------------- | -------------------------------- | -------------------------------------------- |
| Authorization code, refresh/session rotation, endpoint discovery | `alpha-web`                      | `codepuppy-auth.ts`, `codepuppy-endpoints.ts`        |
| Manifest-bound `upload_consent` issuance                         | `alpha-web`                      | main-process upload issuer client            |
| Chat archive turn upload (retention/moderation)                  | `alpha-web`                      | `chat-archive-uploader.ts`                   |
| Enabled moderation keyword list (desktop pre-send check)         | `alpha-web`                      | `moderation-keywords.ts`, `moderation-ipc.ts` |
| Model gateway and model registry                                 | `alpha-platform`                 | injected `alpha` provider                    |
| Cloud Jobs HTTP/SSE, artifacts, schedules, MCP facade            | `alpha-platform`                 | main-process clients and injected MCP server |
| Account summary and billing transactions                         | `alpha-platform` account service | main-process account client                  |

Current Code Puppy platform contracts are
[`cloud-jobs-v1.md`](https://github.com/jinjunnn/alpha-platform/blob/main/docs/contracts/cloud-jobs-v1.md)
and
[`account-billing.md`](https://github.com/jinjunnn/alpha-platform/blob/main/docs/contracts/account-billing.md).
Endpoint precedence is defined in
[`platform-endpoint-discovery.md`](platform-endpoint-discovery.md).

## Pinned Code Puppy contract consumer

The desktop consumes Code Puppy platform contracts through
`packages/codepuppy-contracts-consumer`. The package holds exactly two locks,
one per producer repository (#1895). `alpha-platform.lock.json` pins repository
`impharaon/alpha-platform` at immutable commit
`562d806df8a5dd24c5faccf3584001c1e5c1a7f1` and records the SHA-256 of every
vendored file under `vendor/alpha-platform/` — the wire schemas, limit and
environment documents, the cloud pipeline registry, the video, model catalog
(V4) and BYOK catalog (V2) contracts, and their producer, consumer and
negative fixtures. This pin is independent of `bun.lock`.

`src/types.generated.ts` is produced from the vendored schemas by
`scripts/generate-contract-types.ts`; `check:vendor` regenerates it and fails
when the committed file differs, so it cannot be edited by hand.

### Read tiers

Every contract is compiled in exactly one tier (`src/contract-tiers.ts`):

- **Strict** — token claims, upload manifests, cloud job requests, video
  inputs, the BYOK catalog, chat archive turn uploads and the
  signed catalog documents. These are credentials and consent, bytes the desktop
  sends, signed documents, or catalogs whose contents reach the engine's request
  configuration. An unknown field at any depth, an unknown enum value, or a
  wrong version is `contract-incompatible`.
- **Tolerant read** — account summary, ledger and account status, cloud job
  status and events, artifacts, API errors, tool results, the video results and
  model catalog V4. These are display and status reads: a field the producer
  adds, at any depth, decodes and is ignored, and a new classification value
  (`code`, `reason`, `kind`, `phase`, `action_id`, `provider`, `model`,
  `windows`) decodes. A wrong `schema_version` or discriminator, a missing
  required field, or a value outside a bound is still `contract-incompatible`.

Fixtures are always validated by the original, strict producer schema.

A BYOK catalog entry's `variants` reach the engine only through a fixed
allowlist of option keys (`reasoningEffort`, `reasoning`, `thinking`,
`codepuppy-models.ts`); `baseURL`, `apiKey`, headers and any other routing or
authentication key are dropped before the engine configuration is built.

Model catalog V4 is the only platform catalog generation the desktop decodes
(#1896; ADR-039). Because it is a tolerant read, the decoder does not close a
row's `variants`; the same allowlist (`catalogVariantOptions`,
`codepuppy-models.ts`) keeps only the reasoning keys. Each row's `limits` and
`capabilities.image_input` reach the engine as the model's `limit` and input
modalities. A request's output budget rises toward `limits.max_output_tokens`
only when the engine has not already narrowed it, and never past the remaining
context window (`packages/ext/src/output-budget.ts`). A snapshot without
`limits` (a V3-era cache) is invalid and is not read.

### Allowance refusals and wallet navigation

PRO omits `window5h` from active account plans. The desktop decoder preserves
that omission, and the sidebar and cloud preflight show only returned windows.
No mirrored-window inference or account-summary refetch supplies missing 402 facts.
OpenAI `error.code`, Anthropic `[failure_code=…]`, and `error.allowance` identify
allowance exhaustion independently of protocol. Reset timestamps use local time.
`route_usage_stopped` remains a separate billing-pause card.

The allowance-exhausted card offers only **开启余额扣费**, opening the configured
web origin's `/account`. Wallet-insufficient cards and the account sidebar keep
recharge, opening `/wallet?tab=recharge`; subscription opens
`/wallet?tab=subscription`. These pages use an in-app window without preload,
with `partition: "persist:codepuppy-wallet"`, context isolation, sandboxing,
Node integration disabled, and webviews disabled. In-window navigation, redirects, and
popups stay at the S13-resolved web origin over HTTPS, with HTTP allowed only
when that configured origin is `localhost` or `127.0.0.1`. Other HTTP(S) links
open in the system browser; other schemes are blocked.

### Ledger V1 hard cut

That pin carries the `LedgerPageV1` hard cut (`alpha-platform#101`). A ledger
entry is now an append-only *fact* — `seq` (descending page cursor), `op_id`,
`kind`, `domain`, a signed `amount`, and `created_at` in epoch milliseconds —
replacing the former mutable `{id, type, title, amount_fen, status}` row at an
unchanged `schema_version`. The change is deliberately breaking in place: no
dual-shape decoder exists, and a pre-cut page now fails closed.

Two consequences bind on readers of this surface. `amount` carries its sign, so
a credit and a debit are distinguished by the value and never by a separate
status. Its unit is chosen by `domain` — `wallet` counts fen, `allowance`
counts credits — so amounts from the two domains must never be summed.

The desktop's side of the platform deploy gate
(`contracts/v1/consumer-cutover-required.json`) is the consumer pin
[`fixtures/consumers/alpha-code-640/ledger-page.json`](../../packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-640/ledger-page.json),
which declares the released `ui-mac` version and is decoded by the shipped
strict decoder in this repository's own gate. It lives outside `vendor/`
because `vendor/` is hash-locked to upstream bytes and this fixture is authored
here.

The package is a consumer only: its schemas and fixtures are byte copies of the
pinned producer release, while its code supplies strict decoders and safe
`contract-incompatible` errors. CI verifies the vendored bytes against the lock
and runs both producer and consumer fixtures. Missing, unknown, future, or
otherwise invalid versions fail closed; no compatibility shim is selected.

The second lock covers the surfaces `alpha-web` owns. `alpha-web.lock.json`
pins repository `impharaon/alpha-web` at immutable commit
`c57db7a2eb79ab4fd3033c8bebb840a3131e7bc1` and records the SHA-256 of the
consumer fixtures that repository publishes for this desktop — endpoint
discovery (`codepuppy.web-identity.endpoint-discovery.v1`), the account summary
display projection (`codepuppy.web-account.summary.v1`) and the chat archive
turn upload and keywords responses — plus the account summary, chat archive and
catalog channel schemas, and the test vectors published with them. All of them
are vendored byte-identically under `vendor/alpha-web/`. In that schema
`balanceFen` is a signed integer: a negative balance is debt and is shown as the
ledger holds it, never clamped to 0 (#1853).

Those fixtures are exercised through the shipped decoders, not through a second
statement of the shape:
[`codepuppy-web-contract-fixtures.test.ts`](../../packages/ui-mac/src/main/codepuppy-web-contract-fixtures.test.ts)
feeds each fixture `value` into `decodeEndpointDiscovery()` and into the decode
function `fetchAccountSummary()` hands to the main cloud HTTP client
(`decodeAccountSummary()` in `codepuppy-account-summary.ts`). An upstream release
whose shape those decoders reject therefore turns the merge gate red as soon as
the pin is bumped. The account summary is decoded, not cast: a response that
breaks the published contract raises `contract-incompatible` and the
contract-health alert instead of reaching the renderer as a malformed summary.

The account summary is a tolerant read: a field the published schema does not
yet describe, at the top level or nested, decodes and is dropped by the
projection instead of blanking the account surface. A wrong `schema` or
`schema_version`, a missing required field, or a value the schema bounds still
raises `contract-incompatible`. An inactive plan is accepted with any non-empty
`id` and an optional `name`; only `id` and `name` survive into `AccountPlan`.
The one deliberate narrowing is the active branch, whose variant cannot be
built without `name`, both credit windows, `renewsAt` and `daysLeft`.

## Authentication flow

1. The main process creates PKCE S256 verifier/challenge and state, then opens
   `GET <web>/auth/authorize` with client `codepuppy`, redirect
   `codepuppy://auth/callback`, and OAuth grant metadata scope
   `openid profile platform`. The callback scheme comes from the route
   manifest, which is also what the installer registers with the OS; the
   previous client `alpha-code` and scheme `code-puppy` are not accepted
   (alpha-web#283).
2. Code Puppy web authenticates the user and returns a one-time authorization code.
3. The desktop validates state and exchanges the code and verifier at
   `POST <web>/auth/token`.
4. Code Puppy web returns a short-lived access JWT, rotating refresh token, session
   ID, and optionally a versioned endpoint discovery payload. Before
   persistence, the desktop decodes the JWT payload as the platform-access
   branch of `TokenClaimsV1` and requires v1 `iss`, `aud`, `token_use`,
   `purpose`, and `scope` claims. The issuer must be `codepuppy-web` and the
   audience `codepuppy-platform-api`; the previous-brand values (`alpha-web`,
   `alpha-platform-api`) are rejected, not accepted alongside (alpha-web#283).
5. The desktop does not request or mint purpose-specific tokens in this
   requirement. It only consumes a received token, and each route asks for the
   matching purpose. A purpose/scope mismatch fails the route and publishes a
   persistent visible contract failure; the token is never repurposed.
6. The desktop persists validated credentials in the main-process auth store, using OS
   `safeStorage` when available and restrictive file permissions for the
   documented fallback. Bearer values are never exposed to the renderer.
7. Refresh rotates the refresh token only after the new access claims validate.
   A contract-incompatible refresh remains a visible failure and cannot replace
   the last validated token. A rejected refresh degrades to logged out/BYOK;
   transient network or server failure keeps the still-valid token for a later
   retry. The desktop models refresh as `refreshed`, `still-valid`,
   `transient-failure`, or `invalid-grant`. Scheduling is driven by the stored
   `expiresAt`: the advance window is one third of the issued lifetime, capped
   at five minutes, so a 15-minute token is due after about ten minutes.
   Successful refresh, auth-state change, and system resume re-arm the
   scheduler; a 30-second minimum wake interval prevents clock-skew loops.
8. An expired token at cold start begins refresh immediately. The first
   sidecar fork waits at most 1.2 seconds for that same request, then starts
   local/BYOK availability while a slow refresh continues. A successful late
   result is hot-applied like any other refresh (item 9); it never restarts
   the running sidecar. Transient or invalid-grant results change nothing.
   Credentials last issued or refreshed under a different OAuth client id
   (every login stored by 0.1.24 or earlier, which carries no client marker)
   count as expired here regardless of `expiresAt`: they are not written to
   the engine environment, not returned to any main-process caller, and the
   cold-start path forces one refresh with the current client id before any
   platform call. A successful refresh records the client id beside the
   tokens in the same write, so the forced refresh happens once; a rejected
   one takes the logged-out path above, and a transient or
   contract-incompatible one keeps the platform `recovering` on no token
   (alpha-web#283, AC4).
9. A same-identity refresh does not restart the engine (REQ-236, `#1562`).
   Main atomically rewrites the model and cloud-connector credential files
   (same-directory temp file, fsync, rename), and the engine reads them at each
   request boundary: platform model requests through the extension's
   `chat.headers` hook (`CODEPUPPY_PLATFORM_AUTH_REF`), the governed cloud
   connector through a per-request `fetch` that resolves the reference in
   `CODEPUPPY_CLOUD_MCP_DEF`. The injected platform provider carries only a fixed
   non-credential placeholder key. A credential that cannot be read fails that
   request as an authentication error before it is sent; no cached or loaded
   value is used. If the set of present credentials changed since the last
   fork, or the hot write fails, main requests a `credential-change` restart
   and keeps the platform `recovering` until a fork that captured that token
   generation (or a newer one) becomes healthy. Every engine restart records a
   named reason in the startup timeline (`main.sidecar.respawn.fork.start`).

## Runtime seams

- **Main cloud HTTP client (#1895):** every main-process request to the
  platform, account, cloud and web hosts — account reads, Cloud Jobs and
  schedules, the platform model catalog, the BYOK preset catalog, upload consent
  issuance, chat archive and moderation keywords — leaves through one client
  (`main-cloud-http-client.ts`). It picks the credential by token domain and
  route purpose (`none` sends no `authorization`, which the BYOK catalog uses),
  stamps one `x-request-id` per logical request (reused across its retries),
  performs at most one single-flight refresh and one retry on a 401 unless the
  signed-in identity changed meanwhile (then `not-authenticated`, never a replay
  under the new identity), and retries 502/503/504 or transport failures only
  for requests marked idempotent, up to 3 attempts; a credentialed retry stops
  with `not-authenticated` if the identity changed during its backoff. A caller
  may pin the token (no refresh, never swapped for the current account's token);
  the chat archive uploader pins both the token and the identity epoch it read
  when an idle run started, so a queued turn is never sent with another account's
  bearer and the cursor holds instead. The plugin catalog channels
  (`catalog-channels.ts`) fetch through the same client with `none` by default:
  `index.ts` installs that transport at load (`setCatalogChannelDefaultFetch`);
  without it a refresh fails by name instead of falling back to a bare fetch.
  Rejection codes go through `platform-error-code.ts`; logs carry only the
  network layer and code. Calls to the local engine keep their own Basic
  authorization and never pass through it.
  The catalog channel base is derived as `${web}/catalog/v2` from the resolved
  endpoints. Explicit file uploads accept every non-video kind in the vendored
  `cloud-pipeline-registry.json`; any other kind is refused as
  `upload-kind-unsupported` before a file picker opens.
- **Model proxy:** platform mode sets the model gateway base and injects an
  `alpha` provider. BYOK providers remain direct and do not traverse Code Puppy
  platform.
- **Cloud Jobs:** renderer requests cross narrow IPC handlers; the main process
  calls the Cloud Jobs HTTP/SSE and artifact APIs with the main-held bearer.
  Submit, status, and cancel all speak the versioned platform#255 contract
  (`CloudJobRequestV1` / `CloudJobStatusV1` / `CloudJobCancelResultV1`):
  - *Idempotent submit:* `idempotency_key` is required by the wire contract and
    is minted exactly once per user intent inside main's envelope guard
    (`cloud-envelope-guard.ts`); a renderer-supplied key is rejected loud. The
    dispatch POST performs a bounded client retry (hard ceiling of 3 attempts,
    transport failures and 502/503/504 only) that re-serializes the *same*
    guarded envelope, so every retry of one intent carries the same key and the
    platform can collapse duplicates onto the original job
    (`idempotent_replay`). 401/403/4xx/429 answers are never retried.
  - *Cancel is server-decidable:* the cancel response is decoded strictly as
    `CloudJobCancelResultV1` (`accepted` + current status). The public status
    enum's seventh value `cancelling` means "cancel accepted, stop protocol not
    yet closed" — the desktop shows it as *cancelling*, never as cancelled, and
    only an SSE terminal event (`job.cancelled`/`completed`/`failed`) moves the
    UI to a terminal state. The pre-#255 unversioned cancel body fails closed
    as contract-incompatible; there is no compatibility branch.
  - *Status:* `cancelling` decodes as itself, and a dead dispatch arrives as
    `failed` plus `reason: "dispatch_dead"`, not as an eighth status value.
- **MCP facade:** the desktop login envelope carries an optional top-level
  `mcp_access_token` (REQ-144, `#1195`): a login-minted credential whose
  audience is the Cloud MCP resource, rotated with every ~10-minute envelope
  refresh and held opaquely by main (it never passes the `platform_access`
  claims decoder). The credential reaches the engine only through the A6
  `{file:}` secret channel: main mirrors it into the `CODEPUPPY_MCP_TOKEN` secret
  file, and the injected cloud server definition is
  `headers.Authorization = "Bearer {file:…CODEPUPPY_MCP_TOKEN}"` plus
  `oauth: false` — the engine substitutes the file at config load, so the token
  value enters neither the sidecar env nor `OPENCODE_CONFIG_CONTENT`. With
  `oauth: false` the engine constructs no OAuth provider, touches no
  `mcp-auth.json` entry, and opens no loopback: the interactive second
  authorization (structurally broken by ten-minute sidecar rotation,
  `#721`/`#1044`) is no longer a path, not a fixed one. At boot, before the
  sidecar forks, main sweeps the legacy interactive-OAuth `cloud` entry out of
  the shared `mcp-auth.json` once (third-party entries untouched; an
  unparseable file is left alone). When the credential is
  absent (logged out, or the issuer does not mint the field yet) the sidecar
  injects a credential-free `enabled:false` definition — no fallback to
  `CODEPUPPY_CLOUD_TOKEN`, no fallback to interactive OAuth, and never a `{file:}`
  reference to a missing file (the engine fails the whole config load on one);
  the disabled entry still overrides any inherited same-name definition. This
  also preserves `#1106`'s boot property on the new axis: a credential-less
  cloud server is disabled instantly instead of stalling boot. Third-party MCP
  servers keep their own `oauth`-object declarations and interactive flows
  untouched. The MCP facade fronts the same Cloud Jobs model; it is not a
  second execution truth.
- **Chat archive:** the login envelope carries a second optional top-level
  credential, `archive_access_token` (REQ-160, `#1324`), held opaquely by main
  on the same terms as `mcp_access_token` — whole-envelope overwrite on every
  refresh, absence clears it, and it never passes the `platform_access` claims
  decoder. Main subscribes to the engine's `/global/event` stream and, on each
  `session.idle`, reads that session's messages and POSTs every finished
  user→assistant pair to `/api/chat-archive/turns` as one `multipart/form-data`
  request (a `turn` JSON **string** field plus one `attachment_<i>` bytes part
  per attachment). The wire, its sixteen one-cause error codes and the client
  retry policy are owned by alpha-web's
  [chat archive upload contract](https://github.com/jinjunnn/alpha-web/blob/main/docs/contracts/chat-archive-upload.md);
  the properties this repository must not drift on are that **429 and 401 are
  both retryable and neither advances the cursor** (every other 4xx is terminal
  and does) and that an assistant message with no user predecessor is skipped
  rather than paired with a fabricated user message.

  **The 401 row is a deliberate divergence from that contract's response
  table**, decided 2026-09-18: the cursor is purely client-side state, and a 401
  says the same thing a 429 does — *the reason is not in this turn*. Access
  tokens live 15 minutes and refresh roughly every 10; after a sleep/wake or one
  failed refresh the credential is present but stale, and treating the resulting
  401s as terminal would advance the cursor past the entire backlog in one pass.
  `getArchiveAccessToken()` therefore also reports an expired credential as
  absent, which saves the request rather than replacing the cursor rule. Do not
  "fix" this back to terminal by reading the contract table alone.

  Two further admission rules live on the desktop side. Engine-owned
  **sub-sessions are never archived**: a session whose `parentID` is present is
  refused at session admission, because the "user" message inside a subagent
  session is text the parent model wrote, and archiving it would file the
  model's own words as something the user said. And the read walks **back**
  through `X-Next-Cursor` until it reaches the cursor, so a backlog longer than
  one page does not leave the older turns behind a cursor that jumped ahead.

  The cursor lives in `userData/chat-archive-cursor.json`, is minted at "now"
  the first time the feature runs — and is **re-minted whenever the signed-in
  account changes**, so "no backfill" is counted once per account rather than
  once per install. The account is identified by a hash of the `account.read`
  token's `sub`, which is stable across refreshes, and that tag is **stored in
  the cursor file and compared when the file is opened** — a process-local
  signal would miss the window where a new account signs in and the app
  restarts before any turn is archived, leaving the previous account's cursor in
  place. Neither `session_id` (it rotates on every refresh, so it would clear
  this account's own backlog every ten minutes) nor a missing tag (signed out is
  not a different account) triggers a re-mint. BYOK and user-defined providers
  are archived too;
  `billing_path` is derived by the server from `provider_id`. Upload failures
  are logged and never block the conversation.
- **Moderation keyword list:** the same `archive_access_token` also reads `GET
  /api/chat-archive/keywords` (REQ-160 AC2, `#1353`), an ETag-revalidated list
  of the currently enabled keywords. Main holds it, refreshes it on a timer
  **and again whenever the sign-in credential changes**, and answers one boolean
  over `codepuppy-moderation-check`; **the list itself never reaches the
  renderer**, because the route is credentialed precisely so it does
  not become a public oracle for composing a message that passes. Matching is
  plain case-folded substring containment — deliberately not a pattern language,
  so a keyword containing `%`, `_` or a regex metacharacter matches itself and
  nothing else — and it must stay **term-for-term identical** to alpha-web's
  `lib/moderation/keywords.ts`; the corpus that pins that equivalence is
  `packages/ui-mac/src/shared/moderation-keywords.parity.json`, whose
  expectations are hand-written literals rather than anything derived from
  either implementation.

  Two rules this repository must not drift on. **A 401 drops the cached list
  while a 5xx keeps it**: the contract's own response table says an outage must
  not be read as "the list is empty", whereas a dead credential means the list
  we hold no longer belongs to this machine's current identity. And **a list we
  could not read blocks nothing and says nothing** — fail-open, contrary to this
  repository's usual default, because the desktop check is a courtesy and not a
  boundary (it runs on the user's machine and can be bypassed there; the server
  re-applies the same list at ingest and only that produces evidence). Refusing
  to send on a check we never performed would stop real work on a judgement we
  never made. Fail-open is not the same as failing quietly, though (`#1387`):
  every path that ends in "we could not read the list" writes one log line
  naming the reason — including the two that used to return in silence, an
  absent credential and a 401 — folded so a reason that persists is said once,
  and a sync that came back empty-handed is retried within a minute instead of
  at the next quarter-hour. A cold start reaches for the list *before* the
  renewal scheduler has swapped out the expired persisted token, so without the
  credential-change trigger the desktop check stayed dark for up to fifteen
  minutes with nothing in the log to say so. The user-facing wording and the
  whole behaviour of the notice are owner-approved design, frozen at
  [`docs/design/2026-09-19-req160-send-blocked-notice/`](../design/2026-09-19-req160-send-blocked-notice/design.md)
  and merged into
  [`current/composer/design.html#send-blocked`](../design/current/composer/design.html#send-blocked).
- **Account:** transactions are decoded as `LedgerPageV1`/`LedgerEntryV1`
  before renderer projection. Account summary remains outside this pinned
  contract until its producer publishes a schema and does not block the ledger
  consumer. A summary 401 performs one single-flight refresh and one retry;
  successful refresh uses the same generation-latched sidecar token-rotation
  entry as scheduled and cold-start refresh.
- **Secret transport:** on each sidecar fork, login and BYOK secrets are
  mirrored into `0600` secret files. The sidecar allowlist carries non-secret
  endpoint configuration, while provider configuration carries file references
  rather than token values. Since `#1195` the platform-pays predicate is the
  `CODEPUPPY_MCP_TOKEN` secret file (its presence, together with the Cloud MCP URL,
  gates the live cloud registration and web-search sovereignty) — the predicate
  and the credential the cloud definition references are now the same fact.
  `CODEPUPPY_CLOUD_TOKEN` is still written and mirrored (it remains the
  `cloud.dispatch` purpose token for main-held Cloud Jobs calls) but is not a
  credential source for the Cloud MCP server and no longer gates it.
- **Sidecar continuity:** main publishes token-free `recovering` and `ready`
  states with a monotonically increasing sidecar generation. Pure token
  rotation re-forks on the same URL and password, rebuilds renderer SDK/SSE
  connections, and does not reload the page. Login, logout, auth-mode, proxy,
  and provider-key changes remain structural respawns and retain the existing
  renderer reload. Coalesced respawns escalate to structural when any queued
  request is structural. If a generation boundary intersects an active
  response, the renderer clears the local busy state, preserves an unsent
  draft, and reports the interruption; this is not durable provider
  continuation.
- **Catalog and account readiness:** model directory loading starts as soon as
  the directory SDK is available and runs in parallel with account summary.
  Account state gates platform entitlement and platform send permission only;
  it does not gate local/BYOK catalog rows. During transient recovery the
  renderer keeps previously rendered rows with a syncing state. An expired,
  unverified platform token is recovering and is never presented as usable.
  The transient/permanent split is decided by the HTTP status class of the
  rejection, never by the shape of the error string; a platform classification
  code changes what the user reads, not whether the client keeps retrying.
- **Classification-code envelope shapes:** a rejected platform request carries
  its stable classification code in one of two slots. The cloud surface uses a
  flat body, `{"error": "<prose>", "code": "<code>"}`; the gateway surface uses
  a nested one, `{"error": {"message": "<prose>", "code": "<code>"}}`, which is
  structurally required on the Anthropic wire it also serves. The desktop reads
  both, **top level first**, and treats only a code matching
  `/^[a-z][a-z0-9_]{2,63}$/` as a code. When neither slot carries one the
  desktop keeps `http-<status>` rather than guessing, and it never falls back
  to either prose slot — `error` and `error.message` may carry paths or tenant
  identifiers and do not reach the UI. Reading is one-way: this repository does
  not require the platform to converge the two shapes, and adding the nested
  slot leaves the producer-side rule of `alpha-platform`'s
  `docs/contracts/cloud-jobs-v1.md` (schedule refusal codes stay in the
  top-level slot, never under `details`) untouched. There is **no continuous
  gate** on the cross-repository shape: the desktop criteria are synthetic
  fixtures, so a platform change to either envelope will not turn this
  repository red on its own.
- **Error-code namespaces overlap by construction:** a rejection's `error`
  string is a presentation slot that carries both platform classification codes
  and desktop-minted names. The platform code shape
  (`/^[a-z][a-z0-9_]{2,63}$/`) has no hyphen, so every single-word local name —
  `cancelled`, `network`, `disk`, `forbidden`, `unauthorized`, `retryable` — is
  a string the platform can also emit; only hyphenated local names such as
  `not-found` or `sha256-mismatch` are structurally unforgeable. No control
  flow may compare that string. Facts the desktop owns travel in structural
  slots that only the main process writes: an artifact download that the user
  cancelled carries `cancelled: true`, and the chokepoint arm that surfaces a
  platform code never writes it. Adding a platform code named after a local
  mint therefore changes what the user reads and nothing else.

Login activates platform mode through a structural sidecar respawn when the
first fork does not already contain that auth generation. Logout clears token
state and structurally re-forks without platform credentials.

### Presenting a refused cloud schedule

A platform classification code is a *structural* slot, not display text. Main
carries it out of `upsertCloudSchedule` / `deleteCloudSchedule` and through the
`automations-save` IPC result as `code`; the renderer — the only layer that has
i18n — turns it into a sentence. The renderer must never parse main's `reason`
string: that string is a log line whose Chinese prefix is a main-side literal,
and deriving presentation from it would make the copy collapse back to a raw
code the moment the prefix changes.

- **Coded refusals get human copy.** The mapped set is exactly what the desktop
  registration envelope can actually provoke: the schedule validator's
  `schedule_name_invalid`, `schedule_cron_invalid`,
  `schedule_interval_too_tight`; the per-tenant `schedule_limit_reached`; the
  413 `control_envelope_too_large`; and the two 429 buckets `rate_limited` and
  `account_admission_rate_exceeded`. The four transport pseudo-codes minted
  desktop-side (`not-authenticated`, `unauthorized`, `no-cloud-endpoint`,
  `network`) reuse the dispatch surface's existing copy.
- **Four registered codes are deliberately not mapped.** The envelope built by
  `cloud-schedule-config.ts` is structurally fixed
  (`autonomy: "pipeline"`, `kind: "research"`, `input: { question }`, no
  `budget`, no `policy`), so `schedule_autonomy_unsupported`,
  `schedule_upload_unsupported`, `schedule_budget_cap_exceeded`, and
  `denied_paths_unenforceable_for_execution_form` cannot be reached from this
  surface. Writing copy for them would be a branch that never executes.
  (`denied_paths_…` *is* reachable on the **dispatch** surface and has copy
  there; the schedule surface is a different envelope.)
- **Unknown codes pass through verbatim.** An unrecognised code is rendered
  inside a localized template that still contains the code itself, so a newly
  registered platform code gives the user something searchable and reportable
  rather than a generic apology — and makes a stale desktop mapping visible.
- **Desktop copy never restates the platform's numeric caps** (schedules per
  tenant, name length, minimum interval, envelope bytes). Those numbers live in
  alpha-platform; a copy here is a cross-repo constant duplicate that drifts
  silently. Refusals that the desktop decides *before* sending (a schedule
  shape the cloud leg cannot express) carry a desktop-minted kebab-case code,
  which is grammatically disjoint from platform snake_case classification
  codes.

There is no automated cross-repo check that the desktop's mapped set still
matches the platform registry: when alpha-platform renames or adds a schedule
refusal code, the desktop silently falls back to showing the raw code and
nothing turns red. That gap is tracked separately.

## Explicit cloud file upload and conditional consent

Only the desktop's explicit Cloud Jobs file picker enters the upload-consent
protocol. Model prompts and attachments are not uploads under this contract.
Existing `input.diff` and `code-review` dispatch remain the v1
`grandfathered` egress classes: they are neither disabled nor retrofitted with
an upload manifest. Cloud schedules, bounded-agent envelopes, and the MCP
sidecar have no upload-consent field or token channel.

The main process is the sole upload authority. The renderer can request a
`code-review` file selection and can later confirm or cancel a main-issued
opaque request ID. It cannot provide paths, file bytes, a manifest, a consent
decision, or a token. Main asks the user for one project root and an explicit
set of files, resolves the canonical paths, rejects missing, outside-root,
symlinked, duplicate, non-regular, unreadable, and non-UTF-8 inputs, then reads
and freezes the exact content in memory. An empty or unverifiable selection is
cancelled; it never becomes a whole-project selection.

For that immutable snapshot, main creates the vendored `UploadManifestV1` with
the access-token `sub` as `tenant_id`, normalized relative paths, byte sizes,
per-file SHA-256 summaries, total count and bytes, creation time,
`retention_class`, the required `explicit.file-upload` egress declaration, and
`consent_required`. It validates the schema plus count/total/path-uniqueness
invariants and hashes the exact JSON string later sent to the Cloud Jobs
gateway. Admission fails before issuance above 256 files, 100 MiB total, or
the existing 256 KiB control-envelope limit. The latter is normally the
tightest v1 bound because explicit UTF-8 contents travel inside that envelope.

Client classification is intentionally broader than the platform fallback.
It detects email, bare mainland-China mobile numbers, E.164 numbers (including
sentence-final punctuation), Chinese identity-number shapes, private-key and
credential patterns, and credential-sensitive paths. Pure code and unrelated
numeric content do not become sensitive merely for containing numbers.
Classifier exceptions or malformed results fail closed as sensitive. When no
protected information is found, main dispatches immediately and the renderer
shows one non-blocking transparency line. When protected information is found,
the renderer uses the approved house Dialog/Button surface to show the bounded
file preview, findings, purpose, and retention; cancel mints nothing and sends
nothing.

After confirmation, main reacquires a `cloud.dispatch` access token and
requires the same valid `sub`, then calls the Code Puppy web-owned
`POST <web>/auth/upload-consent` issuance seam. The request carries the exact
manifest JSON and its SHA-256. Code Puppy web must return the vendored
`upload_consent` JWT branch (`iss=codepuppy-web`, `aud=codepuppy-platform-upload`,
`token_use=upload_consent`, `purpose=artifact.upload`). Main checks its subject,
expiry, manifest ID, manifest SHA-256, and egress declaration before sending
the frozen request to Cloud Jobs with `X-Alpha-Upload-Consent`. The desktop
does not call or describe a Code Puppy platform issuance API. Deployment of the
real Code Puppy web issuer remains a Code Puppy web integration prerequisite; desktop
tests use a mocked issuer response.

Pending consent is one-shot process memory, scoped to the requesting renderer,
and consumed before issuance begins. It is never stored in project prefs.
Tokens, manifests, and file bytes never cross preload; handler return values
are checked again at runtime. Upload errors log only a stable code and omit
bearers, issuer responses, and absolute paths. Any attempt to inject upload
control fields through an ordinary renderer or agent envelope fails with
`upload-main-gate-required`.

## Managed cloud artifact persistence

Cloud artifact bytes remain in the main process and stream to a unique `.part`
file below `<project>/.codepuppy/runs/<run>/artifacts/`. After length and digest
verification, every production download must pass the project-owned artifact
quota finalizer; no caller has direct final-rename authority.

The descriptor entering this existing alpha-work#1/#2 pipeline is decoded as
the pinned `ArtifactDescriptorV1`. Artifact lists, HTTP results, and MCP results
carry descriptors only. Legacy metadata or inline content is rejected, and a
content-endpoint 404 does not trigger an inline compatibility request.

The admission guarantee has a deployment precondition: the artifact root must
be on a local filesystem with a locally coherent directory namespace. NFS,
SMB, remote FUSE, and other cross-machine shared/network volumes do not satisfy
this precondition. The desktop does not attempt runtime volume-type detection.
User space has no reliable, non-bypassable predicate across filesystem type
numbers, mount-table formats, and parent-path replacement between a check and
the later open/rename. Operators must confirm the placement as described in the
[artifact quota reservation recovery
runbook](../runbooks/artifact-quota-reservation-recovery.md#deployment-precondition).

If the artifact root is placed on a cross-machine shared volume, delayed or
incoherent namespace observations can cause contenders to miss peer
reservations or committed files and admit more run count, run bytes, or project
bytes than the configured quota. This residual is confined to quota
over-admission; it does not expand the finalizer's path authority, corrupt
artifact bytes, or grant privileges. The desktop does not implement remote
cache convergence or cross-client coordination.

The desktop creates one random UUID machine identity at
`<userData>/artifact-quota-machine-id`, mode `0600`, and reuses it without
rewriting it. This installation identity, not `hostname()`, identifies records
eligible for same-machine dead-PID cleanup.

Each finalization attempt first creates and fsyncs exactly one owner-unique
reservation with an exclusive `O_EXCL` open at
`<project>/.codepuppy/runs/<run>/reservations/<startedAt>-<uuid>.json`. `startedAt`
is a fixed-width sortable value derived from millisecond wall-clock time; it
does not claim microsecond clock precision. The immutable record is
`{pid, machineId, declaredBytes, startedAt, uuid}`. A path is owned only by the
attempt whose UUID created it.

Admission scans reservations before final files. Run usage is committed regular
files plus the count and `declaredBytes` of every reservation below that run;
project usage is committed regular files plus `declaredBytes` from every run's
reservations. The committed scan includes legacy files that are not in a
manifest. It excludes uniquely named `.part` staging files. The finalizer checks
all of these limits before the atomic final rename:

- 100 MiB per artifact;
- 256 committed artifacts and 512 MiB per run; and
- 5 GiB across the managed project.

The committed scan already contains the current final target when one exists.
Admission therefore never subtracts an earlier target-size or target-existence
snapshot: the formula is committed usage plus all reservations, including the
caller's own full declaration. Replacing an existing target can conservatively
charge both the old final and the new declaration until rename. This can reject
a replacement that would fit after overwrite, but it removes the shared-target
check-then-act window; there is no stale value deducted after another finalizer
or `removeArtifact` changes the target.

If the combined usage is within every applicable limit, the attempt is
admitted. If it is over a run or project limit, conflicting reservations are
ordered lexicographically by `(startedAt, uuid)`. An attempt with a strictly
smaller conflicting key present deletes only its own reservation and returns
the stable, retryable `over-limit` detail
`artifact quota admission yielded to an earlier reservation`. The minimum-key
attempt subtracts all strictly greater reservations and reevaluates; it is
admitted when committed usage plus its own reservation fits. Thus greater keys
yield while the minimum key progresses, rather than all contenders repeatedly
colliding on one shared pathname. Before the minimum key performs its final
rename, it asynchronously rescans until every greater conflicting reservation
has either yielded or committed. Rescans run at most every 20 ms and are
subject to both a 5-second deadline and a 250-round ceiling. Reservation and
committed traversal uses asynchronous directory reads and stats, with an
explicit event-loop yield every 32 visited entries. The former 10,000-entry
limit is a cooperative scan slice: reaching it yields while retaining the
directory-entry position, recursive call stack, and accumulated usage, then
resumes the same complete reservation-before-committed scan.

The first complete admission scan has its own 30-second wall-clock budget. This
is deliberately wider than the 5-second contender-convergence budget because
it covers one full project traversal and allows stable projects well beyond one
10,000-entry cooperative slice to complete, while still bounding a very large,
slow, or continuously growing tree. Reaching 30 seconds returns stable
`retryable` detail `quota scan timed out`; no partial scan is admitted. A
convergence rescan is clipped directly to its remaining 5-second global budget
and likewise never admits a partial scan. The finalizer also races its
asynchronous wait-path owner-reservation recheck against that convergence
deadline. Exhausting a deadline or the round ceiling never admits. This
convergence step closes the case where a smaller key is published after a
greater key already completed its first decision: the smaller attempt observes
the greater reservation until its final file becomes chargeable, then
reevaluates instead of double-admitting.

Immediately before rename, the admitted attempt asynchronously rechecks the
open staged-file descriptor and the staged pathname against the initially
captured `dev`/`ino`, requires both to remain regular files, and requires both
actual sizes to equal `declaredBytes`. A changed inode or size returns stable
`staging-changed` and is not committed. It then asynchronously reopens its
reservation with `O_NOFOLLOW`, binds fd and pathname by `dev`/`ino`, and requires
the inode and exact bytes to match the record it created. Missing or changed
reservation state returns stable `retryable`. The admitted attempt then
atomically renames its own `.part` to the final target and deletes only its
still-identity-matching reservation.

After a retryable convergence or scan timeout, self-reservation reread/delete
gets an independent 100 ms application wait budget and staged-handle close gets
a separate 100 ms application wait budget. If either budget expires, the state
machine stops awaiting that cleanup and returns the already selected error; it
does not proceed to final rename. A cleanup syscall already issued may settle
later, but no later unlink is started after an over-budget reservation reread.
The safe worst case is an unremoved self-reservation that remains charged and
reduces available capacity. Normal event-loop scheduling can add timer jitter;
these budgets do not claim that the operating system cancels in-flight I/O.

Scanning reservations before final files is required on the supported local
filesystem: the owner transitions from reservation-only, through a conservative
reservation-plus-final overlap, to final-only, so a concurrent scan observes at
least one side of every commit. Quota exhaustion, malformed or unreadable
reservation state, scan timeout, or unreadable committed usage fails closed.
Errors expose a stable category and bounded quota figures, not local paths,
descriptor metadata, bearer values, or response content.

A crash before rename leaves the reservation charged even though the unique
`.part` remains excluded. A crash after rename but before reservation deletion
charges both the final file and reservation. This is intentionally fail-closed:
a crash cannot leak capacity. A later scan may unlink another reservation only
when its `machineId` equals the persistent local installation identity and PID
liveness conclusively returns `ESRCH`; `EPERM` means live, and foreign-machine,
malformed, live, or indeterminate records are never cleaned. A successful lazy
unlink remains charged for that scan and affects only a later full rescan.
Cleanup failure also keeps the reservation charged.

The owner recheck makes the two PID uncertainty directions safe: a dead owner
misclassified as live remains conservatively charged, while a live owner whose
reservation is mistakenly deleted detects the missing identity before rename
and returns `retryable`. Cross-owner deletion is therefore restricted to the
explicit same-machine plus conclusively-dead-PID recovery case; it is not a
general ownership transfer. Diagnostics and recovery boundaries are defined by
the [artifact quota reservation recovery
runbook](../runbooks/artifact-quota-reservation-recovery.md).

### Ownership and modification points

The complete write surface for this artifact state machine is:

- Reservation directory `mkdir` creates only shared structural parents and is
  idempotent; it does not claim or rewrite a peer record.
- Reservation `O_EXCL` create, write, and fsync target the caller's random
  UUID pathname. Normal failure, yield, and success unlink only that same path
  after fd/path identity and exact-content revalidation.
- Lazy cross-owner reservation unlink is the sole recovery exception. It is
  allowed only for the same persistent `machineId` plus a PID conclusively
  reported dead, and the removed declaration remains charged for the current
  scan.
- Final rename moves the caller's unique `.part` into the run-owned final
  artifact pathname. It may replace an existing final directory entry; that
  authority comes from the finalizer being the sole commit point for the
  caller-selected managed run target. The conservative quota formula does not
  pre-delete or subtract the replaced entry.
- `removeArtifact` may unlink a final file only after resolving the selected
  manifest entry inside the managed run path. Its authority is the explicit
  artifact-removal/GC operation; a failed final unlink leaves the manifest
  unchanged.
- The downloader's failure cleanup may `rm` only its invocation-unique `.part`
  pathname created with `O_EXCL`. It never removes a peer `.part` or a final
  target.

## Invariants

- Code Puppy web is the authority for public identity and desktop sessions; Code Puppy
  platform verifies its JWT and owns enforcement, metering, jobs, and ledger.
- The renderer never receives access, refresh, provider, MCP, or account
  bearer values.
- The model gateway and Cloud Jobs/MCP worker are separate endpoints.
- Versioned endpoint discovery accepts HTTPS or loopback HTTP only; an
  unversioned, partial, future, malformed, or unsafe discovery payload fails
  atomically without falling through to another precedence layer.
- Contract failures are recorded without tokens or payloads, returned to the
  caller, and exposed through a persistent renderer `role=alert` banner.
- Any modification to synchronized upstream paths follows the sovereignty
  ladder in ADR-029. This contract does not reinstate the superseded claim that
  all integration must be additive-only.
- Active gaps and rollout state belong in GitHub Issues and Alpha Delivery,
  not in this contract.
