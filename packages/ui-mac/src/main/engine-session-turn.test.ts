// `#1667`(#1662 L5,清点表 S6 / S9):自动化入口在 OpenCode 2 上「发一条、等跑完、拿回复」。
// 宿主:真判据在 engine-session-turn.cases.ts(独立 `bun test` 子进程:沙箱真引擎 + 本机 OpenAI 兼容模型桩 + 生产 engineClient)。
import { expect, test } from "bun:test"
import { join } from "node:path"

test("prompt → wait → 读回复:成功拿到模型的话、失败抛出引擎的原因、不等就读不到;自动化原输入暂存不执行、切档没生效时空闲不算结算、同项唤起、跨页读原回合、原输入被编辑移走即待确认、撤回与精确读取(engine-session-turn.cases.ts,10 条)", () => {
  const result = Bun.spawnSync({
    cmd: [process.execPath, "test", "--timeout", "120000", join(import.meta.dir, "engine-session-turn.cases.ts")],
    cwd: join(import.meta.dir, "../.."),
    env: process.env,
  })
  const output = `${result.stdout.toString()}${result.stderr.toString()}`
  if (result.exitCode !== 0) throw new Error(output)
  expect(output.match(/(\d+) fail\b/)?.[1], output).toBe("0")
  expect(output.match(/(\d+) pass\b/)?.[1], output).toBe("10")
}, 300_000)

// I-05 契约 C(design upgrade-fewer-takeovers §4):引擎记下的失败原因可能带 Code Puppy 的登记码前缀
// (`[codepuppy:<code>] `,接管的 to-session-error.ts 经 withFailureCode 写进 message)。这里抛出的原因会原样进自动化运行记录的
// 失败摘要(automation-scheduler.ts),所以先经 parseFailureCode 去掉前缀。真引擎上造这个前缀要走 Transport 失败、按退避重试
// 一分多钟,不进门;idle 的形状取 engine-session-turn.cases.ts 的真引擎那条(type / outcome / error.message),前缀由生产函数生成。
test("引擎记下的失败带登记码前缀 ⇒ 抛出的原因是去掉前缀的原文(自动化失败摘要里不出现 [codepuppy:…]);没有前缀的原样", async () => {
  const { promptAndWait } = await import("./engine-session-turn")
  const { withFailureCode } = await import("@opencode/schema/codepuppy-net-failure")
  const clientWith = (message: string) =>
    ({
      session: { prompt: async () => ({}) },
      experimental: { session: { wait: async () => ({}) }, job: { list: async () => [] } },
      message: { list: async () => ({ data: [{ type: "idle", outcome: "failed", error: { type: "provider.transport", message } }] }) },
    }) as never
  const prefixed = await promptAndWait(clientWith(withFailureCode("tcp", "Unable to connect")), { sessionID: "ses_1", text: "go" }, undefined, async () => false).catch((error: Error) => error)
  expect((prefixed as Error).message).toBe("engine turn failed: Unable to connect")
  const plain = await promptAndWait(clientWith("cp-l5 model stub refused"), { sessionID: "ses_1", text: "go" }, undefined, async () => false).catch((error: Error) => error)
  expect((plain as Error).message).toBe("engine turn failed: cp-l5 model stub refused")
})

test("云任务交付与回流结束前不读取最终回复，结束后重新等待回合", async () => {
  const { promptAndWait } = await import("./engine-session-turn")
  const fixture = await import("./unattended-run.messages.fixture.json")
  // 原始捕获按 asc；生产请求最终回复时按 desc 读取。
  const messages = fixture.default.examples.find(item => item.scenario === "default")!.messages.toReversed()
  const entered = Promise.withResolvers<"cloud-pending">()
  const delivery = Promise.withResolvers<boolean>()
  let reads = 0
  let waits = 0
  let clouds = 0
  const client = {
    session: { prompt: async () => {} },
    experimental: { session: { wait: async () => { waits++ } }, job: { list: async () => [] } },
    message: { list: async () => { reads++; return { data: messages } } },
  }
  const turn = promptAndWait(client as never, { sessionID: "ses_cloud", text: "go" }, undefined, async () => {
    if (clouds++) return false
    entered.resolve("cloud-pending")
    return delivery.promise
  })
  try {
    expect(await Promise.race([entered.promise, turn.then(() => "returned")])).toBe("cloud-pending")
    expect(reads).toBe(0)
    delivery.resolve(true)
    expect(await turn).toBe("done")
    expect(waits).toBeGreaterThanOrEqual(2)
  } finally { delivery.resolve(false); await turn }
})

