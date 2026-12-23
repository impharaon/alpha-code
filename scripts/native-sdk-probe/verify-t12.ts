// T12: the pinned Rust AI SDK over real sockets, isolated from production. Run from anywhere in the repository:
//
//   bun scripts/native-sdk-probe/verify-t12.ts
//
// It takes packages/ai-rs out of the pinned upstream commit into a temporary directory, builds t12-client.rs against it
// there, and lets that client call endpoints on 127.0.0.1 that this process owns. The answers are recordings of real
// providers from the same upstream commit. `switch-axes.ts` then puts the client behind the engine's hooks, tools,
// approvals and storage, all of them in this process and none in the managed engine. The last scenario runs the desktop's own engine proof, which shows where
// production sends its model requests today. The receipt holds nothing that differs between two runs: no time, port,
// path or token. Nothing is written to the repository but the receipt.
import assert from "node:assert/strict"
import { spawn, spawnSync, type ChildProcess } from "node:child_process"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync, copyFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { createInterface } from "node:readline"
import { AC03_PENDING, collectG9Violations, readG9Options, T12_EVIDENCE, T12_ROUTES } from "../native-architecture/g9"
import { capabilityInventory, cite } from "./capability-inventory"
import { LoopbackEndpoint, type Answer } from "./loopback-endpoint"
import { RustBridge } from "./rust-bridge"
import { switchAxes } from "./switch-axes"

const root = resolve(import.meta.dir, "../..")
const options = readG9Options(root)
const pin = options.policy.pins.opencode
const work = mkdtempSync(join(realpathSync(tmpdir()), "codepuppy-t12-"))
const children = new Set<ChildProcess>()
const SDK_FEATURES = ["openai-compatible", "anthropic", "google"]
/** Longer than the second a 429 asks to wait, so that a repeat by the SDK would still be seen. */
const PAST_RETRY_AFTER_MS = 1500
/** How long the endpoint watches a stream that nobody cancels. */
const HOLD_MS = 300
const LIMIT_MS = 20_000

// These open nothing. They are written this way so that no scanner and no reader takes them for keys.
const KEYS = { platform: "t12-not-a-secret-platform", anthropic: "t12-not-a-secret-anthropic", google: "t12-not-a-secret-google", custom: "t12-not-a-secret-custom" }
const AMBIENT = "t12-ambient-canary"
const AMBIENT_ENV = Object.fromEntries(["ANTHROPIC_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_GENERATIVE_AI_API_KEY", "OPENAI_API_KEY"]
  .map(name => [name, AMBIENT + "-" + name]))
const CORRELATION_ID = "corr-t12-platform-0001"

type Usage = { input: number; output: number; total: number }
type Report = {
  phase: "done"
  sends: number
  sendsToOtherHosts: number
  text: string
  events: string[]
  toolCalls: Array<{ name: string; input: unknown }>
  toolInputDeltas: number
  finish: { reason: string; usage: Usage } | null
  error: { status: number; retryable: boolean; retryAfterMs: number | null } | null
  beforeRewrite: { url: string; authorized: boolean } | null
  tasksAlive: number
}
type Job = Record<string, unknown>

function within<T>(what: string, promise: Promise<T>, ms = LIMIT_MS): Promise<T> {
  const limit = Promise.withResolvers<never>()
  const timer = setTimeout(() => limit.reject(new Error(what + " took longer than " + ms + " ms")), ms)
  return Promise.race([promise, limit.promise]).finally(() => clearTimeout(timer))
}

function git(...args: string[]) {
  const result = spawnSync("git", args, { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 })
  assert.equal(result.status, 0, "git " + args.join(" ") + ": " + result.stderr)
  return result.stdout
}

/** Runs cargo in the one slot this machine has for heavy work and returns what it printed. */
async function cargo(args: string[], cwd: string, target: string) {
  const command = Bun.which("gate") ? ["gate", "slot", "--", "cargo", ...args] : ["cargo", ...args]
  const child = spawn(command[0]!, command.slice(1), {
    cwd, env: { ...process.env, CARGO_TARGET_DIR: target }, stdio: ["ignore", "pipe", "pipe"],
  })
  children.add(child)
  let output = ""
  child.stdout.on("data", data => { output += data })
  child.stderr.on("data", data => { output += data })
  const code = await new Promise<number | null>((done, failed) => child.once("error", failed).once("close", done))
  children.delete(child)
  return { ok: code === 0, output }
}

// ── the client ──────────────────────────────────────────────────────────────────────────────

