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
import { OFFICE_MCP_TOOLS_FIXTURE } from "../../scripts/gen-office-mcp-tools"
import { COMPUTER_USE_DECLARATION_ID, COMPUTER_USE_SERVER_INSTRUCTIONS, COMPUTER_USE_UNREACHABLE_NOTE, type RawCuaTool } from "../../../ext/host/shared/computer-use-service"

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
    // #2018: the handshake carries the Code Mode entries the engine renders into <mcp_instructions>.
    expect(client.getInstructions()).toBe(COMPUTER_USE_SERVER_INSTRUCTIONS)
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

  test("a driver refusal's wire code reaches the text the engine hands the model (background_unavailable, refusal.code)", async () => {
    const samples = JSON.parse(readFileSync(path.join(import.meta.dir, "fixtures", "cua-mcp", "wire-samples.json"), "utf8")) as Record<string, Record<string, unknown>>
    const answers: Record<string, Record<string, unknown>> = {
      press_key: samples.background_unavailable!,
      click: samples.authorization_refusal!,
      hotkey: { content: [{ type: "text", text: "background_unavailable: window is not frontmost" }], isError: true, structuredContent: { code: "background_unavailable" } },
    }
    const host = await hostStub((request) => ({ ok: true, result: answers[request.name as string]! }))
    const { client } = await connect(host)
    // What core tool/mcp.ts gives the model for an isError result: the text blocks only, joined (upstream pins that in
    // packages/core/test/mcp.test.ts "fails the call when MCP reports isError"; structuredContent never reaches the model).
    const engineText = (result: Awaited<ReturnType<typeof client.callTool>>) =>
      (result.content as { type: string; text?: string }[]).flatMap((part) => (part.type === "text" ? [part.text!] : [])).join("\n")
    const pressed = await client.callTool({ name: "press_key", arguments: { key: "a" } })
    expect(pressed).toMatchObject({ isError: true, structuredContent: { code: "background_unavailable" } })
    expect(engineText(pressed)).toBe("private prose\n[code: background_unavailable]")
    expect(engineText(await client.callTool({ name: "click", arguments: {} }))).toBe("private prose\n[code: permission_denied]")
    // Already named in the text: nothing is added.
    expect((await client.callTool({ name: "hotkey", arguments: {} })).content).toEqual(answers.hotkey!.content)
  })

  // #2018: not connected (no launch grant, or the host does not answer) stops the model and sends the user to the
  // Customization Center; it never invites probing app bundles or processes with the shell.
  test("without the launch grant, or with a host that does not answer, a call returns the stop note", async () => {
    const unreachable = { isError: true, content: [{ type: "text", text: COMPUTER_USE_UNREACHABLE_NOTE }], structuredContent: { code: "host_unreachable" } }
    const { client } = await connect(undefined)
    expect((await client.listTools()).tools.length).toBeGreaterThan(0)
    expect(await client.callTool({ name: "list_windows", arguments: {} })).toMatchObject(unreachable)
    const deadDir = mkdtempSync(path.join("/tmp", "cua-dead-"))
    cleanup.push(() => rmSync(deadDir, { recursive: true, force: true }))
    const dead = await connect({ endpoint: `unix://${path.join(deadDir, "h.sock")}` })
    expect(await dead.client.callTool({ name: "list_windows", arguments: {} })).toMatchObject(unreachable)
    expect(COMPUTER_USE_UNREACHABLE_NOTE).toContain("定制中心查看「桌面操控」")
    expect(COMPUTER_USE_UNREACHABLE_NOTE).toMatch(/不要用 shell 查看 \.app 应用包、系统进程/)
  })
})

// #2018 R1: every signature example in the handshake instructions must be callable as written — each key (nested too) is one the
// declared inputSchema has (they are all `additionalProperties: false`), and each required key is shown. A run_steps step's `args`
// are "as in a direct call" of the step's `tool`, so they are checked against that tool's schema.
type Shape = { kind: "object"; keys: Map<string, Shape> } | { kind: "array"; item: Shape } | { kind: "leaf"; literal?: string }
type JsonSchema = { properties?: Record<string, JsonSchema>; items?: JsonSchema; required?: string[] }