// SPEC-desktop-execution-feedback AC-03 / BR-03(DESIGN §4.2 第 1 条):读结果只看原输入到下一条人工输入之间。用户打开原会话追问后,
// 最新的空闲与回复属于那一轮,不能当成这次运行的结局;合成的「继续」不切断原回合;原输入在更早一页也能翻到。
test("读结果止于下一条人工输入:追问那一轮不算这次运行;合成的继续仍归原回合;翻页找到原输入", async () => {
  const { readAutomationTurnResult } = await import("./engine-session-turn")
  const newestFirst = [
    { id: "msg_i3", type: "idle", outcome: "failed", error: { type: "provider.x", message: "追问那一轮失败" } },
    { id: "msg_a3", type: "assistant", content: [{ type: "text", text: "追问的回复" }] },
    { id: "msg_human", type: "user", text: "再改一下" },
    { id: "msg_i2", type: "idle", outcome: "succeeded" },
    { id: "msg_a2", type: "assistant", content: [{ type: "text", text: "站会摘要已写好" }] },
    { id: "msg_continue", type: "user", text: "继续", metadata: { codepuppyContinue: true } },
    { id: "msg_i1", type: "idle", outcome: "succeeded" },
    { id: "msg_prompt", type: "user", text: "原输入" },
  ]
  const calls: unknown[] = []
  const client = {
    message: {
      list: async (args: { cursor?: string }) => {
        calls.push(args)
        // 两页:第二页才有原输入。
        return args.cursor ? { data: newestFirst.slice(4), cursor: {} } : { data: newestFirst.slice(0, 4), cursor: { next: "page-2" } }
      },
    },
  }
  expect(await readAutomationTurnResult(client as never, { sessionID: "ses", promptID: "msg_prompt" }, undefined)).toEqual({ settled: true, outcome: "succeeded", reply: "站会摘要已写好" })
  expect(calls).toHaveLength(2)
})

test("原输入已不在会话里(编辑重发移走):翻完所有页也找不到 ⇒ 待确认,不拿最新一页里人工回合的结局冒充这次运行", async () => {
  const { readAutomationTurnResult } = await import("./engine-session-turn")
  // 最新一页是人工回合:结算成功、带回复 —— 退回读最新一页就会把它记成原运行的「已完成」。
  const pages = [
    { data: [{ id: "msg_i9", type: "idle", outcome: "succeeded" }, { id: "msg_a9", type: "assistant", content: [{ type: "text", text: "人工回合的回复" }] }, { id: "msg_edit", type: "user", text: "改过的输入" }], cursor: { next: "page-2" } },
    { data: [{ id: "msg_i0", type: "idle", outcome: "failed" }], cursor: {} },
  ]
  const calls: Array<{ cursor?: string }> = []
  const client = { message: { list: async (args: { cursor?: string }) => (calls.push(args), args.cursor ? pages[1] : pages[0]) } }
  expect(await readAutomationTurnResult(client as never, { sessionID: "ses", promptID: "msg_prompt" }, undefined)).toEqual({ settled: false })
  expect(calls.map((call) => call.cursor ?? "first")).toEqual(["first", "page-2"])
})

test("会话里跑的 shell 命令不切原回合(无人值守 AC-06):它之后的回复与空闲仍是这次运行的结局", async () => {
  const { readAutomationTurnResult } = await import("./engine-session-turn")
  const newestFirst = [
    { id: "msg_i1", type: "idle", outcome: "succeeded" },
    { id: "msg_a1", type: "assistant", content: [{ type: "text", text: "已写好" }] },
    { id: "msg_sh", type: "shell", command: "printf shell-interjection", status: "completed" },
    { id: "msg_prompt", type: "user", text: "原输入" },
  ]
  const client = { message: { list: async () => ({ data: newestFirst, cursor: {} }) } }
  expect(await readAutomationTurnResult(client as never, { sessionID: "ses", promptID: "msg_prompt" }, undefined)).toEqual({ settled: true, outcome: "succeeded", reply: "已写好" })
})
