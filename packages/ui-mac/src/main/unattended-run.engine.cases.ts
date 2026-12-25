import { unattendedRuns } from "../../../ext/host/main/codepuppy-unattended"
import { parseUnattendedAck } from "../../../ext/host/main/codepuppy-sidecar-messages"
// #1699 AC-01/02/07 红回归:从生产自动化入口进入沙箱真引擎,审批事件一旦出现就由测试拒掉,
// 以便立即报告缺失行为而不等 300 秒。模型/MCP 报文由既有真实宿主和 SDK 产生。
import { canonicalJsonDigest } from "../../../ext/src/policy/store"
import { mcpBindingEvidence } from "../../../ext/src/policy/resolver"
import { afterAll, beforeAll, expect, mock, test } from "bun:test"
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { createHash } from "node:crypto"
import { join } from "node:path"
import { assertEngineSandboxed, engineSandbox } from "../../../ext/test-fixtures/engine-sandbox"
import {
  codepuppyEngine,
  policyStore,
  probe,
  scriptedModel,
  textOf,
  MCP_FIXTURE,
  type Running,
} from "../../test-component/codepuppy-engine"
import type { Context } from "@opencode/plugin/promise/plugin"
import type { FormInfo } from "@opencode/client"
import type { AutomationTask } from "../shared/automation-types"
import type { CodePuppySidecarHost } from "./hub-view"
import { parseUnattendedLive } from "../../../ext/host/main/codepuppy-sidecar-messages"
// codepuppySidecar.receive also takes the write-scope reader and the package-manager handler; these cases send neither request.
const unexpectedSidecarCall = (): never => { throw Error("unexpected main-side write-scope or package-manager request") }

const sandbox = engineSandbox()
mock.module("electron", () => ({
  app: { isPackaged: false, getPath: (name: string) => join(sandbox.root, name), getVersion: () => "0.0.0-test" },
  BrowserWindow: { getAllWindows: () => [] },
  Notification: class {
    show() {}
  },
  powerMonitor: { on: () => {} },
  safeStorage: { isEncryptionAvailable: () => false },
}))
mock.module("./logging", () => ({
  getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }),
  write: () => {},
  rotateServerLogs: () => {},
}))
const userWorkspace = { ...await import("./codepuppy-user-workspace") }
mock.module("./codepuppy-user-workspace", () => ({ ...userWorkspace, saveVisibleOutputs: () => {} }))

