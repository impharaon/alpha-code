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
// The password and the first credentials arrive in the `start` message and stay in this process. Every later
// question for credentials goes to the host: only it knows the ones that count at that moment.
import { ChildProcess } from "node:child_process"
import { Console } from "node:console"
import { EventEmitter } from "node:events"
import { writeSync } from "node:fs"
import * as http from "node:http"
import { constants } from "node:os"
import { pathToFileURL } from "node:url"
import { MessageChannel, Worker } from "node:worker_threads"

const CONTROL = 1
const STREAM_OPEN = 2
const STREAM_DATA = 3
const STREAM_CREDIT = 4
const STREAM_CLOSE = 5
/** By their number on the pipe. */
const CLOSE_REASONS = ["eof", "cancelled", "released", "protocol-error", "generation-ended"]
const HEADER_BYTES = 5
/** Generation and channel, in front of every stream payload. */
const ADDRESS_BYTES = 8
const MAX_PAYLOAD_BYTES = 8 * 1024 * 1024
const ENVELOPE_VERSION = 1
/** The entry closes the engine within five seconds of a stop; this only catches one that does not. */
const HOST_GONE_GRACE_MS = 6_000
/** How often it is looked whether the host still runs. */
const HOST_LOOK_MS = 1_000
const ENGINE_ANSWER_MS = 5_000
/** Bytes the host may send on a stream before this side has handed them on. */
const WINDOW_BYTES = 256 * 1024
/** How long a stream of the host waits for the message that names it. */
const UNCLAIMED_MS = 1_000
/** Longest line `container-connectors.ts` takes from a container. */
const MAX_LINE_BYTES = 16 * 1024 * 1024

const entry = process.argv.at(-1)

// ── the end of this process ───────────────────────────────────────────────────────────────────

/** A process that gets one of these is broken. By their number: `SIGIOT` is another name of `SIGABRT`. */
const BROKEN = new Set(
  ["SIGILL", "SIGTRAP", "SIGABRT", "SIGFPE", "SIGBUS", "SIGSEGV", "SIGSYS"].flatMap((name) => constants.signals[name] ?? []),
)

// Node has the system hand it a signal as soon as somebody listens for it, and the process then goes back to where the
// signal came from. For one of these that is the instruction that raised it: it raises it again, on and on, and no
// listener is ever called. So nobody is given one, whoever listens, and it ends the process as it does everywhere.
for (const listening of process.listeners("newListener")) {
  process.off("newListener", listening)
  process.on("newListener", (name, listener) => {
    if (!BROKEN.has(constants.signals[name])) listening.call(process, name, listener)
  })
}

/**
 * Shared shutdown coordination between main thread and watcher thread:
 * `[0] = hostLost`, `[1] = trackedGroups`, `[2] = groupsCleaned`, `[3] = exitRequested`.
 */
const stateBox = new Int32Array(new SharedArrayBuffer(16))
const { port1: watchPort, port2: workerPort } = new MessageChannel()
const realExit = process.exit.bind(process)

/**
 * Ends this process and every detached group it started once the host is gone. Runs on a thread of
 * its own with an unbounded group set so main-thread hangs cannot starve it, and holds process exit
 * only while detached groups started here are being asked (`SIGTERM`) and either end or are forced
 * (`SIGKILL`) after their full grace period. A bridge that started nothing has nobody to wait for.
 */
