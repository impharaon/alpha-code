// #1897(ADR-037 决策 4,ADR-055)生产入口闸 G1、G2:聊天里的原生云工具。
//
// 真引擎(嵌入式 OpenCode 2)+ 生产注入 + 真 ext(随包清单核验,原生云工具铸 codepuppy-cloud 身份)+ 脚本化模型。
// main 那一侧不是假回复:ext 经 parentPort 发出的 `codepuppy.cloud.call` 先过 main 的入站解码(parseCloudInbound),再交给
// 生产的 createCloudNativeTools —— 请求走生产的 MainCloudHttpClient(按用途取 platform_access)、生图产物走生产的流式下载与
// SHA-256 校验 —— 打到一个本机 HTTP 桩(平台与云控制面两个入口)。其余 main 消息照旧由测试宿主的假 main 回答。
//
//   G1 模型在会话里调 `cloud_web_search` 与 `cloud_image_generate`:模型收到的工具表里有它们;本机桩收到主进程带用途令牌的请求;
//      工具部件的显示快照是原生云身份,且时间线判卡用的同一条规则(isCloudFacadeTool / cloudFacadeOperationName)认出它是云卡片;
//      图片落在项目里,文件的 SHA-256 等于平台声明的那一个。撤掉 plugin.ts 的原生注册时,模型工具表里没有它们 ⇒ 红。
//   G2 引擎 `GET /api/mcp` 里没有 `codepuppy` 服务,模型工具表里没有任何云 MCP 时代的名字;恢复 `mcp.servers["codepuppy"]` 注入 ⇒ 红。
//
// G3(表单派发 → 受理即跟踪 → 产物落盘)不经引擎,判据在 cloud-ipc.cases.ts 的「#1897 G3」(计划偏离记录)。
// 会话模型走测试宿主的模型节点;云能力就绪态由 main 给(ready),与会话用平台还是自带密钥无关(ADR-055 D-12)。
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import path from "node:path"
import { isContractIncompatibleError } from "@codepuppy/contracts-consumer"
import { RETIRED_MODEL_IDENTIFIERS, cloudFacadeOperationName, isCloudFacadeTool } from "../../../schema/src/codepuppy-cloud-tools"
import { parseCloudInbound, type CloudCallReply } from "../../../ext/host/shared/cloud-native-bridge"
import { createCloudNativeTools, viaMainCloudHttp } from "./cloud-native-tools"
import { downloadArtifactToFile } from "./codepuppy-artifact-download"
import { createMainCloudHttpClient } from "./main-cloud-http-client"
import { assertEngineSandboxed, engineSandbox } from "../../../ext/test-fixtures/engine-sandbox"
import { codepuppyEngine, scriptedModel, type Running } from "../../test-component/codepuppy-engine"

const sandbox = engineSandbox()
const model = scriptedModel()

// ── 本机 HTTP 桩:平台(同步工具)与云控制面(产物内容)────────────────────────────────────────────────
const PNG = Buffer.from("cloud-native-engine-case-png")
const PNG_SHA = createHash("sha256").update(PNG).digest("hex")
const ARTIFACT_ID = `art_tool_image_generate_${"1".repeat(32)}`
type Wire = { method: string; path: string; authorization: string | null; body?: unknown }
const wire: Wire[] = []
const stub = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request) {
    const url = new URL(request.url)
    const text = request.method === "GET" ? "" : await request.text()
    wire.push({ method: request.method, path: url.pathname, authorization: request.headers.get("authorization"), ...(text ? { body: JSON.parse(text) } : {}) })
    if (request.method === "POST" && url.pathname === "/v1/tools/web_search")
      return Response.json({ query: "lighthouse history", provider: "tavily", results: [{ title: "Lighthouses", url: "https://example.com/lighthouse", snippet: "A short history." }] })
    if (request.method === "POST" && url.pathname === "/v1/tools/image_generate")
      return Response.json({
        provider: "openai",
        model: "gpt-image-2.5-flare",
        width: 1024,
        height: 1024,
        image_count: 1,
        reservation_id: "res_engine_case",
        input_tokens: 10,
        output_tokens: 20,
        artifacts: [
          {
            schemaVersion: 1,
            id: ARTIFACT_ID,
            source: "cloud",
            name: "image.png",
            size: PNG.length,
            claimedMime: "image/png",
            detectedMime: "image/png",
            sha256: PNG_SHA,
            trust: "platform",
            role: "primary",
            contentRef: { kind: "http-stream", url: `/v1/cloud/artifacts/${ARTIFACT_ID}/content`, auth: "bearer" },
            verification: { status: "verified" },
            provenance: { producer: "tool", tool: "image_generate" },
          },
        ],
      })
    if (request.method === "GET" && url.pathname === `/v1/cloud/artifacts/${ARTIFACT_ID}/content`)
      return new Response(PNG, { headers: { "content-type": "image/png", "content-length": String(PNG.length) } })
    return Response.json({ error: { code: "not_found", message: "no route" } }, { status: 404 })
  },
})
const BASE = `http://127.0.0.1:${stub.port}`