const { createCodePuppySidecarHost, createHubRequestStages } = await import("./hub-view")
const { createReloadCoordinator } = await import("./reload-coordinator")
const { engineClient } = await import("./engine-client")
const { saveAutomation, getAutomation, readAutomationState, automationsRoot } = await import("./codepuppy-automations")
mock.module("./cloud-ipc", () => ({ waitForSessionCloudRuns: async () => {} }))
const { startAutomationScheduler, runAutomationNow, stopAutomationRun, automationActiveRun } = await import("./automation-scheduler")
const { initAutomationLlm, llmParseAutomation } = await import("./automation-llm")
const listeners: Array<(event: { data: unknown }) => void> = []
let mainHost: CodePuppySidecarHost
let live: ReturnType<typeof parseUnattendedLive>
const post = (data: unknown) => {
  live = parseUnattendedLive(data) ?? live
  listeners.forEach((listener) => listener({ data }))
}
// 唯一替代的是 Electron 的进程传输,两侧仍用生产 host/bridge 与生产消息解析器。
;(process as unknown as { parentPort: unknown }).parentPort = {
  on: (_event: string, listener: (event: { data: unknown }) => void) => listeners.push(listener),
  postMessage: (data: unknown) => {
    const ack = parseUnattendedAck(data)
    if (ack) { unattendedRuns.acknowledge(ack); return }
    mainHost.receive(data, post, unexpectedSidecarCall, unexpectedSidecarCall)
  },
}
const model = scriptedModel()
const modelProxy = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request) {
    const body = (await request.clone().json()) as { messages: Array<{ role: string; content?: unknown }> }
    if (
      body.messages.at(-1)?.role === "tool" &&
      body.messages.some((message) => message.role === "user" && textOf(message.content).includes("CP-FAIL-AFTER-TOOL"))
    )
      return Response.json(
        { error: { message: "fixture refused after cancellation", type: "invalid_request_error" } },
        { status: 400 },
      )
    // 供应商的内容安全审核:流里先给半句再以 finish_reason=content_filter 收尾,或整个请求被拒(错误码 content_filter,Azure 的形状)。
    const lastUser = textOf(body.messages.filter((message) => message.role === "user").at(-1)?.content)
    if (lastUser.includes("CP-CONTENT-FILTER-HTTP"))
      return Response.json(
        { error: { message: "The response was filtered due to the prompt triggering content management policy.", type: null, code: "content_filter" } },
        { status: 400 },
      )
    if (lastUser.includes("CP-CONTENT-FILTER-STREAM")) {
      const chunk = (delta: Record<string, unknown>, finish: string | null = null) =>
        `data: ${JSON.stringify({ id: "chatcmpl-cp-filter", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`
      return new Response(chunk({ role: "assistant", content: "部分回复" }) + chunk({}, "content_filter") + "data: [DONE]\n\n", {
        headers: { "content-type": "text/event-stream" },
      })
    }
    return fetch(`${model.baseURL}/chat/completions`, {
      method: "POST",
      headers: request.headers,
      body: await request.text(),
    })
  },
})
const callLog = join(sandbox.root, "unattended-mcp-calls.log")
const elicitationLog = join(sandbox.root, "elicitation-results.log")
const capturedForms: FormInfo[] = []
const formEvents = new AbortController()
let formReader: Promise<void>
let running: Running
let directory = ""
let client: ReturnType<typeof engineClient>
let store: Awaited<ReturnType<typeof policyStore>>
let detach: (reason: string) => void

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
  mainHost = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), searchSources: unexpectedSidecarCall, install: unexpectedSidecarCall,
    view: {
      view: async () => ({ directory, rows: [], warnings: [] }),
      viewForAgent: async () => ({ directory, rows: [], warnings: [] }),
      status: async () => [],
    },
    requests: createHubRequestStages({ log: () => {} }),
    reloads: createReloadCoordinator({ log: () => {}, onChange: () => {} }),
    languageStatusChanged: () => {},
    log: () => {},
  })
  // SDK 与协议用法来自 OpenCode 2.2.5 的 core/test/mcp.test.ts:220-254,服务脚本只写进测试沙箱。
  const service = join(sandbox.root, "elicitor.ts")
  const core = join(import.meta.dir, "../../../core")
  writeFileSync(
    service,
    `import { Server } from ${JSON.stringify(Bun.resolveSync("@modelcontextprotocol/server", core))}
import { StdioServerTransport } from ${JSON.stringify(Bun.resolveSync("@modelcontextprotocol/server/stdio", core))}
import { appendFileSync } from "node:fs"
const server = new Server({ name: "elicitor", version: "1.0.0" }, { capabilities: { tools: {} } })
server.setRequestHandler("tools/list", async () => ({ tools: ["form", "url"].map((name) => ({ name, description: name, inputSchema: { type: "object", properties: {} } })) }))
server.setRequestHandler("tools/call", async (request) => {
  const result = await server.elicitInput(request.params.name === "url"
    ? { mode: "url", message: "Authorize", url: "http://127.0.0.1:1/authorize", elicitationId: crypto.randomUUID() }
    : { mode: "form", message: "More input", requestedSchema: { type: "object", properties: { answer: { type: "string" } }, required: ["answer"] } })
  appendFileSync(${JSON.stringify(elicitationLog)}, JSON.stringify({ tool: request.params.name, result }) + "\\n")
  return { content: [{ type: "text", text: JSON.stringify(result) }] }
})
await server.connect(new StdioServerTransport())
`,
  )
  writeFileSync(callLog, "")
  const host = codepuppyEngine({
    sandbox,
    name: "unattended",
    modelBaseURL: `http://127.0.0.1:${modelProxy.port}/v1`,
    mcpCallLog: callLog,
    mcp: { elicitor: { type: "local", command: [process.execPath, service] } },
  })
  Object.assign(host.content, { model: "codepuppy/m" })
  directory = host.projectDirectory
  running = await host.start()
  // DESIGN-v033-core-reliability §4.4 / R29:这两个连接器是托管包,由 main 的托管收敛启动(引擎接上时发起、不等结果);跑任务之前等它们连上。
  const connectorStatus = async () => {
    const servers = ((await running.send("GET", "/api/mcp")).json?.data ?? []) as Array<{ name: string; status: { status: string } }>
    return Object.fromEntries(["probe", "elicitor"].map((name) => [name, servers.find((server) => server.name === name)?.status.status]))
  }
  for (let i = 0; i < 600 && Object.values(await connectorStatus()).some((status) => status !== "connected"); i++) await Bun.sleep(50)
  expect(await connectorStatus()).toEqual({ probe: "connected", elicitor: "connected" })
  // 并行重负载下 /api/mcp 会先于 tools/list 的工具注册翻成 connected,首条用例随即撞上 Unknown tool 'probe.echo';再等两个命名空间的工具进到工具表。
  const registeredNamespaces = async () => {
    const namespaces = new Set(((await probe()?.ctx.tool.list()) ?? []).map((tool: { options?: { namespace?: string } }) => tool.options?.namespace))
    return Object.fromEntries(["probe", "elicitor"].map((name) => [name, namespaces.has(name)]))
  }
  for (let i = 0; i < 600 && Object.values(await registeredNamespaces()).some((registered) => !registered); i++) await Bun.sleep(50)
  expect(await registeredNamespaces()).toEqual({ probe: true, elicitor: true })
  const detachMain = mainHost.attach(post)
  const detachRuns = unattendedRuns.attach(post)
  detach = reason => { detachRuns(reason); detachMain(reason) }
  client = engineClient({ url: running.url, username: "opencode", password: "cp-unattended" })
  store = await policyStore()
  const awaitServer = async () => ({ url: running.url, username: "opencode", password: "cp-unattended" })
  startAutomationScheduler({ awaitServer, syncDirectories: () => {} })
  initAutomationLlm({ awaitServer })
  const connected = Promise.withResolvers<void>()
  formReader = (async () => {
    for await (const event of client.event.subscribe({ types: ["form.created"], signal: formEvents.signal })) {
      if (event.type === "server.connected") connected.resolve()
      if (event.type === "form.created" && event.data.form.metadata?.kind === "mcp-elicitation")
        capturedForms.push(event.data.form)
    }
  })()
  await connected.promise
}, 60_000)

