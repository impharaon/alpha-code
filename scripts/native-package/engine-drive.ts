// Drives a packaged engine the way the native host does: over the private pipe of `pipe-parent-port.mjs`, with the start command
// of `sidecar-protocol.ts`. The model behind it is a server of this process that costs nothing and has no public name: only
// the policy proxy knows it, so an engine that went around the proxy would get no answer.
import { randomBytes } from "node:crypto"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import http from "node:http"
import net from "node:net"
import { join } from "node:path"
import { ENGINE_FILES } from "./candidate"
import { repository } from "./engine-runtime"

export const REPLY = "the packaged engine answered"
const MODEL_HOST = "model.candidate.invalid"
const CONTROL = 1

const listen = (server: net.Server) =>
  new Promise<number>((resolve) => server.listen(0, "127.0.0.1", () => resolve((server.address() as net.AddressInfo).port)))

/** An OpenAI-compatible stream with one fixed answer. */
async function modelServer() {
  const requests: string[] = []
  const chunk = (delta: object, finish: string | null = null) =>
    `data: ${JSON.stringify({ id: "chatcmpl-candidate", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`
  const server = http.createServer((request, response) => {
    let body = ""
    request.on("data", (part) => (body += part))
    request.on("end", () => {
      requests.push(`${request.method} ${request.url}`)
      if (!request.url?.endsWith("/v1/chat/completions")) return void response.writeHead(404).end()
      response.writeHead(200, { "content-type": "text/event-stream" })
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

/** Starts the engine, takes one session through one turn and stops it. */
export async function driveEngine(input: DriveInput) {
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
  writeFileSync(join(workspace, "note.txt"), "a file of the project\n")

  const model = await modelServer()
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
  const env = { HOME: home, PATH: "/usr/bin:/bin:/usr/sbin:/sbin", TMPDIR: at("tmp"), NODE_PATH: "", HTTP_PROXY: proxyUrl, HTTPS_PROXY: proxyUrl, NO_PROXY: loopback, no_proxy: loopback }
  mkdirSync(env.TMPDIR)
  const child = Bun.spawn([file(ENGINE_FILES.node), "--eval", bridge, "--", file(ENGINE_FILES.entry)], { cwd: scratch, env, stdin: "pipe", stdout: "pipe", stderr: "pipe" })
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
  const reading = (async () => {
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

  try {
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
    const session = (await api("POST", "/api/session", { location: { directory: workspace }, title: "candidate" }))!.data as { id: string }
    await api("POST", `/api/session/${session.id}/prompt`, { text: "hello" })
    await api("POST", `/api/experimental/session/${session.id}/wait`)
    const messages = (await api("GET", `/api/session/${session.id}/message`))!.data as { type: string; content?: { type: string; text?: string }[] }[]
    const reply = messages.filter((message) => message.type === "assistant").flatMap((message) => message.content ?? []).find((part) => part.type === "text")?.text

    send("stop", {})
    const exit = await Promise.race([child.exited, Bun.sleep(15_000).then(() => "did not stop")])
    return {
      engineVersion: ready.engineVersion as string,
      handshake: { withoutPassword: unauthorized, withPassword: authorized },
      extension,
      turn: { reply, modelRequests: model.requests, proxied: [...new Set(proxy.targets)] },
      exit,
    }
  } catch (error) {
    child.kill("SIGKILL")
    throw new Error(`${error instanceof Error ? error.message : error}\n${(await output).slice(-4_000)}`)
  } finally {
    child.kill("SIGKILL")
    await reading
    for (const { server } of [model, proxy]) {
      server.closeAllConnections()
      server.close()
    }
  }
}