// ── main 的原生云工具执行面(生产代码,只有令牌与地址是这里给的)──────────────────────────────────────────
const client = createMainCloudHttpClient({
  fetch,
  accessToken: (purpose) => `tok-${purpose}`,
  archiveToken: () => undefined,
  refreshTokens: async () => ({ outcome: "failed", generation: 0 }) as never,
  authIdentityEpoch: () => 1,
  isContractIncompatibleError,
  reportContractFailure: () => {},
  warn: () => {},
})
const tracked: unknown[] = []
const mainTools = createCloudNativeTools({
  access: () => "ready",
  endpoints: () => ({ platform: BASE, cloud: BASE }),
  request: viaMainCloudHttp(() => client),
  download: (input, finalize) => downloadArtifactToFile(input, { token: "tok-artifact.read", base: BASE, fetchImpl: fetch, finalize }),
  track: (input) => void tracked.push(input),
  runArtifactPath: (directory, runId, name) => path.join(directory, ".codepuppy", "runs", runId, "artifacts", name),
  log: () => {},
})
const mainCalls: Array<{ tool: string }> = []

let running: Running | undefined
let projectDirectory = ""

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
  const host = codepuppyEngine({ sandbox, name: "cloud-native", modelBaseURL: model.baseURL, bundledManifest: true })
  projectDirectory = host.projectDirectory
  // 测试宿主已装好假 main 的 parentPort;原生云调用改由上面的生产执行面回答(先过 main 的入站解码),其余消息照旧。
  const port = (process as unknown as { parentPort: { on: (event: string, listener: (event: { data: unknown }) => void) => void; postMessage: (message: unknown) => void } }).parentPort
  const listeners: Array<(event: { data: unknown }) => void> = []
  const on = port.on.bind(port)
  const post = port.postMessage.bind(port)
  port.on = (event, listener) => {
    listeners.push(listener)
    on(event, listener)
  }
  port.postMessage = (message) => {
    const inbound = parseCloudInbound(message)
    if (inbound?.type !== "codepuppy.cloud.call") return post(message)
    mainCalls.push({ tool: inbound.tool })
    void mainTools.call(inbound, port).then((reply: CloudCallReply) => {
      for (const listener of listeners) listener({ data: reply })
    })
  }
  running = await host.start()
}, 90_000)

afterAll(async () => {
  await running?.close().catch(() => undefined)
  model.stop()
  stub.stop(true)
})

const send = (method: string, route: string, body?: unknown) => running!.send(method, route, body)

/** 一个会话里依次调这些工具;审批一律准一次(本闸判的是生产入口,不是档位)。返回会话里的工具部件。 */
async function chat(calls: ReadonlyArray<readonly [string, Record<string, unknown>]>) {
  const owner = (await send("POST", "/api/session", { location: { directory: projectDirectory }, agent: "build", model: { id: "m", providerID: "codepuppy" } })).json.data as { id: string }
  for (const [name, args] of calls) {
    await send("POST", `/api/session/${owner.id}/prompt`, { text: `CP-CALL ${JSON.stringify({ name, args })}` })
    const settled = send("POST", `/api/experimental/session/${owner.id}/wait`)
    for (let i = 0; i < 1_000; i++) {
      if (await Promise.race([settled.then(() => true), Bun.sleep(40).then(() => false)])) break
      for (const request of ((await send("GET", `/api/session/${owner.id}/permission`)).json?.data ?? []) as Array<{ id: string }>)
        await send("POST", `/api/session/${owner.id}/permission/${request.id}/reply`, { decision: "once" })
    }
    await settled
  }
  const messages = ((await send("GET", `/api/session/${owner.id}/message?order=asc&limit=200`)).json?.data ?? []) as Array<{ content?: Array<Record<string, any>> }>
  const tools = messages.flatMap((message) => message.content ?? []).filter((item) => item.type === "tool")
  return (name: string) => tools.find((item) => item.name === name)
}
/** 2.x 完成态的工具输出是 `state.content`(Session.Message.ToolState.Completed)里的文本块。 */
const outputOf = (part: Record<string, any> | undefined) =>
  ((part?.state?.content ?? []) as Array<{ type?: string; text?: string }>).filter((item) => item.type === "text").map((item) => item.text ?? "").join("")