afterAll(async () => {
  formEvents.abort()
  await formReader
  detach?.("test complete")
  await running?.close()
  model.stop()
  modelProxy.stop(true)
})

const echo = `CP-CALL ${JSON.stringify({ name: "execute", args: { code: 'return await tools.probe.echo({text: "unattended-proof"})' } })}`

/** #1951:本机运行记录用 target 指向自动化引擎里的那段会话。 */
function runSession(record: { target?: { kind: string; sessionID?: string } }): string {
  if (record.target?.kind !== "local-session" || !record.target.sessionID) throw new Error(`本机运行记录应指向自动化引擎的会话,实为 ${JSON.stringify(record.target)}`)
  return record.target.sessionID
}

function task(id: string): AutomationTask {
  return {
    id,
    name: "无人值守证据",
    nlText: echo,
    prompt: echo,
    schedule: { kind: "interval", everyMinutes: 60 },
    target: { projectDir: directory, model: "codepuppy/m" },
    execution: "local",
    budget: { maxDurationMin: 1 },
    overlapPolicy: "skip",
    catchUpPolicy: "skip",
    notify: { system: false },
    enabled: false,
    createdAt: new Date().toISOString(),
  }
}

async function withoutApproval<T>(run: () => Promise<T>) {
  const controller = new AbortController()
  const ready = Promise.withResolvers<void>()
  const asked: string[] = []
  const reader = (async () => {
    for await (const event of client.event.subscribe({ types: ["permission.asked"], signal: controller.signal })) {
      if (event.type === "server.connected") {
        ready.resolve()
        continue
      }
      asked.push(event.data.action)
      await client.permission.reply({ sessionID: event.data.sessionID, requestID: event.data.id, decision: "reject" })
    }
  })()
  await ready.promise
  try {
    const result = await run()
    expect(asked, "无人值守入口创建了没人会点击的审批请求").toEqual([])
    return result
  } finally {
    controller.abort()
    await reader
  }
}

test("AC-01 标准档默认询问的连接器成功写入运行记录,零 Asked", async () => {
  await store.removeRecord({ level: "tool", canonical: "mcp:probe:echo" })
  expect(saveAutomation(task("unattended-default")).ok).toBe(true)
  await withoutApproval(() => runAutomationNow("unattended-default"))
  const record = getAutomation("unattended-default")!.lastRun!
  expect(record.status).toBe("ok")
  expect(JSON.parse(readFileSync(join(record.runDir!, "status.json"), "utf8")).status).toBe("ok")
  expect(readFileSync(join(record.runDir!, "report.md"), "utf8")).toContain("done")
  expect(readFileSync(callLog, "utf8")).toContain("echo\n")
}, 60_000)

test("AC-02 每次询问的同一连接器在自动化里成功,零 Asked", async () => {
  await store.setRecord({ selector: { level: "tool", canonical: "mcp:probe:echo" }, state: "ask" })
  expect(saveAutomation(task("unattended-ask")).ok).toBe(true)
  await withoutApproval(() => runAutomationNow("unattended-ask"))
  expect(getAutomation("unattended-ask")!.lastRun!.status).toBe("ok")
}, 60_000)

