// The six axes of ADR-037#switch, asked of a managed engine that ran the turns: who holds the credentials, runs the tools and the hooks,
// reads the events, writes the history and approves. Each answer is what is wrong with it, so nothing said is a pass.
import type { SWITCH_AXES } from "../native-architecture/g9"
import { ROUTE_NAMES, type Observed, type Route, type Turn, type TurnName } from "./turns"

export type Axis = (typeof SWITCH_AXES)[number]
type Json = Record<string, any>

/** What the recordings report of their two steps, as tokens of [input, answer, thinking]. */
const TOKENS: Record<Route, [number, number, number][]> = {
  platform: [[243, 14, 0], [276, 5, 0]], byok: [[428, 75, 0], [304, 40, 0]], custom: [[439, 62, 73], [611, 28, 0]],
}
/** What each provider wants back unchanged with its thinking, and one part of it. The platform's recording has no thinking. */
const KEPT: Partial<Record<Route, RegExp>> = { byok: /"reasoning_details":\[\{"type":"reasoning\.text"/, custom: /"signature":"[A-Za-z0-9+/=]{200,}"/ }

const assistants = (turn: Turn) => turn.messages.filter((message) => message.type === "assistant")
const parts = (turn: Turn, type: string) => assistants(turn).flatMap((message) => (message.content ?? []) as Json[]).filter((part) => part.type === type)
const said = (turn: Turn) => parts(turn, "text").map((part) => part.text).join("")

export function axisProblems(observed: Observed, only: readonly Axis[] = ["credentials", "toolRuntime", "pluginHooks", "events", "persistence", "approvals"]) {
  const problems: Partial<Record<Axis, string[]>> = Object.fromEntries(only.map((axis) => [axis, []]))
  const check = (axis: Axis, name: string, ok: boolean) => { if (!ok) problems[axis]?.push(name) }
  for (const route of ROUTE_NAMES) {
    const turn = (name: TurnName) => observed.turns[`${route}: ${name}`]
    const every = Object.entries(observed.turns).filter(([name]) => name.startsWith(route + ": "))

    for (const [name, { sent }] of every) check("credentials", `${name}: each request has the key of its route and no other`, sent.every(({ keyed }) => keyed))

    const tool = turn("tool and next step")
    if (tool) {
      const [read] = parts(tool, "tool")
      check("toolRuntime", `${route}: the tool of the engine read the file`, read?.name === "read" && read.executed === false && JSON.stringify(read.state).includes("1: a note"))
      check("toolRuntime", `${route}: the next step got its result`, tool.sent.length === 2 && JSON.stringify(tool.sent[1]!.body.messages.at(-1)).includes("1: a note"))
      check("events", `${route}: the usage of both steps is what the provider said`, JSON.stringify(assistants(tool).map(({ tokens }) => [tokens?.input, tokens?.output, tokens?.reasoning])) === JSON.stringify(TOKENS[route]))
      check("events", `${route}: the answer came in pieces and is whole`, said(tool).length > 0 && deltas(tool).length > 1 && deltas(tool).join("") === said(tool))
      const kept = KEPT[route]
      if (kept) {
        check("events", `${route}: the thinking is there`, parts(tool, "reasoning").some((part) => part.text))
        check("persistence", `${route}: the next step gives back what came with the thinking`, kept.test(JSON.stringify(tool.sent[1]?.body.messages ?? [])))
      }
      check("persistence", `${route}: the history has both steps`, assistants(tool).length === 2 && tool.messages.at(-1)?.outcome === "succeeded")
    }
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
    if (approved) check("approvals", `${route}: the engine asks once and then runs the tool`, approved.asked.join() === "shell" && parts(approved, "tool")[0]?.state.status === "completed" && approved.sent.length === 2)
    const refused = turn("a tool that is refused")
    if (refused) check("approvals", `${route}: a refused tool does not run and the model hears of it`, refused.asked.join() === "shell" && parts(refused, "tool")[0]?.state.status === "error" && refused.sent.length === 2)
  }
  check("credentials", "a server whose key is gone is not asked, and nobody in its place", observed.withoutKey.requests === 0 && observed.withoutKey.error === "provider.no-route")
  check("approvals", "nothing a refused tool would have written is there", !observed.refusedRan)
  return problems as Record<Axis, string[]>
}

/** The pieces of the last answer, as the event feed of the engine gave them to a client. */
const deltas = (turn: Turn) => turn.events.filter(({ type }) => /text\.delta$/.test(type)).map(({ data }) => String(data.delta ?? data.text ?? ""))
