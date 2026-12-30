// The six axes of ADR-037#switch, asked of a managed engine that ran the turns: who holds the credentials, runs the tools and the hooks,
// reads the events, writes the history and approves. Each answer is what is wrong with it, so nothing said is a pass.
import { isDeepStrictEqual } from "node:util"
import { T12_ASKED, type SWITCH_AXES } from "../native-architecture/g9"
import { recordedText, ROUTE_NAMES, type Observed, type Route, type Turn, type TurnName } from "./turns"

export type Axis = (typeof SWITCH_AXES)[number]
type Json = Record<string, any>

/** What the recordings report of their two steps, as tokens of [input, answer, thinking]. */
const TOKENS: Record<Route, [number, number, number][]> = {
  platform: [[243, 14, 0], [276, 5, 0]], byok: [[428, 75, 0], [304, 40, 0]], custom: [[439, 62, 73], [611, 28, 0]], vendor: [[222, 70, 26], [333, 13, 0]],
}
/** What each provider wants back unchanged with its thinking, and one part of it. The platform's recording has no thinking. */
const KEPT: Partial<Record<Route, RegExp>> = {
  byok: /"reasoning_details":\[\{"type":"reasoning\.text"/, custom: /"signature":"[A-Za-z0-9+/=]{200,}"/, vendor: /"reasoning_content":"219 × 173 = 37,887\./,
}
/** The call each recording makes in the turns with a file. */
const CALL = ["<call>", "read", { path: "<root>/workspace/note.txt" }]

const assistants = (turn: Turn) => turn.messages.filter((message) => message.type === "assistant")
const parts = (turn: Turn, type: string) => assistants(turn).flatMap((message) => (message.content ?? []) as Json[]).filter((part) => part.type === type)
const said = (turn: Turn) => parts(turn, "text").map((part) => part.text).join("")
const spent = (tokens?: Json) => [tokens?.input, tokens?.output, tokens?.reasoning]
/** What the tool said, as the next request tells the model. */
const heard = (turn: Turn) => JSON.stringify(turn.sent[1]?.body.messages.at(-1) ?? "")

/** What a request gives back of the answers before it: the calls with their ids and arguments, and the text. */
export function givenBack(body: Json | undefined) {
  const answers = ((body?.messages ?? []) as Json[]).filter(({ role }) => role === "assistant")
  const blocks = answers.flatMap(({ content }) => (Array.isArray(content) ? content : [{ type: "text", text: content ?? "" }]) as Json[])
  return {
    calls: [
      ...answers.flatMap(({ tool_calls = [] }) => tool_calls as Json[]).map(({ id, function: { name, arguments: input } }) => [id, name, JSON.parse(input)]),
      ...blocks.filter(({ type }) => type === "tool_use").map(({ id, name, input }) => [id, name, input]),
    ],
    text: blocks.filter(({ type }) => type === "text").map(({ text }) => text).join(""),
  }
}

export function axisProblems(observed: Observed, only: readonly Axis[] = ["credentials", "toolRuntime", "pluginHooks", "events", "persistence", "approvals"]) {
  const problems: Partial<Record<Axis, string[]>> = Object.fromEntries(only.map((axis) => [axis, []]))
  const check = (axis: Axis, name: string, ok: boolean) => { if (!ok) problems[axis]?.push(name) }
  for (const route of [...ROUTE_NAMES, "vendor"] as const) {
    const turn = (name: TurnName) => observed.turns[`${route}: ${name}`]
    const every = Object.entries(observed.turns).filter(([name]) => name.startsWith(route + ": "))

    for (const [name, { sent }] of every) check("credentials", `${name}: each request has the key of its route and no other`, sent.every(({ keyed }) => keyed))

    const tool = turn("tool and next step")
    if (tool) {
      const [read] = parts(tool, "tool")
      check("toolRuntime", `${route}: the tool of the engine read the file`, read?.name === "read" && read.executed === false && JSON.stringify(read.state).includes("1: a note"))
      check("toolRuntime", `${route}: the next step got its result`, tool.sent.length === 2 && heard(tool).includes("1: a note"))

      const used = TOKENS[route]
      const sums = used.map((_, step) => [0, 1, 2].map((kind) => used.slice(0, step + 1).reduce((sum, tokens) => sum + tokens[kind]!, 0)))
      const [ended, notices] = ["session.step.ended", "session.usage.updated"].map((type) => tool.events.filter((event) => event.type === type).map(({ data }) => spent(data.tokens)))
      check("events", `${route}: the usage of both steps is what the provider said`, isDeepStrictEqual(assistants(tool).map(({ tokens }) => spent(tokens)), used) && isDeepStrictEqual(ended, used))
      check("events", `${route}: after each step comes one notice of what was used so far`, isDeepStrictEqual(notices, sums))
      check("events", `${route}: the answer came in pieces and is whole`, said(tool).length > 0 && tool.events.filter(({ type }) => type === "session.text.delta").length > 1)

      const text = [recordedText(route, 0), recordedText(route, 1)] as const
      check("persistence", `${route}: the next step gives back the call and the text as the provider gave them`, isDeepStrictEqual(givenBack(tool.sent[1]?.body), { calls: [CALL], text: text[0] }))
      const rows = (type: string) => (tool.stored.parts as Json[]).filter((part) => part.type === type)
      check("persistence", `${route}: the database has the call and the text as the provider gave them`,
        isDeepStrictEqual(rows("tool").map(({ call_id, data }) => [call_id, data.name, data.state.input]), [CALL]) && rows("text").map(({ data }) => data.text).join("") === text.join(""))
      const kept = KEPT[route]
      if (kept) {
        check("events", `${route}: the thinking is there`, parts(tool, "reasoning").some((part) => part.text))
        check("persistence", `${route}: the next step gives back what came with the thinking`, kept.test(JSON.stringify(tool.sent[1]?.body.messages ?? [])))
      }
      check("persistence", `${route}: the history has both steps`, assistants(tool).length === 2 && tool.messages.at(-1)?.outcome === "succeeded")
    }
    for (const [name, { events }] of every) check("events", `${name}: the pieces of each part make that part`, piecesFit(events))
    const long = turn("a tool with a long result")
    if (long) check("toolRuntime", `${route}: the engine cuts a long result`, parts(long, "tool")[0]?.state.metadata?.truncated === true)
    const failing = turn("a tool that fails")
    if (failing) check("toolRuntime", `${route}: the model hears that a tool failed`, parts(failing, "tool")[0]?.state.status === "error" && failing.sent.length === 2)

    for (const [name, { sent, hooks }] of every) {
      const [asked, answered] = ["http.request", "http.response"].map((hook) => hooks.filter((line) => line.hook === hook).length)
      const direct = name.endsWith("a hook answers by itself")
      check("pluginHooks", `${name}: both hooks ran once for each request`, asked === (direct ? 1 : sent.length) && answered === (direct ? 1 : sent.filter(({ answeredWith }) => answeredWith !== null).length))
    }
    const direct = turn("a hook answers by itself")
    if (direct) check("pluginHooks", `${route}: a hook answers instead of the provider`, direct.sent.length === 0 && said(direct).length > 0)
    const request = turn("a hook changes the request")
    if (request) check("pluginHooks", `${route}: the provider gets the request a hook changed`, JSON.stringify(request.sent[0]?.body ?? "").includes("AFTER THE HOOK"))
    const answer = turn("a hook changes the answer")
    if (answer) check("pluginHooks", `${route}: the engine gets the answer a hook changed`, said(answer).includes("CHANGED BY THE HOOK"))

    for (const [name, error] of Object.entries({ "401": "provider.auth", "400": "provider.invalid-request", "a frame that is no JSON": "provider.invalid-output" })) {
      const failed = turn(name as TurnName)
      if (failed) check("events", `${route}: ${name} is ${error}`, failed.messages.at(-1)?.error?.type === error)
    }

    const approved = turn("a tool that has to be approved")
    if (approved) {
      const [shell] = parts(approved, "tool")
      check("approvals", `${route}: the engine asks once and then runs the tool`, approved.asked.join() === "shell" && shell?.state.status === "completed" && approved.sent.length === 2)
      check("approvals", `${route}: the approved command said its word to the history and to the model`, isDeepStrictEqual(shell?.state.content, [{ type: "text", text: "approved\n" }]) && heard(approved).includes('"approved\\n"'))
    }
    const refused = turn("a tool that is refused")
    if (refused) {
      const { status, error } = parts(refused, "tool")[0]?.state ?? {}
      const said = status === "error" && error?.message === "The user declined this tool call"
      check("approvals", `${route}: a refused tool does not run, the history says who refused it and the turn ends there`, refused.asked.join() === "shell" && said && refused.sent.length === 1 && refused.messages.at(-1)?.outcome === "interrupted")
    }
  }
  check("credentials", "a server whose key is gone is not asked, and nobody in its place", observed.withoutKey.requests === 0 && observed.withoutKey.error === "provider.no-route")
  check("approvals", "nothing a refused tool would have written is there", !observed.refusedRan)
  return problems as Record<Axis, string[]>
}

/**
 * The feed gives a part in pieces and then whole. Each piece belongs to the message, and to the place in it or the call, that it names;
 * put together they are the part, and the arguments of a call are what it was called with.
 */
function piecesFit(events: Json[]) {
  const open = new Map<string, string>()
  const inputs = new Map<string, string>()
  for (const { type, data } of events) {
    if (type === "session.tool.called" && !isDeepStrictEqual(JSON.parse(inputs.get(data.id) || "{}"), data.input)) return false
    const [, kind, what] = /^session\.(text|reasoning|tool\.input)\.(started|delta|ended)$/.exec(type) ?? []
    if (!kind) continue
    const part = `${kind} ${data.assistantMessageID} ${data.id ?? data.ordinal}`
    if (what === "started") open.set(part, "")
    else if (!open.has(part)) return false
    else if (what === "delta") open.set(part, open.get(part)! + data.delta)
    else {
      const pieces = open.get(part)!
      // The arguments of a tool are not always given in pieces.
      if (pieces !== data.text && !(kind === "tool.input" && pieces === "")) return false
      if (kind === "tool.input") inputs.set(data.id, data.text)
      open.delete(part)
    }
  }
  return true
}

/** How many steps the engine writes into the history, where that is not one for each request: a summary and a name are none, and one that is given up before its answer is not begun. */
const STEPS: Partial<Record<string, number>> = { "400, too long": 1, "a session without a name": 1, "cancelled before the answer": 0 }

/**
 * Follows each request by its body, from the module that wrote it over the hooks to the provider: every one was asked of the module in a
 * call of its own, that call sent it once and was closed once, both hooks ran once and the provider got it once. The sums of a process
 * can be right although one step went around the module and another one asked it twice.
 */
export function stepProblems({ turns, module, callsOfNoTurn }: Pick<Observed, "turns" | "callsOfNoTurn"> & { module: { file?: string } }) {
  const problems: string[] = []
  for (const [name, { trace, events }] of Object.entries(turns)) {
    const fail = (what: string, step?: number) => problems.push(`${name}${step === undefined ? "" : `, request ${step + 1}`}: ${what}`)
    const turn = name.split(": ")[1]!
    const direct = turn === "a hook answers by itself"
    const answers = direct ? [200] : T12_ASKED[name]!
    const [calls, hooks, provider] = [[...trace.module], [...trace.hooks], [...trace.provider]]
    const take = <Item>(items: Item[], fits: (item: Item) => boolean) => { const at = items.findIndex(fits); return at < 0 ? undefined : items.splice(at, 1)[0] }
    answers.forEach((status, step) => {
      const asked = take(hooks, ({ hook }) => hook === "http.request")
      if (!asked) return fail("the hook did not see it", step)
      const got = direct ? { answeredWith: 200 } : take(provider, ({ body }) => body === asked.sent)
      if (!got) return fail("the provider did not get what the hook left", step)
      const answered = take(hooks, ({ hook, sent }) => hook === "http.response" && sent === asked.sent)
      if ((answered?.status ?? null) !== got.answeredWith) fail("the hook of its answer did not see it", step)
      if (!module.file) return
      const call = take(calls, ({ sent }) => sent.includes(asked.body!))
      if (!call) return fail("the module was not asked", step)
      if (call.sent.length !== 1) fail(`the module sent ${call.sent.length} requests in one call`, step)
      if (call.closed !== 1) fail(`its call was closed ${call.closed} times`, step)
      // An answer that is an error is read by the executor of the engine.
      if (!isDeepStrictEqual(call.answered, got.answeredWith === 200 ? [200] : [])) fail("the module did not get its answer", step)
    })
    if (calls.length) fail(`the module was asked ${calls.length} times more`)
    if (hooks.length) fail(`hooks ran ${hooks.length} times more`)
    if (provider.length) fail(`the provider got ${provider.length} requests more`)
    const begun = events.filter(({ type }) => type === "session.step.started").length
    if (begun !== (STEPS[turn] ?? answers.length)) fail(`the engine began ${begun} steps`)
    const finished = trace.module.filter(({ ended }) => ended === "end").length
    const notices = events.filter(({ type }) => type === "session.usage.updated").length
    if (module.file && notices !== finished) fail(`${notices} notices of usage for ${finished} answers`)
  }
  if (callsOfNoTurn) problems.push(`the module was asked ${callsOfNoTurn} times for no turn`)
  return problems
}