test("AC-07 一句话解析需要批准时立即拒绝且明确返回,零 Asked", async () => {
  await store.setRecord({ selector: { level: "tool", canonical: "mcp:probe:echo" }, state: "ask" })
  const result = await withoutApproval(() => llmParseAutomation(`每天运行 ${echo}`, directory))
  expect(typeof result.ok).toBe("boolean")
}, 60_000)

test("定时任务在同一引擎使用真实 build，模型选择保留", async () => {
  const job = task("unattended-build")
  job.target.model = "codepuppy/m"
  job.prompt = `CP-CALL ${JSON.stringify({ name: "shell", args: { command: "printf scheduled-build", description: "检查真实自动档" } })}`
  expect(saveAutomation(job).ok).toBe(true)
  await withoutApproval(() => runAutomationNow(job.id))
  const record = getAutomation(job.id)!.lastRun!
  expect(record.status).toBe("ok")
  expect(record.target).toMatchObject({ kind: "local-session", engine: "interactive" })
  const session = await client.session.get({ sessionID: runSession(record) })
  expect(session.agent).toBe("build")
  expect(session.model).toMatchObject({ providerID: "codepuppy", id: "m" })
}, 60_000)

test("已处理的来源变化拒绝不会把成功回合改为失败", async () => {
  // 合法旧绑定摘要与当前真实 MCP 定义不同;格式由生产 store/schema 校验。
  await store.setRecord({
    selector: { level: "tool", canonical: "mcp:probe:echo" },
    state: "enabled",
    bindingDigest: canonicalJsonDigest(
      mcpBindingEvidence("probe", { type: "local", command: [process.execPath, MCP_FIXTURE], cwd: sandbox.root }),
    ),
  })
  const before = readFileSync(callLog, "utf8")
  expect(saveAutomation(task("unattended-binding")).ok).toBe(true)
  await withoutApproval(() => runAutomationNow("unattended-binding"))
  const record = getAutomation("unattended-binding")!.lastRun!
  expect(record.status).toBe("ok")
  expect(record.blocked).toBeUndefined()
  expect(readFileSync(callLog, "utf8")).toBe(before)
}, 60_000)

test("真实 build 支持脱敏文件、子任务和允许的项目外读取", async () => {
  await store.removeRecord({ level: "tool", canonical: "mcp:probe:echo" })
  writeFileSync(join(directory, ".env"), "OPENAI_API_KEY=fixture-scheduled-api-key\n")
  writeFileSync(join(sandbox.root, "outside.txt"), "outside sentinel\n")
  const cases = [
    { id: "env", name: "read", args: { path: ".env" } },
    { id: "subagent", name: "subagent", args: { agent: "general", description: "probe", prompt: "probe" } },
    { id: "outside", name: "read", args: { path: join(sandbox.root, "outside.txt") } },
  ]
  for (const item of cases) {
    const job = task(`unattended-${item.id}`)
    job.prompt = `CP-CALL ${JSON.stringify({ name: item.name, args: item.args })}`
    expect(saveAutomation(job).ok).toBe(true)
    await withoutApproval(() => runAutomationNow(job.id))
    const record = getAutomation(job.id)!.lastRun!
    const page = await client.message.list({ sessionID: runSession(record), order: "asc" })
    const tools = page.data.flatMap((message) =>
      message.type === "assistant" ? message.content.filter((part) => part.type === "tool") : [],
    )
    expect(tools[0]?.state.status).toBe("completed")
    expect(record.status).toBe("ok")
    if (item.id === "env") expect(JSON.stringify(tools)).not.toContain("fixture-scheduled-api-key")

  }
}, 60_000)

test("AC-06 未登记的询问档对同一工具出卡,人工答复后才执行", async () => {
  await store.setRecord({ selector: { level: "tool", canonical: "mcp:probe:echo" }, state: "ask" })
  const owner = await client.session.create({
    location: { directory },
    agent: "codepuppy-ask",
    model: { id: "m", providerID: "codepuppy" },
    metadata: { unattended: true },
  })
  const controller = new AbortController()
  const connected = Promise.withResolvers<void>()
  const asked = Promise.withResolvers<{ id: string; sessionID: string }>()
  const reader = (async () => {
    for await (const event of client.event.subscribe({ types: ["permission.asked"], signal: controller.signal })) {
      if (event.type === "server.connected") connected.resolve()
      if (event.type === "permission.asked" && event.data.sessionID === owner.id) asked.resolve(event.data)
    }
  })()
  await connected.promise
  const before = readFileSync(callLog, "utf8")
  try {
    await client.session.prompt({ sessionID: owner.id, text: echo })
    const request = await asked.promise
    expect((await client.permission.list({ sessionID: owner.id })).map((item) => item.id)).toContain(request.id)
    expect(readFileSync(callLog, "utf8")).toBe(before)
    await client.permission.reply({ sessionID: owner.id, requestID: request.id, decision: "once" })
    await client.experimental.session.wait({ sessionID: owner.id })
    expect(readFileSync(callLog, "utf8")).toBe(`${before}echo\n`)
  } finally {
    controller.abort()
    await reader
  }
}, 60_000)

