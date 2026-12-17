import { scheduler } from "node:timers/promises"
// `#1667`(#1662 L5,清点表 S6 / S9):main 的两个自动化入口(定时任务执行 automation-scheduler.ts、一句话解析
// automation-llm.ts)在 v1 用 `session.prompt` —— 那是同步的:等整轮跑完,把最后一条助手消息带回来。
// OpenCode 2 拆成三步:`POST /api/session/:id/prompt` 只「收下输入并排进执行」(`packages/core/src/session/session.ts` 的
// prompt 在返回前 `execution.wake`);`POST /api/experimental/session/:id/wait` 等这一轮跑到空闲;回复从消息列表里读。
// 这一轮的结局在最新那条 `idle` 消息上(`succeeded` / `failed` / `interrupted`,失败带 `error`)。
// 前提:会话是调用方刚建的(两个入口都是),所以「最新的 idle / assistant」就是这一轮的。
import { parseFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { AUTOMATION_RUN_METADATA_KEY } from "../shared/automation-types"
import type { EngineClient } from "./engine-client"

type Content = { type: string; text?: string }
type Listed = { type: string; outcome?: string; error?: { type?: string; message?: string }; content?: Content[] }

/** 这一轮没有成功结束;`errorType` 是引擎记在 `idle` 上的结构类型(如 `provider.content-filter`),调用方据它分原因。 */
export class EngineTurnError extends Error {
  constructor(
    message: string,
    readonly errorType: string | undefined,
  ) {
    super(message)
    this.name = "EngineTurnError"
  }
}

/** 一次本机运行的原输入:哪段会话、哪条输入 ID(暂存、唤起、撤回、精确读取都指向它)。 */
export type StagedInputRef = { sessionID: string; promptID: string }

const tagOf = (error: unknown) => (error && typeof error === "object" ? (error as { _tag?: unknown })._tag : undefined)

/**
 * 暂存原输入:引擎持久收下、不唤起执行(`queue` + `resume:false`,DESIGN §4.1 受理与启动边界)。只发一次;
 * 正常返回即受理凭据,抛错 = 回执中断,受理与否要靠 {@link probeStagedInput} 读。
 */
export async function stageAutomationInput(client: EngineClient, input: StagedInputRef & { text: string; runId: string }, signal: AbortSignal | undefined): Promise<void> {
  await client.session.prompt(
    { sessionID: input.sessionID, id: input.promptID, text: input.text, delivery: "queue", resume: false, metadata: { [AUTOMATION_RUN_METADATA_KEY]: input.runId } },
    { signal },
  )
}

/**
 * 唤起已暂存的同一条输入(queue → steer)。引擎只改仍在等待的那一行;该行已撤回、已送达或不存在时回冲突,
 * 不会重建 —— 返回 `not-pending`,结局交给精确读取。
 */
export async function activateStagedInput(client: EngineClient, ref: StagedInputRef, signal: AbortSignal | undefined): Promise<"activated" | "not-pending"> {
  try {
    await client.session.inbox.update({ sessionID: ref.sessionID, inboxID: ref.promptID, delivery: "steer" }, { signal })
    return "activated"
  } catch (error) {
    if (tagOf(error) === "ConflictError") return "not-pending"
    throw error
  }
}

/** 撤回原输入。204 既可能是撤回成功,也可能是它已送达或本就不在 —— 不凭状态码放槽,结局靠 {@link probeStagedInput}。 */
export async function cancelStagedInput(client: EngineClient, ref: StagedInputRef, signal: AbortSignal | undefined): Promise<void> {
  try {
    await client.session.inbox.cancel({ sessionID: ref.sessionID, inboxID: ref.promptID }, { signal })
  } catch (error) {
    if (tagOf(error) !== "SessionNotFoundError") throw error
  }
}

/** 原输入此刻在哪:已送达成消息 / 仍在等待(带档位) / 都不在(会话已删也算不在)。读不到(断连等)直接抛。 */
export type StagedInputState = { kind: "delivered" } | { kind: "pending"; delivery: "queue" | "steer" } | { kind: "absent" }

export async function probeStagedInput(client: EngineClient, ref: StagedInputRef, signal: AbortSignal | undefined): Promise<StagedInputState> {
  const delivered = async () => {
    try {
      await client.session.message.get({ sessionID: ref.sessionID, messageID: ref.promptID }, { signal })
      return true
    } catch (error) {
      const tag = tagOf(error)
      if (tag === "MessageNotFoundError" || tag === "SessionNotFoundError") return false
      throw error
    }
  }
  if (await delivered()) return { kind: "delivered" }
  let inbox: Awaited<ReturnType<EngineClient["session"]["inbox"]["list"]>>
  try {
    inbox = await client.session.inbox.list({ sessionID: ref.sessionID }, { signal })
  } catch (error) {
    if (tagOf(error) === "SessionNotFoundError") return { kind: "absent" }
    throw error
  }
  const item = inbox.find((entry) => entry.id === ref.promptID)
  if (item) return { kind: "pending", delivery: item.delivery }
  // 读消息与读收件箱之间可能刚好送达:再读一次消息,避免把已送达误判成不在。
  return (await delivered()) ? { kind: "delivered" } : { kind: "absent" }
}

/** 等待回合时的一次请求:路由、在等回合还是后台作业、第几轮等待。调用方据此逐请求记录(DESIGN §4.6 RUN 观测)。 */
export type TurnWaitStep = <T>(route: "session.wait" | "cloud.runs" | "session.job.list", stage: "wait" | "background", pass: number, call: () => Promise<T>) => Promise<T>

/** 等这次运行的回合跑到空闲(含后台作业与云任务回流后的续轮)。每个请求经 `step` 发出。 */
export async function waitAutomationTurn(
  client: EngineClient,
  sessionID: string,
  signal: AbortSignal | undefined,
  waitCloudRuns: (sessionID: string, signal?: AbortSignal) => Promise<boolean>,
  step: TurnWaitStep = (_route, _stage, _pass, call) => call(),
): Promise<void> {
  let pass = 0
  while (true) {
    pass++
    await step("session.wait", "wait", pass, () => client.experimental.session.wait({ sessionID }, { signal }))
    const cloudPending = await step("cloud.runs", "background", pass, () => waitCloudRuns(sessionID, signal))
    const jobs = await step("session.job.list", "background", pass, () => client.experimental.job.list({ sessionID, status: "running", descendants: true }, { signal }))
    if (!jobs.length && !cloudPending) break
    await scheduler.wait(100, { signal })
  }
  // 云任务回流可能刚刚提交了下一轮;再等受理后的轮次完成。
  await step("session.wait", "wait", pass + 1, () => client.experimental.session.wait({ sessionID }, { signal }))
}

/** 原输入之后的回合结局:`settled: false` = 原输入之后还没有空闲结算(还没跑完,或引擎在半途退出)。 */
export type AutomationTurnResult =
  | { settled: true; outcome: string; reply: string; reason?: string; errorType?: string }
  | { settled: false }

/**
 * 人工输入:用户发的消息(引擎合成的「继续」不算);下一条人工输入开始的是后续回合。会话里跑的 shell 命令不接管在册运行
 * (无人值守 AC-06),也不切原回合。
 */
const humanInput = (message: Listed & { metadata?: Record<string, unknown> }) => message.type === "user" && message.metadata?.codepuppyContinue !== true

/** 从新到旧翻页找原输入;返回比它新、且在下一条人工输入之前的那段(新在前)。原输入不在会话里 ⇒ undefined。读不到直接抛。 */
async function originalTurnDesc(client: EngineClient, ref: StagedInputRef, signal: AbortSignal | undefined): Promise<Listed[] | undefined> {
  const newer: Array<Listed & { id?: string }> = []
  let cursor: string | undefined
  for (;;) {
    const page = (await client.message.list(cursor ? { sessionID: ref.sessionID, limit: 50, cursor } : { sessionID: ref.sessionID, order: "desc", limit: 50 }, { signal })) as {
      data: Array<Listed & { id?: string }>
      cursor?: { next?: string }
    }
    const at = page.data.findIndex((message) => message.id === ref.promptID)
    if (at >= 0) {
      newer.push(...page.data.slice(0, at))
      break
    }
    newer.push(...page.data)
    cursor = page.cursor?.next
    if (!cursor || page.data.length === 0) return undefined
  }
  // 新在前:离原输入最近的那条人工输入之后(更旧的一侧)才是这次运行的回合;合成的回流不切断它。
  const human = newer.findLastIndex(humanInput)
  return human < 0 ? newer : newer.slice(human + 1)
}

/**
 * 精确读原输入之后的结局(DESIGN-desktop-execution-feedback §4.2):只看原输入到下一条人工输入之间,用户后来在原会话里追问的
 * 那一轮不算这次运行。原回合里还没有空闲结算 ⇒ `settled: false`。原输入不在消息里(编辑重发移走了它,或还没送达)同样
 * `settled: false` —— 记录保持待确认,不拿最新一页(那可能是人工回合)冒充这次运行的结局。读不到直接抛。
 */
export async function readAutomationTurnResult(client: EngineClient, ref: StagedInputRef, signal: AbortSignal | undefined): Promise<AutomationTurnResult> {
  const messages = await originalTurnDesc(client, ref, signal)
  if (!messages) return { settled: false }
  const idle = messages.find((message) => message.type === "idle")
  if (!idle) return { settled: false }
  const reason = idle.error?.message ? (parseFailureCode(idle.error.message)?.text ?? idle.error.message) : undefined
  return {
    settled: true,
    outcome: idle.outcome ?? "unknown",
    reply: replyText(messages.find((message) => message.type === "assistant")),
    ...(reason ? { reason } : {}),
    ...(idle.error?.type ? { errorType: idle.error.type } : {}),
  }
}

function replyText(message: Listed | undefined): string {
  return (message?.content ?? [])
    .filter((item) => item.type === "text" && typeof item.text === "string")
    .map((item) => item.text)
    .join("\n\n")
    .trim()
}

/** 发一条用户输入、等这一轮跑完,返回最后一条助手消息的文字;这一轮没有成功结束就抛(原因来自引擎)。 */
export async function promptAndWait(client: EngineClient, input: { sessionID: string; text: string; id?: string }, signal: AbortSignal | undefined, waitCloudRuns: (sessionID: string, signal?: AbortSignal) => Promise<boolean>): Promise<string> {
  await client.session.prompt({ sessionID: input.sessionID, text: input.text, ...(input.id === undefined ? {} : { id: input.id }) }, { signal })
  while (true) {
    await client.experimental.session.wait({ sessionID: input.sessionID }, { signal })
    const cloudPending = await waitCloudRuns(input.sessionID, signal)
    const jobs = await client.experimental.job.list({ sessionID: input.sessionID, status: "running", descendants: true }, { signal })
    if (!jobs.length && !cloudPending) break
    await scheduler.wait(100, { signal })
  }
  // 云任务回流可能刚刚提交了下一轮;再等受理后的轮次完成。
  await client.experimental.session.wait({ sessionID: input.sessionID }, { signal })
  const page = await client.message.list({ sessionID: input.sessionID, order: "desc", limit: 50 }, { signal })
  const messages = (page as { data: Listed[] }).data
  const idle = messages.find((message) => message.type === "idle")
  const reason = idle?.error?.message ? (parseFailureCode(idle.error.message)?.text ?? idle.error.message) : undefined
  if (idle?.outcome !== "succeeded")
    throw new EngineTurnError(`engine turn ${idle?.outcome ?? "did not finish"}${reason ? `: ${reason}` : ""}`, idle?.error?.type)
  const reply = messages.find((message) => message.type === "assistant")
  return (reply?.content ?? [])
    .filter((item) => item.type === "text" && typeof item.text === "string")
    .map((item) => item.text)
    .join("\n\n")
    .trim()
}
