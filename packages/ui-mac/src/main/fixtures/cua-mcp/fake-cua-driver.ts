// Stand-in cua-driver for cua-daemon-host tests: process lifecycle only (see PROVENANCE.txt).
// The host passes a controlled environment, so the test steers this process through files in CUA_DRIVER_RS_HOME:
//   script.json  { serveDelayMs?: number, calls?: Record<tool, sampleKey | "exit"> }  — what to answer
//   log.jsonl    one record per process start and per tool call                       — what happened
import { Server } from "@modelcontextprotocol/server"
import { StdioServerTransport } from "@modelcontextprotocol/server/stdio"
import { appendFileSync, existsSync, readFileSync } from "node:fs"
import net from "node:net"
import path from "node:path"
import samples from "./wire-samples.json"

const home = process.env.CUA_DRIVER_RS_HOME!
const log = (record: Record<string, unknown>) => appendFileSync(path.join(home, "log.jsonl"), `${JSON.stringify({ pid: process.pid, ...record })}\n`)
const script = (): { serveDelayMs?: number; calls?: Record<string, string> } =>
  existsSync(path.join(home, "script.json")) ? JSON.parse(readFileSync(path.join(home, "script.json"), "utf8")) : {}
const argv = process.argv.slice(2)
const socket = argv[argv.indexOf("--socket") + 1]!
log({ kind: argv[0], argv, env: process.env })

if (argv[0] === "serve") {
  // Parent liveness: the host keeps this stdin open; when it closes, the driver goes.
  process.stdin.resume()
  process.stdin.on("end", () => process.exit(0))
  setTimeout(() => net.createServer((client) => client.end()).listen(socket), script().serveDelayMs ?? 0)
} else if (argv[0] === "mcp") {
  const server = new Server({ name: "fake-cua-driver", version: "0.73.7" }, { capabilities: { tools: {} } })
  server.setRequestHandler("tools/list", async () => ({ tools: [] }) as never)
  server.setRequestHandler("tools/call", async (request) => {
    log({ kind: "call", name: request.params.name, arguments: request.params.arguments })
    const answer = script().calls?.[request.params.name]
    if (answer === "exit") process.exit(3)
    if (answer) return (samples as Record<string, unknown>)[answer] as never
    return { content: [{ type: "text", text: `ok ${request.params.name}` }], structuredContent: { ok: true } } as never
  })
  await server.connect(new StdioServerTransport())
}