async function buildClient() {
  const archive = join(work, "ai-rs.tar")
  const upstream = join(work, "upstream")
  const probe = join(work, "client")
  mkdirSync(upstream)
  mkdirSync(join(probe, "src"), { recursive: true })
  git("archive", "--output=" + archive, pin, "packages/ai-rs")
  assert.equal(spawnSync("tar", ["-xf", archive, "-C", upstream]).status, 0, "cannot unpack the pinned packages/ai-rs")
  const source = join(upstream, "packages/ai-rs")
  const manifest = Bun.TOML.parse(readFileSync(join(source, "Cargo.toml"), "utf8")) as { workspace: { package: { version: string } } }
  for (const name of ["Cargo.lock", "rust-toolchain.toml"]) copyFileSync(join(source, name), join(probe, name))
  copyFileSync(join(import.meta.dir, "t12-client.rs"), join(probe, "src/main.rs"))
  writeFileSync(join(probe, "Cargo.toml"), `[package]
name = "t12-client"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
opencode-ai = { path = "../upstream/packages/ai-rs/crates/opencode-ai", default-features = false, features = ${JSON.stringify(SDK_FEATURES)} }
bytes = "1"
futures-util = { version = "0.3", default-features = false, features = ["std"] }
serde_json = "1"
tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time", "io-util", "net"] }
url = "2"

[profile.dev]
debug = false
incremental = false

[workspace]
`)
  const target = join(work, "target")
  let build = await cargo(["build", "--quiet", "--offline"], probe, target)
  // Only a crate this machine never had is worth a download, and the upstream lock says which one it is.
  if (!build.ok && /--offline|offline mode/.test(build.output)) {
    console.log("T12 a locked crate is not cached; cargo downloads it once")
    build = await cargo(["build", "--quiet"], probe, target)
  }
  assert(build.ok, "the client does not build:\n" + build.output.slice(-4000))

  type Lock = { package: Array<{ name: string; version: string; source?: string; checksum?: string }> }
  const locked = (file: string) => (Bun.TOML.parse(readFileSync(file, "utf8")) as Lock).package
    .map(item => [item.name, item.version, item.source, item.checksum].join(" "))
  const known = new Set(locked(join(source, "Cargo.lock")))
  const used = locked(join(probe, "Cargo.lock")).filter(item => !item.startsWith("t12-client "))
  return {
    binary: join(target, "debug/t12-client"),
    sdk: { crate: "opencode-ai", version: manifest.workspace.package.version, features: SDK_FEATURES,
      packages: used.length, packagesOutsideUpstreamLock: used.filter(item => !known.has(item)).length },
  }
}

/** One client process for one job. `during` acts while it runs, `reported` once it is done and still alive. */
async function call(binary: string, job: Job, reported: () => void, during?: (tell: (line: string) => void, dropped: Promise<void>) => Promise<void>) {
  const child = spawn(binary, [], { cwd: work, env: { ...AMBIENT_ENV }, stdio: ["pipe", "pipe", "pipe"] })
  children.add(child)
  const dropped = Promise.withResolvers<void>()
  let report: Report | undefined
  let complaint = ""
  child.stderr.on("data", data => { complaint += data })
  createInterface({ input: child.stdout }).on("line", line => {
    const said = JSON.parse(line) as { phase: "dropped" } | Report
    if (said.phase === "dropped") dropped.resolve()
    else {
      report = said
      reported()
      child.stdin.end()
    }
  })
  const ended = new Promise<number | null>((done, failed) => child.once("error", failed).once("close", done))
  const tell = (line: string) => { child.stdin.write(line + "\n") }
  try {
    tell(JSON.stringify(job))
    await within("the client", Promise.race([during?.(tell, dropped.promise), ended.then(code => assert.equal(code, 0, complaint))]))
    assert.equal(await within("the end of the client", ended), 0, complaint)
    assert(report, "the client reported nothing: " + complaint)
    return report
  } finally {
    child.kill("SIGKILL")
    children.delete(child)
  }
}

// ── the answers ─────────────────────────────────────────────────────────────────────────────

