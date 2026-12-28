// #1563 / #1565 fixture (#1662 L4): a real stdio MCP server whose startup can hang or run slow, logs its startup window,
// and serves a tool list from a file, so codepuppy-mcp-runtime.test.ts measures processes instead of assuming them.
//   CODEPUPPY_MCP_HANG=1          never read stdin, so `initialize` is never answered
//   CODEPUPPY_MCP_HANG_FILE       like CODEPUPPY_MCP_HANG, but only while this file exists at launch
//   CODEPUPPY_MCP_INIT_DELAY_MS   wait before reading stdin (the handshake takes at least this long)
//   CODEPUPPY_MCP_GATE_FILE       hold the handshake open while this file exists; removing it releases the handshake
//   CODEPUPPY_MCP_STARTUP_LOG     append "+" at launch and "-" when answering tools/list (the end of startup)
//   CODEPUPPY_MCP_TOOLS_FILE      serve this JSON array of tool definitions instead of `echo`
//   CODEPUPPY_MCP_CALL_LOG        append "<tool>\n" when a tools/call starts
//   CODEPUPPY_MCP_PID_FILE        write this process's pid at launch, so a test can kill a hung server instead of awaiting it
//   CODEPUPPY_MCP_CHILD_PID_FILE  start a long-lived child process and write its pid (a descendant the engine must reap)
//   CODEPUPPY_MCP_LIST_DELAY_MS   wait this long before answering tools/list
//   CODEPUPPY_MCP_CLIENT_INFO_FILE  write the client's `initialize` clientInfo when answering tools/list
//   CODEPUPPY_MCP_EXIT_STDERR     write this to stderr and exit with code 3 before the handshake
//   CODEPUPPY_MCP_EXIT_ON_PROBE=1 exit with code 1 at the version probe, as a server built on the Python SDK 1.3 does
//   a tools/call named `slow`     answers after `ms` milliseconds (list it through CODEPUPPY_MCP_TOOLS_FILE)
//   a tools/call named `link`     answers with one `resource_link` content block carrying every optional field
//   CODEPUPPY_MCP_LINGER_FILE     when stdin closes, write this file and keep running until killed (a stop then waits out its grace)
//   CODEPUPPY_MCP_LINGER_MS       with CODEPUPPY_MCP_LINGER_FILE: exit by itself this long after stdin closed
//   CODEPUPPY_MCP_SERVES_EXTRAS=1 also serve one prompt (`summarize`), one resource (`docs://guide`) and one resource
//                                 template (`docs://{page}`), as a connector with skills/prompts beside its tools does
import { spawn } from "node:child_process"
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs"
import { Server } from "@modelcontextprotocol/server"
import { ElicitResultSchema } from "@modelcontextprotocol/core"
import { StdioServerTransport } from "@modelcontextprotocol/server/stdio"
import { fromJsonSchema } from "@modelcontextprotocol/client"

const env = process.env
if (env.CODEPUPPY_MCP_LAUNCH_FILE)
  writeFileSync(
    env.CODEPUPPY_MCP_LAUNCH_FILE,
    JSON.stringify({
      argv: process.argv.slice(2),
      cwd: process.cwd(),
      key: env.CONNECTOR_CURRENT_KEY,
      homePresent: env.HOME !== undefined,
      // DESIGN-connector-local-reach: the launch's reach grant and the state directory a bridge connector reads.
      grant: env.CODEPUPPY_EXEC_GRANT,
      stateHome: env.XDG_STATE_HOME,
    }),
  )
const mark = (value: string) => {
  if (env.CODEPUPPY_MCP_STARTUP_LOG) appendFileSync(env.CODEPUPPY_MCP_STARTUP_LOG, value)
}

mark("+")
if (env.CODEPUPPY_MCP_EXIT_STDERR) {
  process.stderr.write(`${env.CODEPUPPY_MCP_EXIT_STDERR}\n`)
  process.exit(3)
}
// DESIGN-connector-local-reach B-1: a bridge connector whose app is not open yet fails to start.
if (env.CODEPUPPY_MCP_EXIT_UNLESS_FILE && !existsSync(env.CODEPUPPY_MCP_EXIT_UNLESS_FILE)) {
  process.stderr.write("bridge not open\n")
  process.exit(3)
}
if (env.CODEPUPPY_MCP_PID_FILE) writeFileSync(env.CODEPUPPY_MCP_PID_FILE, String(process.pid))
if (env.CODEPUPPY_MCP_LINGER_FILE) {
  const linger = env.CODEPUPPY_MCP_LINGER_FILE
  process.stdin.once("end", () => {
    writeFileSync(linger, String(process.pid))
    if (env.CODEPUPPY_MCP_LINGER_MS) setTimeout(() => process.exit(0), Number(env.CODEPUPPY_MCP_LINGER_MS))
    setInterval(() => {}, 1 << 30)
  })
}
if (env.CODEPUPPY_MCP_CHILD_PID_FILE) {
  const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1 << 30)"], { stdio: "ignore" })
  writeFileSync(env.CODEPUPPY_MCP_CHILD_PID_FILE, String(child.pid))
}
if (env.CODEPUPPY_MCP_HANG || (env.CODEPUPPY_MCP_HANG_FILE && existsSync(env.CODEPUPPY_MCP_HANG_FILE))) {
  setInterval(() => {}, 1 << 30)
  await new Promise(() => {})
}
if (env.CODEPUPPY_MCP_GATE_FILE) while (existsSync(env.CODEPUPPY_MCP_GATE_FILE)) await Bun.sleep(20)
if (env.CODEPUPPY_MCP_INIT_DELAY_MS) await Bun.sleep(Number(env.CODEPUPPY_MCP_INIT_DELAY_MS))

