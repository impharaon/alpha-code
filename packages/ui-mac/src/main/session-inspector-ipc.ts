// sessionInspector —— design §4.6 / spec AC-12、AC-14:会话的上下文来源与水位、统计、导出。
// 数据全部在 main 从引擎会话读取(口令只在 main);导出走 main 的保存对话框,只在用户点了导出时执行。
// 上下文来源 = main 注入的规则文件(identity / behavior)+ 本项目的记忆上下文文件 + 引擎当前装载的技能(索引只带名字与描述)。
// 已用 = 最近一次助手回合的输入 + 缓存读 token;窗口 = 该模型在引擎模型表里的 limit.context。
import * as fs from "node:fs"
import * as path from "node:path"
import { BrowserWindow, dialog, ipcMain } from "electron"
import type { EngineConnection } from "./engine-authorization"
import { engineClient, type EngineClient } from "./engine-client"
import { readMemoryContext } from "../shared/memory-context-file"
import {
  type ContextBreakdownResult,
  type ContextSource,
  type SessionExportFormat,
  type SessionExportResult,
  type SessionRef,
  type SessionStatsResult,
} from "../shared/domain-services"

type Message = Awaited<ReturnType<EngineClient["message"]["list"]>>["data"][number]
type Session = Awaited<ReturnType<EngineClient["session"]["get"]>>
type Inspectable = { session: Pick<EngineClient["session"], "get">; message: Pick<EngineClient["message"], "list">; skill: Pick<EngineClient["skill"], "list">; model: Pick<EngineClient["model"], "list"> }

const bytesOf = (text: string) => Buffer.byteLength(text)
const fileBytes = (file: string) => {
  try {
    return fs.statSync(file).size
  } catch {
    return undefined
  }
}

async function allMessages(client: Inspectable, sessionID: string): Promise<Message[]> {
  const messages: Message[] = []
  let cursor: string | undefined
  do {
    const page = await client.message.list({ sessionID, limit: 200, ...(cursor ? { cursor } : { order: "asc" as const }) })
    messages.push(...page.data)
    cursor = page.cursor?.next ?? undefined
  } while (cursor)
  return messages
}

const assistants = (messages: Message[]) => messages.filter((message): message is Extract<Message, { type: "assistant" }> => message.type === "assistant")

/** #2000 F6:水位只要最近一次报了用量的回复 —— 从最新往前读,读到就停,不把整段对话搬进 main。 */
async function latestMeasuredReply(client: Inspectable, sessionID: string) {
  let cursor: string | undefined
  do {
    const page = await client.message.list({ sessionID, limit: 20, ...(cursor ? { cursor } : { order: "desc" as const }) })
    const found = assistants(page.data).find((reply) => reply.tokens)
    if (found) return found
    cursor = page.cursor?.next ?? undefined
  } while (cursor)
  return undefined
}

export function sessionStatsOf(session: Session, messages: Message[]): Extract<SessionStatsResult, { ok: true }> {
  const replies = assistants(messages)
  const sum = (pick: (tokens: NonNullable<(typeof replies)[number]["tokens"]>) => number) => replies.reduce((total, reply) => total + (reply.tokens ? pick(reply.tokens) : 0), 0)
  return {
    ok: true,
    messages: messages.filter((message) => message.type === "user" || message.type === "assistant").length,
    userTurns: messages.filter((message) => message.type === "user").length,
    toolCalls: replies.reduce((total, reply) => total + reply.content.filter((part) => part.type === "tool").length, 0),
    tokens: { input: sum((t) => t.input), output: sum((t) => t.output), cacheRead: sum((t) => t.cache.read) },
    startedAt: session.time.created,
    updatedAt: session.time.updated,
  }
}

/** 导出成 Markdown:用户回合与助手正文/工具名按时间顺序,不含推理过程与工具原始输出。 */
export function sessionMarkdown(session: Session, messages: Message[]): string {
  const lines = [`# ${session.title ?? session.id}`, ""]
  for (const message of messages) {
    if (message.type === "user") lines.push("## 用户", "", message.text, "")
    else if (message.type === "assistant") {
      const text = message.content.flatMap((part) => (part.type === "text" ? [part.text] : part.type === "tool" ? [`> 工具 \`${part.name}\``] : []))
      if (text.length) lines.push("## 助手", "", ...text, "")
    }
  }
  return lines.join("\n")
}

