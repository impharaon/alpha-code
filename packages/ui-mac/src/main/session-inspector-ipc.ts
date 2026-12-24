// sessionInspector —— design §4.6 / spec AC-12、AC-14:会话的上下文来源与水位、统计、导出。
// 数据全部在 main 从引擎会话读取(口令只在 main);导出走 main 的保存对话框,只在用户点了导出时执行。
// 上下文来源 = main 注入的规则文件(identity / behavior)+ 本项目的记忆上下文文件 + 这次会话(最近一次压缩之后)真带进来的技能
// + 这个目录里连上了的连接器(#2000;它们的工具定义交给模型,大小量不出来,只列名字)。
// 已用 = 最近一次助手回合的输入 + 缓存读 token;窗口 = 该模型在引擎模型表里的 limit.context。各来源与各类的 token 是按正文粗估的。
// 水位与分项分两次读:圆环的水位(contextBreakdown)切会话就读、只读最新一页;来源与分项(contextDetail)只在打开弹层时读。
import * as fs from "node:fs"
import * as path from "node:path"
import { BrowserWindow, dialog, ipcMain } from "electron"
import type { EngineConnection } from "../../../ext/host/main/engine-authorization"
import { engineClient, type EngineClient } from "./engine-client"
import { readMemoryContext } from "../../../ext/host/shared/memory-context-file"
import { estimateTokens } from "../shared/token-estimate"
import { VIDEO_MCP_NAME } from "../../../ext/host/shared/media-attachment"
import {
  type ContextBreakdownResult,
  type ContextMeterResult,
  type ContextSource,
  type SessionExportFormat,
  type SessionExportResult,
  type SessionRef,
  type SessionStatsResult,
} from "../shared/domain-services"

type Message = Awaited<ReturnType<EngineClient["message"]["list"]>>["data"][number]
type Session = Awaited<ReturnType<EngineClient["session"]["get"]>>
type Inspectable = {
  session: Pick<EngineClient["session"], "get">
  message: Pick<EngineClient["message"], "list">
  model: Pick<EngineClient["model"], "list">
  mcp: Pick<EngineClient["mcp"], "list">
}
type McpServer = Awaited<ReturnType<EngineClient["mcp"]["list"]>>["data"][number]

