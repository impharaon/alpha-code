// `#1667`(#1662 L5,清点表 S6 / S9):自动化两个入口在 OpenCode 2 上的「发一条、等跑完、拿回复」(engine-session-turn.ts),
// 对着沙箱里的真引擎 + 一个本机的 OpenAI 兼容模型桩判(模型桩回固定文字,慢 400ms —— 让「没等就读」读不到这一轮)。
//   · 成功:返回值就是模型桩说的那句话;
//   · 模型那边 400(不可重试;5xx 引擎会退避重试):抛错,原因里带引擎记下的失败(不是空回复冒充成功);
//   · 反向臂:prompt 之后不调 wait 直接读消息列表 ⇒ 读不到这一轮的回复(wait 这一步是必需的,不是装饰)。
// 客户端是生产的 engineClient(经 HTTP 打引擎监听的回环端口,带 Basic 口令)。
// 本文件由 engine-session-turn.test.ts 宿主起独立 `bun test` 子进程跑。HOME / XDG 全在临时沙箱里,绝不碰 owner 的数据目录。
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { assertEngineSandboxed, engineSandbox, engineSlot } from "../../../ext/test-fixtures/engine-sandbox"
import { buildEngineServerOptions } from "../../../ext/host/main/engine-server-options"
import { engineClient } from "./engine-client"
import {
  activateStagedInput,
  cancelStagedInput,
  probeStagedInput,
  promptAndWait,
  readAutomationTurnResult,
  stageAutomationInput,
} from "./engine-session-turn"
import { SessionMessage } from "@opencode/schema/session-message"
import { engineProjectTrust } from "../../../ext/host/main/engine-project-trust"

const sandbox = engineSandbox()
const PASSWORD = "cp-l5-turn"
const REPLY = "cp-l5 automation reply"
const model = { status: 200, delayMs: 400, calls: 0 }

const chunk = (delta: Record<string, unknown>, finish: string | null = null) =>
  `data: ${JSON.stringify({ id: "chatcmpl-cp-l5", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`

const llm = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request) {
    if (!request.url.endsWith("/v1/chat/completions")) return new Response("not found", { status: 404 })
    model.calls++
    await new Promise((resolve) => setTimeout(resolve, model.delayMs))
    if (model.status !== 200) return Response.json({ error: { message: "cp-l5 model stub refused", type: "server_error" } }, { status: model.status })
    const body = chunk({ role: "assistant", content: REPLY }) + chunk({}, "stop") + "data: [DONE]\n\n"
    return new Response(body, { headers: { "content-type": "text/event-stream" } })
  },
})

const engines: Array<{ close: () => Promise<void> }> = []
let client: ReturnType<typeof engineClient>
let projectDirectory = ""

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
  const { startEngine } = await import("../../../ext/engine/engine-embed")
  const slot = engineSlot(sandbox, "turn")
  projectDirectory = slot.projectDirectory
  const content = JSON.stringify({
    providers: {
      stub: { package: "aisdk:@ai-sdk/openai-compatible", settings: { baseURL: `http://127.0.0.1:${llm.port}/v1`, apiKey: "cp-l5-not-a-key" }, models: { m: { name: "m" } } },
    },
    model: "stub/m",
  })
  const engine = await startEngine(
    buildEngineServerOptions({
      hostname: "127.0.0.1",
      port: 0,
      password: PASSWORD,
      engineVersion: "test",
      databasePath: slot.databasePath,
      configDirectory: slot.configDirectory,
      config: { content },
      models: { fetch: false },
      filewatcher: false,
      platform: process.platform,
    }),
    { packageManagerEnvironment: {}, projectTrust: engineProjectTrust },
  )
  engines.push(engine)
  client = engineClient({ url: engine.url, username: "opencode", password: PASSWORD })
})

afterAll(async () => {
  for (const engine of engines.reverse()) await engine.close().catch(() => undefined)
  llm.stop(true)
})

const freshSession = async () => (await client.session.create({ location: { directory: projectDirectory }, title: "cp-l5 turn" })).id