function endWithoutHost() {
  const { receiveMessageOnPort, workerData } = require("node:worker_threads")
  const { stateBox, host, look, grace, port } = workerData
  const groups = new Set()

  function groupAlive(pgid) {
    if (process.platform === "win32" || pgid <= 1 || pgid === process.pid) return false
    try {
      process.kill(-pgid, 0)
      return true
    } catch (error) {
      return error?.code !== "ESRCH"
    }
  }

  function sendGroup(pgid, sig) {
    if (process.platform === "win32" || pgid <= 1 || pgid === process.pid) return
    try {
      process.kill(-pgid, sig)
    } catch {
      // Already gone, or no group of its own.
    }
  }

  function drainPort(onAdded) {
    let packet
    while ((packet = receiveMessageOnPort(port)) !== undefined) {
      const msg = packet.message
      if (msg?.add > 1 && msg.add !== process.pid) {
        groups.add(msg.add)
        if (onAdded) onAdded(msg.add)
      }
      if (msg?.check > 1 && !groupAlive(msg.check)) groups.delete(msg.check)
    }
  }

  function pruneDead() {
    for (const pgid of groups) {
      if (!groupAlive(pgid)) groups.delete(pgid)
    }
  }

  while (process.ppid === host && Atomics.load(stateBox, 0) === 0) {
    Atomics.wait(stateBox, 0, 0, look)
    drainPort()
    pruneDead()
  }
  Atomics.store(stateBox, 0, 1)

  const askedAt = new Map()
  const askGroup = (pgid) => {
    if (!askedAt.has(pgid)) {
      sendGroup(pgid, "SIGTERM")
      askedAt.set(pgid, Date.now())
    }
  }

  drainPort()
  pruneDead()
  for (const pgid of groups) askGroup(pgid)

  const engineDeadline = Date.now() + grace
  const hardCeiling = engineDeadline + grace + 1_000
  const sleep = new Int32Array(new SharedArrayBuffer(4))
  let announcedClean = false

  const announceCleaned = () => {
    if (announcedClean) return
    announcedClean = true
    Atomics.store(stateBox, 2, 1)
    Atomics.notify(stateBox, 2)
    port.postMessage({ cleaned: true })
  }

  while (Date.now() < hardCeiling) {
    drainPort(askGroup)
    for (const pgid of [...groups]) {
      if (!groupAlive(pgid)) {
        groups.delete(pgid)
        askedAt.delete(pgid)
        continue
      }
      const sent = askedAt.get(pgid) ?? 0
      if (Date.now() - sent >= grace) sendGroup(pgid, "SIGKILL")
    }
    if (groups.size === 0) {
      announceCleaned()
      if (Atomics.load(stateBox, 3) !== 0) return
      if (Date.now() >= engineDeadline) break
    }
    Atomics.wait(sleep, 0, 0, 10)
  }

  for (const pgid of groups) sendGroup(pgid, "SIGKILL")
  announceCleaned()
  if (Atomics.load(stateBox, 3) !== 0) return
  try {
    process.kill(-process.pid, "SIGKILL")
  } catch {
    process.kill(process.pid, "SIGKILL")
  }
}

const watch = new Worker(`(${endWithoutHost})()`, {
  eval: true,
  // None of the options of this process, among them this very script.
  execArgv: [],
  workerData: { stateBox, host: process.ppid, look: HOST_LOOK_MS, grace: HOST_GONE_GRACE_MS, port: workerPort },
  transferList: [workerPort],
})
watch.on("error", (error) => console.error("nobody looks for the host any more:", error))
watch.unref()
watchPort.on("message", (msg) => {
  if (msg?.cleaned) {
    watch.unref()
    watchPort.unref()
  }
})
watchPort.unref()

// How this process was started is no setting for the shells and servers the engine starts.
delete process.env.ELECTRON_RUN_AS_NODE
// Nor are the options the user has for their own programs one of this process, which some would keep from
// starting: those it starts get them back.
if (process.env.CODEPUPPY_NODE_OPTIONS !== undefined) process.env.NODE_OPTIONS = process.env.CODEPUPPY_NODE_OPTIONS
delete process.env.CODEPUPPY_NODE_OPTIONS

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
/** Requests that the entry tells apart by a string of its own. */
let namedRequests = 0
const notice = (kind, body) => control(kind, pipeId("notice", ++notices), body)

// Keep children off the binary control pipe (fd 0/1) and report every detached child process group
// synchronously to the host so connectors, plug-in hosts and commands always end with the engine.
const spawnChild = ChildProcess.prototype.spawn

function safeStdioEntry(entry, index) {
  if (entry === "inherit") return index === 0 ? "ignore" : index === 1 ? 2 : "inherit"
  if (entry === 0 || entry === process.stdin || (entry && typeof entry === "object" && entry.fd === 0)) {
    return "ignore"
  }
  if (entry === 1 || (entry && typeof entry === "object" && entry.fd === 1)) return 2
  return entry
}

