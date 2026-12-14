// DESIGN-computer-use §4.2 第 2 条:随包桥接服务(resources/cua-mcp/server.ts),构建产物经真 stdio MCP 驱动。
// 工具清单是一次真实导出(fixtures/cua-mcp/describe-darwin.json,见 PROVENANCE.txt)经生产分类写出的那一份;宿主端点是本测试的桩。
import { afterEach, describe, expect, test } from "bun:test"
import { Client } from "@modelcontextprotocol/client"
import { StdioClientTransport } from "@modelcontextprotocol/client/stdio"
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import net from "node:net"
import { tmpdir } from "node:os"
import path from "node:path"
import { bundleCuaMcpServer, writeCuaToolsSchema } from "../../scripts/build-cua-mcp"
import type { RawCuaTool } from "../shared/computer-use-service"

const raw = JSON.parse(readFileSync(path.join(import.meta.dir, "fixtures", "cua-mcp", "describe-darwin.json"), "utf8")).tools as RawCuaTool[]
const cleanup: Array<() => Promise<void> | void> = []
afterEach(async () => { for (const step of cleanup.splice(0).reverse()) await step() })

/** A stand-in for main's host endpoint: records every line and answers with `reply`. */
async function hostStub(reply: (request: Record<string, unknown>) => Record<string, unknown>) {
  const dir = mkdtempSync(path.join("/tmp", "cua-srv-"))
  const socket = path.join(dir, "h.sock")
  const requests: Record<string, unknown>[] = []
  let connections = 0
  const server = net.createServer((client) => {
    connections++
    let buffer = ""
    client.setEncoding("utf8")
    client.on("data", (chunk: string) => {
      buffer += chunk
      const end = buffer.indexOf("\n")
      if (end < 0) return
      const request = JSON.parse(buffer.slice(0, end))
      requests.push(request)
      client.end(`${JSON.stringify(reply(request))}\n`)
    })
  })
  await new Promise<void>((resolve) => server.listen(socket, resolve))
  cleanup.push(() => new Promise<void>((resolve) => server.close(() => { rmSync(dir, { recursive: true, force: true }); resolve() })))
  return { endpoint: `unix://${socket}`, requests, connections: () => connections }
}

async function connect(host: { endpoint: string } | undefined) {
  const dir = mkdtempSync(path.join(tmpdir(), "cua-mcp-build-"))
  cleanup.push(() => rmSync(dir, { recursive: true, force: true }))
  const entry = await bundleCuaMcpServer(dir)
  const tools = await writeCuaToolsSchema(dir, raw)
  const transport = new StdioClientTransport({
    command: process.execPath, args: [entry, "/work"], stderr: "pipe",
    env: host ? { CODEPUPPY_CUA_ENDPOINT: host.endpoint, CODEPUPPY_CUA_TOKEN: "t".repeat(64) } : {},
  })
  const client = new Client({ name: "cua-mcp-test", version: "1" })
  await client.connect(transport)
  cleanup.push(async () => { await client.close(); await transport.close() })
  return { client, tools }
}

describe("bridge server", () => {
  test("static: handshake and tools/list come from tools-schema.json without touching the host, and no skills capability is offered", async () => {
    const host = await hostStub(() => ({ ok: true, result: { content: [] } }))
    const { client, tools } = await connect(host)
    const listed = (await client.listTools()).tools
    expect(listed.map((tool) => tool.name)).toEqual(tools.map((tool) => tool.name))
    // No property anywhere in a schema is a file-output argument (a description may still mention one; the host strips it at call time).
    const propertyKeys = (value: unknown): string[] =>
      Array.isArray(value) ? value.flatMap(propertyKeys)
        : value && typeof value === "object" ? Object.entries(value as Record<string, unknown>).flatMap(([key, child]) => [...(key === "properties" && child && typeof child === "object" ? Object.keys(child) : []), ...propertyKeys(child)])
        : []
    expect(listed.flatMap((tool) => propertyKeys(tool.inputSchema)).filter((key) => key.endsWith("_out_file"))).toEqual([])
    expect(client.getServerCapabilities()?.tools).toBeDefined()
    expect(JSON.stringify(client.getServerCapabilities())).not.toContain("skills")
    expect(host.connections()).toBe(0)
  })

  test("skills and unknown tools are method-not-found; a blocked upstream tool is not callable", async () => {
    const host = await hostStub(() => ({ ok: true, result: { content: [] } }))
    const { client } = await connect(host)
    const anyResult = { "~standard": { version: 1, vendor: "test", validate: (value: unknown) => ({ value }) } }
    await expect(client.request({ method: "skills/list", params: {} } as never, anyResult as never)).rejects.toMatchObject({ code: -32601 })
    await expect(client.callTool({ name: "check_for_update", arguments: {} })).rejects.toMatchObject({ code: -32601 })
    expect(host.connections()).toBe(0)
  })

  test("a call goes to the host with the launch token, the session from _meta and the arguments; host refusals become tool errors", async () => {
    const host = await hostStub((request) =>
      request.name === "click"
        ? { ok: false, code: "permission_required", message: "请打开辅助功能" }
        : { ok: true, result: { content: [{ type: "text", text: "windows" }], structuredContent: { windows: [] } } })
    const { client } = await connect(host)
    const result = await client.callTool({ name: "list_windows", arguments: { app: "Calculator" }, _meta: { "ai.opencode/sessionID": "ses_1" } })
    expect(result).toMatchObject({ content: [{ type: "text", text: "windows" }], structuredContent: { windows: [] } })
    expect(host.requests[0]).toEqual({ schema: "codepuppy.cua-host.v1", token: "t".repeat(64), op: "call_tool", sessionID: "ses_1", name: "list_windows", arguments: { app: "Calculator" } })
    const refused = await client.callTool({ name: "click", arguments: {} })
    expect(refused).toMatchObject({ isError: true, content: [{ type: "text", text: "请打开辅助功能" }], structuredContent: { code: "permission_required" } })
  })

  test("without the launch grant the server still lists tools, and a call says it is not connected", async () => {
    const { client } = await connect(undefined)
    expect((await client.listTools()).tools.length).toBeGreaterThan(0)
    expect(await client.callTool({ name: "list_windows", arguments: {} })).toMatchObject({ isError: true })
  })
})