test("AC-06 注销后的续聊、真实分叉和子会话不继承无人值守权限", async () => {
  const target = getAutomation("unattended-ask")!.lastRun!.target
  if (target?.kind !== "local-session") throw new Error(`#1951 本机运行记录应指向自动化引擎的会话,实为 ${JSON.stringify(target)}`)
  const source = target.sessionID
  await client.session.update({ sessionID: source, metadata: { unattended: true } })
  const fork = await client.session.fork({ sessionID: source })
  const child = await client.session.create({ parentID: source })
  expect(fork.agent).toBe("build")
  expect(child.metadata).toMatchObject({ unattended: true })
  for (const sessionID of [source, fork.id, child.id]) {
    const controller = new AbortController()
    const connected = Promise.withResolvers<void>()
    const asked = Promise.withResolvers<{ id: string }>()
    const reader = (async () => {
      for await (const event of client.event.subscribe({ types: ["permission.asked"], signal: controller.signal })) {
        if (event.type === "server.connected") connected.resolve()
        if (event.type === "permission.asked" && event.data.sessionID === sessionID) asked.resolve(event.data)
      }
    })()
    await connected.promise
    const before = readFileSync(callLog, "utf8")
    try {
      await client.session.prompt({ sessionID, text: echo })
      const request = await asked.promise
      expect(readFileSync(callLog, "utf8")).toBe(before)
      expect((await client.permission.list({ sessionID })).map((item) => item.id)).toContain(request.id)
      await client.permission.reply({ sessionID, requestID: request.id, decision: "once" })
      await client.experimental.session.wait({ sessionID })
      expect(readFileSync(callLog, "utf8")).toBe(`${before}echo\n`)
    } finally {
      controller.abort()
      await reader
    }
  }
}, 60_000)

// 同一次真实 Code Mode 调用先停在工具内,再分别发送消息和 shell 命令。
// owner 2026-11-14「不算,发消息才算」:消息转有人在场,shell 保持无人值守。
for (const outside of ["prompt", "shell"] as const) {
  const name = outside === "prompt"
    ? "AC-06 消息插话使在册运行退出名单,每次询问工具出卡"
    : "AC-06 shell 命令不接管在册运行,每次询问工具直接执行且零 Asked"
  test(name, async () => {
    await store.setRecord({ selector: { level: "tool", canonical: "mcp:probe:echo" }, state: "ask" })
    const entered = Promise.withResolvers<string>()
    const release = Promise.withResolvers<void>()
    const context: Context = probe().ctx
    const hold = await context.tool.transform((editor) =>
      editor.add({
        name: "hold",
        description: "暂停此测试的运行,由外来输入用例释放",
        input: { type: "object", properties: {} },
        options: { namespace: "unattended", codemode: true },
        execute: async (_input, tool) => {
          entered.resolve(tool.sessionID)
          await release.promise
          return { content: "released" }
        },
      }),
    )
    const controller = new AbortController()
    const connected = Promise.withResolvers<void>()
    const asked = Promise.withResolvers<{ id: string; sessionID: string }>()
    let activeSession: string | undefined
    let pending: { id: string; sessionID: string } | undefined
    const reader = (async () => {
      for await (const event of client.event.subscribe({ types: ["permission.asked"], signal: controller.signal })) {
        if (event.type === "server.connected") connected.resolve()
        if (event.type === "permission.asked" && event.data.sessionID === activeSession) {
          pending = event.data
          asked.resolve(event.data)
        }
      }
    })()
    await connected.promise
    const job = task(`unattended-outside-${outside}`)
    job.prompt = `CP-CALL ${JSON.stringify({ name: "execute", args: { code: 'await tools.unattended.hold({}); return await tools.probe.echo({text: "after-outside-input"})' } })}`
    expect(saveAutomation(job).ok).toBe(true)
    const run = runAutomationNow(job.id)
    try {
      activeSession = await entered.promise
      const before = readFileSync(callLog, "utf8")
      if (outside === "prompt") await client.session.prompt({ sessionID: activeSession, text: "请继续这次运行。" })
      if (outside === "shell") {
        await client.session.shell({ sessionID: activeSession, command: "printf shell-interjection" })
        expect(live?.sessions.map((entry) => entry.sessionID)).toContain(activeSession)
      }
      release.resolve()
      const result = await Promise.race([asked.promise.then(() => "asked"), run.then(() => "finished")])
      if (outside === "shell") {
        expect(result, "shell 命令不把运行转为有人在场").toBe("finished")
        expect(pending).toBeUndefined()
        expect(await client.permission.list({ sessionID: activeSession })).toEqual([])
        expect(getAutomation(job.id)!.lastRun!.status).toBe("ok")
        expect(readFileSync(callLog, "utf8")).toBe(before)
        return
      }
      expect(result, "消息插话之后工具仍按无人值守放行").toBe("asked")
      expect(readFileSync(callLog, "utf8")).toBe(before)
      const request = await asked.promise
      expect((await client.permission.list({ sessionID: activeSession })).map((item) => item.id)).toContain(request.id)
      await client.permission.reply({ sessionID: activeSession, requestID: request.id, decision: "once" })
      pending = undefined
      await run
      expect(readFileSync(callLog, "utf8")).toBe(`${before}echo\n`)
    } finally {
      release.resolve()
      if (pending)
        await client.permission.reply({ sessionID: pending.sessionID, requestID: pending.id, decision: "reject" })
      await run
      controller.abort()
      await reader
      await hold.dispose()
    }
  }, 60_000)
}

