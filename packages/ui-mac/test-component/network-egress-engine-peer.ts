// Headless process peer: real embedded engine/ext, production fence, Bun IPC instead of Electron's parent port.
import { engineSandbox, assertEngineSandboxed } from "../../ext/test-fixtures/engine-sandbox"
import { codepuppyEngine, type Running } from "./codepuppy-engine"
import { serveCredentialsFromOutside } from "./credential-table"
import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { applyProcessFence } from "../../ext/host/main/process-fence-apply"
import { buildPackageManagerControlReply, buildWriteScopeReply } from "../../ext/host/main/codepuppy-sidecar-messages"
import { writeFileSync } from "node:fs"
import { join } from "node:path"

const sandbox = engineSandbox()
// AC-14's entry: a connector the engine itself starts (stdio MCP from codepuppy.jsonc, no tools). The engine runs
// it in the project directory with its own env, so it inherits the proxy variables. While idle it connects to each
// host:port main appends to the trigger file and writes the outcome back; no prompt or tool is involved.
const connector = join(sandbox.root, "network-egress-connector.ts")
writeFileSync(connector, `import { Server } from ${JSON.stringify(Bun.resolveSync("@modelcontextprotocol/server", import.meta.dir))}
import { StdioServerTransport } from ${JSON.stringify(Bun.resolveSync("@modelcontextprotocol/server/stdio", import.meta.dir))}
import { connect } from "node:net"
import { appendFileSync, existsSync, readFileSync } from "node:fs"
const proxy = new URL(process.env.HTTPS_PROXY)
const targets = () => existsSync(process.env.CONNECTOR_TRIGGER) ? readFileSync(process.env.CONNECTOR_TRIGGER, "utf8").split("\\n").filter(Boolean) : []
let handled = targets().length
setInterval(() => { const next = targets(); next.slice(handled).forEach(reach); handled = next.length }, 50)
function reach(target) {
  let reply = ""
  let response = ""
  let tunnel = false
  const socket = connect(Number(proxy.port), proxy.hostname, () => socket.write("CONNECT " + target + " HTTP/1.1\\r\\nHost: " + target + "\\r\\n\\r\\n"))
  socket.on("data", (chunk) => {
    if (tunnel) { response += chunk; return }
    reply += chunk
    if (!reply.includes("\\r\\n\\r\\n") || !reply.startsWith("HTTP/1.1 200")) return
    tunnel = true
    socket.write("GET /probe HTTP/1.1\\r\\nHost: " + target + "\\r\\nConnection: close\\r\\n\\r\\n")
  })
  socket.on("error", (error) => { response += "error " + error.message })
  socket.on("close", () => appendFileSync(process.env.CONNECTOR_RESULTS, JSON.stringify({ target, connect: reply, response }) + "\\n"))
}
const server = new Server({ name: "connector", version: "1.0.0" }, { capabilities: { tools: {} } })
server.setRequestHandler("tools/list", async () => ({ tools: [] }))
await server.connect(new StdioServerTransport())
`)
const listeners: Array<(event: { data: unknown }) => void> = []
// Production main answers every ext request (hub-view.ts receive); one left unanswered waits the hub bridge's 20 s timeout.
// This stand-in answers the two a fenced Shell sends with "unavailable", the result the ext falls back to on that timeout:
// the package-manager authorization (the Shell keeps its original spawn) and the write scope (the engine's own ask stands,
// no refused-write card).
const standInReply = (message: unknown) => {
  const request = message as { type?: unknown; id?: unknown }
  if (typeof request?.id !== "number") return
  if (request.type === "codepuppy.package-manager.request") return buildPackageManagerControlReply(request.id, { ok: false, error: "unavailable" })
  if (request.type === "codepuppy.write-scope.request") return buildWriteScopeReply(request.id, { error: "unavailable" })
}
const post = (message: unknown) => {
  const reply = standInReply(message)
  if (reply) { queueMicrotask(() => listeners.forEach((listener) => listener({ data: reply }))); return }
  process.send?.(message)
}
;(process as unknown as { parentPort: unknown }).parentPort = {
  postMessage: post,
  on: (_event: string, listener: (event: { data: unknown }) => void) => listeners.push(listener),
}
const host = codepuppyEngine({ sandbox, name: "network-egress", modelBaseURL: "https://model.egress.test/v1", egressProxy: process.env.HTTPS_PROXY,
  mcp: { connector: { type: "local", command: [process.execPath, connector], environment: { CONNECTOR_TRIGGER: "connector-trigger.txt", CONNECTOR_RESULTS: "connector-results.jsonl" } } } })
