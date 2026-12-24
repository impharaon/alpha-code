// The turns of T12 and the model that answers them. The managed engine runs each turn over one of its three routes, and the model
// keeps what reached it. Every answer is a recording of a real provider; only its tool and the arguments are those of this engine.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { T12_ROUTES, T12_TURNS } from "../native-architecture/g9"
import { managedEngine, PLATFORM_KEY, repo, type ManagedEngine } from "./managed-engine"
import { modelEndpoint, type Answer, type Seen } from "./model-endpoint"

type Json = Record<string, any>

// ── the routes ──────────────────────────────────────────────────────────────────────────────

/** The model of each route, and the key it is asked with. The user's own server speaks the Messages API and has a path of its own. */
export const ROUTES = {
  platform: { model: { providerID: "codepuppy", id: "m" }, request: T12_ROUTES.platform, credential: ["authorization", `Bearer ${PLATFORM_KEY}`] },
  byok: { model: { providerID: "minimax-byok", id: "MiniMax-M3" }, request: T12_ROUTES.byok, credential: ["authorization", "Bearer not-a-secret-byok"] },
  custom: { model: { providerID: "my-lab", id: "claude-sonnet-4-5" }, request: T12_ROUTES.custom, credential: ["x-api-key", "not-a-secret-custom"] },
} as const
export type Route = keyof typeof ROUTES
export const ROUTE_NAMES = Object.keys(ROUTES) as Route[]

/** A key of the user for a provider the app ships, and a server the user added. Main projects both as it does for a real user. */
const providers = (origin: string) => ({
  keys: { MINIMAX_API_KEY: { key: "not-a-secret-byok", provider: "minimax-byok", baseURL: `${origin}/minimax/v1` } },
  custom: [
    { id: "my-lab", name: "My lab", compat: "anthropic" as const, baseURL: `${origin}/lab/v1`, models: ["claude-sonnet-4-5"], key: "not-a-secret-custom" },
    { id: "no-key", name: "A server without a key", compat: "openai" as const, baseURL: `${origin}/none/v1`, models: ["m"] },
  ],
})
/** Keys lying around in the environment of the engine. None of them is for this app. */
const AMBIENT = "not-a-secret-of-the-shell"
const SHELL = Object.fromEntries(["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "MOONSHOT_API_KEY", "MINIMAX_API_KEY", "CODEPUPPY_API_KEY"].map((name) => [name, AMBIENT]))

// ── the answers ─────────────────────────────────────────────────────────────────────────────

const recorded = (file: string, at: number) => JSON.parse(readFileSync(join(repo, "packages/ai/test/fixtures/recordings", file), "utf8")).interactions[at].response.body as string
/** A step with a tool and the step after it, as the provider of each route's wire format gave them. */
const RECORDINGS: Record<Route, string> = {
  platform: "deepinfra-chat/deepinfra-llama-3-3-70b-tool-loop.json",
  byok: "minimax-chat/m3-continues-a-tool-loop-with-default-thinking.json",
  custom: "bedrock-mantle-messages/replays-signed-thinking-through-a-tool-loop-and-native-system-update.json",
}
const framesOf = (body: string) => body.split("\n\n").filter((frame) => frame.trim()).map((frame) => frame + "\n\n")
const dataOf = (frame: string) => /^data: (\{.*\})\s*$/m.exec(frame)?.[1]
/** The recorded step with another tool. Its arguments come in two pieces, the rest of the frames stay as they are. No two calls have one id. */
function calling(body: string, tool: { id: string; name: string; input: Json }) {
  const text = JSON.stringify(tool.input)
  const pieces = [text.slice(0, 9), text.slice(9)]
  return framesOf(body).flatMap((frame) => {
    const data = dataOf(frame)
    if (!data) return [frame]
    const event = JSON.parse(data)
    const say = (changed: Json) => frame.replace(data, () => JSON.stringify(changed))
    if (event.content_block?.type === "tool_use") return [say({ ...event, content_block: { ...event.content_block, id: tool.id, name: tool.name } })]
    if (event.delta?.type === "input_json_delta") return event.delta.partial_json === "" ? [frame] : [say({ ...event, delta: { ...event.delta, partial_json: pieces.shift() ?? "" } })]
    const called = event.choices?.[0]?.delta?.tool_calls?.[0]
    if (!called) return [frame]
    const choice = event.choices[0]
    const part = (args: string, first: boolean, delta: Json) => say({ ...event, choices: [{ ...choice, finish_reason: first ? null : choice.finish_reason, delta: { ...delta, tool_calls: [first ? { ...called, id: tool.id, function: { name: tool.name, arguments: args } } : { index: called.index, function: { arguments: args } }] } }] })
    return [part(pieces[0]!, true, choice.delta), part(pieces[1]!, false, {})]
  })
}

const refused = (status: number, error: Json, headers: Record<string, string> = {}): Answer => ({ status, headers: { "content-type": "application/json", ...headers }, parts: [JSON.stringify({ type: "error", error })] })
const says = (route: Route): Answer => ({ parts: framesOf(recorded(RECORDINGS[route], 1)) })
/** The headings the engine wants in the summary of a conversation (packages/core/src/session/compaction.ts). */
const SUMMARY = ["## Objective", "## Requirements", "## Decisions", "## Work State", "### Completed", "### Active", "### Blocked", "## Next Move", "## Relevant Files", "## Important Context"].map((heading) => `${heading}\n- None\n\n`).join("")
/** The recorded answer with the summary in front of its text. The summary has the name of the turn, for the next request does not have to. */
function sumsUp(route: Route, turn: string): Answer {
  const summary = SUMMARY.replace("None", `T12<${route}: ${turn}>`)
  let written = false
  return { parts: says(route).parts!.map((frame) => frame.replace(/"(content|text)":"(?=[^"])/, (start) => { const text = written ? "" : JSON.stringify(summary).slice(1, -1); written = true; return start + text })) }
}