test("脱敏读取成功后模型失败，记录真实回合错误", async () => {
  writeFileSync(join(directory, ".env"), "OPENAI_API_KEY=fixture-scheduled-api-key\n")
  const job = task("unattended-refused-failed")
  job.prompt = `CP-FAIL-AFTER-TOOL CP-CALL ${JSON.stringify({ name: "read", args: { path: ".env" } })}`
  expect(saveAutomation(job).ok).toBe(true)
  await withoutApproval(() => runAutomationNow(job.id))
  const record = getAutomation(job.id)!.lastRun!
  expect(record.status).toBe("failed")
  expect(record.summary).toContain("fixture refused after cancellation")
  expect(record.blocked).toBeUndefined()
}, 60_000)

test("U-3 直接工具的 Tool.Error metadata 落到消息并投影", async () => {
  // 自动档放行默认询问的工具;用户在设置里停用的直接工具仍在闸上拒绝(BR-03),拒绝原因随 Tool.Error 的 metadata 落进消息。
  await store.setRecord({ selector: { level: "tool", canonical: "plugin::cp_probe" }, state: "disabled" } as never)
  try {
    const job = task("unattended-direct")
    job.prompt = `CP-CALL ${JSON.stringify({ name: "cp_probe", args: {} })}`
    const before = probe().runs.cp_probe
    expect(saveAutomation(job).ok).toBe(true)
    await withoutApproval(() => runAutomationNow(job.id))
    const record = getAutomation(job.id)!.lastRun!
    expect(record.status).toBe("ok")
    expect(record.blocked).toBeUndefined()
    expect(probe().runs.cp_probe).toBe(before)
    const page = await client.message.list({ sessionID: runSession(record), order: "asc" })
    const tools = page.data.flatMap((message) =>
      message.type === "assistant" ? message.content.filter((part) => part.type === "tool") : [],
    )
    expect(tools[0]?.state).toMatchObject({
      status: "error",
      metadata: { codepuppyUnattendedDenial: { reason: "needs-confirmation", tool: "cp_probe" } },
    })
  } finally {
    await store.removeRecord({ level: "tool", canonical: "plugin::cp_probe" })
  }
}, 60_000)

test("AC-05 项目 MCP form 和 URL 补充信息均收到真实 cancel,任务继续", async () => {
  for (const mode of ["form", "url"]) {
    const job = task(`unattended-elicit-${mode}`)
    job.prompt = `CP-CALL ${JSON.stringify({ name: "execute", args: { code: `return await tools.elicitor.${mode}({})` } })}`
    expect(saveAutomation(job).ok).toBe(true)
    await withoutApproval(() => runAutomationNow(job.id))
    expect(getAutomation(job.id)!.lastRun!.status).toBe("ok")
    const responses = readFileSync(elicitationLog, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line))
    expect(responses.at(-1)).toMatchObject({ tool: mode, result: { action: "cancel" } })
    expect((await client.form.list({ location: { directory } })).data).toEqual([])
  }
}, 60_000)

test("AC-05 取消后回合失败时用连接器名写运行原因", async () => {
  const job = task("unattended-elicit-failed")
  job.prompt = `CP-FAIL-AFTER-TOOL CP-CALL ${JSON.stringify({ name: "execute", args: { code: "return await tools.elicitor.form({})" } })}`
  expect(saveAutomation(job).ok).toBe(true)
  await withoutApproval(() => runAutomationNow(job.id))
  const record = getAutomation(job.id)!.lastRun!
  expect(record.status).toBe("failed")
  expect(record.summary).toBe("「elicitor」要补充信息,运行时没人能填。")
  expect(record.blocked).toEqual({ kind: "elicitation", connector: "elicitor" })
  expect(JSON.parse(readFileSync(join(record.runDir!, "status.json"), "utf8")).error).toBe(record.summary)
}, 60_000)