/** A response a real provider gave, from the recordings upstream tests against, and the request it answered. */
function recording(file: string, index: number) {
  const { interactions } = JSON.parse(git("show", `${pin}:packages/ai/test/fixtures/recordings/${file}`)) as {
    interactions: Array<{ request: { body: string }; response: { status: number; headers: Record<string, string>; body: string } }>
  }
  const { request, response: { status, headers, body } } = interactions[index]!
  return { status, headers, first: body, request: JSON.parse(request.body), origin: `packages/ai/test/fixtures/recordings/${file}#${index}` }
}
/** A recording and what a reader finds in it. */
const recorded = (file: string, index: number, says: { text: string; usage: Usage }) => ({ ...recording(file, index), says })
const answers = {
  platform: recorded("vercel-native/continues-chat-muse-reasoning-and-tools.json", 0,
    { text: "I'll look up the weather in Paris for you.", usage: { input: 566, output: 156, total: 722 } }),
  anthropic: recorded("examples/providers/built-in.json", 2, { text: "ready", usage: { input: 15, output: 4, total: 19 } }),
  google: recorded("examples/providers/built-in.json", 3, { text: "ready", usage: { input: 9, output: 1, total: 10 } }),
  custom: recorded("deepinfra-chat/deepinfra-llama-3-3-70b-text.json", 0, { text: "Hello!", usage: { input: 25, output: 3, total: 28 } }),
}
/** Refusals in the shape upstream classifies; packages/ai/test/provider-error.test.ts holds the originals. */
const NAMES: Record<number, { anthropic: string; google: string }> = {
  401: { anthropic: "authentication_error", google: "UNAUTHENTICATED" },
  429: { anthropic: "rate_limit_error", google: "RESOURCE_EXHAUSTED" },
  503: { anthropic: "overloaded_error", google: "UNAVAILABLE" },
}
const REFUSALS = {
  anthropic: (status: number) => ({ type: "error", error: { type: NAMES[status]!.anthropic, message: "Try again" } }),
  google: (status: number) => ({ error: { code: status, status: NAMES[status]!.google, message: "Try again" } }),
}
const refusal = (provider: keyof typeof REFUSALS, status: number): Answer => ({
  status, headers: { "content-type": "application/json", ...(status === 429 ? { "retry-after": "1" } : {}) },
  first: JSON.stringify(REFUSALS[provider](status)),
})

// ── the scenarios ───────────────────────────────────────────────────────────────────────────

let sendsToOtherHosts = 0

/** One endpoint, one job, and what each side saw of it. */
async function observe(binary: string, route: keyof typeof T12_ROUTES, answer: Answer, job: (origin: string) => Job, during?: (endpoint: LoopbackEndpoint, tell: (line: string) => void, dropped: Promise<void>) => Promise<void>) {
  const endpoint = await LoopbackEndpoint.start(T12_ROUTES[route], answer)
  try {
    let leakedSockets = -1
    const report = await call(binary, job(endpoint.origin), () => { leakedSockets = endpoint.open }, during && ((tell, dropped) => during(endpoint, tell, dropped)))
    sendsToOtherHosts += report.sendsToOtherHosts
    const wire = endpoint.requests.map(request => request.raw).join("\n")
    return { endpoint, report, wire, leakedSockets, request: endpoint.requests[0]! }
  } finally {
    await within("the end of the endpoint", endpoint.close())
  }
}
type Seen = Awaited<ReturnType<typeof observe>>

/** The request line as sent, and what the endpoint answered it with. Only the port differs between two runs, and it is not part of it. */
const counted = ({ endpoint, report, request }: Seen) => ({
  outboundRequests: endpoint.requests.length, connections: endpoint.connections, sdkSends: report.sends,
  request: request.method + " " + request.path, answeredWith: endpoint.answeredWith[0] ?? null,
})
const answered = ({ report }: Seen, { says }: { says: { text: string; usage: Usage } }) => {
  assert.equal(report.error, null)
  assert(report.finish, "the stream has no end")
  assert.deepEqual({ text: report.text, usage: report.finish.usage }, says, "the SDK read something else than the provider sent")
  return { text: report.text, events: report.events, finish: report.finish.reason, usage: report.finish.usage }
}

const BYOK = {
  anthropic: { path: "/v1", model: "claude-haiku-4-5", header: "x-api-key", key: KEYS.anthropic, answer: answers.anthropic },
  google: { path: "/v1beta", model: "gemini-2.5-flash", header: "x-goog-api-key", key: KEYS.google, answer: answers.google },
}
/** A server of the user's own, under a path of its own. */
const custom = (origin: string): Job => ({ provider: "openai-compatible", providerId: "my-lab", baseUrl: origin + "/lab/v1", model: "lab-model", auth: "explicit", key: KEYS.custom })