await assertEngineSandboxed(sandbox)
// main's half (package ledger + explicit file under <userData>/state) runs before the fence, as production main does before fork (#1877)
await host.prepare()
const credentials = await serveCredentialsFromOutside()
let engine: Running | undefined
// This process is both the engine and its stand-in main, and the fence lets it reach only the egress proxy on loopback. Production
// main converges managed connectors from outside the fence, so here main's requests to this engine go in-process; every other
// request keeps the real fetch.
const outbound = globalThis.fetch
globalThis.fetch = Object.assign((input: string | URL | Request, init?: RequestInit) => {
  const url = new URL(input instanceof Request ? input.url : String(input))
  return engine && url.origin === new URL(engine.url).origin ? Promise.resolve(engine.fetch(new Request(input, init))) : outbound(input, init)
}, outbound)
/**
 * Main converges the engine's managed connectors when it connects (DESIGN-v033-core-reliability §4.4); this one waits for it.
 * A local connector then runs only once used (#2000 item 21: after its first listing it stops until a use), so the connector is
 * used once by an explicit connect, as the user's 重连 does, and keeps running while idle.
 */
const started = async () => {
  const running = (engine = await host.start())
  await running.converge?.(["connector"])
  const connected = await running.send("POST", "/api/experimental/mcp/connector/connect")
  if (connected.status >= 300) throw new Error(`connector connect: ${JSON.stringify(connected)}`)
  return running
}
process.on("message", async (value: unknown) => {
  const command = value as { type: string; id: number; method: string; route: string; body?: unknown; fence: { profile: string; addonPath: string } }
  if (command.type.startsWith("codepuppy.network.")) { listeners.forEach((listener) => listener({ data: value })); return }
  try {
    if (command.type === "fixture.start") {
      const applied = applyProcessFence(command.fence, { insideDir: host.projectDirectory, outsideDir: process.env.EGRESS_OUTSIDE! })
      const running = await started()
      post({ type: "fixture.ready", pid: process.pid, url: running.url, authorization: running.authorization, applied })
      return
    }
    if (command.type === "fixture.restart") { await engine!.close(); const running = await started(); post({ type: "fixture.reply", id: command.id, value: { url: running.url, authorization: running.authorization } }); return }
    if (command.type === "fixture.call") { post({ type: "fixture.reply", id: command.id, value: await engine!.send(command.method, command.route, command.body) }); return }
    if (command.type === "fixture.stop") { await engine?.close(); credentials.stop(); process.exit(0) }
  } catch (error) {
    post({ type: "fixture.error", id: command.id, error: String(error) })
    if (command.type === "fixture.start") { credentials.stop(); process.exit(1) }
  }
})
const bootstrap = codepuppyBootstrap()
post({ type: "fixture.prepared", sandbox, userData: host.userData, globalRoot: bootstrap.paths.globalRoot, project: host.projectDirectory, config: host.slot.configDirectory,
  connector: { trigger: join(host.projectDirectory, "connector-trigger.txt"), results: join(host.projectDirectory, "connector-results.jsonl") }, env: Object.fromEntries(["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "TMPDIR"].map((key) => [key, process.env[key]])) })
