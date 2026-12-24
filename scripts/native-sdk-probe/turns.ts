// The turns of T12 and the model that answers them. The managed engine runs each turn over one of its three routes, and the model
// keeps what reached it. Every answer is a recording of a real provider; only its tool and the arguments are those of this engine.
import { Database } from "bun:sqlite"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { T12_ASKED, T12_ROUTES, T12_TURNS } from "../native-architecture/g9"
import type { ModuleCall } from "./driver"
import { managedEngine, PLATFORM_KEY, repo, type ManagedEngine } from "./managed-engine"
import { modelEndpoint, type Answer, type Seen } from "./model-endpoint"

type Json = Record<string, any>

// ── the routes ──────────────────────────────────────────────────────────────────────────────

/** The model of each route, and the key it is asked with. The user's own server speaks the Messages API and has a path of its own. */
export const ROUTES = {
  platform: { model: { providerID: "codepuppy", id: "m" }, request: T12_ROUTES.platform, credential: ["authorization", `Bearer ${PLATFORM_KEY}`] },
  byok: { model: { providerID: "minimax-byok", id: "MiniMax-M3" }, request: T12_ROUTES.byok, credential: ["authorization", "Bearer not-a-secret-byok"] },
  custom: { model: { providerID: "my-lab", id: "claude-sonnet-4-5" }, request: T12_ROUTES.custom, credential: ["x-api-key", "not-a-secret-custom"] },
  /** A server of the user's as well. By its name the engine takes it for Z.AI and asks it as such. */
  vendor: { model: { providerID: "zai", id: "glm-5.3" }, request: "POST /zai/v1/chat/completions", credential: ["authorization", "Bearer not-a-secret-vendor"] },
} as const
export type Route = keyof typeof ROUTES
export const ROUTE_NAMES = Object.keys(T12_ROUTES) as (keyof typeof T12_ROUTES)[]
/** The key the platform gives while the engine runs. */
const RENEWED = "another-key-that-opens-nothing"

