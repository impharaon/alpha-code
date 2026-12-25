// A small server that speaks the engine's protocol, for the live tests of `managed.rs`. Statuses,
// bodies and events are the ones the in-tree engine (2.2.5) answered when probed.
//
// As the entry of a managed engine it takes its address and password from the `start` message and
// talks to the host like `packages/ext/host/main/sidecar.ts`. Without a parent port it is somebody
// else's server: `node protocol-engine.mjs <port> <password>`.
//
// Started in a folder called `slow-events` it opens an event stream only after a while.
//
// What a prompt's text asks for: "drop the answer" is admitted but never answered. `/test/*` routes
// are the test's own.
import { spawn } from "node:child_process"
import * as http from "node:http"
import { constants } from "node:os"

const sessions = new Map()
const streams = new Set()
const decisions = []
const requests = []
let opened = 0
let events = 0
let password

const data = (value) => [200, { data: value }]
/** How long this engine takes to say what it knows of a session, after `/test/slow-sessions`. */
let sessionLookup = 0
const SLOW_SESSION_MS = 4_300
/** How long an engine in `slow-events` keeps whoever wants its events waiting. */
const SLOW_EVENTS_MS = 400
const refused = (status, tag) => [status, { _tag: tag, message: "said by the engine" }]

function publish(type, body, session) {
  const location = session && { location: session.location }
  const event = { id: `evt_${++events}`, type, created: Date.now(), data: body, ...location }
  for (const stream of streams) stream.write(`data: ${JSON.stringify(event)}\n\n`)
}

function deliver(session, item) {
  session.inbox = session.inbox.filter((queued) => queued.id !== item.id)
  session.messages.push({ id: item.id, type: "user", time: item.time, text: item.payload.text, metadata: item.payload.metadata })
  publish("session.inbox.delivered", { sessionID: session.id, inboxID: item.id }, session)
  const answer = `msg_answer_${session.messages.length}`
  session.messages.push({ id: answer, type: "assistant", time: { created: Date.now() }, content: [{ type: "text", text: "done" }] })
  session.messages.push({ id: `msg_idle_${session.messages.length}`, type: "idle", outcome: "succeeded", time: { created: Date.now() } })
  publish("session.execution.succeeded", { sessionID: session.id }, session)
}

function prompt(session, body) {
  if (!body.id.startsWith("msg_")) return refused(400, "InvalidRequestError")
  const known = session.inbox.find((item) => item.id === body.id)
  if (known) return data(known)
  const payload = { text: body.text, ...(body.metadata && { metadata: body.metadata }) }
  const item = { id: body.id, sessionID: session.id, time: { created: Date.now() }, type: "user", payload, delivery: body.delivery }
  session.inbox.push(item)
  publish("session.inbox.enqueued", { sessionID: session.id, inboxID: item.id, item }, session)
  if (body.resume !== false) deliver(session, item)
  return body.text === "drop the answer" ? undefined : data(item)
}

function inSession(method, session, [part, id, action], query, body) {
  switch (`${method} ${part ?? ""}`) {
    case "GET ":
      return data({
        id: session.id,
        location: session.location,
        time: { created: session.created, updated: session.created },
        ...(session.parentID && { parentID: session.parentID }),
        ...(session.agent && { agent: session.agent }),
        ...(session.model && { model: session.model }),
      })
    // `session.switchAgent` and `session.switchModel` in packages/protocol/src/groups/session.ts.
    case "POST agent":
      session.agent = body.agent
      return [204]
    case "POST model":
      session.model = body.model
      return [204]
    // `session.interrupt` in the same file. This server is done with a turn as soon as it has it.
    case "POST interrupt":
      return [200, { interrupted: false }]
    case "POST prompt":
      return prompt(session, body)
    // `session.compact` in packages/protocol/src/groups/session.ts: accepted, and nothing is summed up.
    case "POST compact":
      return [204]
    case "GET message": {
      if (!id) {
        const kind = query.get("type")
        const found = session.messages.filter((known) => !kind || known.type === kind)
        return data(found.reverse().slice(0, Number(query.get("limit") ?? 50)))
      }
      const message = session.messages.find((known) => known.id === id)
      return message ? data(message) : refused(404, "MessageNotFoundError")
    }
    case "GET inbox":
      return data(session.inbox)
    case "GET permission":
      return data([])
    case "PATCH inbox": {
      const item = session.inbox.find((queued) => queued.id === id)
      if (!item) return refused(409, "ConflictError")
      item.delivery = body.delivery
      if (item.delivery === "steer") deliver(session, item)
      return [204]
    }
    case "POST permission":
      if (action !== "reply" || id !== "per_1") return refused(404, "PermissionNotFoundError")
      decisions.push(body.decision)
      publish("permission.replied", { sessionID: session.id, requestID: id, reply: body.decision }, session)
      return [204]
  }
  return refused(404, "RouteNotFound")
}