const safeFileName = (title: string) => title.replace(/[\\/:*?"<>|\r\n]+/g, " ").trim().slice(0, 60) || "session"

/**
 * 写成的文件落在会话工作区里时,给出它的工作区相对路径(`#1938`:文件页签据此刷新);落在别处或判不出来 = undefined。
 * 两边都取真实路径再比,符号链接给出的工作区也算;renderer 不自己比路径。
 */
export function workspaceRelativeOf(directory: string, file: string): string | undefined {
  try {
    const relative = path.relative(fs.realpathSync(directory), fs.realpathSync(file))
    if (!relative || path.isAbsolute(relative) || relative === ".." || relative.startsWith(`..${path.sep}`)) return undefined
    return relative.split(path.sep).join("/")
  } catch {
    return undefined
  }
}

/** 保存框从会话目录起步(`#1938`);用户仍可另选位置。取消 = null。 */
export async function chooseSavePathInDialog(defaultName: string, directory: string): Promise<string | null> {
  const window = BrowserWindow.getFocusedWindow() ?? BrowserWindow.getAllWindows()[0]
  const options = { defaultPath: path.join(directory, defaultName) }
  const result = window ? await dialog.showSaveDialog(window, options) : await dialog.showSaveDialog(options)
  return result.canceled || !result.filePath ? null : result.filePath
}

export function createSessionInspector(deps: {
  engine: () => Promise<Inspectable | null>
  instructionFiles: () => Array<{ id: string; label: string; file: string }>
  memoryContextDir: () => string
  chooseSavePath: (defaultName: string, directory: string) => Promise<string | null>
}) {
  async function load(ref: SessionRef) {
    const client = await deps.engine()
    if (!client) return { error: "unavailable" as const }
    try {
      const session = await client.session.get({ sessionID: ref.sessionID })
      return { client, session, error: undefined }
    } catch {
      return { error: "not-found" as const }
    }
  }

  return {
    async contextBreakdown(ref: SessionRef): Promise<ContextBreakdownResult> {
      const loaded = await load(ref)
      if (loaded.error !== undefined) return { ok: false, code: loaded.error, message: loaded.error === "unavailable" ? "the engine is not running" : "no such session" }
      const { client, session } = loaded
      const sources: ContextSource[] = []
      for (const instruction of deps.instructionFiles()) {
        const bytes = fileBytes(instruction.file)
        if (bytes) sources.push({ kind: "instruction", id: instruction.id, label: instruction.label, bytes })
      }
      // 量的是真进对话的正文(去掉文件头、两份拼起来),没有条目就是 0,不把空文件的头算进去。
      const memoryBytes = Buffer.byteLength(readMemoryContext(deps.memoryContextDir(), ref.directory))
      if (memoryBytes) sources.push({ kind: "memory", id: "memory-context", label: "长期记忆", bytes: memoryBytes })
      const location = { location: { directory: ref.directory } }
      const [skills, models, last] = await Promise.all([
        client.skill.list(location).then((page) => page.data, () => []),
        client.model.list(location).then((page) => page.data, () => []),
        latestMeasuredReply(client, ref.sessionID).catch(() => undefined),
      ])
      for (const skill of skills) sources.push({ kind: "skill", id: skill.id, label: skill.name, bytes: bytesOf(`${skill.name}${skill.description ?? ""}`) })
      const usedTokens = last?.tokens ? last.tokens.input + last.tokens.cache.read : 0
      const modelRef = last?.model ?? session.model
      const model = modelRef ? models.find((entry) => entry.providerID === modelRef.providerID && (entry.id === modelRef.id || entry.modelID === modelRef.id)) : undefined
      return { ok: true, sources, usedTokens, windowTokens: model?.limit.context ?? null }
    },
    async stats(ref: SessionRef): Promise<SessionStatsResult> {
      const loaded = await load(ref)
      if (loaded.error !== undefined) return { ok: false, code: "not-found", message: "no such session" }
      const messages = await allMessages(loaded.client, ref.sessionID).catch(() => [] as Message[])
      return sessionStatsOf(loaded.session, messages)
    },
    async exportSession(ref: SessionRef & { format: SessionExportFormat }): Promise<SessionExportResult> {
      const loaded = await load(ref)
      if (loaded.error !== undefined) return { ok: false, code: "not-found", message: "no such session" }
      let messages: Message[]
      try {
        messages = await allMessages(loaded.client, ref.sessionID)
      } catch (error) {
        return { ok: false, code: "io", message: error instanceof Error ? error.message : String(error) }
      }
      const extension = ref.format === "json" ? "json" : "md"
      const target = await deps.chooseSavePath(`${safeFileName(loaded.session.title ?? loaded.session.id)}.${extension}`, ref.directory)
      if (!target) return { ok: false, code: "cancelled" }
      const content = ref.format === "json" ? JSON.stringify({ session: loaded.session, messages }, null, 2) : sessionMarkdown(loaded.session, messages)
      try {
        fs.writeFileSync(target, content)
      } catch (error) {
        return { ok: false, code: "io", message: error instanceof Error ? error.message : String(error) }
      }
      const relPath = workspaceRelativeOf(ref.directory, target)
      return relPath ? { ok: true, savedTo: target, savedInWorkspace: { relPath } } : { ok: true, savedTo: target }
    },
  }
}

const refOf = (value: unknown): SessionRef | undefined => {
  if (!value || typeof value !== "object") return
  const { directory, sessionID } = value as Record<string, unknown>
  return typeof directory === "string" && directory && typeof sessionID === "string" && sessionID ? { directory, sessionID } : undefined
}

export function registerSessionInspectorIpc(input: {
  isAppRenderer: (id: number) => boolean
  engine: () => Promise<EngineConnection | null>
  instructionFiles: () => Array<{ id: string; label: string; file: string }>
  memoryContextDir: () => string
}) {
  const inspector = createSessionInspector({
    engine: async () => {
      const connection = await input.engine()
      return connection ? engineClient(connection) : null
    },
    instructionFiles: input.instructionFiles,
    memoryContextDir: input.memoryContextDir,
    chooseSavePath: chooseSavePathInDialog,
  })
  const unavailable = { ok: false, code: "not-found", message: "invalid session" } as const
  ipcMain.handle("session-context-breakdown", (event, raw: unknown) => {
    const ref = input.isAppRenderer(event.sender.id) ? refOf(raw) : undefined
    return ref ? inspector.contextBreakdown(ref) : unavailable
  })
  ipcMain.handle("session-stats", (event, raw: unknown) => {
    const ref = input.isAppRenderer(event.sender.id) ? refOf(raw) : undefined
    return ref ? inspector.stats(ref) : unavailable
  })
  ipcMain.handle("session-export", (event, raw: unknown) => {
    const ref = input.isAppRenderer(event.sender.id) ? refOf(raw) : undefined
    const format = raw && typeof raw === "object" ? (raw as { format?: unknown }).format : undefined
    return ref && (format === "markdown" || format === "json") ? inspector.exportSession({ ...ref, format }) : unavailable
  })
}