describe("OpenCode 2 上的「发一条、等跑完、拿回复」", () => {
  test("成功:返回模型这一轮说的话", async () => {
    model.status = 200
    expect(await promptAndWait(client, { sessionID: await freshSession(), text: "hello" }, undefined, async () => false)).toBe(REPLY)
  }, 120_000)

  test("模型 400:抛错,原因来自引擎记下的失败", async () => {
    model.status = 400
    try {
      await expect(promptAndWait(client, { sessionID: await freshSession(), text: "hello" }, undefined, async () => false)).rejects.toThrow(/engine turn failed/)
    } finally {
      model.status = 200
    }
  }, 120_000)

  test("反向臂:prompt 之后不等就读 ⇒ 读不到这一轮的回复", async () => {
    const sessionID = await freshSession()
    await client.session.prompt({ sessionID, text: "hello" })
    const early = (await client.message.list({ sessionID, order: "desc", limit: 50 })) as { data: Array<{ type: string; content?: Array<{ type: string; text?: string }> }> }
    expect(early.data.some((message) => message.type === "assistant" && message.content?.some((item) => item.text === REPLY))).toBe(false)
    await client.experimental.session.wait({ sessionID })
  }, 120_000)
})

// DESIGN-desktop-execution-feedback §4.1:调度器停启判据所依赖的引擎事实,用生产的分步函数对真引擎逐条钉住。
describe("自动化原输入:暂存不执行、同项唤起、撤回与精确读取(§4.1 受理与启动边界)", () => {
  const staged = async () => {
    const ref = { sessionID: await freshSession(), promptID: SessionMessage.ID.create() }
    await stageAutomationInput(client, { ...ref, text: "hello", runId: "auto-cp-run" }, undefined)
    return ref
  }

  test("queue + resume:false 只暂存:模型不被调用,收件箱里是同 ID 的 queue 项,消息里还没有它", async () => {
    model.status = 200
    const calls = model.calls
    const ref = await staged()
    await Bun.sleep(600)
    expect(model.calls).toBe(calls)
    expect(await probeStagedInput(client, ref, undefined)).toEqual({ kind: "pending", delivery: "queue" })
    await cancelStagedInput(client, ref, undefined)
  }, 120_000)

  test("同项切 steer 才唤起:跑完后精确读到原输入之后的结局与回复;已送达的项再切档回冲突,不重建", async () => {
    model.status = 200
    const ref = await staged()
    expect(await activateStagedInput(client, ref, undefined)).toBe("activated")
    await client.experimental.session.wait({ sessionID: ref.sessionID })
    expect(await probeStagedInput(client, ref, undefined)).toEqual({ kind: "delivered" })
    expect(await readAutomationTurnResult(client, ref, undefined)).toMatchObject({ settled: true, outcome: "succeeded", reply: REPLY })
    expect(await activateStagedInput(client, ref, undefined)).toBe("not-pending")
    const messages = (await client.message.list({ sessionID: ref.sessionID, order: "asc" })).data
    expect(messages.filter((message) => message.type === "user").map((message) => (message as { metadata?: unknown }).metadata)).toEqual([{ codepuppyAutomationRunId: "auto-cp-run" }])
  }, 120_000)

  // R1 审计 #2:切档回执丢在生效之前时,原项仍是 queue —— 这时 wait 立刻回来、会话里没有任何结算,看着像「跑完了」;
  // 但迟到的 PATCH 一落到引擎就照常唤起它。所以 wait 返回空闲与 PATCH 回执都不能当作放槽依据,只能看确切读到的原项。
  test("切档没生效时 wait 立刻返回、没有结算,原项仍排在 queue;迟到的 PATCH 落地后照常唤起执行", async () => {
    model.status = 200
    const calls = model.calls
    const ref = await staged()
    await client.experimental.session.wait({ sessionID: ref.sessionID })
    expect(await probeStagedInput(client, ref, undefined)).toEqual({ kind: "pending", delivery: "queue" })
    expect(await readAutomationTurnResult(client, ref, undefined)).toEqual({ settled: false })
    expect(model.calls).toBe(calls)
    expect(await activateStagedInput(client, ref, undefined)).toBe("activated")
    await client.experimental.session.wait({ sessionID: ref.sessionID })
    expect(await probeStagedInput(client, ref, undefined)).toEqual({ kind: "delivered" })
    expect(model.calls).toBeGreaterThan(calls)
    expect(await readAutomationTurnResult(client, ref, undefined)).toMatchObject({ settled: true, outcome: "succeeded" })
  }, 120_000)

  // DESIGN §4.2 / R1 审计 #4:结局只从原输入到下一条人工输入之间读;原运行与人工回合结局相反,读错一段就记反。
  test("原输入在第一页之外:原运行成功、之后多轮人工追问且最后一轮失败 ⇒ 翻页读到原运行的成功,不是人工回合的失败", async () => {
    model.status = 200
    model.delayMs = 0
    try {
      const ref = await staged()
      expect(await activateStagedInput(client, ref, undefined)).toBe("activated")
      await client.experimental.session.wait({ sessionID: ref.sessionID })
      for (let i = 0; i < 20; i++) {
        await client.session.prompt({ sessionID: ref.sessionID, text: `再看一眼 ${i}` })
        await client.experimental.session.wait({ sessionID: ref.sessionID })
      }
      model.status = 400
      await client.session.prompt({ sessionID: ref.sessionID, text: "最后再改一下" })
      await client.experimental.session.wait({ sessionID: ref.sessionID })
      const newest = (await client.message.list({ sessionID: ref.sessionID, order: "desc", limit: 50 })).data as Array<{ id: string; type: string; outcome?: string }>
      expect(newest.some((message) => message.id === ref.promptID), "原输入应在第一页之外").toBe(false)
      expect(newest.find((message) => message.type === "idle")?.outcome).toBe("failed")
      expect(await readAutomationTurnResult(client, ref, undefined)).toMatchObject({ settled: true, outcome: "succeeded", reply: REPLY })
    } finally {
      model.status = 200
      model.delayMs = 400
    }
  }, 120_000)

  test("原输入被编辑重发移走(revert 到原输入再发):最新是失败的人工回合 ⇒ 待确认,不拿它结算原运行", async () => {
    model.status = 200
    model.delayMs = 0
    try {
      const ref = await staged()
      expect(await activateStagedInput(client, ref, undefined)).toBe("activated")
      await client.experimental.session.wait({ sessionID: ref.sessionID })
      expect(await readAutomationTurnResult(client, ref, undefined)).toMatchObject({ settled: true, outcome: "succeeded" })
      await client.session.revert.stage({ sessionID: ref.sessionID, messageID: ref.promptID })
      model.status = 400
      await client.session.prompt({ sessionID: ref.sessionID, text: "改过的输入" })
      await client.experimental.session.wait({ sessionID: ref.sessionID })
      const all = (await client.message.list({ sessionID: ref.sessionID, order: "desc", limit: 50 })).data as Array<{ id: string; type: string; outcome?: string }>
      expect(all.some((message) => message.id === ref.promptID), "编辑重发后原输入应已移走").toBe(false)
      expect(all.find((message) => message.type === "idle")?.outcome).toBe("failed")
      expect(await readAutomationTurnResult(client, ref, undefined)).toEqual({ settled: false })
    } finally {
      model.status = 200
      model.delayMs = 400
    }
  }, 120_000)

  test("唤起之前撤回:原输入不在了,迟到的 PATCH 回冲突、无可启动项,模型一次都没被调用", async () => {
    const calls = model.calls
    const ref = await staged()
    await cancelStagedInput(client, ref, undefined)
    expect(await probeStagedInput(client, ref, undefined)).toEqual({ kind: "absent" })
    expect(await activateStagedInput(client, ref, undefined)).toBe("not-pending")
    await Bun.sleep(600)
    expect(model.calls).toBe(calls)
  }, 120_000)

  test("已送达后的 DELETE 也回 204 ⇒ 精确读仍是已送达(不能凭 204 放槽);按原会话中断后结局不是成功", async () => {
    model.status = 200
    model.delayMs = 3_000
    try {
      const ref = await staged()
      expect(await activateStagedInput(client, ref, undefined)).toBe("activated")
      for (let i = 0; i < 1_500 && (await probeStagedInput(client, ref, undefined)).kind !== "delivered"; i++) await Bun.sleep(20)
      await cancelStagedInput(client, ref, undefined)
      expect(await probeStagedInput(client, ref, undefined)).toEqual({ kind: "delivered" })
      await client.session.interrupt({ sessionID: ref.sessionID })
      await client.experimental.session.wait({ sessionID: ref.sessionID })
      const result = await readAutomationTurnResult(client, ref, undefined)
      expect(result.settled && result.outcome).not.toBe("succeeded")
    } finally {
      model.delayMs = 400
    }
  }, 120_000)
})