async function byok(binary: string, provider: keyof typeof BYOK) {
  const { path, model, header, key, answer } = BYOK[provider]
  const run = (answer: Answer, auth: Job) => observe(binary, provider, answer, origin => ({ provider, baseUrl: origin + path, model, ...auth }))
  const explicit = { auth: "explicit", key }
  const [withKey, without, limited, unavailable] = await Promise.all([
    run(answer, explicit),
    run(answer, { auth: "none" }),
    run(refusal(provider, 429), { ...explicit, settleMs: PAST_RETRY_AFTER_MS }),
    run(refusal(provider, 503), { ...explicit, settleMs: PAST_RETRY_AFTER_MS }),
  ])
  const credentials = (seen: Seen) => ({
    credentialOnTheWire: seen.request.headers[header] === key,
    ambientKeyOnTheWire: seen.wire.includes(AMBIENT),
  })
  const refused = (seen: Seen) => {
    assert(seen.report.error, "a refusal is an error")
    return { ...counted(seen), ...seen.report.error, watchedMs: PAST_RETRY_AFTER_MS }
  }
  return {
    explicitKey: { ...counted(withKey), credentialHeader: header, ...credentials(withKey), ...answered(withKey, answer), answer: answer.origin },
    authNone: { ...counted(without), ...credentials(without), headersNamingACredential: Object.keys(without.request.headers).filter(name => /key|auth|token/.test(name)) },
    status429: refused(limited),
    status503: refused(unavailable),
  }
}

async function platformGateway(binary: string) {
  const authorization = "Bearer " + KEYS.platform
  const seen = await observe(binary, "platform", answers.platform, origin => ({
    // `.invalid` never resolves: without the middleware the request goes nowhere.
    provider: "openai-compatible", providerId: "codepuppy-platform", baseUrl: "http://provider.invalid/v1", model: "platform-model", auth: "none", tool: "get_weather",
    rewrite: { url: origin + "/v1/chat/completions", headers: { authorization, "x-correlation-id": CORRELATION_ID } },
  }))
  return {
    ...counted(seen),
    rewrittenFrom: seen.report.beforeRewrite?.url,
    credentialBeforeRewrite: seen.report.beforeRewrite?.authorized,
    credentialOnTheWire: seen.request.headers.authorization === authorization,
    authorization: "Bearer <redacted>",
    correlationId: CORRELATION_ID,
    correlationIdOnTheWire: seen.request.headers["x-correlation-id"] === CORRELATION_ID,
    ambientKeyOnTheWire: seen.wire.includes(AMBIENT),
    ...answered(seen, answers.platform),
    toolInputDeltas: seen.report.toolInputDeltas,
    toolCalls: seen.report.toolCalls,
    answer: answers.platform.origin,
  }
}

async function customEndpoint(binary: string) {
  const seen = await observe(binary, "custom", answers.custom, custom)
  return {
    ...counted(seen),
    providerId: "my-lab",
    authorization: "Bearer <redacted>",
    credentialOnTheWire: seen.request.headers.authorization === "Bearer " + KEYS.custom,
    ambientKeyOnTheWire: seen.wire.includes(AMBIENT),
    ...answered(seen, answers.custom),
    answer: answers.custom.origin,
  }
}

/** The platform's answer up to and including its first text, and the rest of it. */
function heldAnswer(): Answer & { held: string } {
  const { status, headers, first } = answers.platform
  const cut = first.indexOf("\n\n", first.indexOf('"content":"')) + 2
  assert(cut > 2 && cut < first.length, "the recording has no text to cut after")
  return { status, headers, first: first.slice(0, cut), held: first.slice(cut) }
}

async function cancellation(binary: string) {
  // The client says that it dropped the call and lives on until the endpoint saw the hang-up, so its exit is not the cause.
  const cancelled = (first: (endpoint: LoopbackEndpoint, tell: (line: string) => void) => Promise<void>) =>
    async (endpoint: LoopbackEndpoint, tell: (line: string) => void, dropped: Promise<void>) => {
      await first(endpoint, tell)
      await dropped
      await within("the hang-up", endpoint.disconnected, 5000)
      tell("disconnected")
    }
  const [midStream, beforeHeaders] = await Promise.all([
    observe(binary, "custom", heldAnswer(), origin => ({ ...custom(origin), cancel: "after-first-text" }), cancelled(async () => undefined)),
    observe(binary, "custom", { status: 200, first: "", silent: true }, origin => ({ ...custom(origin), cancel: "before-headers" }),
      cancelled(async (endpoint, tell) => {
        await endpoint.received
        tell("cancel")
      })),
  ])
  const left = (seen: Seen) => ({ leakedSockets: seen.leakedSockets, leakedTasks: seen.report.tasksAlive })
  return {
    midStream: { ...counted(midStream), textBeforeCancel: midStream.report.text, chunk2Sent: midStream.endpoint.heldPartSent,
      serverObservedDisconnectBeforeChunk2: midStream.endpoint.disconnectedWhileHeld, ...left(midStream) },
    beforeHeaders: { ...counted(beforeHeaders), serverObservedDisconnectBeforeHeaders: beforeHeaders.endpoint.disconnectedWhileHeld, ...left(beforeHeaders) },
  }
}

