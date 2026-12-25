// Drives a packaged engine the way the native host does: over the private pipe of `pipe-parent-port.mjs`, with the start command
// of `sidecar-protocol.ts`. The model behind it is a server of this process that costs nothing and has no public name: only
// the policy proxy knows it, so an engine that went around the proxy would get no answer.
import { randomBytes } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs"
import http from "node:http"
import net from "node:net"
import { isAbsolute, join, relative } from "node:path"
import { fileURLToPath } from "node:url"
import { homeVariables } from "../test-isolation/home"
import { BUILD_MARK, runningProblems, turnProblems, type RunningEngine, type SeenRequest } from "./builds"
import { ENGINE_FILES, RUNTIME_MANIFEST, RUST_SDK } from "./candidate"
import { repository } from "./engine-runtime"
import type { RuntimeManifest } from "./sbom"

export const REPLY = "the packaged engine answered"
const PLAIN = "hello"
/** The prompt that makes the model read a file of the project first, which the engine does in its fenced worker. */
const READ = "read the note"
const NOTE = "a file of the project"
const MODEL_HOST = "model.candidate.invalid"
const CONTROL = 1

const listen = (server: net.Server) =>
  new Promise<number>((resolve) => server.listen(0, "127.0.0.1", () => resolve((server.address() as net.AddressInfo).port)))

/** An OpenAI-compatible stream with one fixed answer. It asks for `note` first when the last prompt is `READ`. */
async function modelServer(note: string) {
  const requests: (SeenRequest & { body: string })[] = []
  const chunk = (delta: object, finish: string | null = null) =>
    `data: ${JSON.stringify({ id: "chatcmpl-candidate", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`
  const server = http.createServer((request, response) => {
    let body = ""
    request.on("data", (part) => (body += part))
    request.on("end", () => {
      requests.push({ request: `${request.method} ${request.url}`, userAgent: String(request.headers["user-agent"]), body })
      if (!request.url?.endsWith("/v1/chat/completions")) return void response.writeHead(404).end()
      response.writeHead(200, { "content-type": "text/event-stream" })
      const last = (JSON.parse(body) as { messages: { role: string; content: unknown }[] }).messages.at(-1)
      if (last?.role === "user" && JSON.stringify(last.content).includes(READ)) {
        const call = { index: 0, id: "call_note", type: "function", function: { name: "read", arguments: JSON.stringify({ path: note }) } }
        response.write(chunk({ role: "assistant", tool_calls: [call] }))
        return void response.end(`${chunk({}, "tool_calls")}data: [DONE]\n\n`)
      }
      response.write(chunk({ role: "assistant", content: REPLY }))
      response.end(`${chunk({}, "stop")}data: [DONE]\n\n`)
    })
  })
  return { port: await listen(server), requests, server }
}

/** The one way out, as the fence of an engine leaves it one. It reaches the model and nothing else. */
async function policyProxy(model: number) {
  const targets: string[] = []
  const server = http.createServer((request, response) => {
    const url = new URL(request.url!, "http://proxy.invalid")
    targets.push(url.host)
    if (url.hostname !== MODEL_HOST) return void response.writeHead(403).end()
    const options = { host: "127.0.0.1", port: model, path: url.pathname, method: request.method, headers: request.headers }
    request.pipe(http.request(options, (answer) => answer.pipe(response.writeHead(answer.statusCode!, answer.headers))))
  })
  server.on("connect", (request, socket) => {
    targets.push(request.url!)
    if (!request.url!.startsWith(`${MODEL_HOST}:`)) return void socket.end("HTTP/1.1 403 Forbidden\r\n\r\n")
    const upstream = net.connect(model, "127.0.0.1", () => {
      socket.write("HTTP/1.1 200 Connection Established\r\n\r\n")
      upstream.pipe(socket).pipe(upstream)
    })
    for (const end of [socket, upstream]) end.on("error", () => (socket.destroy(), upstream.destroy()))
  })
  return { port: await listen(server), targets, server }
}

async function freePort() {
  const server = net.createServer()
  const port = await listen(server)
  await new Promise((resolve) => server.close(resolve))
  return port
}