function safeStdio(stdio) {
  if (stdio === "inherit") return ["ignore", 2, 2]
  if (!Array.isArray(stdio)) return stdio
  let changed = false
  const mapped = stdio.map((entry, index) => {
    const next = safeStdioEntry(entry, index)
    if (next !== entry) changed = true
    return next
  })
  return changed ? mapped : stdio
}

ChildProcess.prototype.spawn = function spawnTracked(options) {
  const stdio = safeStdio(options?.stdio)
  const next = stdio === options?.stdio ? options : { ...options, stdio }
  const result = spawnChild.call(this, next)
  if (Number.isInteger(this.pid) && this.pid > 0) {
    const pid = this.pid
    const pgid = next?.detached ? pid : undefined
    if (pgid !== undefined && process.platform !== "win32") {
      Atomics.add(stateBox, 1, 1)
      watchPort.postMessage({ add: pgid })
      this.once("close", () => watchPort.postMessage({ check: pgid }))
    }
    if (generation !== undefined && !leaving) {
      try {
        notice("engine.process-group", pgid !== undefined ? { pid, pgid, event: "start" } : { pid, event: "start" })
      } catch {}
      this.once("exit", () => {
        if (generation !== undefined && !leaving && Atomics.load(stateBox, 0) === 0) {
          try {
            notice("engine.process-group", { pid, event: "exit" })
          } catch {}
        }
      })
    }
  }
  return result
}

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
    // What really runs, as this process has it. A packaged engine says which build it is
    // (`scripts/native-package/builds.ts`); one of the repository is of none.
    const build = globalThis[Symbol.for("codepuppy.engine.build")]
    const runtime = {
      node: process.versions.node,
      program: process.execPath,
      build: build ? { buildId: String(build.buildId), sdkMode: String(build.sdkMode) } : null,
    }
    notice("ready", { listenUrl: `http://${start.hostname}:${start.port}`, engineVersion: String(version), runtime })
  } catch (error) {
    fail("engine-not-answering", error)
    process.exit(1)
  }
}

let beating = false

/**
 * The entry beats before the engine listens, too: a beat the engine cannot answer is not one. `refusals` are the plugins
 * it would not run, and `revision` is the published list of packages it goes by.
 */