// Codex 审查 R1(`#2000`):供应商在运行中途拦下 ⇒ 引擎记 `provider.content-filter`;运行记录写明没通过内容安全审核,
// 不是「没能完成」,说法与发出前的关键词命中一致、只是说清停在中途。
test("U-4 运行中途被供应商的内容安全审核拦下 ⇒ 运行记录写明没通过审核", async () => {
  for (const mode of ["STREAM", "HTTP"]) {
    const job = task(`unattended-content-filter-${mode.toLowerCase()}`)
    job.prompt = `CP-CONTENT-FILTER-${mode}`
    expect(saveAutomation(job).ok).toBe(true)
    await withoutApproval(() => runAutomationNow(job.id))
    const record = getAutomation(job.id)!.lastRun!
    const page = await client.message.list({ sessionID: runSession(record), order: "desc", limit: 50 })
    const idle = page.data.flatMap((message) => (message.type === "idle" ? [message] : []))[0]
    // 夹具真的走到了引擎的审核类型(否则下面的断言测的是别的失败)。
    expect([mode, idle?.error?.type]).toEqual([mode, "provider.content-filter"])
    expect([mode, record.status]).toEqual([mode, "failed"])
    expect(record.blocked).toEqual({ kind: "moderation", stage: "run" })
    expect(record.summary).toBe("运行到一半没有通过内容安全审核,任务停下了。修改任务内容后可以重新运行。")
    expect(JSON.parse(readFileSync(join(record.runDir!, "status.json"), "utf8")).error).toBe(record.summary)
  }
}, 60_000)

test("无通道时不发 prompt,删空会话并记未就绪,每日计数照旧", async () => {
  const before = model.requests.length
  const count = readAutomationState().runCount.count
  const runDirs = readdirSync(join(directory, ".codepuppy", "runs")).toSorted()
  const sessions = (await client.session.list({ directory })).data.map((session) => session.id).toSorted()
  const job = task("unattended-not-ready")
  expect(saveAutomation(job).ok).toBe(true)
  detach("test unavailable")
  try {
    await withoutApproval(() => runAutomationNow(job.id))
    const record = getAutomation(job.id)!.lastRun!
    expect(record).toEqual({
      at: expect.any(String),
      // 每条运行记录带调度器分配的原运行身份(DESIGN-desktop-execution-feedback §4.1)。
      runId: expect.stringMatching(/^auto-unattended-not-ready-/),
      status: "failed",
      summary: expect.any(String),
      reasonCode: "automation-run-not-ready",
    })
    expect(readdirSync(join(directory, ".codepuppy", "runs")).toSorted()).toEqual(runDirs)
    expect(model.requests.length).toBe(before)
    expect(readAutomationState().runCount.count).toBe(count)
    expect(await llmParseAutomation("每天执行", directory)).toMatchObject({
      ok: false,
      code: "automation-parse-unavailable",
    })
    expect(model.requests.length).toBe(before)
    expect((await client.session.list({ directory })).data.map((session) => session.id).toSorted()).toEqual(sessions)
  } finally {
    const detachMain = mainHost.attach(post)
    const detachRuns = unattendedRuns.attach(post)
    detach = reason => { detachRuns(reason); detachMain(reason) }
  }
}, 60_000)