/** The same observations where the answer must be the other one. A check that cannot fail shows nothing. */
async function controls(binary: string) {
  let disconnectedWhileHeld = true
  const [twice, astray, environment, held] = await Promise.all([
    observe(binary, "custom", answers.custom, origin => ({ ...custom(origin), calls: 2 })),
    observe(binary, "custom", answers.custom, origin => ({ ...custom(origin), baseUrl: origin + "/v1" })),
    observe(binary, "anthropic", answers.anthropic, origin => ({ provider: "anthropic", baseUrl: origin + "/v1", model: "claude-haiku-4-5", auth: "environment" })),
    observe(binary, "custom", heldAnswer(), custom, async endpoint => {
      await endpoint.received
      await Bun.sleep(HOLD_MS)
      disconnectedWhileHeld = endpoint.disconnectedWhileHeld
      endpoint.release()
    }),
  ])
  return {
    twoCalls: { shows: "the endpoint counts a second send", ...counted(twice) },
    wrongRoute: { shows: "a request without the /lab of the user's address is answered 404 and reaches no recording", ...counted(astray), ...astray.report.error, text: astray.report.text },
    keyFromEnvironment: { shows: "a key of the environment is recognised on the wire; from_env() without a key sends it", ...counted(environment), ambientKeyOnTheWire: environment.wire.includes(AMBIENT) },
    heldWithoutCancel: { shows: "a stream nobody drops stays connected and is read to its end", ...counted(held), serverObservedDisconnect: disconnectedWhileHeld, chunk2Sent: held.endpoint.heldPartSent, finish: answered(held, answers.platform).finish },
  }
}

// ── the reversal ────────────────────────────────────────────────────────────────────────────

const PROOF = "foundation_proof_c5"

/** With no native module registered, a turn from the desktop's Send goes through the TypeScript SDK, once. */
async function reversal(product: string) {
  // The desktop's build must not land in the repository, wherever the caller's environment points.
  const asked = process.env.CARGO_TARGET_DIR && resolve(process.env.CARGO_TARGET_DIR)
  const target = asked && !(asked + "/").startsWith(root + "/") ? asked : join(work, "desktop-target")
  const run = await cargo(["test", "--locked", "--quiet", "--manifest-path", join(root, "codepuppy-desktop/Cargo.toml"),
    "-p", "codepuppy-desktop", "--test", PROOF, "--", "--nocapture"], root, target)
  const counts = /path B: engine starts (\d+), prompts sent (\d+), model turns (\d+), title requests (\d+)/.exec(run.output)
  const passed = /test result: ok\. (\d+) passed; 0 failed; 0 ignored/.exec(run.output)
  assert(run.ok && counts && passed, PROOF + " did not pass:\n" + run.output.slice(-6000))
  const [engineStarts, promptsSent, turnRequests, titleRequests] = counts.slice(1).map(Number) as [number, number, number, number]
  const native = options.rustWorkspaces.classes.engineNative
  return {
    engineNativeRegistered: native.registered,
    engineNativeManifests: options.manifests.filter(item => item.file === native.candidateManifest).length,
    nativeReferences: options.nativeReferences.length,
    modelPath: "TypeScript @opencode/ai",
    callSite: [
      cite(root, product, ["packages/core/src/session/runner/step.ts", "const providerStream = llm.stream(input.prepared.request, input.prepared.options).pipe("]),
      cite(root, product, ["packages/core/src/effect/app-node-platform.ts", "export const llmClient = makeGlobalNode({"]),
    ],
    proof: { test: PROOF, passed: Number(passed[1]), engine: "from source on Bun, started by the desktop's production composition" },
    engineStarts, promptsSent, turnRequests, titleRequests,
    outboundRequestsPerTurn: turnRequests / promptsSent,
    duplicateTurnRequests: turnRequests - promptsSent,
    undoingAnActiveNativeLayer: "not testable in the product: there is no native layer to undo. switchAxes.approvals.inversion undoes the bridge of the probe. The gate at the user's entry belongs to the switch (ADR-037#switch).",
  }
}

