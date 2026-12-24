// 桌面操控桥接服务(DESIGN-computer-use §4.2 第 2 条)。引擎以 `{codepuppyNode} {codepuppyResources}/cua-mcp/server.js {workspace}`
// 拉起它(围栏内,stdio MCP)。握手与工具清单只从同目录 tools-schema.json 回答 —— 不连宿主、不拉起任何驱动进程;不声明技能能力,
// `skills/*` 与不在清单里的工具一律 -32601。只有真正的 tools/call 才经宿主签发的恒定端点(CODEPUPPY_CUA_ENDPOINT,带单次启动令牌
// CODEPUPPY_CUA_TOKEN)交给 Electron main 的 CuaDaemonHost,一次调用一条连接、一行 JSON 去一行 JSON 回。
import { ProtocolError, ProtocolErrorCode, Server } from "@modelcontextprotocol/server"
import { StdioServerTransport } from "@modelcontextprotocol/server/stdio"
import { readFileSync } from "node:fs"
import net from "node:net"
import { fileURLToPath, pathToFileURL } from "node:url"
import {
  COMPUTER_USE_SERVER_INSTRUCTIONS,
  COMPUTER_USE_UNREACHABLE_NOTE,
  CUA_HOST_SCHEMA,
  decodeCuaHostCallResponse,
  type ComputerUseToolDefinition,
  type CuaHostCallRequestV1,
  type CuaHostCallResponseV1,
} from "../../../ext/host/shared/computer-use-service"

/** 引擎在每次 MCP 请求的 `_meta` 里带会话(core mcp/client.ts);缺省归入 "default"。 */
const SESSION_META = "ai.opencode/sessionID"

export type CuaHostEndpoint = { endpoint: string; token: string }

/** 把一次调用交给宿主:`unix://` 或 `tcp://127.0.0.1:<port>`,一行请求、一行回复。 */
export function callHost(host: CuaHostEndpoint, request: Omit<CuaHostCallRequestV1, "schema" | "token" | "op">, signal?: AbortSignal): Promise<CuaHostCallResponseV1> {
  return new Promise((resolve, reject) => {
    const target = host.endpoint.startsWith("unix://")
      ? { path: host.endpoint.slice("unix://".length) }
      : (() => {
          const url = new URL(host.endpoint)
          if (url.protocol !== "tcp:" || url.hostname !== "127.0.0.1") throw new Error("invalid computer-use host endpoint")
          return { host: "127.0.0.1", port: Number(url.port) }
        })()
    const socket = net.connect(target)
    let buffer = ""
    const fail = (error: Error) => { socket.destroy(); reject(error) }
    signal?.addEventListener("abort", () => fail(new Error("cancelled")), { once: true })
    socket.setEncoding("utf8")
    socket.on("connect", () => {
      const line: CuaHostCallRequestV1 = { schema: CUA_HOST_SCHEMA, token: host.token, op: "call_tool", ...request }
      socket.write(`${JSON.stringify(line)}\n`)
    })
    socket.on("data", (chunk: string) => {
      buffer += chunk
      const end = buffer.indexOf("\n")
      if (end < 0) return
      socket.end()
      let decoded: CuaHostCallResponseV1 | undefined
      try { decoded = decodeCuaHostCallResponse(JSON.parse(buffer.slice(0, end))) } catch { decoded = undefined }
      if (decoded) resolve(decoded)
      else reject(new Error("invalid computer-use host response"))
    })
    socket.on("error", fail)
    socket.on("close", () => reject(new Error("computer-use host closed the connection")))
  })
}

/**
 * 引擎把 `isError` 的结果只按文字块拼成失败信息交给模型,`structuredContent` 不进去(core tool/mcp.ts)。驱动的线上码
 * (`structuredContent.code` 或 `structuredContent.refusal.code`,如 `background_unavailable`)不在任何文字块里时,补一行
 * `[code: …]`,模型才分得清是哪一类拒绝。别的字段不动。
 */
export function withWireCode(result: Record<string, unknown>): Record<string, unknown> {
  const structured = result.structuredContent as { code?: unknown; refusal?: { code?: unknown } | null } | undefined
  const code = typeof structured?.code === "string" ? structured.code : typeof structured?.refusal?.code === "string" ? structured.refusal.code : undefined
  if (!code) return result
  const content = Array.isArray(result.content) ? (result.content as Record<string, unknown>[]) : []
  if (content.some((part) => part.type === "text" && typeof part.text === "string" && part.text.includes(code))) return result
  return { ...result, content: [...content, { type: "text", text: `[code: ${code}]` }] }
}

export function createComputerUseServer(input: { tools: readonly ComputerUseToolDefinition[]; host: CuaHostEndpoint | undefined }) {
  const names = new Set(input.tools.map((tool) => tool.name))
  // #2018:握手交出核心入口的 Code Mode 签名(引擎渲进 <mcp_instructions>);连不上宿主时交回的是止损的话,不是一句裸错误。
  const server = new Server({ name: "codepuppy-computer-use", version: "1.0.0" }, { capabilities: { tools: {} }, instructions: COMPUTER_USE_SERVER_INSTRUCTIONS })
  const unreachable = { content: [{ type: "text", text: COMPUTER_USE_UNREACHABLE_NOTE }], structuredContent: { code: "host_unreachable" }, isError: true }
  server.setRequestHandler("tools/list", async () => ({ tools: input.tools }) as never)
  server.setRequestHandler("tools/call", async (request, context) => {
    const name = request.params.name
    if (!names.has(name)) throw new ProtocolError(ProtocolErrorCode.MethodNotFound, `Unknown tool: ${name}`)
    if (!input.host) return unreachable as never
    const meta = context.mcpReq._meta as Record<string, unknown> | undefined
    const sessionID = typeof meta?.[SESSION_META] === "string" ? (meta[SESSION_META] as string) : undefined
    const args = (request.params.arguments ?? {}) as Record<string, unknown>
    try {
      const response = await callHost(input.host, { ...(sessionID ? { sessionID } : {}), name, arguments: args }, context.mcpReq.signal)
      if (response.ok) return withWireCode(response.result) as never
      return { content: [{ type: "text", text: response.message }], structuredContent: { code: response.code }, isError: true } as never
    } catch {
      return unreachable as never
    }
  })
  return server
}

/** 同目录随包的工具清单(build-cua-mcp.ts 写出)。 */
export function readToolsSchema(file = fileURLToPath(new URL("./tools-schema.json", import.meta.url))): ComputerUseToolDefinition[] {
  const parsed = JSON.parse(readFileSync(file, "utf8")) as { tools?: unknown }
  if (!Array.isArray(parsed.tools)) throw new Error("tools-schema.json has no tools")
  return parsed.tools as ComputerUseToolDefinition[]
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const endpoint = process.env.CODEPUPPY_CUA_ENDPOINT
  const token = process.env.CODEPUPPY_CUA_TOKEN
  const server = createComputerUseServer({ tools: readToolsSchema(), host: endpoint && token ? { endpoint, token } : undefined })
  await server.connect(new StdioServerTransport())
}