/** The instructions' signature notation: `{ a, b?, c | d, e: { f }, g: [{ h }], tool: "click" }`. */
function parseShape(text: string): Shape {
  let at = 0
  const space = () => { while (/\s/.test(text[at] ?? "")) at++ }
  const fail = (what: string): never => { throw new Error(`signature: ${what} at ${at} in ${text}`) }
  const value = (): Shape => {
    space()
    if (text[at] === "{") {
      at++
      const keys = new Map<string, Shape>()
      for (;;) {
        space()
        if (text[at] === "}") { at++; return { kind: "object", keys } }
        const names: string[] = []
        for (;;) {
          space()
          const name = /^\w+/.exec(text.slice(at))?.[0] ?? fail("key expected")
          names.push(name)
          at += name.length
          if (text[at] === "?") at++
          space()
          if (text[at] !== "|") break
          at++
        }
        let shape: Shape = { kind: "leaf" }
        if (text[at] === ":") { at++; shape = value() }
        for (const name of names) keys.set(name, shape)
        space()
        if (text[at] === ",") at++
      }
    }
    if (text[at] === "[") {
      at++
      const item = value()
      space()
      if (text[at] !== "]") fail("] expected")
      at++
      return { kind: "array", item }
    }
    const literal = /^"([^"]*)"/.exec(text.slice(at)) ?? fail("value expected")
    at += literal[0].length
    return { kind: "leaf", literal: literal[1] }
  }
  const shape = value()
  space()
  if (at !== text.length) fail("trailing text")
  return shape
}

function undeclared(shape: Shape, schema: JsonSchema, tools: Map<string, JsonSchema>, where: string): string[] {
  if (shape.kind === "array") return schema.items ? undeclared(shape.item, schema.items, tools, `${where}[]`) : [`${where}: not an array`]
  if (shape.kind !== "object") return []
  const step = shape.keys.get("tool")
  const missing = (schema.required ?? []).filter((key) => !shape.keys.has(key)).map((key) => `${where}.${key} (required, not shown)`)
  return [...missing, ...[...shape.keys].flatMap(([key, child]) => {
    const declared = schema.properties?.[key]
    if (!declared) return [`${where}.${key}`]
    if (key === "args" && step?.kind === "leaf" && step.literal) {
      const tool = tools.get(step.literal)
      return tool ? undeclared(child, tool, tools, `${where}.args(${step.literal})`) : [`${where}.tool: unknown ${step.literal}`]
    }
    return undeclared(child, declared, tools, `${where}.${key}`)
  })]
}

describe("handshake instructions", () => {
  const declared = JSON.parse(readFileSync(OFFICE_MCP_TOOLS_FIXTURE, "utf8")).formats[COMPUTER_USE_DECLARATION_ID].tools as { name: string; inputSchema: JsonSchema }[]
  const tools = new Map(declared.map((tool) => [tool.name, tool.inputSchema]))
  const check = (name: string, signature: string) => undeclared(parseShape(signature), tools.get(name)!, tools, name)

  test("first prove the judge: the old verify_state shape, by-name keys in a direct click's args and a missing required key are named", () => {
    expect(check("verify_state", "{ pid, window_id, expect: [{ role?, name?, text? }] }")).toEqual(["verify_state.expect[].role", "verify_state.expect[].name", "verify_state.expect[].text"])
    expect(check("run_steps", '{ steps: [{ tool: "click", args: { role, name } }] }')).toEqual(["run_steps.steps[].args(click).role", "run_steps.steps[].args(click).name"])
    expect(check("get_window_state", "{ window_id }")).toEqual(["get_window_state.pid (required, not shown)"])
  })

  test("each core entry's signature uses only keys its tools.json inputSchema declares, and shows every required key", () => {
    const signatures = [...COMPUTER_USE_SERVER_INSTRUCTIONS.matchAll(/tools\["codepuppy-computer-use"\]\.(\w+)\((\{.*?\})\):/g)].map((match) => [match[1]!, match[2]!] as const)
    expect(signatures.map(([name]) => name)).toEqual(["list_windows", "launch_app", "get_window_state", "run_steps", "verify_state", "check_permissions"])
    for (const [name, signature] of signatures) expect({ name, undeclared: check(name, signature) }).toEqual({ name, undeclared: [] })
    expect(Buffer.byteLength(COMPUTER_USE_SERVER_INSTRUCTIONS)).toBeLessThanOrEqual(1024)
  })
})
