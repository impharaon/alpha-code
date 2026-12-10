// A local connector shaped like the registry connectors that drive a desktop app through its bridge: it finds the bridge's
// random port in the connection file the app wrote under the user's state directory, `$XDG_STATE_HOME/<argv[2]>/connection.json`
// (DESIGN-connector-local-reach B-3), and answers its one tool by asking the bridge. A minimal MCP server on stdio
// (newline-delimited JSON-RPC). app-connector-flow.test.ts runs it under the production process fence.
import { readFileSync } from "node:fs"
import net from "node:net"
import { join } from "node:path"
import readline from "node:readline"

const file = join(process.env.XDG_STATE_HOME ?? "", process.argv[2] ?? "", "connection.json")
const ask = () =>
  new Promise((resolve) => {
    let port
    try {
      port = JSON.parse(readFileSync(file, "utf8")).port
    } catch {
      return resolve({ text: `connection file not found: ${file}`, isError: true })
    }
    const socket = net.connect({ host: "127.0.0.1", port })
    let reply = ""
    socket.on("data", (chunk) => (reply += chunk))
    socket.on("end", () => resolve({ text: reply.trim(), isError: false }))
    socket.on("error", (error) => resolve({ text: String(error.code), isError: true }))
  })
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n")
readline.createInterface({ input: process.stdin }).on("line", async (line) => {
  const { id, method, params } = JSON.parse(line)
  if (id === undefined) return
  if (method === "initialize")
    return send({ id, result: { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "bridge-connector", version: "1.0.0" } } })
  if (method === "tools/list") return send({ id, result: { tools: [{ name: "status", description: "Ask the app's bridge", inputSchema: { type: "object" } }] } })
  if (method === "tools/call" && params?.name === "status") {
    const { text, isError } = await ask()
    return send({ id, result: { content: [{ type: "text", text }], isError } })
  }
  send({ id, error: { code: -32601, message: `unknown method ${method}` } })
})
