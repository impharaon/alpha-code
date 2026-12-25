// 用户按下停止时,宿主先停会话、再逐个结束它派出的子代理(crates/codepuppy-engine/src/ports.rs `stop_helpers`)。引擎每结束一个都会把
// 「子代理已取消」写进派出它的会话并把它叫醒(packages/core/src/session/execution/subagent-report.ts;`quiet=true` 也一样),宿主紧跟着的
// 那次停止总比这一轮的模型请求晚一点:用户按的是停,模型却又被问一次、又计一次费。
// 所以只由这种通知叫醒的一轮先等一小会儿再发请求:宿主的停止到了,这一轮就在这里结束;没有人停,它照引擎原来的样子继续
// (例如用户只停了那个子代理,派出它的会话仍要知道并接着做)。
import { setTimeout as wait } from "node:timers/promises"

/** 宿主的停止紧跟在取消之后(实测 20 毫秒发出、百毫秒内生效),这里留足余量。 */
export const STOP_FOLLOWS_MS = 1_000

type Message = { readonly role: string; readonly content: unknown }

const CANCELLED = /^<background-result kind="subagent" [^>]*state="cancelled"/

function texts(content: unknown): string[] {
  if (typeof content === "string") return [content]
  return Array.isArray(content) ? content.map((part) => (typeof part?.text === "string" ? part.text : "")) : [""]
}

/** 上一次回答之后只有「子代理已取消」的通知。工具结果是 `tool` 角色,所以还在做事的一轮不算。 */
export function onlyStoppedSubagents(messages: readonly Message[]): boolean {
  const last = messages.findLastIndex((message) => message.role !== "user")
  const since = messages.slice(last + 1).flatMap((message) => texts(message.content))
  return messages[last]?.role === "assistant" && since.length > 0 && since.every((text) => CANCELLED.test(text))
}

export async function awaitStop(event: { readonly messages: readonly Message[] }, signal: AbortSignal, ms = STOP_FOLLOWS_MS) {
  if (onlyStoppedSubagents(event.messages)) await wait(ms, undefined, { signal })
}