function answer(method, path, query, body) {
  const [, area, id, ...rest] = path
  if (area === "info") return [200, { version: "2.2.5", channel: "latest" }]
  // `model.list` in packages/protocol/src/groups/model.ts, of which the host reads these two fields.
  if (area === "model" && !id) return data([{ id: "deepseek-chat", providerID: "deepseek-byok" }])
  if (area === "session" && method === "POST" && !id) {
    const { id, location, parentID } = body
    const session = sessions.get(id) ?? { id, location, parentID, created: Date.now(), inbox: [], messages: [] }
    sessions.set(session.id, session)
    return data({ id: session.id, location: session.location })
  }
  if (area === "session" && id === "active") return data({})
  // `experimental.job.list`: this server moves nothing to the background.
  if (area === "experimental" && id === "job") return data([])
  if (area === "session") {
    const session = sessions.get(id)
    return session ? inSession(method, session, rest, query, body) : refused(404, "SessionNotFoundError")
  }
  return refused(404, "RouteNotFound")
}

async function inTest(route, body) {
  if (route === "log") {
    const environment = Object.keys(process.env)
    return [200, { requests, decisions, streams: { open: streams.size, opened }, environment }]
  }
  if (route === "ask") {
    const session = [...sessions.values()][0]
    publish("permission.asked", { id: "per_1", sessionID: session.id, action: "bash", resources: ["ls"] }, session)
  }
  // An event of the first session, as the test tells it.
  if (route === "event") {
    const session = [...sessions.values()][0]
    publish(body.type, { sessionID: session.id }, session)
  }
  // A step the session is at, with the subagents it sent out (`SessionMessage.Assistant`).
  if (route === "step") {
    const session = sessions.get(body.session)
    const sent = (child) => ({ type: "tool", id: `call_${child}`, name: "subagent", state: { status: "completed", input: {}, metadata: { sessionID: child } } })
    const agent = session.agent ?? (session.parentID ? "general" : "build")
    session.messages.push({ id: body.id, type: "assistant", agent, time: { created: Date.now() }, content: body.sentOut.map(sent) })
  }
  if (route === "slow-sessions") sessionLookup = SLOW_SESSION_MS
  if (route === "cut") for (const stream of streams) stream.destroy()
  if (route === "host") return [200, await askHost()]
  if (route === "exit") process.exit(3)
  // What a plugin that does not return makes of the engine it runs in.
  if (route === "hang") for (;;);
  // A native module broke this process, which stands in it: the signal of that comes while no listener could be called.
  // One listens for every signal there is a name for, as `signal-exit` (3.0.7 and 4.1.0, `signals.js`) does for most.
  if (route === "broken") {
    for (const name of Object.keys(constants.signals)) {
      try {
        process.on(name, () => {})
      } catch {
        // Nobody can listen for this one.
      }
    }
    process.kill(process.pid, body.signal)
    for (;;);
  }
  return [200, {}]
}