/** What the model does with the first request of a turn, and with the ones after it. */
export type Play = (route: Route, asked: { turn: string; at: number; path: string }) => Answer
const started = (route: Route) => framesOf(recorded(RECORDINGS[route], 1)).slice(0, 4)
const useTool = (name: string, input: (path: string) => Json): Play => (route, { turn, at, path }) =>
  at === 0 ? { parts: calling(recorded(RECORDINGS[route], 0), { id: `call_of_turn_${TURNS.indexOf(turn as TurnName)}`, name, input: input(path) }) } : says(route)
const once = (first: (route: Route) => Answer): Play => (route, { at }) => (at === 0 ? first(route) : says(route))

export const PLAYS: Record<keyof typeof T12_TURNS, Play> = {
  text: (route) => says(route),
  "tool and next step": useTool("read", (path) => ({ path })),
  "tool and next step, once more": useTool("read", (path) => ({ path })),
  "a tool with a long result": useTool("read", (path) => ({ path: path.replace(/note\.txt$/, "long.txt") })),
  "a tool that fails": useTool("read", (path) => ({ path: path + ".gone" })),
  "a tool that has to be approved": useTool("shell", () => ({ command: "echo approved", description: "Say it" })),
  "a tool that is refused": useTool("shell", () => ({ command: "echo refused > refused.txt", description: "Write it" })),
  "401": once(() => refused(401, { type: "authentication_error", message: "invalid key" })),
  "400, too long": (route, { turn, at }) =>
    at === 0 ? refused(400, { type: "invalid_request_error", message: "prompt is too long: 250000 tokens > 200000 maximum", code: "context_length_exceeded" }) : at === 1 ? sumsUp(route, turn) : says(route),
  "400": once(() => refused(400, { type: "invalid_request_error", message: "unknown parameter" })),
  "429, then the answer": once(() => refused(429, { type: "rate_limit_error", message: "slow down" }, { "retry-after": "1" })),
  "503, then the answer": once(() => refused(503, { type: "overloaded_error", message: "overloaded" }, { "retry-after": "1" })),
  "an error in the answer": once((route) => ({ parts: [...started(route), `data: ${JSON.stringify({ type: "error", error: { type: "invalid_request_error", message: "stopped", code: "bad" } })}\n\n`] })),
  "the answer stops early": once((route) => ({ parts: started(route) })),
  "the connection breaks": once((route) => ({ parts: started(route), cut: true })),
  "a frame that is no JSON": once((route) => ({ parts: [...started(route), "data: {not json\n\n"] })),
  "cancelled in the answer": (route) => ({ parts: started(route), hold: true }),
  "cancelled before the answer": () => ({ silent: true }),
  "a session without a name": (route) => says(route),
  "a hook answers by itself": (route) => says(route),
  "a hook changes the request": (route) => says(route),
  "a hook changes the answer": (route) => says(route),
}
export type TurnName = keyof typeof T12_TURNS
export const TURNS = Object.keys(T12_TURNS) as TurnName[]

// ── the user's plugin ───────────────────────────────────────────────────────────────────────

