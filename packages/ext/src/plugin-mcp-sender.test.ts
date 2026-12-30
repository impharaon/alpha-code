import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"

const serverUrl = "http://localhost:3845/mcp"
const table = Bun.resolveSync("@opencode/util/codepuppy-plugin-mcp", import.meta.dir)
const sender = join(import.meta.dir, "../host/main/plugin-mcp-sender.ts")

/** The packaged engine in small: Node, the table of the ways, the sender, and a proxy that writes down what it is asked. */
const program = `
import * as http from "node:http"
import { installPluginMcpSender, pluginMcpFetch, publishPluginMcpProxies } from ${JSON.stringify(table)}
import { sendThroughProxy } from ${JSON.stringify(sender)}

const asked = []
let goesOn
const proxy = http.createServer(async (request, response) => {
  let body = ""
  for await (const chunk of request) body += chunk
  const { host, authorization: key, "proxy-authorization": pass } = request.headers
  asked.push({ method: request.method, url: request.url, host, key, pass, body })
  if (request.method === "DELETE") return response.writeHead(204).end(goesOn)
  response.writeHead(200, { "content-type": "text/event-stream", "mcp-session-id": "session-1" })
  response.write("data: one\\n\\n")
  goesOn = () => response.end("data: two\\n\\n")
})
await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve))

const serverUrl = ${JSON.stringify(serverUrl)}
installPluginMcpSender(sendThroughProxy)
publishPluginMcpProxies({
  design: [{
    packageId: "written", entryId: "design", generation: "1", definitionDigest: "sha256:" + "d".repeat(64),
    serverUrl, proxyUrl: "http://127.0.0.1:" + proxy.address().port, proxyAuthorization: "Bearer " + "b".repeat(64),
  }],
})
const send = pluginMcpFetch("design", serverUrl, async () => { throw new Error("the fence keeps it from there") })
const why = (sent) => sent.then(() => "it was answered", (error) => error.message)
const headers = { authorization: "Bearer mine", "content-type": "application/json" }
const answer = await send(serverUrl, { method: "POST", headers, body: JSON.stringify({ id: 1, text: "caf\u00e9" }) })
const reader = answer.body.getReader()
const next = async () => new TextDecoder().decode((await reader.read()).value)
// The second event is written once the proxy answered another request, so the first one came while the answer was open.
const first = await next()
const closed = await send(serverUrl, { method: "DELETE", headers })
const second = await next()
const givenUp = await why(send(serverUrl, { signal: AbortSignal.abort(new Error("given up")) }))
const elsewhere = await why(send("http://localhost:3845/admin"))
proxy.close()
console.log(JSON.stringify({
  asked, events: [first, second], status: [answer.status, closed.status], session: answer.headers.get("mcp-session-id"),
  empty: closed.body, givenUp, elsewhere,
}))
`

// The scenario \`connector_accounts\` of the native client has the same behind the real fence and the real proxy.
test("on Node a request to a connector on this computer goes through the proxy with its pass and streams its answer", async () => {
  const root = mkdtempSync(join(tmpdir(), "cp-plugin-mcp-sender-"))
  try {
    writeFileSync(join(root, "engine.ts"), program)
    const built = await Bun.build({ entrypoints: [join(root, "engine.ts")], outdir: join(root, "out"), target: "node", format: "esm" })
    expect(built.success, built.logs.join("\n")).toBe(true)
    const ran = spawnSync(Bun.which("node")!, [built.outputs[0]!.path], { cwd: root, encoding: "utf8" })
    expect(ran.status, ran.stderr).toBe(0)
    const request = { url: serverUrl, host: "localhost:3845", key: "Bearer mine", pass: `Bearer ${"b".repeat(64)}` }
    expect(JSON.parse(ran.stdout)).toEqual({
      asked: [
        { ...request, method: "POST", body: '{"id":1,"text":"caf\u00e9"}' },
        { ...request, method: "DELETE", body: "" },
      ],
      events: ["data: one\n\n", "data: two\n\n"],
      status: [200, 204],
      session: "session-1",
      empty: null,
      givenUp: "given up",
      elsewhere: "the fence keeps it from there",
    })
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