/** Writes only below `sandbox` and reads no file of the developer's: what a fenced child of the engine may do. */
const childProfile = (sandbox: string, denied: readonly string[], proxy: number) =>
  [
    "(version 1)",
    "(allow default)",
    "(deny file-write*)",
    `(allow file-write* (subpath ${JSON.stringify(sandbox)}) (subpath "/dev"))`,
    ...denied.map((folder) => `(deny file-read* (subpath ${JSON.stringify(folder)}))`),
    "(deny network*)",
    `(allow network-outbound (remote ip "localhost:${proxy}"))`,
  ].join("\n")

/**
 * Asks the process that runs the engine what it is, from the inside: the module writes it to `file` on a signal. Nothing of it is in
 * a package; it is handed to this one process on its command line.
 */
const selfReport = (file: string) => `
import { renameSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
process.on("SIGUSR2", () => {
  process.report.excludeNetwork = true
  const { sharedObjects } = process.report.getReport()
  const { node, electron } = process.versions
  const mark = globalThis[Symbol.for(${JSON.stringify(BUILD_MARK)})]
  // The module the engine loaded, and not one of its own: only what is loaded already is asked.
  const rust = sharedObjects.find((name) => ${RUST_SDK}.test(name))
  const asked = rust ? createRequire(rust)(rust).opened() : null
  const file = ${JSON.stringify(file)}
  writeFileSync(file + ".part", JSON.stringify({ program: process.execPath, node, electron: electron ?? null, entry: process.argv.at(-1), mark: mark ?? null, libraries: sharedObjects, asked }))
  renameSync(file + ".part", file)
})
`

/** What the process at `pid` says of itself, with the files of `engine` by their path in it. */
async function askRunning(pid: number, file: string, engine: string): Promise<RunningEngine> {
  process.kill(pid, "SIGUSR2")
  const deadline = Date.now() + 10_000
  while (!existsSync(file)) {
    if (Date.now() > deadline) throw new Error("the engine does not say what it runs")
    await Bun.sleep(10)
  }
  const said = JSON.parse(readFileSync(file, "utf8")) as RunningEngine
  const [folder, real] = [engine, realpathSync(engine)]
  const inside = (path: string) => [folder, real].map((base) => relative(base, path)).find((name) => !name.startsWith("..") && !isAbsolute(name)) ?? path
  const mark = said.mark && { ...said.mark, module: inside(fileURLToPath(said.mark.module)) }
  // The program itself is the first of its own libraries.
  const libraries = said.libraries.map(inside).filter((name) => name !== inside(said.program))
  return { ...said, program: inside(said.program), entry: inside(said.entry), mark, libraries }
}

/** What ran is not what the manifest of the engine names. Its output would say nothing more about that. */
class WrongEngine extends Error {
  constructor(problems: string) {
    super(`this is not the engine its manifest names:\n${problems}`)
  }
}

export interface DriveInput {
  /** The packaged engine, `…/runtimes/engine`. */
  engine: string
  /** An existing empty folder, by its canonical path. */
  sandbox: string
  /** The folders of the developer nothing may read. */
  denied: readonly string[]
  /** Told of the engine's process as soon as it runs. */
  started(pid: number): void
}

/**
 * Starts the engine, takes one session through one turn, lets another read a file, and stops it. Throws when what ran, or what the
 * model got from it, is not what the manifest of the engine says.
 */