/** A name nobody can have (RFC 6761), so no request to it leaves the machine even if the proxy let it. */
const ELSEWHERE = "refused.invalid"
/** A key of the user for a provider the app ships, and a server the user added. Main projects both as it does for a real user. */
const providers = (origin: string) => ({
  keys: { MINIMAX_API_KEY: { key: "not-a-secret-byok", provider: "minimax-byok", baseURL: `${origin}/minimax/v1` } },
  custom: [
    { id: "my-lab", name: "My lab", compat: "anthropic" as const, baseURL: `${origin}/lab/v1`, models: ["claude-sonnet-4-5"], key: "not-a-secret-custom" },
    { id: "zai", name: "My own GLM", compat: "openai" as const, baseURL: `${origin}/zai/v1`, models: ["glm-5.3"], key: "not-a-secret-vendor" },
    { id: "elsewhere", name: "A server on the internet", compat: "openai" as const, baseURL: `https://${ELSEWHERE}/v1`, models: ["m"], key: "not-a-secret-elsewhere" },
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
  vendor: "zai-chat/glm-5-3-preserves-reasoning-through-a-tool-loop-and-follow-up.json",
}
const framesOf = (body: string) => body.split("\n\n").filter((frame) => frame.trim()).map((frame) => frame + "\n\n")
const dataOf = (frame: string) => /^data: (\{.*\})\s*$/m.exec(frame)?.[1]
/** The recorded step with another tool. Its arguments come in two pieces, the rest of the frames stay as they are. No two calls have one id. */
function calling(body: string, tool: { id: string; name: string; input: Json }) {
  const text = JSON.stringify(tool.input)
  const pieces = [text.slice(0, 9), text.slice(9)]
  let written = false
  return framesOf(body).flatMap((frame) => {
    const data = dataOf(frame)
    if (!data) return [frame]
    const event = JSON.parse(data)
    const say = (changed: Json) => frame.replace(data, () => JSON.stringify(changed))
    if (event.content_block?.type === "tool_use") return [say({ ...event, content_block: { ...event.content_block, id: tool.id, name: tool.name } })]
    if (event.delta?.type === "input_json_delta") return event.delta.partial_json === "" ? [frame] : [say({ ...event, delta: { ...event.delta, partial_json: pieces.shift() ?? "" } })]
    const called = event.choices?.[0]?.delta?.tool_calls?.[0]
    if (!called) return [frame]
    if (written) return []
    written = true
    const choice = event.choices[0]
    const part = (args: string, first: boolean, delta: Json) => say({ ...event, choices: [{ ...choice, finish_reason: first ? null : choice.finish_reason, delta: { ...delta, tool_calls: [first ? { ...called, id: tool.id, function: { name: tool.name, arguments: args } } : { index: called.index, function: { arguments: args } }] } }] })
    return [part(pieces[0]!, true, choice.delta), part(pieces[1]!, false, {})]
  })
}

/** The text of a recorded step, as its provider wrote it. */
export const recordedText = (route: Route, at: 0 | 1) => framesOf(recorded(RECORDINGS[route], at)).map((frame) => JSON.parse(dataOf(frame) ?? "{}")).map(({ choices, delta }) => choices?.[0]?.delta?.content ?? (delta?.type === "text_delta" ? delta.text : "")).join("")

const refused = (status: number, error: Json, headers: Record<string, string> = {}): Answer => ({ status, headers: { "content-type": "application/json", ...headers }, parts: [JSON.stringify({ type: "error", error })] })
const says = (route: Route): Answer => ({ parts: framesOf(recorded(RECORDINGS[route], 1)) })
/** The headings the engine wants in the summary of a conversation (packages/core/src/session/compaction.ts). */
const SUMMARY = ["## Objective", "## Requirements", "## Decisions", "## Work State", "### Completed", "### Active", "### Blocked", "## Next Move", "## Relevant Files", "## Important Context"].map((heading) => `${heading}\n- None\n\n`).join("")
/** The recorded answer with the summary in front of its text. The summary has the name of the turn, for the next request does not have to. */
function sumsUp(route: Route, turn: string): Answer {
  const summary = SUMMARY.replace("None", `T12<${route}: ${turn}>`)
  let written = false
  // A chat may have a `text` in its thinking as well, and a summary there is none.
  const said = route === "custom" ? /"text":"(?=[^"])/ : /"content":"(?=[^"])/
  return { parts: says(route).parts!.map((frame) => frame.replace(said, (start) => { const text = written ? "" : JSON.stringify(summary).slice(1, -1); written = true; return start + text })) }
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
const PLUGIN = `import { createHash } from "node:crypto"
const hash = (text) => createHash("sha256").update(text).digest("hex")
const turn = (text) => /T12<([^>]*)>/.exec(text)?.[1]
export default { id: "probe.user-plugin", setup: async (ctx) => {
  await ctx.session.hook("http.request", async (event) => {
    const text = await event.request.clone().text(), name = turn(text)
    const sent = name?.endsWith("a hook changes the request") ? text.replace("BEFORE THE HOOK", "AFTER THE HOOK") : text
    console.log("HOOK " + JSON.stringify({ hook: "http.request", turn: name, kind: event.kind, body: hash(text), sent: hash(sent) }))
    if (name?.endsWith("a hook answers by itself")) event.response = new Response(name.startsWith("custom") ? ${JSON.stringify(says("custom").parts!.join(""))} : ${JSON.stringify(HOOK_ANSWER)}, { headers: { "content-type": "text/event-stream" } })
    if (sent !== text) event.request = new Request(event.request, { body: sent })
  })
  await ctx.session.hook("http.response", async (event) => {
    const text = await event.request.clone().text(), name = turn(text)
    console.log("HOOK " + JSON.stringify({ hook: "http.response", turn: name, kind: event.kind, status: event.response.status, sent: hash(text) }))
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
/** A hook that ran, and the hashes of the body it got and of the one it left. */
export interface Hook { hook: "http.request" | "http.response"; kind: string; status?: number }
export interface Turn {
  sent: Sent[]
  hooks: Hook[]
  asked: string[]
  messages: Json[]
  events: Json[]
  /** The rows of the conversation in the engine's database, after the engine has ended. */
  stored: Json
  /** What the module, the hooks and the provider saw of each request, by the hash of its body. No two runs have the same. */
  trace: { module: ModuleCall[]; hooks: (Hook & { body?: string; sent: string })[]; provider: { body: string; answeredWith: number | null }[] }
}

/** The same words for what is new in each run: ids, times, ports and folders. `ids` numbers the ids, so two of them stay two. */
export function plain(value: unknown, known: Array<[string, string]>, ids = new Map<string, string>()): any {
  const numbered = (id: string, kind: string) => {
    if (!ids.has(id)) ids.set(id, `<${kind} ${[...ids.values()].filter((other) => other.startsWith(`<${kind} `)).length + 1}>`)
    return ids.get(id)!
  }
  const text = (raw: string) => known.reduce((current, [from, to]) => current.replaceAll(from, to), raw)
    .replace(/\b(ses|msg|evt|prt|per|prj|wrk|job|tool|call|req|que|sh)_[0-9A-Za-z]{12,}/g, numbered).replace(/\bcall_of_turn_\d+/g, "<call>").replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/g, "<uuid>")
  const walk = (current: unknown, key = ""): unknown => {
    if (typeof current === "string") return text(current)
    if (typeof current === "number" && /^(time|at|created|updated|completed|started|ended|start|end|initialized|duration|elapsed|ms|cursor|seq|version|pid)$/i.test(key)) return "<number>"
    if (Array.isArray(current)) return current.map((item) => walk(item, key))
    if (typeof current === "object" && current !== null) return Object.fromEntries(Object.entries(current).map(([name, item]) => [text(name), walk(item, name)]))
    return current
  }
  return walk(value)
}

export interface Run { host: string; root: string; only?: (name: string) => boolean; env?: Record<string, string> }

const hash = (text: string) => createHash("sha256").update(text).digest("hex")
const KEYS = [...Object.values(ROUTES).map(({ credential: [, value] }) => value.replace("Bearer ", "")), RENEWED, AMBIENT]
const sentOf = (route: Route, request: Seen, known: Array<[string, string]>, ids: Map<string, string>, key?: string): Sent => {
  const [name, usual] = ROUTES[route].credential
  const value = key ?? usual
  const whole = JSON.stringify(request.headers) + request.text
  return {
    request: `${request.method} ${request.path}`, answeredWith: request.answeredWith, hungUp: request.hungUp,
    keyed: request.headers[name] === value && KEYS.every((key) => whole.split(key).length === (value.endsWith(key) ? 2 : 1)),
    headers: plain(Object.fromEntries(HEADERS.flatMap((header) => (request.headers[header] === undefined ? [] : [[header, request.headers[header]]]))), known, ids),
    body: plain(request.body, known, ids),
  }
}

/** The rows of one conversation. What a turn left out would show here, and so would what an engine keeps in a way of its own. */
function storedOf(database: Database, session: string, known: Array<[string, string]>, ids: Map<string, string>) {
  const rows = (query: string) => plain((database.query(query).all(session) as Json[]).map((row) => Object.fromEntries(Object.entries(row).filter(([name]) => !name.startsWith("time_")).map(([name, value]) =>
    [name, typeof value === "string" && /^[[{]/.test(value) ? JSON.parse(value) : value]))), known, ids)
  return {
    messages: rows("SELECT * FROM session_message WHERE session_id = ? ORDER BY seq"),
    parts: rows("SELECT part.* FROM session_part part JOIN session_message message ON message.id = part.message_id WHERE part.session_id = ? ORDER BY message.seq, part.ordinal"),
    session: rows("SELECT * FROM session_v2 WHERE id = ?"),
  }
}

/** Runs the turns in one engine, some at a time, and says what each one did on both sides. */
export async function runTurns({ host, root, only = () => true, env }: Run) {
  mkdirSync(root, { recursive: true })
  const seen = new Map<string, Seen[]>()
  const strays: string[] = []
  const paths = Object.fromEntries(Object.entries(ROUTES).map(([route, { request }]) => [request, route])) as Record<string, Route>
  const model = await modelEndpoint((request) => {
    const route = paths[`${request.method} ${request.path}`]
    const name = /T12<([^>]*)>/.exec(request.text)?.[1]
    if (!route || !name?.startsWith(route + ": ")) { strays.push(`${request.method} ${request.path}`); return { status: 404 } }
    const requests = seen.get(name) ?? []
    seen.set(name, [...requests, request])
    const turn = name.split(": ")[1] as TurnName
    return (PLAYS[turn] ?? PLAYS.text)(route, { turn, at: requests.length, path: /FILE (\S+note\.txt)/.exec(request.text)?.[1] ?? "" })
  })
  const engine = await managedEngine({ host, root, platform: `${model.origin}/v1`, ...providers(model.origin), plugin: PLUGIN, env: { ...SHELL, ...env } })
  const known: Array<[string, string]> = [[root, "<root>"], [model.origin, "<model>"], [new URL(engine.ready.url).host, "<engine>"]]
  const sessions: Record<string, string> = {}
  const ids: Record<string, Map<string, string>> = {}
  const run = async () => {
    writeFileSync(join(engine.workspace, "note.txt"), "a note\n")
    writeFileSync(join(engine.workspace, "long.txt"), Array.from({ length: 6000 }, (_, line) => `line ${line} of a long file`).join("\n"))
    const turns: Record<string, Omit<Turn, "stored">> = {}
    const until = async (ready: () => boolean) => { for (let tries = 0; tries < 1000 && !ready(); tries++) await Bun.sleep(10) }
    const one = async (name: string, key?: string) => {
      const [route, turn] = name.split(": ") as [Route, string]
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
      const numbers = (ids[name] = new Map())
      // The messages first: their order is the same in every run.
      const messages = plain(await engine.messages(id), known, numbers)
      const requests = seen.get(name) ?? []
      turns[name] = {
        asked, messages,
        // The name of a session is asked for beside its first answer, and either may be first.
        sent: requests.toSorted((a, b) => (turn === "a session without a name" ? a.text.length - b.text.length : 0)).map((request) => sentOf(route, request, known, numbers, key)),
        events: plain(engine.events.filter((event) => JSON.stringify(event).includes(id)).map(({ type, data }) => ({ type, data })), known, numbers),
        hooks: [], trace: { module: [], hooks: [], provider: requests.map(({ text, answeredWith }) => ({ body: hash(text), answeredWith })) },
      }
    }
    const AFTER_NEW_KEY = "platform: after a new key"
    const queue = Object.keys(T12_ASKED).filter((name) => name !== AFTER_NEW_KEY && only(name))
    await Promise.all(Array.from({ length: 6 }, async () => { for (let next = queue.shift(); next; next = queue.shift()) await one(next) }))
    if (only(AFTER_NEW_KEY)) {
      await engine.renewPlatformKey(RENEWED)
      await one(AFTER_NEW_KEY, `Bearer ${RENEWED}`)
    }
    // A server whose key is gone is not asked, and nobody else in its place.
    const before = model.requests.length
    const nobody = "T12<nobody> who answers this?"
    const keyless = await engine.session({ providerID: "no-key", id: "m" })
    await engine.prompt(keyless, nobody)
    await engine.settled(keyless)
    const withoutKey = { requests: model.requests.length - before, error: (await engine.messages(keyless)).at(-1)?.error?.type as string | undefined }
    const module = await engine.sdk()
    // What does leave the machine is seen: a server on the internet ends at the proxy.
    const elsewhere = [...engine.elsewhere]
    const outside = await engine.session({ providerID: "elsewhere", id: "m" })
    await engine.prompt(outside, nobody)
    await until(() => engine.elsewhere.length > elsewhere.length)
    await engine.call("POST", `/api/session/${outside}/interrupt`)
    await engine.settled(outside)
    const seenElsewhere = [...new Set(engine.elsewhere.slice(elsewhere.length))]

    for (const line of engine.log.flatMap((text) => text.split("\n")).filter((text) => text.startsWith("HOOK "))) {
      const { turn, ...hook } = JSON.parse(line.slice(5)) as Turn["trace"]["hooks"][number] & { turn: string }
      const { body: _, sent: __, ...ran } = hook
      turns[turn]?.hooks.push(ran)
      turns[turn]?.trace.hooks.push(hook)
    }
    for (const { turn, ...call } of module.calls) turns[turn!]?.trace.module.push(call)
    const { url: _, ...runtime } = engine.ready
    return {
      runtime, module, turns, withoutKey, refusedRan: existsSync(join(engine.workspace, "refused.txt")), strays, elsewhere, seenElsewhere, requests: model.requests.length,
      // Whatever the module was asked beside the turns.
      callsOfNoTurn: module.calls.filter(({ turn }) => turn === undefined || !(turn in turns)).length,
    }
  }
  const observed = await run().finally(async () => { await stopped(engine); model.close() })
  const database = new Database(engine.storage.database, { create: false, readwrite: true })
  try {
    return { ...observed, sessions, turns: Object.fromEntries(Object.entries(observed.turns).map(([name, turn]): [string, Turn] => [name, { ...turn, stored: storedOf(database, sessions[name]!, known, ids[name]!) }])) }
  } finally {
    database.close()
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
    const sent: Partial<Record<(typeof ROUTE_NAMES)[number], Sent[]>> = {}
    for (const route of ROUTE_NAMES) {
      const before = model.requests.length
      const id = sessions[`${route}: ${turn}`]!
      await engine.prompt(id, "Go on.")
      await engine.settled(id)
      const ids = new Map<string, string>()
      sent[route] = model.requests.slice(before).map((request) => sentOf(route, request, known, ids))
    }
    return { sent: sent as Record<(typeof ROUTE_NAMES)[number], Sent[]>, module: await engine.sdk() }
  } finally {
    await stopped(engine)
    model.close()
  }
}