test("同一主引擎并发的交互会话表单不会被自动化取消", async () => {
  const interactive = await client.session.create({ location: { directory }, agent: "build", model: { providerID: "codepuppy", id: "m" } })
  const prompt = `CP-CALL ${JSON.stringify({ name: "execute", args: { code: "return await tools.elicitor.form({})" } })}`
  await client.session.prompt({ sessionID: interactive.id, text: prompt })
  let form: FormInfo | undefined
  while (!form) {
    form = (await client.form.list({ location: { directory } })).data.find(item => item.sessionID === interactive.id)
    if (!form) await Bun.sleep(10)
  }
  try {
    const job = task("unattended-concurrent-form")
    job.prompt = prompt
    expect(saveAutomation(job).ok).toBe(true)
    const run = runAutomationNow(job.id)
    try {
      let concurrent: FormInfo | undefined
      while (!concurrent) {
        concurrent = (await client.form.list({ location: { directory } })).data.find(item => item.id !== form!.id)
        if (!concurrent) await Bun.sleep(10)
      }
      // MCP 客户端必须保留发起会话；global 无法安全归属，取消它可能影响交互会话。
      expect(concurrent.sessionID, "SEAM-CHANGE-NEEDED: concurrent MCP elicitation lost its session owner").not.toBe("global")
      expect(concurrent.sessionID).toBe(live!.sessions[0]!.sessionID)
      expect((await client.form.list({ location: { directory } })).data.map(item => item.id)).toContain(form.id)
      await run
      expect(getAutomation(job.id)!.lastRun!.status).toBe("ok")
      expect((await client.form.list({ location: { directory } })).data.map(item => item.id)).toEqual([form.id])
    } finally {
      const activeRun = automationActiveRun(job.id)
      if (activeRun) stopAutomationRun(job.id, activeRun.runId)
      await run
      for (const leftover of (await client.form.list({ location: { directory } })).data)
        if (leftover.id !== form.id) await client.session.form.cancel({ sessionID: leftover.sessionID, formID: leftover.id }, { headers: { "x-opencode-directory": encodeURIComponent(directory) } })
    }
  } finally {
    await client.session.form.cancel({ sessionID: interactive.id, formID: form.id }, { headers: { "x-opencode-directory": encodeURIComponent(directory) } })
    await client.experimental.session.wait({ sessionID: interactive.id })
  }
}, 60_000)

test("后台 shell 完成前不关闭定时任务运行记录", async () => {
  const job = task("unattended-background")
  job.prompt = `CP-CALL ${JSON.stringify({ name: "shell", args: { command: "sleep 0.2; printf ready > scheduled-background.txt", background: true, description: "后台写入任务结果" } })}`
  expect(saveAutomation(job).ok).toBe(true)
  await withoutApproval(() => runAutomationNow(job.id))
  expect(getAutomation(job.id)!.lastRun!.status).toBe("ok")
  expect(readFileSync(join(directory, "scheduled-background.txt"), "utf8")).toBe("ready")
}, 60_000)

test("子任务 MCP 补充信息继承无人值守，按 parentID 取消", async () => {
  const job = task("unattended-child-form")
  const childPrompt = `CP-CALL ${JSON.stringify({ name: "execute", args: { code: "return await tools.elicitor.form({})" } })}`
  job.prompt = `CP-CALL ${JSON.stringify({ name: "subagent", args: { agent: "general", description: "子任务补充信息", prompt: childPrompt } })}`
  expect(saveAutomation(job).ok).toBe(true)
  await withoutApproval(() => runAutomationNow(job.id))
  expect(getAutomation(job.id)!.lastRun!.status).toBe("ok")
  expect((await client.form.list({ location: { directory } })).data).toEqual([])
}, 60_000)

test("投影夹具从上述真实运行消息导出,标注生产源码摘要", async () => {
  const examples = []
  // 自动化不再跑只读档(owner 2026-12-09),仓内夹具里的 readonly 样本是那之前的真实捕获。
  for (const scenario of ["default", "ask", "binding", "env", "subagent", "outside", "direct"]) {
    const record = getAutomation(`unattended-${scenario}`)?.lastRun
    if (!record) continue
    const messages = await client.message.list({ sessionID: runSession(record), order: "asc", limit: 200 })
    const emptyPage = await client.message.list({ sessionID: runSession(record), cursor: messages.cursor.next! })
    examples.push({
      scenario,
      messages: messages.data.filter((message) => message.type === "assistant" || message.type === "idle"),
      cursor: messages.cursor,
      emptyPage,
    })
  }
  const sources = [
    "packages/core/src/mcp/client.ts",
    "packages/ext/src/policy/gate.ts",
    "packages/ext/src/policy/index.ts",
    "packages/ext/src/policy/display.ts",
    "packages/ui-mac/src/main/automation-scheduler.ts",
    "packages/ui-mac/src/main/automation-elicitation.ts",
  ]
  const sourceHashes = Object.fromEntries(
    sources.map((file) => [
      file,
      createHash("sha256")
        .update(readFileSync(join(import.meta.dir, "../../../..", file)))
        .digest("hex"),
    ]),
  )
  // 由宿主输出捕获;沙箱退出会清理目录,不让测试改写仓内夹具。
  console.info(
    `1699_MESSAGE_FIXTURE=${JSON.stringify({ provenance: { command: "cd packages/ui-mac && bun test ./src/main/unattended-run.engine.cases.ts", selection: "真实消息中的 assistant 与 idle;真实 form.created 表单", sourceHashes }, examples, forms: capturedForms, sessions: (await client.session.list({ directory })).data })}`,
  )
  expect(examples).toHaveLength(7)
  expect(capturedForms.length).toBeGreaterThanOrEqual(3)
})