const HOOK_ANSWER = says("platform").parts!.join("")
/** Sees and changes both bodies, and answers one turn itself. */
const PLUGIN = `const turn = (text) => /T12<([^>]*)>/.exec(text)?.[1]
export default { id: "probe.user-plugin", setup: async (ctx) => {
  await ctx.session.hook("http.request", async (event) => {
    const text = await event.request.clone().text(), name = turn(text)
    console.log("HOOK " + JSON.stringify({ hook: "http.request", turn: name, kind: event.kind }))
    if (name?.endsWith("a hook answers by itself")) event.response = new Response(name.startsWith("custom") ? ${JSON.stringify(says("custom").parts!.join(""))} : ${JSON.stringify(HOOK_ANSWER)}, { headers: { "content-type": "text/event-stream" } })
    if (name?.endsWith("a hook changes the request")) event.request = new Request(event.request, { body: text.replace("BEFORE THE HOOK", "AFTER THE HOOK") })
  })
  await ctx.session.hook("http.response", async (event) => {
    const name = turn(await event.request.clone().text())
    console.log("HOOK " + JSON.stringify({ hook: "http.response", turn: name, kind: event.kind, status: event.response.status }))
    if (!name?.endsWith("a hook changes the answer")) return
    event.response = new Response((await event.response.text()).replace(/ (sunny|temperature|beau)/g, " CHANGED BY THE HOOK"), event.response)
  })
} }
`

// ── one engine ──────────────────────────────────────────────────────────────────────────────

const HEADERS = ["accept", "authorization", "x-api-key", "anthropic-version", "anthropic-beta", "content-type", "user-agent", "x-session-affinity"]
export interface Sent {
  request: string
  headers: Record<string, string>
  body: any
  answeredWith: number | null
  hungUp: boolean
  /** The key of the route is there, and no other key anywhere in the request. */
  keyed: boolean
}
export interface Turn {
  sent: Sent[]
  hooks: Json[]
  asked: string[]
  messages: Json[]
  events: Json[]
}

/** The same words for what is new in each run: ids, times, ports and folders. */
export function plain(value: unknown, known: Array<[string, string]>): any {
  const text = (raw: string) => known.reduce((current, [from, to]) => current.replaceAll(from, to), raw)
    .replace(/\b(ses|msg|evt|prt|per|prj|wrk|job|tool|call|req|que|sh)_[0-9A-Za-z]{12,}/g, "<$1>").replace(/\bcall_of_turn_\d+/g, "<call>").replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/g, "<uuid>")
  const walk = (current: unknown, key = ""): unknown => {
    if (typeof current === "string") return text(current)
    if (typeof current === "number" && /^(time|at|created|updated|completed|started|ended|start|end|initialized|duration|elapsed|ms|cursor|seq|version|pid)$/i.test(key)) return "<number>"
    if (Array.isArray(current)) return current.map((item) => walk(item, key))
    if (typeof current === "object" && current !== null) return Object.fromEntries(Object.entries(current).map(([name, item]) => [text(name), walk(item, name)]))
    return current
  }
  return walk(value)
}

export interface Run { host: string; root: string; only?: (route: Route, turn: TurnName) => boolean; env?: Record<string, string> }

const KEYS = [...Object.values(ROUTES).map(({ credential: [, value] }) => value.replace("Bearer ", "")), AMBIENT]
const sentOf = (route: Route, request: Seen, known: Array<[string, string]>): Sent => {
  const [name, value] = ROUTES[route].credential
  const whole = JSON.stringify(request.headers) + request.text
  return {
    request: `${request.method} ${request.path}`, answeredWith: request.answeredWith, hungUp: request.hungUp,
    keyed: request.headers[name] === value && KEYS.every((key) => whole.split(key).length === (value.endsWith(key) ? 2 : 1)),
    headers: plain(Object.fromEntries(HEADERS.flatMap((header) => (request.headers[header] === undefined ? [] : [[header, request.headers[header]]]))), known),
    body: plain(request.body, known),
  }
}