async function beat({ refusals, revision }) {
  if (beating) return
  beating = true
  try {
    const active = await engine("/api/session/active")
    notice("engine.heartbeat", {
      monotonicMs: Math.floor(performance.now()),
      activeTurns: Object.keys(active.data).length,
      refusals,
      revision,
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
/** The diagnostics the host reads. An engine is told by nothing else, and tells no host of what it does not name here. */
port.diagnostics = Object.freeze(["engine.permission.v1"])
/** Messages that arrived before the entry listened. */
let early = []

function deliver(data, ports = []) {
  if (early) early.push([data, ports])
  else port.emit("message", { data, ports })
}

port.on("newListener", (event) => {
  if (event !== "message" || !early) return
  queueMicrotask(() => {
    const waiting = early ?? []
    early = undefined
    for (const [data, ports] of waiting) deliver(data, ports)
  })
})

/** Answers to requests of the host carry the host's own id. */
const ANSWERS_THE_HOST = new Set(["write-probe-result"])

/**
 * Messages that have a member of their own named like one of the envelope's. Each travels whole, both ways, as the
 * member `message`; so does every `host-code.` message.
 */
const WHOLE = new Set([
  "codepuppy.hub.install.request",
  "codepuppy.hub.request.request",
  "codepuppy.network.attached",
  "codepuppy.network.snapshot",
  "codepuppy.reload.report",
  "codepuppy.reload.request",
  "codepuppy.video.understand",
  "codepuppy.video.understand.reply",
])

/** The skill's text as the pipe carries bytes: in hexadecimal. */
function hexSkill(message) {
  const observation = message.command?.observation
  if (!(observation?.skillMdBytes instanceof Uint8Array)) return message
  const skillMdBytes = Buffer.from(observation.skillMdBytes).toString("hex")
  return { ...message, command: { ...message.command, observation: { ...observation, skillMdBytes } } }
}

const CONNECTOR_REPLY = "codepuppy.mcp-runtime.reply"
const SESSION_REPLY = "codepuppy.plugin.session.reply"

/** A connector may answer with more than one frame holds. Whoever asked hears that, and waits for nothing. */
function connectorReply(message) {
  try {
    control(CONNECTOR_REPLY, message.id, message)
  } catch (error) {
    if (!(error instanceof RangeError)) throw error
    control(CONNECTOR_REPLY, message.id, { type: CONNECTOR_REPLY, id: message.id, ok: false, detail: error.message })
  }
}

port.postMessage = (message) => {
  const type = message?.type
  if (typeof type !== "string") {
    // What became of a message about a chat has only its number, which is the host's.
    if (typeof message?.ok === "boolean" && Number.isSafeInteger(message.id)) return control(SESSION_REPLY, message.id, message)
    return console.error("parent port: a message without a type was not sent")
  }
  switch (type) {
    // Nothing changes it while this process runs.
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
      return void beat(message)
    case "stopped":
      return // The exit that follows says so.
  }
  if (type.startsWith("host-code.")) return control(type, pipeId("named", ++namedRequests), { message })
  if (type === CONNECTOR_REPLY) return connectorReply(message)
  if (ANSWERS_THE_HOST.has(type)) return control(type, Number(message.id), message)
  // Its string stays in the message, and the answer brings it back.
  if (typeof message.id === "string") return control(type, pipeId("named", ++namedRequests), message)
  if (!Number.isSafeInteger(message.id)) return notice(type, WHOLE.has(type) ? { message } : message)
  const id = pipeId(type.split(".", 2).join("."), message.id)
  if (WHOLE.has(type)) return control(type, id, { message: { ...message, id } })
  if (type === "codepuppy.skill-consent.request") return control(type, id, { ...hexSkill(message), id })
  // The envelope's `kind` names the message and takes the place of the message's own, which says
  // what the entry asks about.
  control(type, id, { ...message, id, filterKind: message.kind })
}

Object.defineProperty(process, "parentPort", { configurable: true, enumerable: true, value: port })

// ── streams ───────────────────────────────────────────────────────────────────────────────────
// Bytes both ways on one channel, each direction within the credit its reader granted. A close ends
// both directions. The host opens odd channels and this side even ones.

const word = (value) => {
  const bytes = Buffer.allocUnsafe(4)
  bytes.writeUInt32BE(value)
  return bytes
}
const writeStream = (kind, channel, rest) => writeFrame(kind, Buffer.concat([word(generation), word(channel), rest]))

/** The pipe's side of every open stream, by channel. */
const streams = new Map()
/** Ports of the host's streams that nobody took yet, by channel. */
const unclaimed = new Map()
let nextChannel = 2
let takeStream

/**
 * One end of a stream, used like a `MessagePort`. `message` brings `{ data }`, `close` its reason,
 * once and after the last byte; both only after `start()`. `postMessage` copies its bytes and
 * answers false while some of them wait for credit; `drain` says that they have left. `close()`
 * ends the stream behind them and hands on nothing more.
 */
function addStream(channel, credit, granted) {
  const stream = new EventEmitter()
  let [outgoing, arrived] = [[], []]
  let [started, full, closing, told] = [false, false, false, false]
  let ended

  /** `tell` is false when the host ended it. */
  const end = (reason, tell) => {
    if (ended) return
    ended = reason
    outgoing = []
    streams.delete(channel)
    unclaimed.delete(channel)
    if (tell) writeStream(STREAM_CLOSE, channel, Buffer.of(CLOSE_REASONS.indexOf(reason)))
    handOn()
  }
  const flush = () => {
    while (credit > 0 && outgoing.length > 0) {
      const next = outgoing.shift()
      const now = next.subarray(0, Math.min(credit, MAX_PAYLOAD_BYTES - ADDRESS_BYTES))
      if (now.length < next.length) outgoing.unshift(next.subarray(now.length))
      credit -= now.length
      writeStream(STREAM_DATA, channel, now)
    }
    if (ended) return false
    if (outgoing.length > 0) return !(full = true)
    if (closing) end("eof", true)
    else if (full) {
      full = false
      stream.emit("drain")
    }
    return true
  }
  const grant = (bytes) => {
    if (ended || bytes === 0) return
    granted += bytes
    writeStream(STREAM_CREDIT, channel, word(bytes))
  }
  const handOn = () => {
    while (started && arrived.length > 0) {
      const data = arrived.shift()
      stream.emit("message", { data })
      grant(data.length)
    }
    if (!started || !ended || told) return
    told = true
    queueMicrotask(() => stream.emit("close", ended))
  }

  stream.postMessage = (bytes) => {
    if (ended || closing) return false
    const copy = Buffer.from(bytes)
    if (copy.length > 0) outgoing.push(copy)
    return flush()
  }
  stream.start = () => {
    if (started) return
    started = true
    queueMicrotask(handOn)
  }
  stream.close = () => {
    if (ended || closing) return
    closing = true
    const unwanted = arrived.reduce((sum, data) => sum + data.length, 0)
    arrived = []
    flush()
    grant(unwanted)
  }
  streams.set(channel, {
    end,
    credit(bytes) {
      if (credit + bytes >= 2 ** 32) return end("protocol-error", true)
      credit += bytes
      flush()
    },
    data(bytes) {
      if (bytes.length > granted) return end("protocol-error", true)
      granted -= bytes.length
      // Nobody wants it any more, but a host that waits for credit would not read the last bytes.
      if (closing) return grant(bytes.length)
      // A copy: the pipe's own buffer is larger and would live as long.
      if (bytes.length > 0) arrived.push(Buffer.from(bytes))
      handOn()
    },
  })
  return stream
}

/** Opens a stream to the host, which may send `windowBytes` before they are handed on. */
function openStream(windowBytes = WINDOW_BYTES) {
  if (generation === undefined || leaving) throw new Error("there is no host to open a stream to")
  const [channel, window] = [nextChannel, word(windowBytes)]
  nextChannel += 2
  const stream = addStream(channel, 0, windowBytes)
  writeStream(STREAM_OPEN, channel, window)
  return stream
}

/** Gives every stream of the host that no message names to `listener`. */
function onStream(listener) {
  takeStream = listener
  for (const stream of unclaimed.values()) queueMicrotask(() => listener(stream))
  unclaimed.clear()
}

globalThis.__codepuppyPipeStreams = { openStream, onStream }

/**
 * The port `connector-launch-sidecar.ts` reaches a container through: one message per line. A line that begins with a
 * zero byte is the host's own and says how the container ended (`containers.rs`); no message of a connector has one.
 */
function linePort(stream) {
  const lines = new EventEmitter()
  let line = []
  let size = 0
  lines.start = stream.start
  lines.close = stream.close
  lines.postMessage = ({ message, close }) => {
    if (typeof message === "string") stream.postMessage(`${message}\n`)
    else if (close === true) stream.close()
  }
  stream.on("message", ({ data }) => {
    for (let at = data.indexOf(10); at >= 0; at = data.indexOf(10)) {
      const message = Buffer.concat([...line, data.subarray(0, at)]).toString("utf8").replace(/\r$/, "")
      data = data.subarray(at + 1)
      line = []
      size = 0
      const own = message.lastIndexOf("\0")
      if (own >= 0) lines.emit("message", { data: { end: JSON.parse(message.slice(own + 1)) } })
      else if (message.trim()) lines.emit("message", { data: { message } })
    }
    line.push(data)
    size += data.length
    if (size > MAX_LINE_BYTES) stream.close()
  })
  stream.on("close", () => lines.emit("close"))
  return lines
}

function receiveStream(kind, payload) {
  const length = kind === STREAM_DATA ? payload.length : ADDRESS_BYTES + (kind === STREAM_CLOSE ? 1 : 4)
  if (payload.length < ADDRESS_BYTES || payload.length !== length) return broken(`a stream frame of ${payload.length} bytes`)
  const [sent, channel, rest] = [payload.readUInt32BE(0), payload.readUInt32BE(4), payload.subarray(ADDRESS_BYTES)]
  if (channel === 0) return broken("a stream on the reserved channel")
  if (kind === STREAM_CLOSE && !CLOSE_REASONS[rest[0]]) return broken(`close reason ${rest[0]}`)
  if (sent !== generation) return
  const known = streams.get(channel)
  if (kind === STREAM_OPEN) {
    if (known) return known.end("protocol-error", true)
    const stream = addStream(channel, rest.readUInt32BE(0), WINDOW_BYTES)
    writeStream(STREAM_CREDIT, channel, word(WINDOW_BYTES))
    if (takeStream) return takeStream(stream)
    unclaimed.set(channel, stream)
    // Looked at behind what is already in the pipe: its name may be there while this side was busy.
    const cancel = () => unclaimed.has(channel) && streams.get(channel).end("cancelled", true)
    setTimeout(() => setImmediate(cancel), UNCLAIMED_MS).unref()
    return
  }
  // Frames may still be under way when this side ends a stream.
  if (kind === STREAM_CREDIT) known?.credit(rest.readUInt32BE(0))
  else if (kind === STREAM_DATA) known?.data(rest)
  else known?.end(CLOSE_REASONS[rest[0]])
}

// ── reading ───────────────────────────────────────────────────────────────────────────────────

let halted = false

function broken(what) {
  halted = true
  process.stdin.pause()
  fail("pipe-protocol", what)
  process.exit(1)
}

const LOOPBACK = ["127.0.0.1", "localhost", "::1"]

/** Generations count from 1 in 32 bits. */
const MAX_GENERATION = 0xffffffff
/** Kinds are printable ASCII, as `ControlEnvelopeHeader::parse` reads them. */
const KIND = /^[!-~]{1,128}$/

const HEADER = ["v", "generation", "requestId", "kind"]
/** How `serde_json` reads an unsigned integer: `1.0`, `1e0` and `-0` are numbers of another kind. */
const UNSIGNED = /^(?:0|[1-9][0-9]*)$/
/** Refuses what is not UTF-8 instead of mending it, and leaves a byte order mark for the parser to refuse. */
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })

/** Where the string that opens at `at` ends, its closing quote included. */
function stringEnd(text, at) {
  for (let next = at + 1; next < text.length; next += 1) {
    if (text[next] === "\\") next += 1
    else if (text[next] === '"') return next + 1
  }
  return text.length
}

function memberName(literal) {
  try {
    return JSON.parse(literal)
  } catch {
    // Neither does the whole message parse then.
    return undefined
  }
}

/**
 * Every value the object in `text` gives each header member, as it is written there. `JSON.parse` keeps the last
 * of two members of one name and reads `1.0` as 1, so both are looked for before it. Text that is not JSON gives
 * something or nothing here; it is the parser's to refuse.
 */
function headerLexemes(text) {
  const written = Object.fromEntries(HEADER.map((name) => [name, []]))
  let [depth, literal, member, from] = [0, "", undefined, 0]
  for (let at = 0; at < text.length; at += 1) {
    const char = text[at]
    if (char === '"') {
      const end = stringEnd(text, at)
      if (depth === 1) literal = text.slice(at, end)
      at = end - 1
    } else if (char === "{" || char === "[") {
      depth += 1
    } else if (char === ":" && depth === 1) {
      ;[member, from] = [memberName(literal), at + 1]
    } else if (char === "," || char === "}" || char === "]") {
      if (depth === 1 && HEADER.includes(member)) written[member].push(text.slice(from, at).trim())
      if (depth === 1) member = undefined
      if (char !== ",") depth -= 1
    }
  }
  return written
}

/**
 * Takes an envelope apart, or says what is wrong with its header, which `written` has as it came. The values are
 * not quoted: a message this side cannot read may hold credentials anywhere.
 */
function openEnvelope(message, written) {
  if (message === null || typeof message !== "object" || Array.isArray(message)) return { fault: "a control message that is not an object" }
  const { v, generation: sent, requestId, kind, ...body } = message
  const unsigned = (name) => written[name].length === 1 && UNSIGNED.test(written[name][0])
  if (!unsigned("v") || v !== ENVELOPE_VERSION) return { fault: `a control message that is not of envelope version ${ENVELOPE_VERSION}` }
  if (!unsigned("generation") || sent < 1 || sent > MAX_GENERATION) return { fault: "a control message without a valid generation" }
  // Known from here on, so that even the refusal of the first message says whose it is.
  generation ??= sent
  if (!unsigned("requestId") || !Number.isSafeInteger(requestId)) return { fault: "a control message without a valid requestId" }
  if (written.kind.length !== 1 || typeof kind !== "string" || !KIND.test(kind)) return { fault: "a control message without a valid kind" }
  return { sent, requestId, kind, body }
}

function receiveControl(payload) {
  let text
  try {
    text = utf8.decode(payload)
  } catch {
    return broken("a control message that is not valid UTF-8")
  }
  const written = headerLexemes(text)
  let message
  try {
    message = JSON.parse(text)
  } catch {
    // The parser's own message quotes the payload, which may hold credentials.
    return broken("a control message that is not JSON")
  }
  const { fault, sent, requestId, kind, body } = openEnvelope(message, written)
  if (fault) return broken(fault)
  // A process serves one generation.
  if (sent !== generation) return
  if (WHOLE.has(kind)) {
    if (requestId >= RANGE) body.message.id = requestId % RANGE
    return deliver(body.message)
  }
  // A string is the entry's own name for its request.
  if (requestId >= RANGE && typeof body.id !== "string") body.id = requestId % RANGE
  // The entry answers these by the number in them.
  if (kind === "codepuppy.mcp-runtime.request" || kind === "codepuppy.plugin.session") body.id = requestId
  // These carry the entry's own message, `type` included or deliberately without one.
  if (kind.startsWith("codepuppy.")) {
    const privateInput = body.result?.lease?.shellPrivateInput
    if (kind === "codepuppy.package-manager.reply" && privateInput) {
      privateInput.data = new Uint8Array(Buffer.from(privateInput.data, "hex"))
    }
    // One that names a stream brings it along, as a transferred port would come.
    const named = unclaimed.get(body.stream?.channelId)
    if (!named) return deliver(body)
    unclaimed.delete(body.stream.channelId)
    return deliver(body, [linePort(named)])
  }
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
    case "credentials.reply":
      return deliver(body)
    case "host-code.begin.reply":
    case "host-code.settle.reply":
      return deliver(body.message)
    case "egress-proxy": {
      const direct = [...new Set([...LOOPBACK, ...body.bypass])].join(",")
      // curl reads the proxy of an unencrypted address from the small name only.
      const names = body.proxyUrl ? ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"] : []
      const proxied = Object.fromEntries(names.map((name) => [name, body.proxyUrl]))
      return deliver({ type: kind, environment: { ...proxied, NO_PROXY: direct, no_proxy: direct } })
    }
    case "write-probe":
      return deliver({ type: kind, id: requestId, directory: body.directory })
    default:
      return deliver({ type: kind, ...body })
  }
}

function receive(kind, payload) {
  if (kind === CONTROL) return receiveControl(payload)
  if (kind > CONTROL && kind <= STREAM_CLOSE) return receiveStream(kind, payload)
  broken(`frame kind ${kind}`)
}

let leaving = false

process.exit = function guardedExit(code = 0) {
  const normalized = Number.isInteger(code) ? code : Number(process.exitCode) || 0
  // A bridge that started no detached group has nobody to wait for; what went wrong is already written out.
  if (Atomics.load(stateBox, 1) === 0 || Atomics.load(stateBox, 2) !== 0) return realExit(normalized)
  Atomics.store(stateBox, 3, 1)
  Atomics.store(stateBox, 0, 1)
  Atomics.notify(stateBox, 0)
  Atomics.wait(stateBox, 2, 0, HOST_GONE_GRACE_MS + 1_500)
  return realExit(normalized)
}

/** The host is gone, so nothing here may outlive it: descendants are asked first, and the entry closes. */
function hostGone() {
  if (leaving) return
  leaving = true
  Atomics.store(stateBox, 0, 1)
  Atomics.notify(stateBox, 0)
  if (Atomics.load(stateBox, 1) > 0 && Atomics.load(stateBox, 2) === 0) {
    watch.ref()
    watchPort.ref()
    if (Atomics.load(stateBox, 2) !== 0) {
      watch.unref()
      watchPort.unref()
    }
  }
  for (const stream of [...streams.values()]) stream.end("generation-ended")
  deliver({ type: "stop" })
}

let unread = Buffer.alloc(0)

process.stdin.on("data", (chunk) => {
  if (halted) return
  unread = unread.length === 0 ? chunk : Buffer.concat([unread, chunk])
  while (!halted && unread.length >= HEADER_BYTES) {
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
