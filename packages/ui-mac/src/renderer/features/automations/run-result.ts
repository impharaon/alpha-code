// 一次本机自动化运行的同次结果(SPEC-desktop-execution-feedback BR-03 / AC-03,DESIGN §4.2 第 1 条):回复与交付只认原提交那个
// 回合 —— 从原输入(promptId)起,到下一条人工输入之前;引擎合成的后继输入(云任务回流等)仍归原回合,用户后来在原会话里
// 追问的那一轮归它自己。文件沿用本机产物的同一套准入与去重(readLocalArtifacts),子会话只沿这一段里的子代理调用读。
// 零 DOM、零 window.api;读消息由调用方给。
import type { AutomationRunRecord } from "../../../shared/automation-types"
import { PROJECT_HIDDEN_DIR } from "../../../shared/project-hidden-dir"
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

/**
 * 这次运行的落点目录(DESIGN §4.2):记录里存的关联目录;旧记录没有关联时问原会话自己所在的目录。都没有 ⇒ undefined ——
 * 不用任务现在的项目(任务后来改了项目,不改历史落点)。读会话目录失败照常抛,由调用方说明。
 */
export async function runDirectory(
  record: Pick<AutomationRunRecord, "target" | "association">,
  sessionDirectory: (sessionID: string) => Promise<string>,
): Promise<string | undefined> {
  if (record.association?.directory) return record.association.directory
  if (record.target?.kind !== "local-session") return undefined
  return sessionDirectory(record.target.sessionID)
}

const slash = (value: string) => value.replace(/\\/g, "/").replace(/\/+$/, "")

/**
 * 运行目录入口(DESIGN §4.2「新旧运行目录只经原项目、运行索引、围栏验证后给文件夹入口」):只有 `runDir` 正是
 * 「原项目/.codepuppy/runs/<这次运行的 id>」时才给;返回交给 main 守卫(相对路径、真实目标、普通文件)复验的那份文件 ——
 * 本机运行是调度器写的 `status.json`,云端作业是交付清单 `artifacts.json`。对不上 ⇒ undefined。
 */
export function runFolderTarget(
  record: Pick<AutomationRunRecord, "runId" | "runDir" | "target">,
  directory: string | undefined,
): { directory: string; relPath: string } | undefined {
  const cloud = record.target?.kind === "cloud-job" ? record.target.jobId : undefined
  const id = record.runId ?? cloud
  if (!directory || !id || !record.runDir || /[\\/]/.test(id)) return undefined
  const folder = `${PROJECT_HIDDEN_DIR}/runs/${id}`
  if (slash(record.runDir) !== `${slash(directory)}/${folder}`) return undefined
  return { directory, relPath: `${folder}/${cloud && !record.runId ? "artifacts.json" : "status.json"}` }
}

/**
 * 一次运行的同次结果。`found: false` = 原会话里已找不到这次运行的原输入(编辑重发移走了它):同次结果无从界定,
 * 不拿会话里后来的内容代替。`unread` = 读失败的子会话个数,其余已核实的照常列出。
 */
export type RunResult = { found: false } | { found: true; reply: string; files: LocalArtifact[]; unread: number }

/**
 * 读一次运行的同次结果。`messagesOf` 读一段会话的全量消息(升序);原会话读失败 ⇒ reject,由调用方说明读不到,已有记录照常显示;
 * 子会话读失败只记个数。`directory` 由调用方给这次运行的落点(记录里的关联,旧记录问原会话自己),不用任务现在的项目。
 */
export async function readRunResult(
  input: { directory: string; sessionID: string; promptId?: string },
  messagesOf: (sessionID: string) => Promise<readonly SessionMessageWithParts[]>,
): Promise<RunResult> {
  let reply = ""
  let found = false
  let unread = 0
  const files = await readLocalArtifacts(input.directory, input.sessionID, messagesOf, {
    writes: "created-or-updated",
    root: (messages) => {
      const turn = originalTurn(messages, input.promptId)
      found = turn.length > 0
      reply = originalReply(turn)
      return turn
    },
    onUnreadChild: () => void unread++,
  })
  return found ? { found, reply, files, unread } : { found: false }
}