const server = http.createServer(async (request, response) => {
  const url = new URL(request.url, "http://engine")
  const path = url.pathname.split("/").filter(Boolean)
  const chunks = []
  for await (const chunk of request) chunks.push(chunk)
  const body = chunks.length > 0 ? JSON.parse(Buffer.concat(chunks).toString("utf8")) : undefined
  const reply = (status, value) => {
    response.writeHead(status, { "content-type": "application/json" })
    response.end(value === undefined ? undefined : JSON.stringify(value))
  }
  const expected = `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}`
  if (request.headers.authorization !== expected) return reply(...refused(401, "UnauthorizedError"))
  if (path[0] === "test") return reply(...(await inTest(path[1], body)))
  requests.push(`${request.method} ${url.pathname}`)
  console.log("served", requests.at(-1))
  if (path[1] === "event") {
    if (started?.bootstrap.paths.initialDirectory.endsWith("/slow-events")) await new Promise((done) => setTimeout(done, SLOW_EVENTS_MS))
    opened += 1
    streams.add(response)
    response.on("close", () => streams.delete(response))
    response.writeHead(200, { "content-type": "text/event-stream" })
    return response.write(`data: ${JSON.stringify({ id: `evt_${++events}`, type: "server.connected", data: {} })}\n\n`)
  }
  if (sessionLookup > 0 && request.method === "GET" && path[1] === "session" && path.length === 3) {
    await new Promise((done) => setTimeout(done, sessionLookup))
  }
  const answered = answer(request.method, path, url.searchParams, body)
  if (!answered) return request.socket.destroy()
  reply(...answered)
})

// ── as a managed engine ───────────────────────────────────────────────────────────────────────

const port = process.parentPort
const waiting = []
let started
const printKeys = (credentials) => console.log("keys", ...Object.values(credentials).map((entry) => entry.value))

/** Requests of three requesters that each count from 1, all under way at once. */
async function askHost() {
  const asked = [
    { type: "codepuppy.hub.view.request", id: 1, directory: "/work/repo" },
    { type: "codepuppy.cloud.access.get", id: 1 },
    {
      type: "host-code.begin",
      requestId: "begin-1",
      packageId: "pkg",
      scopeKey: "global",
      entryId: "main",
      directory: "/work/repo",
      digest: { kind: "observed", entryDigest: `sha256:${"0".repeat(64)}` },
    },
    { type: "credentials.request", id: 1 },
    { type: "package-manager-environment.request", id: 1 },
  ]
  const answers = Promise.withResolvers()
  waiting.push({ left: asked.length, received: [], answers })
  asked.forEach((message) => port.postMessage(message))
  return answers.promise
}

function stop() {
  for (const stream of streams) stream.end()
  server.close(() => {
    port.postMessage({ type: "stopped" })
    setImmediate(() => process.exit(0))
  })
  server.closeIdleConnections()
}

if (port) {
  port.on("message", ({ data: message }) => {
    if (message.type === "stop") return stop()
    if (message.type === "write-probe") {
      // A folder that hangs: the probe never comes back.
      if (message.directory.endsWith("/hangs")) return
      return port.postMessage({ type: "write-probe-result", id: message.id, outcome: "writable", detail: message.directory })
    }
    if (message.type === "start") {
      started = message
      password = message.password
      // A server the engine started and that would outlive it.
      spawn(process.execPath, ["--eval", "setTimeout(() => {}, 600000)"], { stdio: "ignore" })
      // What a stray print of a library would do to the pipe, and to the log.
      console.log("listening with", message.password)
      printKeys(message.credentials)
      process.stdout.write("printed\n")
      if (message.bootstrap.paths.initialDirectory.endsWith("/refused")) {
        port.postMessage({ type: "error", error: { message: "no such folder" } })
        return setImmediate(() => process.exit(1))
      }
      if (message.bootstrap.paths.initialDirectory.endsWith("/hangs")) return
      return server.listen(message.port, message.hostname, () => {
        port.postMessage({ type: "ready", prewarmOutcome: "ready", prewarmMs: 1 })
        port.postMessage({ type: "engine.heartbeat", refusals: [] })
      })
    }
    if (message.type === "credentials" && message.revision) printKeys(message.credentials)
    const round = waiting[0]
    if (!round) return
    round.received.push(message)
    if (--round.left === 0) waiting.shift().answers.resolve({ received: round.received, start: Object.keys(started) })
  })
} else {
  password = process.argv[3]
  server.listen(Number(process.argv[2]), "127.0.0.1")
}
