// The six axes ADR-037#switch asks about, for one possible switch: the model protocol of the managed engine from the
// TypeScript `@opencode/ai` to the Rust `opencode-ai`. Every answer rests on source text that is looked up in git when
// the receipt is written, so a line number is never typed by hand and a text that is gone stops the run.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import type { SWITCH_AXES } from "../native-architecture/g9"

/** A text that stands on exactly one line of `file`. */
type Anchor = readonly [file: string, text: string]
type Axis = {
  question: string
  /** Where the managed engine of today answers it. */
  today: readonly Anchor[]
  /** Where the pinned upstream, its Rust SDK included, answers it. */
  target: readonly Anchor[]
  /** Scenarios of the receipt that showed it over the wire. */
  shownBy: readonly string[]
  /** What is still missing. A switch is allowed only when this is empty for every axis. */
  open: string
}

const RUST = "packages/ai-rs/crates/opencode-ai/src/"
const RUNNER = "packages/core/src/session/runner/"
const EXTENSION = "packages/ext/src/plugin.ts"

export const AXES: Record<(typeof SWITCH_AXES)[number], Axis> = {
  credentials: {
    question: "Does the Rust SDK get the same credential, and only that one?",
    today: [
      [EXTENSION, 'await context.session.hook("http.request", (event) => {'],
      ["packages/ext/src/platform-credential-header.ts", "export function platformRequestCredentialHeader(input: {"],
    ],
    target: [
      [RUST + "transport/mod.rs", "pub trait HttpMiddleware: Send + Sync + 'static {"],
      [RUST + "provider.rs", ".find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))"],
    ],
    shownBy: ["platformGateway", "byok", "customEndpoint"],
    open: "No bridge carries the http.request hook into an HttpMiddleware. from_env() reads the keys of the environment, so a bridge has to pass an explicit key or AuthSource::None on every call.",
  },
  toolRuntime: {
    question: "Do tools still run in the one tool runtime of the engine?",
    today: [[RUNNER + "step.ts", "return input.prepared.executeTool({"]],
    target: [
      [RUNNER + "step.ts", "return input.prepared.executeTool({"],
      [RUST + "schema/events.rs", "ToolCall(ToolCallEvent),"],
      [RUST + "client.rs", "pub fn agent_loop(&self, request: Request) -> LoopCall<'_> {"],
    ],
    shownBy: ["platformGateway"],
    open: "The tool call arrives whole, but the request that carries a tool result back was not sent through the SDK. agent_loop would run tools in Rust and must stay unused.",
  },
  pluginHooks: {
    question: "Do model.request, http.request and http.response still run once for every request?",
    today: [
      ["packages/core/src/session/model-request.ts", 'const modelHook = yield* hooks.trigger("session", "model.request", {'],
      ["packages/core/src/session/model-request.ts", 'const after = yield* hooks.trigger("session", "http.response", {'],
      [EXTENSION, 'await context.session.hook("model.request", (event) => refuseOutsideProviderAllowList(event, providerAllowList()))'],
    ],
    target: [
      [RUNNER + "step.ts", "const providerStream = llm.stream(input.prepared.request, input.prepared.options).pipe("],
      ["packages/server/src/process.ts", 'export const start = Effect.fn("ServerProcess.start")(function* <E, R>('],
    ],
    shownBy: [],
    open: "start(), the entry of the managed engine, takes no layer replacement, so there is no seam at which the hooks could meet the SDK. Nothing of this axis ran with the SDK.",
  },
  events: {
    question: "Does the engine read the stream events of the SDK?",
    today: [[RUNNER + "publish-llm-event.ts", 'export const createLLMEventPublisher = (bus: Pick<Bus.Interface, "publish">, input: Input) => {']],
    target: [
      [RUNNER + "publish-stream-event.ts", 'export const createStreamEventPublisher = (bus: Pick<Bus.Interface, "publish">, input: Input) => {'],
      [RUST + "schema/events.rs", "pub enum StreamEvent {"],
    ],
    shownBy: ["platformGateway", "byok", "customEndpoint"],
    open: "Text, tool input, tool call and usage events were seen in Rust. That their JSON equals the events the TypeScript publisher reads was not compared.",
  },
  persistence: {
    question: "Does one writer keep the messages, and can the next request replay them?",
    today: [["packages/core/src/session/projector.ts", "(batch) => db.insert(SessionMessageTable).values(batch).run().pipe(Effect.orDie),"]],
    target: [
      ["packages/core/src/session/projector.ts", "(batch) => db.insert(SessionMessageTable).values(batch).run().pipe(Effect.orDie),"],
      [RUNNER + "to-llm-message.ts", "const nativeMetadata = (provider: string, state: Record<string, unknown> | undefined): NativeMetadata | undefined =>"],
    ],
    shownBy: [],
    open: "The engine stays the only writer. That provider metadata, such as the signature of a thinking block, survives the way through Rust and back was not shown.",
  },
  approvals: {
    question: "Is a tool still approved before it runs?",
    today: [["packages/core/src/session/model-request.ts", "// Permission.assert and the question tool throw declines as defects so tools cannot"]],
    target: [["packages/core/src/session/model-request.ts", "// Permission and question tools raise interaction errors as defects. Promise plugins"]],
    shownBy: [],
    open: "Approval sits before executeTool, outside the SDK. A turn with an approval was not run with the SDK behind it.",
  },
}

/** What has to exist before production may switch, whatever the axes say. */
export const PREREQUISITES = [
  { rule: "ADR-037#switch", needs: "An Issue, a decision and a change of its own, with a gate at the user's entry that turns red when the switch is undone." },
  { rule: "ADR-048#sovereignty", needs: "The proofs of these authorities pass with the native layer in place.", authorities: ["l1r-platform-credential-header", "l1r-output-caps", "provider-allowlist"] },
  { rule: "ADR-061#rust", needs: "codepuppy-engine-native is registered with its package, manifest and loader before it is created." },
] as const

const texts = new Map<string, string[]>()

/** `file:line` of the one line of `file` at `revision` that contains the text. */
export function cite(root: string, revision: string, [file, text]: Anchor) {
  const key = revision + ":" + file
  const lines = texts.get(key) ?? execFileSync("git", ["show", key], { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }).split("\n")
  texts.set(key, lines)
  const found = lines.flatMap((line, index) => line.includes(text) ? [index + 1] : [])
  assert.equal(found.length, 1, `${key} has ${found.length} lines with ${JSON.stringify(text)}; look at the axis again`)
  return file + ":" + found[0]
}

export function capabilityInventory(root: string, product: string, upstream: string) {
  const registry = JSON.parse(execFileSync("git", ["show", product + ":docs/architecture/codepuppy-authority-registry.json"],
    { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 })) as { entries: Array<{ id: string; retired?: unknown }> }
  const live = new Set(registry.entries.filter(item => !item.retired).map(item => item.id))
  for (const item of PREREQUISITES) {
    for (const id of "authorities" in item ? item.authorities : []) assert(live.has(id), "no live authority " + id)
  }
  return {
    rule: "ADR-037#switch",
    todayAt: product,
    targetAt: upstream,
    switchAllowed: Object.values(AXES).every(axis => !axis.open),
    axes: Object.fromEntries(Object.entries(AXES).map(([name, axis]) => [name, {
      ...axis,
      today: axis.today.map(anchor => cite(root, product, anchor)),
      target: axis.target.map(anchor => cite(root, upstream, anchor)),
    }])),
    prerequisites: PREREQUISITES,
  }
}
