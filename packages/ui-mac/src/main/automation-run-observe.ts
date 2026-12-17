// DESIGN-desktop-execution-feedback §4.6 RUN 观测:本机自动化运行的每次 SDK 调用按同一个 runId 关联。
// 只记 runId、路由、起止、应答是否已到、归类原因与枚举结论;不记提示正文、路径、响应体或错误消息。
import type { AutomationTurnResult, probeStagedInput } from "./engine-session-turn"
import { getLogger } from "./logging"

export type RunRoute =
  | "session.create"
  | "session.prompt"
  | "session.inbox.update"
  | "session.inbox.cancel"
  | "session.inbox.probe"
  | "session.wait"
  | "session.messages"
  | "session.interrupt"

/** 应答到没到、归类原因:引擎声明过的错误体 = 应答已到,原因取错误类名;客户端错误按原因(Transport = 应答没到);中止单独记。 */
export function runStepCause(error: unknown): { responded: boolean; cause: string } {
  if (error && typeof error === "object") {
    const { _tag, name, reason } = error as { _tag?: unknown; name?: unknown; reason?: unknown }
    if (typeof _tag === "string") return { responded: true, cause: _tag }
    if (name === "ClientError" && typeof reason === "string") return { responded: reason !== "Transport", cause: `ClientError.${reason}` }
    if (name === "AbortError" || name === "TimeoutError") return { responded: false, cause: name }
  }
  return { responded: false, cause: "unknown" }
}

export async function runStep<T>(runId: string, route: RunRoute, call: () => Promise<T>, outcome?: (value: T) => string): Promise<T> {
  const startedAt = Date.now()
  try {
    const value = await call()
    getLogger().log("automation: run step", { runId, route, startedAt, ms: Date.now() - startedAt, responded: true, outcome: outcome?.(value) ?? "ok" })
    return value
  } catch (error) {
    getLogger().log("automation: run step", { runId, route, startedAt, ms: Date.now() - startedAt, ...runStepCause(error), outcome: "error" })
    throw error
  }
}

export const probeOutcome = (state: Awaited<ReturnType<typeof probeStagedInput>>) => (state.kind === "pending" ? `pending:${state.delivery}` : state.kind)
export const resultOutcome = (result: AutomationTurnResult) => (result.settled ? `settled:${result.outcome}` : "unsettled")