// ── the run ─────────────────────────────────────────────────────────────────────────────────

function cleanUp() {
  for (const child of children) child.kill("SIGKILL")
  for (const bridge of RustBridge.running) bridge.kill()
  rmSync(work, { recursive: true, force: true })
}
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) process.once(signal, () => { cleanUp(); process.exit(1) })

async function verify() {
  assert.equal(spawnSync("git", ["cat-file", "-e", pin + "^{commit}"], { cwd: root }).status, 0,
    "the pinned upstream commit is not here; git fetch https://github.com/anomalyco/opencode " + pin)
  // The receipt names the revision it speaks about, so that revision has to be what is on disk.
  assert.equal(git("status", "--porcelain", "--", "packages", "codepuppy-desktop"), "", "packages or codepuppy-desktop has uncommitted changes")
  const product = git("log", "-1", "--format=%H", "--", "packages", "codepuppy-desktop").trim()
  const inventory = capabilityInventory(root, product, pin)
  const { binary, sdk } = await buildClient()
  console.log("T12 client built against", sdk.crate, sdk.version, "@", pin)

  const [scenarios, axes, reversed, control] = await Promise.all([
    Promise.all([platformGateway(binary), byok(binary, "anthropic"), byok(binary, "google"), customEndpoint(binary), cancellation(binary)]),
    switchAxes({ root, pin, work: join(work, "axes"), binary, ambient: { env: AMBIENT_ENV, canary: AMBIENT }, keys: KEYS, recorded: recording, refusal, within }),
    reversal(product),
    controls(binary),
  ])
  const [platform, anthropic, google, custom, cancelled] = scenarios
  const receipt = {
    schema: 1,
    task: "T12",
    criteria: ["AC-03", "AC-12", "AC-17"],
    ac03Status: AC03_PENDING,
    codepuppyRevision: product,
    upstream: { source: options.inventory.source, revision: pin, ...sdk },
    host: process.platform + "-" + process.arch,
    transport: {
      kind: "loopback-tcp", protocol: "HTTP/1.1 with chunked SSE",
      client: "a Transport of the probe on tokio TcpStream that dials 127.0.0.1 only; ReqwestTransport was not used",
      sendsToOtherHosts: sendsToOtherHosts + axes.sendsToOtherHosts,
    },
    // git lists files it does not track yet apart from the others, and a commit must not change the receipt.
    harness: Object.fromEntries(Object.entries(options.evidence.harness).sort()),
    scenarios: { platformGateway: platform, byok: { anthropic, google }, customEndpoint: custom, cancellation: cancelled, reversal: reversed },
    controls: control,
    switchAxes: axes.proofs,
    capabilityInventory: inventory,
    notVerified: [
      "Production does not use the Rust SDK. No route of this receipt went through the managed engine, a Node-API module or the user's Send.",
      "switchAxes ran the engine's own modules in the process of the probe. The managed engine has no seam for the bridge, and its database, Permission.assert and plugin host did not take part.",
      "A hook that reads or replaces the body of a response: the bridge gives the host its status and headers, and the body stays in Rust",
      "Windows, the packaged application and a real provider or gateway on the network",
      "ReqwestTransport, TLS, proxies and redirects",
      "OpenAI Responses, WebSocket, Bedrock and Vertex",
      "Equality of the Rust and TypeScript request and event JSON beyond the recordings of switchAxes.events",
    ],
  }
  const raw = JSON.stringify(receipt, null, 2) + "\n"
  for (const secret of [...Object.values(KEYS), AMBIENT, work]) assert(!raw.includes(secret), "the receipt repeats a key or a path of this run")
  const { violations } = collectG9Violations({ ...options, evidence: { ...options.evidence, raw } })
  assert.equal(violations.length, 0, "G9 refuses this receipt:\n" + violations.map(item => "  " + item.message).join("\n") + "\n" + raw)
  mkdirSync(dirname(join(root, T12_EVIDENCE)), { recursive: true })
  writeFileSync(join(root, T12_EVIDENCE), raw)
  console.log("T12 three routes, both cancellations and the refusals: one request each. Reversal:", reversed.promptsSent, "prompts,",
    reversed.turnRequests, "requests through", reversed.modelPath + ". Isolated axes:", Object.keys(axes.proofs).join(", ") + ". AC-03:", AC03_PENDING)
}

try {
  await verify()
} finally {
  cleanUp()
}
