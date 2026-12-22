// Engine end of the private pipe: gives a sidecar entry the `process.parentPort` it was written for.
//
//   node --eval "<this file>" -- <absolute path of the entry>
//
// The host (`src/managed.rs`) passes this source on the command line, so no copy of it lies on disk.
// Frames are `[u8 kind][u32 be length][payload]` on stdin and stdout (`codepuppy_contracts::pipe_frame`).
// A control payload is JSON: the envelope `{ v, generation, requestId, kind }` and the message's own
// members beside it. This side takes the envelope off what arrives, puts it on what leaves, and
// translates the few messages whose native form differs from the entry's (`sidecar_wire.rs`).
//
// The password and the credentials arrive in the `start` message and stay in this process.
import { Console } from "node:console"
import { EventEmitter } from "node:events"
import { writeSync } from "node:fs"
import * as http from "node:http"
import { pathToFileURL } from "node:url"

const CONTROL = 1
const STREAM_OPEN = 2
const STREAM_CLOSE = 5
const CLOSE_CANCELLED = 1
const HEADER_BYTES = 5
const MAX_PAYLOAD_BYTES = 8 * 1024 * 1024
const ENVELOPE_VERSION = 1
/** The entry closes the engine within five seconds of a stop; this only catches one that does not. */
const HOST_GONE_GRACE_MS = 6_000
const ENGINE_ANSWER_MS = 5_000

const entry = process.argv.at(-1)

// How this process was started is no setting for the shells and servers the engine starts.
delete process.env.ELECTRON_RUN_AS_NODE

// Everything printed goes to stderr: one stray byte on stdout would break the frame stream.
Object.defineProperty(process, "stdout", { configurable: true, get: () => process.stderr })
globalThis.console = new Console({ stdout: process.stderr, stderr: process.stderr })

// ── writing ───────────────────────────────────────────────────────────────────────────────────

const sleeper = new Int32Array(new SharedArrayBuffer(4))

/** Written before it returns, so a message sent just before `process.exit` still arrives. */
function writeFrame(kind, payload) {
  const frame = Buffer.allocUnsafe(HEADER_BYTES + payload.length)
  frame.writeUInt8(kind, 0)
  frame.writeUInt32BE(payload.length, 1)
  payload.copy(frame, HEADER_BYTES)
  for (let written = 0; written < frame.length; ) {
    try {
      written += writeSync(1, frame, written)
    } catch (error) {
      if (error?.code !== "EAGAIN") return hostGone()
      Atomics.wait(sleeper, 0, 0, 1)
    }
  }
}

let generation

function control(kind, requestId, body) {
  const envelope = { ...body, v: ENVELOPE_VERSION, generation, requestId, kind }
  const payload = Buffer.from(JSON.stringify(envelope), "utf8")
  if (payload.length > MAX_PAYLOAD_BYTES) throw new RangeError(`the ${kind} message is larger than one frame`)
  writeFrame(CONTROL, payload)
}

// ── request ids ───────────────────────────────────────────────────────────────────────────────
// The entry's requesters each count from 1, and so does the host. On the pipe one id names one
// request, so every requester gets a range of its own above the host's.

const RANGE = 2 ** 32
const ranges = []

function pipeId(range, id) {
  let index = ranges.indexOf(range)
  if (index < 0) index = ranges.push(range) - 1
  return (index + 1) * RANGE + id
}

let notices = 0
let hostCodeRequests = 0
const notice = (kind, body) => control(kind, pipeId("notice", ++notices), body)

// ── the engine this process runs ──────────────────────────────────────────────────────────────

let start

/** Asks the engine itself, never through a proxy. */
function engine(path) {
  const authorization = `Basic ${Buffer.from(`opencode:${start.password}`).toString("base64")}`
  return new Promise((resolve, reject) => {
    const options = { host: start.hostname, port: start.port, path, headers: { authorization } }
    const request = http.get({ ...options, agent: false, timeout: ENGINE_ANSWER_MS }, (response) => {
      const chunks = []
      response.on("data", (chunk) => chunks.push(chunk))
      response.on("error", reject)
      response.on("end", () => {
        if (response.statusCode !== 200) return reject(new Error(`the engine answered ${response.statusCode}`))
        try {
          resolve(JSON.parse(Buffer.concat(chunks).toString("utf8")))
        } catch (error) {
          reject(error)
        }
      })
    })
    request.on("timeout", () => request.destroy(new Error("the engine did not answer in time")))
    request.on("error", reject)
  })
}

const reason = (error) => (error instanceof Error ? error.message : String(error ?? "no reason given"))
const fail = (code, error) => notice("fatal-startup-error", { code, message: reason(error) })

async function announceReady(message) {
  if (message.injectionFailure) console.error("the configuration was not applied:", reason(message.injectionFailure.message))
  try {
    const { version } = await engine("/api/info")
    notice("ready", { listenUrl: `http://${start.hostname}:${start.port}`, engineVersion: String(version) })
  } catch (error) {
    fail("engine-not-answering", error)
    process.exit(1)
  }
}

let beating = false

/** The entry beats before the engine listens, too: a beat the engine cannot answer is not one. */
async function beat() {
  if (beating) return
  beating = true
  try {
    const active = await engine("/api/session/active")
    notice("engine.heartbeat", {
      monotonicMs: Math.floor(performance.now()),
      activeTurns: Object.keys(active.data).length,
    })
  } catch {
    // Said by the missing beat.
  } finally {
    beating = false
  }
}