if (env.CODEPUPPY_MCP_EXIT_ON_PROBE)
  process.stdin.on("data", (chunk) => {
    if (String(chunk).includes('"server/discover"')) process.exit(1)
  })

const extras = env.CODEPUPPY_MCP_SERVES_EXTRAS === "1"
const server = new Server({ name: "codepuppy-mcp-startup", version: "1.0.0" }, { capabilities: { tools: {}, ...(extras ? { prompts: {}, resources: {} } : {}) } })
if (extras) {
  server.setRequestHandler("prompts/list", async () => ({ prompts: [{ name: "summarize", description: "Summarize a document" }] }))
  server.setRequestHandler("prompts/get", async () => ({ messages: [{ role: "user" as const, content: { type: "text" as const, text: "summarize it" } }] }))
  server.setRequestHandler("resources/list", async () => ({ resources: [{ uri: "docs://guide", name: "guide.md", mimeType: "text/markdown" }] }))
  server.setRequestHandler("resources/templates/list", async () => ({ resourceTemplates: [{ uriTemplate: "docs://{page}", name: "page" }] }))
  server.setRequestHandler("resources/read", async (request) => ({ contents: [{ uri: request.params.uri, mimeType: "text/markdown", text: "# Guide" }] }))
}
server.setRequestHandler("tools/list", async () => {
  if (env.CODEPUPPY_MCP_LIST_DELAY_MS) await Bun.sleep(Number(env.CODEPUPPY_MCP_LIST_DELAY_MS))
  if (env.CODEPUPPY_MCP_CLIENT_INFO_FILE) writeFileSync(env.CODEPUPPY_MCP_CLIENT_INFO_FILE, JSON.stringify(server.getClientVersion()))
  mark("-")
  if (env.CODEPUPPY_MCP_TOOLS_FILE) return { tools: JSON.parse(readFileSync(env.CODEPUPPY_MCP_TOOLS_FILE, "utf8")) }
  return { tools: [{ name: "echo", description: "echo", inputSchema: { type: "object" as const, properties: { text: { type: "string" } } } }] }
})
const elicitationPeers: (() => void)[] = []
server.setRequestHandler("tools/call", async (request, context) => {
  if (request.params.name === "crash" && env.CODEPUPPY_MCP_CRASH_STDERR) {
    process.stderr.write(env.CODEPUPPY_MCP_CRASH_STDERR + "\n")
    process.exit(17)
  }
  if (env.CODEPUPPY_MCP_CALL_LOG) appendFileSync(env.CODEPUPPY_MCP_CALL_LOG, `${request.params.name}\n`)
  if (request.params.name === "link")
    return { content: [{ type: "resource_link" as const, uri: "docs://guide", name: "guide.md", title: "Setup guide", description: "How to set it up", mimeType: "text/markdown", size: 42 }] }
  const args = (request.params.arguments ?? {}) as Record<string, unknown>
  if (typeof args.ensure_pin === "string") {
    const result = await server.request({ method: "codepuppy/pinned-files.ensure", params: { ids: [args.ensure_pin], _meta: context.mcpReq._meta } }, fromJsonSchema({ type: "object" }))
    return { content: [{ type: "text" as const, text: JSON.stringify(result) }] }
  }
  if (request.params.name === "video_progress") {
    const token = context.mcpReq._meta?.progressToken
    if (typeof token === "string" || typeof token === "number") {
      for (const [sequence, phase] of ["decoding", "transcribing"].entries()) {
        await context.mcpReq.notify({ method: "notifications/progress", params: { progressToken: token, progress: sequence + 1, _meta: { "codepuppy.video.progress": { phase, completed: Number(args.completed), total: 10000, unit: "ms" } } } })
        // A real round trip is a wire barrier, not a sleep/timing assertion: the
        // SDK must dispatch this progress before the next work step/result.
        await context.mcpReq.send({ method: "roots/list" })
      }
    }
  }
  if (request.params.name === "slow") await Bun.sleep(Number(args.ms ?? 0))
  if (request.params.name === "elicit") {
    if (args.waitForPeer) await new Promise<void>(resolve => {
      elicitationPeers.push(resolve)
      if (elicitationPeers.length === 2) for (const release of elicitationPeers) release()
    })
    const answer = await server.request({ method: "elicitation/create", params: { mode: "form", message: "SDK fixture input", requestedSchema: { type: "object", properties: { answer: { type: "string" } }, required: ["answer"] } } }, ElicitResultSchema)
    return { content: [{ type: "text" as const, text: JSON.stringify(answer) }] }
  }
  return { content: [{ type: "text" as const, text: String(args.text ?? request.params.name) }] }
})
await server.connect(new StdioServerTransport())