/** Runs the turns in one engine, some at a time, and says what each one did on both sides. */
export async function runTurns({ host, root, only = () => true, env }: Run) {
  mkdirSync(root, { recursive: true })
  const seen = new Map<string, Seen[]>()
  const strays: string[] = []
  const paths = Object.fromEntries(ROUTE_NAMES.map((route) => [ROUTES[route].request, route])) as Record<string, Route>
  const model = await modelEndpoint((request) => {
    const route = paths[`${request.method} ${request.path}`]
    const name = /T12<([^>]*)>/.exec(request.text)?.[1]
    if (!route || !name) { strays.push(`${request.method} ${request.path}`); return { status: 404 } }
    const requests = seen.get(name) ?? []
    seen.set(name, [...requests, request])
    const [, turn] = name.split(": ") as [Route, TurnName]
    return PLAYS[turn](route, { turn, at: requests.length, path: /FILE (\S+note\.txt)/.exec(request.text)?.[1] ?? "" })
  })
  const engine = await managedEngine({ host, root, platform: `${model.origin}/v1`, ...providers(model.origin), plugin: PLUGIN, env: { ...SHELL, ...env } })
  try {
    writeFileSync(join(engine.workspace, "note.txt"), "a note\n")
    writeFileSync(join(engine.workspace, "long.txt"), Array.from({ length: 6000 }, (_, line) => `line ${line} of a long file`).join("\n"))
    const known: Array<[string, string]> = [[root, "<root>"], [model.origin, "<model>"], [new URL(engine.ready.url).host, "<engine>"]]
    const turns: Record<string, Turn> = {}
    const sessions: Record<string, string> = {}
    const until = async (ready: () => boolean) => { for (let tries = 0; tries < 1000 && !ready(); tries++) await Bun.sleep(10) }
    const one = async (route: Route, turn: TurnName) => {
      const name = `${route}: ${turn}`
      const id = (sessions[name] = await engine.session(ROUTES[route].model, turn === "a session without a name" ? null : undefined))
      await engine.prompt(id, `T12<${name}> BEFORE THE HOOK. FILE ${join(engine.workspace, "note.txt")}`)
      if (turn.startsWith("cancelled")) {
        await until(() => seen.has(name))
        if (turn === "cancelled in the answer") await until(() => engine.events.some((event) => /delta/.test(event.type) && JSON.stringify(event).includes(id)))
        await engine.call("POST", `/api/session/${id}/interrupt`)
      }
      const asked = await engine.settled(id, turn === "a tool that is refused" ? "reject" : "once")
      // The feed says it a little later, and a session without a name gets one beside its answer.
      const last = turn === "a session without a name" ? /^session\.(renamed|execution\.succeeded)$/ : /^session\.execution\.(succeeded|failed|interrupted)$/
      const ended = () => new Set(engine.events.filter((event) => last.test(event.type) && JSON.stringify(event).includes(id)).map(({ type }) => type)).size
      await until(() => ended() === (turn === "a session without a name" ? 2 : 1))
      await Bun.sleep(50)
      turns[name] = {
        asked,
        // The name of a session is asked for beside its first answer, and either may be first.
        sent: (seen.get(name) ?? []).toSorted((a, b) => (turn === "a session without a name" ? a.text.length - b.text.length : 0)).map((request) => sentOf(route, request, known)),
        messages: plain(await engine.messages(id), known),
        events: plain(engine.events.filter((event) => JSON.stringify(event).includes(id)).map(({ type, data }) => ({ type, data })), known),
        hooks: [],
      }
    }
    const queue = ROUTE_NAMES.flatMap((route) => TURNS.filter((turn) => only(route, turn)).map((turn) => [route, turn] as const))
    await Promise.all(Array.from({ length: 6 }, async () => { for (let next = queue.shift(); next; next = queue.shift()) await one(...next) }))
    for (const line of engine.log.flatMap((text) => text.split("\n")).filter((text) => text.startsWith("HOOK "))) {
      const { turn, ...hook } = JSON.parse(line.slice(5))
      turns[turn]?.hooks.push(hook)
    }
    // A server whose key is gone is not asked, and nobody else in its place.
    const before = model.requests.length
    const keyless = await engine.session({ providerID: "no-key", id: "m" })
    await engine.prompt(keyless, "T12<platform: text> who answers this?")
    await engine.settled(keyless)
    const withoutKey = { requests: model.requests.length - before, error: (await engine.messages(keyless)).at(-1)?.error?.type as string | undefined }
    const { url: _, ...runtime } = engine.ready
    return { runtime, module: await engine.sdk(), turns, sessions, withoutKey, refusedRan: existsSync(join(engine.workspace, "refused.txt")), strays, elsewhere: engine.elsewhere, requests: model.requests.length }
  } finally {
    await stopped(engine)
    model.close()
  }
}
async function stopped(engine: ManagedEngine) {
  const code = await engine.stop()
  if (code !== 0) console.log("the engine ended with", code)
}
export type Observed = Awaited<ReturnType<typeof runTurns>>

/** Starts another engine on the folder of an earlier one, goes on with one conversation of each route and returns what it sent. */
export async function goOn({ host, root, sessions, turn }: { host: string; root: string; sessions: Record<string, string>; turn: TurnName }) {
  const model = await modelEndpoint((request) => says(ROUTE_NAMES.find((route) => ROUTES[route].request === `${request.method} ${request.path}`)!))
  const engine = await managedEngine({ host, root, platform: `${model.origin}/v1`, ...providers(model.origin), plugin: PLUGIN, env: SHELL })
  try {
    const known: Array<[string, string]> = [[root, "<root>"], [model.origin, "<model>"], [`: ${turn}>`, ": the turn before>"]]
    const sent: Partial<Record<Route, Sent[]>> = {}
    for (const route of ROUTE_NAMES) {
      const before = model.requests.length
      const id = sessions[`${route}: ${turn}`]!
      await engine.prompt(id, "Go on.")
      await engine.settled(id)
      sent[route] = model.requests.slice(before).map((request) => sentOf(route, request, known))
    }
    return { sent: sent as Record<Route, Sent[]>, module: await engine.sdk() }
  } finally {
    await stopped(engine)
    model.close()
  }
}