export async function driveEngine(input: DriveInput) {
  const manifest = JSON.parse(readFileSync(join(input.engine, RUNTIME_MANIFEST), "utf8")) as RuntimeManifest
  const at = (...parts: string[]) => join(input.sandbox, ...parts)
  const [home, root] = [at("home"), at("home/data-root")]
  const storage = {
    dataHome: join(root, "opencode/data"),
    cacheHome: join(root, "opencode/cache"),
    stateHome: join(root, "opencode/state"),
    data: join(root, "opencode/data/engine"),
    cache: join(root, "opencode/cache/engine"),
    state: join(root, "opencode/state/engine"),
    database: join(root, "opencode/data/engine/opencode.db"),
    config: join(root, "state/engine/engine-global"),
  }
  const [scratch, workspace] = [join(root, "engine-scratch-cwd"), at("workspace")]
  for (const folder of [...Object.values(storage).filter((path) => !path.endsWith(".db")), scratch, workspace]) mkdirSync(folder, { recursive: true })
  const note = join(workspace, "note.txt")
  writeFileSync(note, `${NOTE}\n`)

  const model = await modelServer(note)
  const proxy = await policyProxy(model.port)
  const proxyUrl = `http://127.0.0.1:${proxy.port}`
  // The configuration the host writes before a start. The model catalogue is the host's; this engine gets one model by hand.
  const provider = { package: "aisdk:@ai-sdk/openai-compatible", settings: { baseURL: `http://${MODEL_HOST}/v1`, apiKey: "costs-nothing" }, models: { m: { name: "m" } } }
  writeFileSync(join(root, "state/engine/user-last-good.jsonc"), JSON.stringify({ providers: { candidate: provider }, model: "candidate/m" }))

  const [password, port] = [randomBytes(24).toString("base64url"), await freePort()]
  const file = (name: string) => join(input.engine, name)
  const start = {
    type: "start",
    hostname: "127.0.0.1",
    port,
    password,
    fence: { kind: "seatbelt", profile: childProfile(input.sandbox, input.denied, proxy.port), addonPath: file(ENGINE_FILES.fence), originalProxyEnvironment: {} },
    bootstrap: {
      v: 3,
      purpose: "interactive",
      paths: {
        userData: root,
        globalRoot: root,
        runtimeSnapshot: join(root, "state/engine/runtime-snapshot.json"),
        userConfig: join(root, "config.jsonc"),
        initialDirectory: workspace,
        database: storage.database,
        engineConfigDirectory: storage.config,
        engineStorage: storage,
        standaloneConfigDirectory: join(home, ".config/opencode"),
        extPlugin: file("codepuppy-ext"),
        extBundledManifest: file(ENGINE_FILES.extManifest),
        officeMcpManifest: file(ENGINE_FILES.office),
      },
      engine: { modelsFetch: false, filewatcher: true },
      platform: { credentialRef: `{file:${join(root, "credentials/CODEPUPPY_API_KEY")}}` },
      webSearch: { killSwitch: false },
      skills: { factoryDirs: [] },
      policy: {},
      permission: {},
      network: { egressProxy: proxyUrl },
      switches: {
        // The one model of this run is not in the platform's catalogue.
        modelsDisabled: true,
        identityDisabled: false,
        behaviorDisabled: false,
        promptRebrandDisabled: false,
        automationDisabled: false,
        readonlyDisabled: false,
        ecosystemInherit: false,
        extVerbose: false,
      },
      sidecarGeneration: 1,
    },
    packageManagerEnvironment: {},
    credentials: {},
  }

  const bridge = readFileSync(join(repository, "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs"), "utf8")
  const loopback = "127.0.0.1,localhost,::1"
  const env = { ...homeVariables(home), PATH: "/usr/bin:/bin:/usr/sbin:/sbin", TMPDIR: at("tmp"), NODE_PATH: "", HTTP_PROXY: proxyUrl, HTTPS_PROXY: proxyUrl, NO_PROXY: loopback, no_proxy: loopback }
  mkdirSync(env.TMPDIR)
  const report = join(env.TMPDIR, "running.json")
  const probe = `data:text/javascript,${encodeURIComponent(selfReport(report))}`
  const child = Bun.spawn([file(ENGINE_FILES.node), "--import", probe, "--eval", bridge, "--", file(ENGINE_FILES.entry)], { cwd: scratch, env, stdin: "pipe", stdout: "pipe", stderr: "pipe" })
  input.started(child.pid)
  const output = new Response(child.stderr).text()

  const send = (kind: string, body: object, requestId = 1) => {
    const payload = Buffer.from(JSON.stringify({ ...body, v: 1, generation: 1, requestId, kind }))
    const header = Buffer.alloc(5)
    header.writeUInt8(CONTROL, 0)
    header.writeUInt32BE(payload.length, 1)
    child.stdin.write(Buffer.concat([header, payload]))
    child.stdin.flush()
  }
  type Message = { kind: string; requestId: number } & Record<string, any>
  const received: Message[] = []
  const receive = (message: Message) => {
    received.push(message)
    // What a host with a signed-out account and no installed package answers (`sidecar_wire.rs`).
    if (message.kind === "codepuppy.package.source") send("codepuppy.package.source.reply", { ok: true, states: [] }, message.requestId)
    if (message.kind === "codepuppy.cloud.access.get")
      send("codepuppy.cloud.access", { type: "codepuppy.cloud.access", state: "logged-out" }, message.requestId)
  }
  const receiving = (async () => {
    let unread = Buffer.alloc(0)
    for await (const part of child.stdout) {
      unread = Buffer.concat([unread, part])
      while (unread.length >= 5 && unread.length >= 5 + unread.readUInt32BE(1)) {
        const end = 5 + unread.readUInt32BE(1)
        if (unread[0] === CONTROL) receive(JSON.parse(unread.subarray(5, end).toString("utf8")))
        unread = unread.subarray(end)
      }
    }
  })()
  const base = `http://127.0.0.1:${port}`
  const basic = `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}`
  const api = async (method: string, path: string, body?: object) => {
    const headers = { authorization: basic, "x-opencode-directory": encodeURIComponent(workspace), "content-type": "application/json" }
    const answer = await fetch(base + path, { method, headers, body: body && JSON.stringify(body), signal: AbortSignal.timeout(30_000) })
    if (!answer.ok) throw new Error(`${method} ${path} answered ${answer.status}: ${(await answer.text()).slice(0, 400)}`)
    return answer.status === 204 ? undefined : ((await answer.json()) as { data: any })
  }

  const drive = async () => {
    send("start", start)
    const deadline = Date.now() + 40_000
    while (!received.some((message) => message.kind === "ready" || message.kind === "fatal-startup-error")) {
      if (child.exitCode !== null || Date.now() > deadline) break
      await Bun.sleep(25)
    }
    const ready = received.find((message) => message.kind === "ready")
    if (!ready) throw new Error(`the engine did not get ready: ${JSON.stringify(received.filter((message) => message.kind !== "engine.heartbeat"))}`)

    const unauthorized = (await fetch(`${base}/api/info`)).status
    const authorized = (await fetch(`${base}/api/info`, { headers: { authorization: basic } })).status
    const plugins = (await api("GET", "/api/plugin"))!.data as { source?: { path?: string }; state?: { status?: string } }[]
    const extension = plugins.find((plugin) => plugin.source?.path === file("codepuppy-ext"))?.state?.status
    const ask = async (text: string) => {
      const session = (await api("POST", "/api/session", { location: { directory: workspace }, title: "candidate" }))!.data as { id: string }
      const before = model.requests.length
      await api("POST", `/api/session/${session.id}/prompt`, { text })
      await api("POST", `/api/experimental/session/${session.id}/wait`)
      const messages = (await api("GET", `/api/session/${session.id}/message`))!.data as { type: string; content?: { type: string; text?: string }[] }[]
      const reply = messages.filter((message) => message.type === "assistant").flatMap((message) => message.content ?? []).findLast((part) => part.type === "text")?.text
      return { reply, requests: model.requests.slice(before) }
    }
    const turn = await ask(PLAIN)
    const reading = await ask(READ)
    if (reading.reply !== REPLY) throw new Error(`the engine did not read a file for the model: ${JSON.stringify(reading)}`)
    const running = await askRunning(child.pid, report, input.engine)

    send("stop", {})
    const exit = await Promise.race([child.exited, Bun.sleep(15_000).then(() => "did not stop")])
    // Counted at its end, so that one that came late is seen too.
    const turns = turnProblems(model.requests.map((seen) => seen.body), { plain: PLAIN, read: READ, note: NOTE })
    if (turns.length > 0) throw new Error(turns.join("\n"))
    const requests = model.requests.map(({ body: _, ...seen }) => seen)
    return {
      engineVersion: ready.engineVersion as string,
      handshake: { withoutPassword: unauthorized, withPassword: authorized },
      extension,
      turn: { reply: turn.reply, modelRequests: turn.requests.map((seen) => seen.request), proxied: [...new Set(proxy.targets)] },
      /** A file the model asked for came to it through the fenced worker of the engine. */
      read: { reply: reading.reply, modelRequests: reading.requests.length },
      build: { buildId: manifest.buildId, sdkMode: manifest.sdkMode },
      running,
      requests,
      exit,
    }
  }
  try {
    const seen = await drive()
    const problems = runningProblems(manifest, seen.running, seen.requests)
    if (problems.length > 0) throw new WrongEngine(problems.join("\n"))
    return seen
  } catch (error) {
    if (error instanceof WrongEngine) throw error
    child.kill("SIGKILL")
    throw new Error(`${error instanceof Error ? error.message : error}\n${(await output).slice(-4_000)}`)
  } finally {
    child.kill("SIGKILL")
    await receiving
    for (const { server } of [model, proxy]) {
      server.closeAllConnections()
      server.close()
    }
  }
}
