// DESIGN-desktop-execution-feedback §4.6 RUN 观测:本机自动化运行的每次 SDK 调用按同一个 runId 关联。
// 只记 runId、路由、起止、响应头是否已到、归类原因与枚举结论;不记提示正文、路径、响应体或错误消息。
import { AsyncLocalStorage } from "node:async_hooks"
import type { AutomationTurnResult, probeStagedInput } from "./engine-session-turn"
import { getLogger } from "./logging"

export type RunRoute =
  | "session.create"
  | "session.prompt"
  | "session.inbox.update"
  | "session.inbox.cancel"
  | "session.inbox.probe"
  | "session.wait"
  | "session.job.list"
  | "cloud.runs"
  | "session.messages"
  | "session.interrupt"

/** 归类原因:引擎声明过的错误体取错误类名;客户端错误按原因;中止单独记。 */
export function runStepCause(error: unknown): string {
  if (error && typeof error === "object") {
    const { _tag, name, reason } = error as { _tag?: unknown; name?: unknown; reason?: unknown }
    if (typeof _tag === "string") return _tag
    if (name === "ClientError" && typeof reason === "string") return `ClientError.${reason}`
    if (name === "AbortError" || name === "TimeoutError") return name
  }
  return "unknown"
}

/** 一次 RUN 步骤里是否拿到过响应头:由 {@link observedFetch} 在请求边界记下,不从错误类型推断(读正文断开同样抛 Transport)。 */
const steps = new AsyncLocalStorage<{ headers: boolean }>()

/** 自动化运行打引擎用的 fetch:响应头一到,就记到当前 RUN 步骤上。 */
export const observedFetch = ((input: Parameters<typeof fetch>[0], init?: Parameters<typeof fetch>[1]) =>
  fetch(input, init).then((response) => {
    const step = steps.getStore()
    if (step) step.headers = true
    return response
  })) as typeof fetch

/** 失败但应答已经回来:声明过的错误体、状态码 / 内容类型 / 格式不对(这些都在拿到响应之后才判得出)。 */
const answered = (error: unknown) => {
  const { _tag, name, reason } = (error ?? {}) as { _tag?: unknown; name?: unknown; reason?: unknown }
  return typeof _tag === "string" || (name === "ClientError" && typeof reason === "string" && reason !== "Transport")
}

/** `fields`:这一次请求所处的阶段等枚举事实(例如等待回合的第几轮、在等回合还是后台作业)。 */
export async function runStep<T>(runId: string, route: RunRoute, call: () => Promise<T>, outcome?: (value: T) => string, fields?: Record<string, string | number>): Promise<T> {
  const startedAt = Date.now()
  const step = { headers: false }
  try {
    const value = await steps.run(step, call)
    getLogger().log("automation: run step", { runId, route, ...fields, startedAt, ms: Date.now() - startedAt, headers: "arrived", outcome: outcome?.(value) ?? "ok" })
    return value
  } catch (error) {
    const headers = step.headers || answered(error) ? "arrived" : "none"
    getLogger().log("automation: run step", { runId, route, ...fields, startedAt, ms: Date.now() - startedAt, headers, cause: runStepCause(error), outcome: "error" })
    throw error
  }
}

export const probeOutcome = (state: Awaited<ReturnType<typeof probeStagedInput>>) => (state.kind === "pending" ? `pending:${state.delivery}` : state.kind)
export const resultOutcome = (result: AutomationTurnResult) => (result.settled ? `settled:${result.outcome}` : "unsettled")
