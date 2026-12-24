// The six axes ADR-037#switch asks about, for one possible switch: the model requests of the managed engine from the TypeScript
// `@opencode/ai` to the Rust `opencode-ai`. Every answer rests on source text that is looked up when the receipt is written, so no
// line number is typed by hand and a text that is gone stops the run.
import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import type { SWITCH_AXES } from "../native-architecture/g9"

/** A text that stands on exactly one line of `file`. */
type Anchor = readonly [file: string, text: string]
type Axis = {
  question: string
  /** Where the engine of today answers it. */
  today: readonly Anchor[]
  /** Where an engine with the Rust AI SDK answers it. */
  target: readonly Anchor[]
  answer: string
  /** What production still lacks. A switch is allowed only when this is empty for every axis. */
  open: string
}

const RUNNER = "packages/core/src/session/runner/"
const REQUEST = "packages/core/src/session/model-request.ts"
const ADAPTER = "packages/codepuppy-engine-native/engine/text-operations.ts"

const AXES: Record<(typeof SWITCH_AXES)[number], Axis> = {
  credentials: {
    question: "Does each provider get its own credential, and only that one?",
    today: [["packages/ext/src/platform-credential-header.ts", "export function platformRequestCredentialHeader(input: {"], ["packages/ai/src/route/send.ts", "const headers = yield* Auth.toEffect(input.auth)({"]],
    target: [["packages/ext/src/platform-credential-header.ts", "export function platformRequestCredentialHeader(input: {"], [ADAPTER, "const headers = yield* Auth.toEffect(resolve(api.auth, request.model.auth, request.apiKey))({"]],
    answer: "The official code signs outside of the module, which never sees a key. The platform's key is still written by the extension in http.request, and a renewed one is used at once.",
    open: "Real gateways took only the few rounds of `live/run.ts`, and none of them with a renewed key.",
  },
  toolRuntime: {
    question: "Do tools still run in the one tool runtime of the engine?",
    today: [[RUNNER + "step.ts", "return input.prepared.executeTool({"]],
    target: [[RUNNER + "step.ts", "return input.prepared.executeTool({"]],
    answer: "Same code. The module hands over a tool call as an event and cannot run one: the functions it exports know no tool.",
    open: "MCP tools and subagents ran in neither engine here.",
  },
  pluginHooks: {
    question: "Do the hooks for request and response run once for every request?",
    today: [[REQUEST, 'const before = yield* hooks.trigger("session", "http.request", { ...scope, request, response: undefined })']],
    target: [[REQUEST, 'const before = yield* hooks.trigger("session", "http.request", { ...scope, request, response: undefined })'], [ADAPTER, "return yield* Send.run(executor.execute, post, request.http, options?.http)"]],
    answer: "The request goes through the executor of the engine with the hooks that came with the step. A hook sees, changes or replaces both bodies.",
    open: "Plugins of real users were not among them.",
  },
  events: {
    question: "Does the engine read the events of the SDK?",
    today: [[RUNNER + "publish-stream-event.ts", 'export const createStreamEventPublisher = (bus: Pick<Bus.Interface, "publish">, input: Input) => {']],
    target: [[RUNNER + "publish-stream-event.ts", 'export const createStreamEventPublisher = (bus: Pick<Bus.Interface, "publish">, input: Input) => {'], [ADAPTER, "const eventOf = (event: Record<string, unknown>) =>"]],
    answer: "The two SDKs have the same events, usage and classes of errors. What differs is listed in the receipt.",
    open: "The answers compared are recordings and frames made from them. What a provider sends that breaks its own API differs as listed.",
  },
  persistence: {
    question: "Does one writer keep the messages, and can the next request replay them?",
    today: [["packages/core/src/session/projector.ts", "(batch) => db.insert(SessionMessageTable).values(batch).run().pipe(Effect.orDie),"], [RUNNER + "to-llm-message.ts", "const nativeMetadata = (provider: string, state: Record<string, unknown> | undefined): NativeMetadata | undefined =>"]],
    target: [["packages/core/src/session/projector.ts", "(batch) => db.insert(SessionMessageTable).values(batch).run().pipe(Effect.orDie),"], [RUNNER + "to-llm-message.ts", "const nativeMetadata = (provider: string, state: Record<string, unknown> | undefined): NativeMetadata | undefined =>"]],
    answer: "Same code, and the module keeps nothing. Both engines write the same rows. A conversation goes on after a restart with the same request, in the engine that began it and in the other one.",
    open: "No conversation of a real provider was continued.",
  },
  approvals: {
    question: "Is a tool still approved before it runs?",
    today: [[REQUEST, "// Permission and question tools raise interaction errors as defects. Promise plugins"]],
    target: [[REQUEST, "// Permission and question tools raise interaction errors as defects. Promise plugins"]],
    answer: "Same code. The engine asks, an approved command runs and is heard, and a refused one does not run.",
    open: "The approval card of the desktop was not in front of this engine.",
  },
}

/** What has to exist before production may switch, whatever the axes say. */
const PREREQUISITES = [
  { rule: "ADR-037#switch", needs: "An Issue, a decision and a change of its own, with a gate at the user's entry that turns red when the switch is undone." },
  { rule: "ADR-048#sovereignty", needs: "The proofs of these authorities pass in the engine that ships.", authorities: ["l1r-platform-credential-header", "l1r-output-caps", "provider-allowlist"] },
] as const

/** `file:line` of the one line of `file` that contains the text. */
function cite(root: string, [file, text]: Anchor) {
  const found = readFileSync(join(root, file), "utf8").split("\n").flatMap((line, index) => (line.includes(text) ? [index + 1] : []))
  assert.equal(found.length, 1, `${file} has ${found.length} lines with ${JSON.stringify(text)}; look at the axis again`)
  return file + ":" + found[0]
}

export function capabilityInventory(root: string) {
  const registry = JSON.parse(readFileSync(join(root, "docs/architecture/codepuppy-authority-registry.json"), "utf8")) as { entries: Array<{ id: string; retired?: unknown }> }
  const live = new Set(registry.entries.filter((item) => !item.retired).map((item) => item.id))
  for (const item of PREREQUISITES) for (const id of "authorities" in item ? item.authorities : []) assert(live.has(id), "no live authority " + id)
  return {
    rule: "ADR-037#switch",
    switchAllowed: Object.values(AXES).every((axis) => !axis.open),
    axes: Object.fromEntries(Object.entries(AXES).map(([name, axis]) => [name, { ...axis, today: axis.today.map((anchor) => cite(root, anchor)), target: axis.target.map((anchor) => cite(root, anchor)) }])),
    prerequisites: PREREQUISITES,
  }
}