describe("#1897 G1/G2 cloud-native: chat reaches the native cloud tools through main; no cloud MCP is left", () => {
  test("G1 cloud_web_search and cloud_image_generate: in the model's tool list, executed by main against the stub, recognised as cloud cards, image saved with the declared hash", async () => {
    const tool = await chat([
      ["cloud_web_search", { query: "lighthouse history" }],
      ["cloud_image_generate", { prompt: "a lighthouse at dusk", output_path: "assets/lighthouse.png" }],
    ])

    // 模型收到的工具表里有它们(未注册 ⇒ 没有,脚本化的调用也落空)
    const offered = new Set(model.requests.flatMap((request) => request.tools))
    expect(offered.has("cloud_web_search")).toBe(true)
    expect(offered.has("cloud_image_generate")).toBe(true)

    // main 收到了两次调用,并带着按用途取的令牌打到本机桩
    expect(mainCalls.map((call) => call.tool)).toEqual(["cloud_web_search", "cloud_image_generate"])
    expect(wire.map((entry) => [entry.method, entry.path, entry.authorization])).toEqual([
      ["POST", "/v1/tools/web_search", "Bearer tok-model.invoke"],
      ["POST", "/v1/tools/image_generate", "Bearer tok-model.invoke"],
      ["GET", `/v1/cloud/artifacts/${ARTIFACT_ID}/content`, "Bearer tok-artifact.read"],
    ])
    expect(wire[0]!.body).toMatchObject({ query: "lighthouse history" })

    // 工具部件:完成、原生云身份、时间线判卡用的同一条规则认出它
    for (const [name, operation] of [["cloud_web_search", "web_search"], ["cloud_image_generate", "image_generate"]] as const) {
      const part = tool(name)
      expect([name, part?.state?.status]).toEqual([name, "completed"])
      const display = part?.state?.metadata?.codepuppyDisplay
      expect([display?.identity?.source, display?.identity?.origin, display?.authority?.kind]).toEqual(["plugin", "codepuppy-cloud", "codepuppy-cloud"])
      expect(isCloudFacadeTool(display)).toBe(true)
      expect(cloudFacadeOperationName(display)).toBe(operation)
    }
    expect(outputOf(tool("cloud_web_search"))).toContain("https://example.com/lighthouse")

    // 图片在项目里,文件哈希 == 平台声明 == 工具输出里的 sha256
    const output = JSON.parse(outputOf(tool("cloud_image_generate"))) as { saved_path: string; sha256: string }
    expect(output.sha256).toBe(PNG_SHA)
    const saved = path.resolve(projectDirectory, output.saved_path)
    expect(fs.realpathSync(saved)).toBe(fs.realpathSync(path.join(projectDirectory, "assets", "lighthouse.png")))
    expect(createHash("sha256").update(fs.readFileSync(saved)).digest("hex")).toBe(PNG_SHA)
    expect(tracked).toEqual([])
  }, 150_000)

  test("G2 the engine lists no codepuppy MCP server, and the model was never offered a cloud-MCP-era tool name", async () => {
    const servers = ((await send("GET", "/api/mcp")).json?.data ?? []) as Array<{ name: string }>
    expect(servers.map((server) => server.name)).not.toContain("codepuppy")
    const offered = [...new Set(model.requests.flatMap((request) => request.tools))]
    expect(offered.length).toBeGreaterThan(0)
    expect(offered.filter((name) => (RETIRED_MODEL_IDENTIFIERS as readonly string[]).includes(name) || name.startsWith("codepuppy_cloud_"))).toEqual([])
  }, 60_000)
})
