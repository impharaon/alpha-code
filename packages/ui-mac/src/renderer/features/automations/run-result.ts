// 一次本机自动化运行的同次结果(SPEC-desktop-execution-feedback BR-03 / AC-03,DESIGN §4.2 第 1 条):回复与交付只认原提交那个
// 回合 —— 从原输入(promptId)起,到下一条人工输入之前;引擎合成的后继输入(云任务回流等)仍归原回合,用户后来在原会话里
// 追问的那一轮归它自己。文件沿用本机产物的同一套准入与去重(readLocalArtifacts),子会话只沿这一段里的子代理调用读。
// 零 DOM、零 window.api;读消息由调用方给。
import type { AutomationRunRecord } from "../../../shared/automation-types"
import { readLocalArtifacts, type LocalArtifact, type SessionMessageWithParts } from "../../codepuppy-ui/session-rail/artifacts/local-artifacts"

/**
 * 人工输入:用户消息里有一段不是引擎合成的文字(合成的回流 / 继续标 `synthetic`)。会话里跑的 shell 命令投影成
 * 「用户消息 + 紧随的 `${id}:assistant` bash 回执」(services/engine-shapes.ts):它不接管在册运行,也不切原回合,
 * 与 main 读结局(engine-session-turn.ts)同一条规则。
 */
function humanInput(message: SessionMessageWithParts, index: number, messages: readonly SessionMessageWithParts[]): boolean {
  if (message.info.role !== "user") return false
  if (messages[index + 1]?.info.id === `${message.info.id}:assistant`) return false
  return message.parts.some((part) => part.type === "text" && !(part as { synthetic?: boolean }).synthetic)
}

/**
 * 原回合:原输入那条到下一条人工输入之前。`promptId` 缺席(旧记录)时,本机运行的会话是这次运行新建的,第一条人工输入就是
 * 原输入 —— 只在这种 typed target 能唯一确定原回合时才这样界定。找不到原输入 ⇒ 空(不推测归属)。
 */
export function originalTurn(messages: readonly SessionMessageWithParts[], promptId: string | undefined): readonly SessionMessageWithParts[] {
  const start = promptId ? messages.findIndex((message) => message.info.id === promptId) : messages.findIndex(humanInput)
  if (start < 0) return []
  const next = messages.findIndex((message, index) => index > start && humanInput(message, index, messages))
  return messages.slice(start, next < 0 ? undefined : next)
}

/** 原回合里最后一条有文字的助手回复(合成文字不算)。 */
export function originalReply(turn: readonly SessionMessageWithParts[]): string {
  for (const message of [...turn].reverse()) {
    if (message.info.role !== "assistant") continue
    const text = message.parts
      .filter((part) => part.type === "text" && !(part as { synthetic?: boolean }).synthetic)
      .map((part) => (part as { text: string }).text)
      .join("\n\n")
      .trim()
    if (text) return text
  }
  return ""
}

/**
 * 这次运行留下的会话现在能不能打开(DESIGN §4.1 暂存会话边界):原输入还没唤起,或停止后原输入还要撤回 / 中断时不给入口;
 * 旧记录(没有关联)照旧按 target 打开。返回可打开的会话 id。
 */
export function openableRunSession(record: Pick<AutomationRunRecord, "target" | "association" | "stage">): string | undefined {
  if (record.target?.kind !== "local-session") return undefined
  const association = record.association
  if (association && association.activation !== "requested") return undefined
  if (association?.endRequest && record.stage) return undefined
  return record.target.sessionID
}

export type RunResult = { reply: string; files: LocalArtifact[] }

/**
 * 读一次运行的同次结果。`messagesOf` 读一段会话的全量消息(升序);任一读失败 ⇒ reject,由调用方说明读不到,已有记录照常显示。
 * 目录用这次运行关联的那个(任务后来改了项目不改历史落点)。
 */
export async function readRunResult(
  input: { directory: string; sessionID: string; promptId?: string },
  messagesOf: (sessionID: string) => Promise<readonly SessionMessageWithParts[]>,
): Promise<RunResult> {
  let reply = ""
  const files = await readLocalArtifacts(input.directory, input.sessionID, messagesOf, {
    writes: "created-or-updated",
    root: (messages) => {
      const turn = originalTurn(messages, input.promptId)
      reply = originalReply(turn)
      return turn
    },
  })
  return { reply, files }
}
