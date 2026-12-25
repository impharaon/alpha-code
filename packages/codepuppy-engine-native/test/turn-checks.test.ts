// What `verify-t12.ts` says of a turn. Each case spoils one thing in a turn that is right and expects it to be named.
import { expect, test } from "bun:test"
import { compared } from "../../../scripts/native-sdk-probe/compare-turns"
import { axisProblems, stepProblems } from "../../../scripts/native-sdk-probe/switch-axes"
import type { Turn } from "../../../scripts/native-sdk-probe/turns"

const TOOL = "platform: tool and next step"
const message = "<msg 2>"
const usage = (type: string, input: number, output: number) => ({ type, data: { assistantMessageID: message, cost: 0, tokens: { input, output, reasoning: 0, cache: { read: 0, write: 0 } } } })
const text = (what: string, data: object) => ({ type: `session.text.${what}`, data: { assistantMessageID: "<msg 3>", ordinal: 0, ...data } })
const input = (what: string, id: string, data: object = {}) => ({ type: `session.tool.input.${what}`, data: { assistantMessageID: message, id, ...data } })
const call = (sent: string[], answered: number[], ended: "end" | "failed" | undefined, closed = 1) => ({ sent, answered, ended, closed })
const hooks = (body: string, status = 200) => [{ hook: "http.request" as const, kind: "primary", body, sent: body }, { hook: "http.response" as const, kind: "primary", status, sent: body }]

/** A step that calls two tools side by side, and the step after it. */
const turn = (): Turn => ({
  sent: [], hooks: [], asked: [], messages: [], stored: { parts: [] },
  events: [
    { type: "session.step.started", data: { assistantMessageID: message } },
    input("started", "a"), input("started", "b"), input("delta", "a", { delta: '{"path":' }), input("delta", "a", { delta: '"x"}' }), input("delta", "b", { delta: '{"path":"y"}' }),
    input("ended", "a", { text: '{"path":"x"}' }), input("ended", "b", { text: '{"path":"y"}' }),
    { type: "session.tool.called", data: { id: "a", input: { path: "x" } } }, { type: "session.tool.called", data: { id: "b", input: { path: "y" } } },
    usage("session.step.ended", 243, 14), usage("session.usage.updated", 243, 14),
    { type: "session.step.started", data: { assistantMessageID: "<msg 3>" } },
    text("started", {}), text("delta", { delta: "Paris " }), text("delta", { delta: "is sunny." }), text("ended", { text: "Paris is sunny." }),
    usage("session.step.ended", 276, 5), usage("session.usage.updated", 519, 19),
  ],
  trace: { module: [call(["1"], [200], "end"), call(["2"], [200], "end")], hooks: [...hooks("1"), ...hooks("2")], provider: [{ body: "1", answeredWith: 200 }, { body: "2", answeredWith: 200 }] },
})
/** Only the events are asked about, so the rest of the observation may be empty. */
const eventsOf = (spoiled: Turn) => axisProblems({ turns: { [TOOL]: spoiled }, withoutKey: { requests: 0 }, refusedRan: false } as unknown as Parameters<typeof axisProblems>[0], ["events"]).events
const PIECES = `${TOOL}: the pieces of each part make that part`
const NOTICES = "platform: after each step comes one notice of what was used so far"

test("two engines may cut a text where they like", () => {
  const other = turn()
  other.events.splice(14, 2, text("delta", { delta: "Paris is sunny." }))
  expect(compared(TOOL, turn(), other)).toEqual({ same: true, difference: "" })
  expect(eventsOf(turn())).not.toContain(PIECES)
  expect(eventsOf(turn())).not.toContain(NOTICES)
})

test("a lost or a changed notice of usage is seen, also when the last one is right", () => {
  const first = turn().events.findIndex(({ type }) => type === "session.usage.updated")
  for (const instead of [[], [usage("session.usage.updated", 243, 15)], [usage("session.usage.updated", 243, 14), usage("session.usage.updated", 243, 14)]]) {
    const other = turn()
    other.events.splice(first, 1, ...instead)
    expect(compared(TOOL, turn(), other).same).toBe(false)
    expect(eventsOf(other)).toContain(NOTICES)
  }
})

test("a piece that names another call, another message or no part at all is seen", () => {
  for (const [at, change] of [[3, { id: "b" }], [5, { id: "a" }], [4, { id: "c" }], [15, { assistantMessageID: message }], [15, { ordinal: 1 }]] as const) {
    const other = turn()
    other.events[at] = { ...other.events[at]!, data: { ...other.events[at]!.data, ...change } }
    expect(compared(TOOL, turn(), other).same, JSON.stringify(change)).toBe(false)
    expect(eventsOf(other), JSON.stringify(change)).toContain(PIECES)
  }
})

test("each request is followed through the module, the hooks and the provider", () => {
  const plain = (body: string) => ({ ...turn(), events: turn().events.slice(12), trace: { module: [call([body], [200], "end")], hooks: hooks(body), provider: [{ body, answeredWith: 200 }] } })
  const observed = (change: (turns: Record<string, Turn>) => void, file: string | undefined = "module") => {
    const turns: Record<string, Turn> = { "platform: text": plain("p"), "byok: text": plain("b"), [TOOL]: turn() }
    change(turns)
    return stepProblems({ turns, module: { file }, callsOfNoTurn: 0 })
  }
  expect(observed(() => {})).toEqual([])
  // One step goes around the module and another one asks it twice: as many calls as requests, and each of them closed.
  expect(observed((turns) => {
    turns["platform: text"]!.trace.module = []
    turns["byok: text"]!.trace.module.unshift(call([], [], undefined))
  })).toEqual(["platform: text, request 1: the module was not asked", "platform: text: 1 notices of usage for 0 answers", "byok: text: the module was asked 1 times more"])
  expect(observed((turns) => turns["byok: text"]!.trace.provider.push({ body: "b", answeredWith: 200 }))).toEqual(["byok: text: the provider got 1 requests more"])
  expect(observed((turns) => { turns["byok: text"]!.trace.provider[0]!.body = "other" })).toEqual(["byok: text, request 1: the provider did not get what the hook left", "byok: text: the module was asked 1 times more", "byok: text: hooks ran 1 times more", "byok: text: the provider got 1 requests more"])
  expect(observed((turns) => { turns[TOOL]!.trace.hooks.splice(1, 1) })).toEqual([`${TOOL}, request 1: the hook of its answer did not see it`])
  expect(observed((turns) => { turns[TOOL]!.trace.module[1]!.closed = 0 })).toEqual([`${TOOL}, request 2: its call was closed 0 times`])
  expect(observed((turns) => { turns[TOOL]!.trace.module[0]!.sent.push("again") })).toEqual([`${TOOL}, request 1: the module sent 2 requests in one call`])
  expect(observed((turns) => { turns[TOOL]!.events.shift() })).toEqual([`${TOOL}: the engine began 1 steps`])
  // The official engine has no module, and its requests are followed all the same.
  expect(observed((turns) => { for (const turn of Object.values(turns)) turn.trace.module = []; turns[TOOL]!.trace.provider.pop() }, "")).toEqual([`${TOOL}, request 2: the provider did not get what the hook left`, `${TOOL}: hooks ran 1 times more`])
})