// ── the parent port ───────────────────────────────────────────────────────────────────────────

const port = new EventEmitter()
port.setMaxListeners(0)
/** Messages that arrived before the entry listened. */
let early = []

function deliver(data) {
  if (early) early.push(data)
  else port.emit("message", { data, ports: [] })
}

port.on("newListener", (event) => {
  if (event !== "message" || !early) return
  queueMicrotask(() => {
    const waiting = early ?? []
    early = undefined
    for (const data of waiting) deliver(data)
  })
})

/** Answers to requests of the host carry the host's own id. */
const ANSWERS_THE_HOST = new Set(["write-probe-result", "project-config-view-reply"])

port.postMessage = (message) => {
  const type = message?.type
  if (typeof type !== "string") return console.error("parent port: a message without a type was not sent")
  switch (type) {
    // The host pushes every change of these two, so the copy here is the current one.
    case "credentials.request":
      return queueMicrotask(() => deliver({ type: "credentials", id: message.id, credentials: start.credentials }))
    case "package-manager-environment.request":
      return queueMicrotask(() =>
        deliver({
          type: "package-manager-environment.result",
          id: message.id,
          environment: start.packageManagerEnvironment,
        }),
      )
    case "ready":
      return void announceReady(message)
    case "error":
      return fail("engine-start-failed", message.error?.message)
    case "engine.heartbeat":
      return void beat()
    case "stopped":
      return // The exit that follows says so.
  }
  // Correlated by a string of its own, so it travels whole.
  if (type.startsWith("host-code.")) return control(type, pipeId("host-code", ++hostCodeRequests), { message })
  if (ANSWERS_THE_HOST.has(type)) return control(type, Number(message.id), message)
  if (!Number.isSafeInteger(message.id)) return notice(type, message)
  const id = pipeId(type.split(".", 2).join("."), message.id)
  control(type, id, { ...message, id })
}

Object.defineProperty(process, "parentPort", { configurable: true, enumerable: true, value: port })

// ── reading ───────────────────────────────────────────────────────────────────────────────────

function broken(what) {
  fail("pipe-protocol", what)
  process.exit(1)
}

const LOOPBACK = ["127.0.0.1", "localhost", "::1"]

function receiveControl(payload) {
  let message
  try {
    message = JSON.parse(payload.toString("utf8"))
  } catch {
    // The parser's own message quotes the payload, which may hold credentials.
    return broken("a control message that is not JSON")
  }
  const { v, generation: sent, requestId, kind, ...body } = message
  if (v !== ENVELOPE_VERSION) return broken(`envelope version ${v}`)
  generation ??= sent
  // A process serves one generation.
  if (sent !== generation) return
  if (requestId >= RANGE) body.id = requestId % RANGE
  // These carry the entry's own message, `type` included or deliberately without one.
  if (kind.startsWith("codepuppy.")) return deliver(body)
  switch (kind) {
    case "start":
      if (start === undefined) {
        start = body
        import(pathToFileURL(entry).href).catch((error) => {
          fail("entry-load-failed", error)
          process.exit(1)
        })
      }
      return deliver(body)
    case "credentials.snapshot":
      start.credentials = body.credentials
      return deliver(body)
    case "host-code.begin.reply":
    case "host-code.settle.reply":
      return deliver(body.message)
    case "egress-proxy": {
      const direct = [...new Set([...LOOPBACK, ...body.bypass])].join(",")
      const environment = { HTTPS_PROXY: body.proxyUrl, HTTP_PROXY: body.proxyUrl, NO_PROXY: direct, no_proxy: direct }
      return deliver({ type: kind, environment })
    }
    case "write-probe":
      return deliver({ type: kind, id: requestId, directory: body.directory })
    case "project-config-view":
      return deliver({ type: kind, id: String(requestId), directory: body.directory })
    default:
      return deliver({ type: kind, ...body })
  }
}

function receive(kind, payload) {
  if (kind === CONTROL) return receiveControl(payload)
  if (kind > CONTROL && kind <= STREAM_CLOSE) {
    // No entry takes a stream over this pipe, so one is ended as soon as it opens.
    if (kind === STREAM_OPEN) writeFrame(STREAM_CLOSE, Buffer.concat([payload.subarray(0, 8), Buffer.of(CLOSE_CANCELLED)]))
    return
  }
  broken(`frame kind ${kind}`)
}

let leaving = false

/** The host is gone, so nothing here may outlive it: the entry closes the engine, or is ended. */
function hostGone() {
  if (leaving) return
  leaving = true
  setTimeout(() => process.exit(0), HOST_GONE_GRACE_MS).unref()
  deliver({ type: "stop" })
}

let unread = Buffer.alloc(0)

process.stdin.on("data", (chunk) => {
  unread = unread.length === 0 ? chunk : Buffer.concat([unread, chunk])
  while (unread.length >= HEADER_BYTES) {
    const length = unread.readUInt32BE(1)
    if (length > MAX_PAYLOAD_BYTES) return broken(`a frame of ${length} bytes`)
    const end = HEADER_BYTES + length
    if (unread.length < end) return
    const [kind, payload] = [unread[0], unread.subarray(HEADER_BYTES, end)]
    unread = unread.subarray(end)
    receive(kind, payload)
  }
})
process.stdin.on("end", hostGone)
process.stdin.on("error", hostGone)