const fileText = (file: string) => {
  try {
    return fs.readFileSync(file, "utf8")
  } catch {
    return ""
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

/**
 * 这次会话里真带进上下文的技能:最近一次完成的压缩之后,引擎记下的技能消息与「技能」工具的结果(同名取最后一次)。
 * 压缩之前的已经被摘要替换,不再在上下文里。
 */
const sinceLastCompaction = (messages: readonly Message[]) =>
  messages.slice(messages.findLastIndex((message) => message.type === "compaction" && (message as { status?: string }).status === "completed") + 1)

export function skillsInContext(messages: readonly Message[]): ContextSource[] {
  const loaded = new Map<string, ContextSource>()
  for (const message of sinceLastCompaction(messages)) {
    if (message.type === "skill") {
      const skill = message as { skill: string; name: string; text: string }
      loaded.set(skill.name, { kind: "skill", id: skill.skill, label: skill.name, tokens: estimateTokens(skill.text) })
    }
    if (message.type !== "assistant") continue
    for (const part of (message as { content?: ReadonlyArray<Record<string, unknown>> }).content ?? []) {
      const state = part.state as { status?: string; input?: { name?: unknown }; content?: ReadonlyArray<{ type?: string; text?: string }> } | undefined
      if (part.type !== "tool" || part.name !== "skill" || state?.status !== "completed" || typeof state.input?.name !== "string") continue
      const text = (state.content ?? []).map((item) => (item.type === "text" ? (item.text ?? "") : "")).join("\n")
      loaded.set(state.input.name, { kind: "skill", id: state.input.name, label: state.input.name, tokens: estimateTokens(text) })
    }
  }
  return [...loaded.values()]
}

/** 引擎按文字交给模型的附件(packages/core session/runner/to-llm-message.ts:`text/plain` 与目录);图片 / PDF 走媒体,不在这里估。 */
const TEXT_ATTACHMENT_MIMES = new Set(["text/plain", "application/x-directory"])

/**
 * 「文件与工具结果」(#2000):最近一次压缩之后的工具结果文字(技能工具的结果算进技能)+ 用户附上、按文字交给模型的文件。
 */
export function filesInContext(messages: readonly Message[]): number {
  let total = 0
  for (const message of sinceLastCompaction(messages)) {
    if (message.type === "user") {
      for (const file of (message as { files?: ReadonlyArray<{ mime?: string; data?: string }> }).files ?? [])
        if (file.mime && TEXT_ATTACHMENT_MIMES.has(file.mime) && typeof file.data === "string") total += estimateTokens(Buffer.from(file.data, "base64").toString("utf8"))
      continue
    }
    if (message.type !== "assistant") continue
    for (const part of (message as { content?: ReadonlyArray<Record<string, unknown>> }).content ?? []) {
      const state = part.state as { content?: ReadonlyArray<{ type?: string; text?: string }> } | undefined
      if (part.type !== "tool" || part.name === "skill") continue
      for (const item of state?.content ?? []) if (item.type === "text" && typeof item.text === "string") total += estimateTokens(item.text)
    }
  }
  return total
}

/** 本次带入的连接器(#2000):这个目录里连上了的(它们的工具交给模型);App 自带的识图与视频服务不算连接器。 */
export function connectorsInContext(servers: readonly McpServer[]): ContextSource[] {
  return servers
    .filter((server) => server.status.status === "connected" && server.name !== VIDEO_MCP_NAME)
    .map((server) => ({ kind: "mcp" as const, id: server.name, label: server.title || server.name }))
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

  const failed = (error: "unavailable" | "not-found") =>
    ({ ok: false, code: error, message: error === "unavailable" ? "the engine is not running" : "no such session" }) as const
  const windowOf = (models: Awaited<ReturnType<Inspectable["model"]["list"]>>["data"], modelRef: Session["model"] | undefined) => {
    const model = modelRef ? models.find((entry) => entry.providerID === modelRef.providerID && (entry.id === modelRef.id || entry.modelID === modelRef.id)) : undefined
    return model?.limit.context ?? null
  }

  return {
    /**
     * 输入框圆环的水位(#2000 F6):切到会话时读它。只要最近一次报了用量的回复 —— 从最新一页往前读、读到就停,
     * 不把整段对话搬进 main。分项在 `contextDetail`,只有打开上下文弹层时才读。
     */
    async contextBreakdown(ref: SessionRef): Promise<ContextMeterResult> {
      const loaded = await load(ref)
      if (loaded.error !== undefined) return failed(loaded.error)
      const { client, session } = loaded
      const location = { location: { directory: ref.directory } }
      const [models, last] = await Promise.all([
        client.model.list(location).then((page) => page.data, () => []),
        latestMeasuredReply(client, ref.sessionID).catch(() => undefined),
      ])
      const usedTokens = last?.tokens ? last.tokens.input + last.tokens.cache.read : 0
      return { ok: true, usedTokens, windowTokens: windowOf(models, last?.model ?? session.model) }
    },
    /** 上下文弹层的分项(#2000):只在用户打开弹层时读 —— 最近一次压缩之后的消息、连上了的连接器、各类占用。 */
    async contextDetail(ref: SessionRef): Promise<ContextBreakdownResult> {
      const loaded = await load(ref)
      if (loaded.error !== undefined) return failed(loaded.error)
      const { client, session } = loaded
      const sources: ContextSource[] = []
      for (const instruction of deps.instructionFiles()) {
        const tokens = estimateTokens(fileText(instruction.file))
        if (tokens) sources.push({ kind: "instruction", id: instruction.id, label: instruction.label, tokens })
      }
      // 量的是真进对话的正文(去掉文件头、两份拼起来),没有条目就是 0,不把空文件的头算进去。
      const memoryTokens = estimateTokens(readMemoryContext(deps.memoryContextDir(), ref.directory))
      if (memoryTokens) sources.push({ kind: "memory", id: "memory-context", label: "长期记忆", tokens: memoryTokens })
      const location = { location: { directory: ref.directory } }
      const [models, messages, servers] = await Promise.all([
        client.model.list(location).then((page) => page.data, () => []),
        allMessages(client, ref.sessionID).catch(() => [] as Message[]),
        client.mcp.list(location).then((page) => page.data, () => [] as McpServer[]),
      ])
      const skills = skillsInContext(messages)
      sources.push(...skills, ...connectorsInContext(servers))
      const last = assistants(messages).filter((reply) => reply.tokens).at(-1)
      const rules = sources.filter((source) => source.kind === "instruction" || source.kind === "memory").reduce((sum, source) => sum + (source.tokens ?? 0), 0)
      const skillTokens = skills.reduce((sum, source) => sum + (source.tokens ?? 0), 0)
      const fileTokens = filesInContext(messages)
      // 还没有回复时引擎没报用量:至少是已经带进来的规则、记忆、技能与文件。
      const usedTokens = Math.max(last?.tokens ? last.tokens.input + last.tokens.cache.read : 0, rules + skillTokens + fileTokens)
      // 各类都是粗估:文件与工具结果最多占到规则、记忆与技能之外的全部,几类加起来正好是已用。
      const files = Math.min(fileTokens, Math.max(usedTokens - rules - skillTokens, 0))
      return {
        ok: true,
        sources,
        groups: { rules, skills: skillTokens, files, conversation: Math.max(usedTokens - rules - skillTokens - files, 0) },
        usedTokens,
        windowTokens: windowOf(models, last?.model ?? session.model),
      }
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
  ipcMain.handle("session-context-detail", (event, raw: unknown) => {
    const ref = input.isAppRenderer(event.sender.id) ? refOf(raw) : undefined
    return ref ? inspector.contextDetail(ref) : unavailable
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
