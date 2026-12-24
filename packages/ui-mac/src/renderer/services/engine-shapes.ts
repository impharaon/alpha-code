// `#1910` 2b:2.x 会话与消息 → Code Puppy 自有形状(shared/engine-types.ts)。逐支沿用 engine-adapter/opencode2 的
// messages.ts 与 v1-shapes.ts(`#1668`、`#1669`、`#1553`、REQ-142、ADR-041、H2)—— 那里的判定已对真引擎采样逐个钉过,
// 这里直接在 `@opencode/client/promise` 的结果上做,不再经 URL 拦截与 v1 SDK。2e 删适配层时这份是唯一的。
import type { SessionInfo, SessionInboxInfo, SessionMessageAssistant, SessionMessageInfo, SessionStructuredError } from "@opencode/client/promise"
import { isNetFailureLayer, parseFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { MEDIA_ATTACHMENT_PART_NAME, mediaAttachmentPart, STAGED_ATTACHMENT_PART_NAME, stagedAttachmentPart } from "../../../../ext/src/staged-attachment-part"
import { MEDIA_METADATA_KEY, mediaAttachmentOf, type MediaAttachment } from "../../../../ext/host/shared/media-attachment"
import { ATTACHMENT_METADATA_KEY, type StagedAttachmentMeta } from "../../../../ext/host/shared/attachment-path"
import type { AssistantMessage, FilePart, Message, MessageError, MessageWithParts, Part, Session, Todo, ToolPart, UserMessage } from "../../shared/engine-types"

type ModelSelection = { id: string; providerID: string; variant?: string }
const emptyTokens = { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

/** 2.x 会话 → 自有会话;缺标题按创建时间补(与冻结 withTimestampedFallback 同一规则)。 */
export function toSession(input: SessionInfo): Session {
  return {
    id: input.id,
    slug: input.id,
    projectID: input.projectID,
    directory: input.location.directory,
    path: input.subpath,
    parentID: input.parentID,
    cost: input.cost,
    tokens: input.tokens,
    title: input.title ?? `${input.parentID ? "Child" : "New"} session - ${new Date(input.time.created).toISOString()}`,
    agent: input.agent,
    model: input.model,
    version: "",
    time: input.time,
    revert: input.revert && { messageID: input.revert.messageID, partID: input.revert.partID, snapshot: input.revert.snapshot },
  }
}

// ── part 的有序 id:「消息 id + 四位序号」,助手消息的序号 = 2.x content 下标(流式与快照同号)────────────
export const partID = (messageID: string, index: number) => `${messageID}:${String(index).padStart(4, "0")}`
/** shell 消息投影成用户 + 助手两条,助手那条是 `<id>:assistant`。 */
export const baseID = (id: string) => id.replace(/:assistant$/, "")
export function contentKeys(content: SessionMessageAssistant["content"]) {
  const counters = { text: 0, reasoning: 0 }
  return content.map((item) => (item.type === "text" ? `text:${counters.text++}` : item.type === "reasoning" ? `reasoning:${counters.reasoning++}` : `tool:${item.id}`))
}

// ── 发送:界面的 parts → 2.x prompt ─────────────────────────────────────────────────────────────
export type PromptPartInput = {
  type: string
  text?: string
  synthetic?: boolean
  metadata?: Record<string, unknown>
  mime?: string
  url?: string
  filename?: string
  name?: string
  source?: { value?: string; start?: number; end?: number; text?: { value: string; start: number; end: number } }
}

function isStagedAttachmentPart(part: unknown): part is { metadata: Record<string, StagedAttachmentMeta> } {
  const value = part as { type?: string; synthetic?: boolean; metadata?: Record<string, unknown> }
  return value?.type === "text" && value.synthetic === true && !!value.metadata?.[ATTACHMENT_METADATA_KEY]
}

/** 正文 = 非 synthetic 文本依次拼接;暂存附件(I11)与媒体附件进 `files`(`data:` URI 只装 meta,从不 `file://`)。 */
export function toPrompt(parts: readonly PromptPartInput[]) {
  const text = parts.filter((part) => part.type === "text" && !part.synthetic).map((part) => part.text ?? "").join("\n")
  type PromptFile = { uri: string; name?: string; mention?: { start: number; end: number; text: string } }
  const files = parts.flatMap((part): PromptFile[] => {
    const media = part.type === "text" && part.synthetic ? mediaAttachmentOf(part.metadata) : undefined
    if (media) return [mediaAttachmentPart(media)]
    if (isStagedAttachmentPart(part)) return [stagedAttachmentPart(part.metadata[ATTACHMENT_METADATA_KEY]!)]
    if (part.type !== "file" || !part.url) return []
    const mention = part.source?.text
    return [{ uri: part.url, ...(part.filename ? { name: part.filename } : {}), ...(mention ? { mention: { start: mention.start, end: mention.end, text: mention.value } } : {}) }]
  })
  const agents = parts.flatMap((part) => {
    if (part.type !== "agent" || !part.name) return []
    const s = part.source
    const mention = s && s.value !== undefined && s.start !== undefined && s.end !== undefined ? { mention: { start: s.start, end: s.end, text: s.value } } : {}
    return [{ name: part.name, ...mention }]
  })
  return { text, files, agents }
}

/** 全部 part 都是 synthetic 文本(时间线的「继续」)⇒ 不显示正文、但开一个新回合。 */
export function syntheticText(parts: readonly PromptPartInput[]) {
  if (parts.length === 0 || !parts.every((part) => part.type === "text" && part.synthetic && !isStagedAttachmentPart(part))) return undefined
  return parts.map((part) => part.text ?? "").join("\n")
}

/** 「继续」落成带这个 metadata 键的真用户消息(回合改动才查得到,REQ-142);读回时正文标回 synthetic。 */
export const CONTINUE_METADATA_KEY = "codepuppyContinue"

// ── 读回:2.x 消息 → {info, parts} ───────────────────────────────────────────────────────────────
const textPart = (sessionID: string, messageID: string, ordinal: number, text: string, synthetic?: boolean): Part => ({
  id: `${messageID}:text:${ordinal}`,
  sessionID,
  messageID,
  type: "text",
  text,
  synthetic,
})
const modelRef = (model: ModelSelection) => ({ providerID: model.providerID, modelID: model.id, variant: model.variant })
const assistantBase = (sessionID: string, id: string, parentID: string, model: ModelSelection, agent: string) => ({
  id,
  sessionID,
  role: "assistant" as const,
  parentID,
  modelID: model.id,
  providerID: model.providerID,
  variant: model.variant,
  mode: agent,
  agent,
  path: { cwd: "", root: "" },
})

function decodeToolInput(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return undefined
  }
}
const toolInput = (name: string, input: Record<string, unknown>) =>
  ["edit", "write"].includes(name) && typeof input.path === "string" && typeof input.filePath !== "string" ? { ...input, filePath: input.path } : input
function toolMetadata(name: string, metadata: Record<string, unknown>) {
  const file = name === "edit" && Array.isArray(metadata.files) ? metadata.files.find(record) : undefined
  if (!file || typeof file.file !== "string") return metadata
  return {
    ...metadata,
    filediff: { file: file.file, patch: typeof file.patch === "string" ? file.patch : undefined, additions: typeof file.additions === "number" ? file.additions : 0, deletions: typeof file.deletions === "number" ? file.deletions : 0 },
  }
}

function toolPart(sessionID: string, messageID: string, tool: Extract<SessionMessageAssistant["content"][number], { type: "tool" }>): ToolPart {
  const start = tool.time.ran ?? tool.time.created
  const end = tool.time.completed ?? start
  const s = tool.state
  const state: ToolPart["state"] =
    s.status === "streaming"
      ? (() => {
          const value = decodeToolInput(s.input)
          return { status: "pending", input: toolInput(tool.name, record(value) ? value : {}), raw: s.input }
        })()
      : s.status === "running"
        ? { status: "running", input: toolInput(tool.name, s.input), metadata: toolMetadata(tool.name, s.metadata), time: { start } }
        : s.status === "error"
          ? { status: "error", input: toolInput(tool.name, s.input), error: s.error.message, metadata: toolMetadata(tool.name, s.metadata ?? {}), time: { start, end } }
          : (() => {
              const attachments = s.content.flatMap((item, index): FilePart[] =>
                item.type === "file" ? [{ id: `${tool.id}:file:${index}`, sessionID, messageID, type: "file", mime: item.mime, filename: item.name ?? undefined, url: item.uri }] : [],
              )
              return {
                status: "completed",
                input: toolInput(tool.name, s.input),
                output: s.content.flatMap((item) => (item.type === "text" ? [item.text] : [])).join("\n"),
                title: tool.name,
                metadata: toolMetadata(tool.name, s.metadata ?? {}),
                time: { start, end },
                ...(attachments.length ? { attachments } : {}),
              }
            })()
  return { id: tool.id, sessionID, messageID, type: "tool", callID: tool.id, tool: tool.name, state, metadata: {} }
}

/** 2.x 消息列表(升序)→ 消息与各自的 part(冻结 normalizeSessionMessages 在 2.x 输入上走的分支)。 */
function projectMessages(sessionID: string, source: readonly SessionMessageInfo[]) {
  const messages: Message[] = []
  const parts = new Map<string, Part[]>()
  let agent = ""
  let model: ModelSelection = { id: "", providerID: "" }
  let parentID: string | undefined
  const user = (id: string, time: { created: number }): UserMessage => ({ id, sessionID, role: "user", time: { created: time.created }, agent, model: modelRef(model) })
  for (const message of source) {
    if (message.type === "agent-switched") agent = message.agent
    else if (message.type === "model-switched") model = message.model
    else if (message.type === "user") {
      parentID = message.id
      messages.push(user(message.id, message.time))
      parts.set(message.id, [
        textPart(sessionID, message.id, 0, message.text),
        ...(message.files ?? []).map((file, index): FilePart => ({
          id: `${message.id}:file:${index}`,
          sessionID,
          messageID: message.id,
          type: "file",
          mime: file.mime,
          filename: file.name,
          url: promptFileUrl(file),
          source: file.mention
            ? { type: "file", text: { value: file.mention.text, start: file.mention.start, end: file.mention.end }, path: file.mention.text.startsWith("@") ? file.mention.text.slice(1) : (file.name ?? file.mention.text) }
            : undefined,
        })),
        ...(message.agents ?? []).map((item, index): Part => ({
          id: `${message.id}:agent:${index}`,
          sessionID,
          messageID: message.id,
          type: "agent",
          name: item.name,
          source: item.mention ? { value: item.mention.text, start: item.mention.start, end: item.mention.end } : undefined,
        })),
      ])
    } else if (message.type === "synthetic" && message.description?.trim()) {
      parentID = message.id
      messages.push(user(message.id, message.time))
      parts.set(message.id, [textPart(sessionID, message.id, 0, message.description, true)])
    } else if (message.type === "shell") {
      messages.push(user(message.id, message.time), {
        ...assistantBase(sessionID, `${message.id}:assistant`, message.id, model, agent),
        time: message.time,
        cost: 0,
        tokens: emptyTokens,
      })
      parts.set(message.id, [textPart(sessionID, message.id, 0, message.command)])
      const input = { command: message.command }
      const start = message.time.created
      const state: ToolPart["state"] =
        message.status === "running"
          ? { status: "running", input, time: { start } }
          : { status: "completed", input, output: message.output?.output ?? "", title: "Shell", metadata: { status: message.status, exit: message.exit, truncated: message.output?.truncated }, time: { start, end: message.time.completed ?? start } }
      parts.set(`${message.id}:assistant`, [{ id: `${message.id}:tool`, sessionID, messageID: `${message.id}:assistant`, type: "tool", callID: message.shellID, tool: "bash", state }])
      parentID = undefined
    } else if (message.type === "assistant") {
      agent = message.agent
      model = message.model
      if (!parentID) continue
      const parent = messages.findLast((item) => item.id === parentID)
      if (parent?.role === "user") Object.assign(parent, { agent: message.agent, model: modelRef(message.model) })
      const aborted = message.error && /abort|interrupt/.test(message.error.type.toLowerCase())
      messages.push({
        ...assistantBase(sessionID, message.id, parentID, message.model, message.agent),
        time: message.time,
        error: message.error ? { name: aborted ? "MessageAbortedError" : "UnknownError", data: { message: message.error.message } } : undefined,
        cost: message.cost ?? 0,
        tokens: message.tokens ?? emptyTokens,
        finish: message.finish,
      })
      const ordinals = { text: 0, reasoning: 0 }
      parts.set(
        message.id,
        message.content.flatMap((content): Part[] => {
          if (content.type === "text") {
            const part = textPart(sessionID, message.id, ordinals.text++, content.text)
            return content.text.trim() ? [part] : []
          }
          if (content.type === "reasoning") {
            const id = `${message.id}:reasoning:${ordinals.reasoning++}`
            const time = { start: content.time?.created ?? message.time.created, end: content.time?.completed }
            return content.text.trim() ? [{ id, sessionID, messageID: message.id, type: "reasoning", text: content.text, time }] : []
          }
          return [toolPart(sessionID, message.id, content)]
        }),
      )
    } else if (message.type === "compaction" && parentID) {
      parts.set(parentID, [...(parts.get(parentID) ?? []), { id: `${message.id}:compaction`, sessionID, messageID: parentID, type: "compaction", auto: message.reason === "auto" }])
    }
  }
  return { messages, parts }
}

// ── 暂存与媒体附件的往返(引擎按字节嗅探,读回时按固定文件名认出)────────────────────────────────
const utf8FromBase64 = (data: string) => new TextDecoder().decode(Uint8Array.from(atob(data), (char) => char.charCodeAt(0)))
const dataOf = (url: string) => url.match(/^data:[^,]*;base64,(.*)$/)?.[1]

export function stagedAttachmentOf(file: { filename?: string; url?: string }): StagedAttachmentMeta | undefined {
  const data = file.filename === STAGED_ATTACHMENT_PART_NAME && file.url ? dataOf(file.url) : undefined
  if (!data) return undefined
  try {
    const value = JSON.parse(utf8FromBase64(data)) as StagedAttachmentMeta
    return value && value.v === 1 ? value : undefined
  } catch {
    return undefined
  }
}

/** 用户消息 / 收件箱条目里一个附件的地址:内联的字节写成 `data:` URI。 */
export function promptFileUrl(file: { mime: string; data: string; source: { type: string; uri?: string } }): string {
  return file.source.type === "uri" && file.source.uri ? file.source.uri : `data:${file.mime};base64,${file.data}`
}

/** 一个附件读回的样子:暂存文档与音视频按固定文件名认出(只带元数据),其余是地址原样的文件(图片 / 文本内联)。 */
export type MessageAttachment =
  | { kind: "document"; meta: StagedAttachmentMeta }
  | { kind: "media"; media: MediaAttachment }
  | { kind: "file"; name?: string; mime: string; url: string }

export function messageAttachmentOf(file: { filename?: string; mime: string; url: string }): MessageAttachment {
  if (file.filename === MEDIA_ATTACHMENT_PART_NAME) {
    const data = dataOf(file.url)
    try {
      const media = data ? mediaAttachmentOf({ [MEDIA_METADATA_KEY]: JSON.parse(utf8FromBase64(data)) }) : undefined
      if (media) return { kind: "media", media }
    } catch {
      // 坏的媒体元数据:按普通文件留着
    }
  }
  const meta = stagedAttachmentOf(file)
  if (meta) return { kind: "document", meta }
  return { kind: "file", ...(file.filename ? { name: file.filename } : {}), mime: file.mime, url: file.url }
}

function restoreAttachment(part: Part): Part {
  if (part.type !== "file") return part
  const attachment = messageAttachmentOf(part)
  if (attachment.kind === "file") return part
  const metadata = attachment.kind === "media" ? { [MEDIA_METADATA_KEY]: attachment.media } : { [ATTACHMENT_METADATA_KEY]: attachment.meta }
  return { id: part.id, sessionID: part.sessionID, messageID: part.messageID, type: "text", text: "", synthetic: true, metadata }
}

// ── 工具 part:2.x 内建工具的键 → 工具卡读的键 ────────────────────────────────────────────────────
const PATCH_TYPES: Record<string, string> = { added: "add", deleted: "delete", modified: "update" }

function cardTool(part: Part): Part {
  if (part.type !== "tool") return part
  const state = part.state as { status: string; input: Record<string, unknown>; metadata?: Record<string, unknown> }
  const { input, metadata } = state
  const files = Array.isArray(metadata?.files) ? (metadata.files as Array<Record<string, unknown>>) : undefined
  const next = (changes: { input?: Record<string, unknown>; metadata?: Record<string, unknown> }) =>
    ({ ...part, state: { ...state, ...(changes.input ? { input: { ...input, ...changes.input } } : {}), ...(changes.metadata ? { metadata: { ...metadata, ...changes.metadata } } : {}) } }) as Part
  if (part.tool === "read" && typeof input.path === "string" && input.filePath === undefined) return next({ input: { filePath: input.path } })
  if (part.tool === "edit" && files && metadata?.diff === undefined) return next({ metadata: { diff: files.flatMap((file) => (typeof file.patch === "string" ? [file.patch] : [])).join("\n") } })
  if (part.tool === "patch" && files) return next({ metadata: { files: files.map((file) => ({ ...file, relativePath: file.file, type: PATCH_TYPES[String(file.status)] })) } })
  if (part.tool === "subagent") {
    const background = input.background === true || (state.status === "completed" && metadata?.status === "running")
    return next({
      ...(typeof input.agent === "string" ? { input: { subagent_type: input.agent } } : {}),
      ...(metadata ? { metadata: { ...(typeof metadata.sessionID === "string" ? { sessionId: metadata.sessionID } : {}), ...(background ? { background } : {}) } } : {}),
    })
  }
  return part
}

const displayOf = (part: Part) => {
  const display = part.type === "tool" ? (part.state as { metadata?: { codepuppyDisplay?: unknown } }).metadata?.codepuppyDisplay : undefined
  return display === undefined ? {} : { display }
}
const semanticKey = (messageID: string, part: Part) =>
  part.type === "tool" ? `tool:${part.callID}` : part.id.startsWith(`${messageID}:`) ? part.id.slice(messageID.length + 1) : part.id

// ── 回合失败(`#1669`)────────────────────────────────────────────────────────────────────────────
/** ① 一步没开出来就失败时 2.x 只在 idle 上记错误:换成同 id 的空助手消息带着它。 */
function withFailedTurns(source: readonly SessionMessageInfo[]): SessionMessageInfo[] {
  let agent = ""
  let model: SessionMessageAssistant["model"] = { id: "", providerID: "" }
  let unreported = false
  return source.map((message) => {
    if (message.type === "agent-switched") agent = message.agent
    if (message.type === "model-switched") model = message.model
    if (message.type === "user" || (message.type === "synthetic" && !!message.description?.trim())) unreported = true
    if (message.type === "shell") unreported = false
    if (message.type === "assistant") {
      agent = message.agent
      model = message.model
      unreported = !message.error
    }
    if (message.type !== "idle" || message.outcome !== "failed" || !message.error || !unreported) return message
    unreported = false
    return { id: message.id, type: "assistant", time: { created: message.time.created, completed: message.time.created }, agent, model, content: [], finish: "error", error: message.error } satisfies SessionMessageAssistant
  })
}

/**
 * 登记码前缀读回:网络层进 `metadata.codepuppyNetLayer`(回合错误卡按层选句子)、主机名进 `codepuppyNetHost`;
 * 其余登记码进 `codepuppyFailureCode`,不丢弃(DESIGN-v033-plugins-preview-office §4.3)。
 */
export function errorData(message: string): {
  message: string
  metadata?: { codepuppyNetLayer: string; codepuppyNetHost?: string } | { codepuppyFailureCode: string }
} {
  const parsed = parseFailureCode(message)
  if (!parsed) return { message }
  if (!isNetFailureLayer(parsed.code)) return { message: parsed.text, metadata: { codepuppyFailureCode: parsed.code } }
  return { message: parsed.text, metadata: { codepuppyNetLayer: parsed.code, ...(parsed.host ? { codepuppyNetHost: parsed.host } : {}) } }
}

/** ② 按 0.1.26 给同类失败的名字还原(带状态 → APIError;provider.auth → ProviderAuthError;provider.transport → APIError)。 */
function turnError(frozen: MessageError, error: SessionStructuredError): MessageError {
  const parsed = errorData(error.message)
  const data = error.type === "provider.transport" && !(parsed.metadata && "codepuppyNetLayer" in parsed.metadata) ? { ...parsed, metadata: { ...parsed.metadata, codepuppyNetCode: "unattributed" } } : parsed
  const aborted = frozen.name === "MessageAbortedError"
  if (!aborted && error.status !== undefined) return { name: "APIError", data: { ...data, statusCode: error.status, ...(error.response ? { responseBody: error.response.body } : {}) } }
  if (!aborted && error.type === "provider.auth") return { name: "ProviderAuthError", data }
  if (!aborted && error.type === "provider.transport") return { name: "APIError", data }
  return { ...frozen, data: { ...frozen.data, ...data } }
}

/** 2.x 消息列表(升序)→ {info, parts}:有序 part id、附件还原、工具卡键、来源快照、回合错误名。 */
export function toMessages(sessionID: string, source: readonly SessionMessageInfo[]): MessageWithParts[] {
  const turns = withFailedTurns(source)
  const projected = projectMessages(sessionID, turns)
  const keys = new Map<string, string[]>()
  const errors = new Map<string, SessionStructuredError>()
  const continued = new Set<string>()
  for (const message of turns) {
    if (message.type === "assistant") keys.set(message.id, contentKeys(message.content))
    if (message.type === "assistant" && message.error) errors.set(message.id, message.error)
    if (message.type === "user" && message.metadata?.[CONTINUE_METADATA_KEY] === true) continued.add(message.id)
  }
  return projected.messages.map((info) => {
    const order = keys.get(info.id)
    const parts = (projected.parts.get(info.id) ?? []).map((part, index) => {
      const restored = cardTool(restoreAttachment(part))
      const position = order ? order.indexOf(semanticKey(info.id, part)) : -1
      return { ...restored, ...displayOf(restored), ...(continued.has(info.id) && restored.type === "text" ? { synthetic: true } : {}), id: partID(info.id, position >= 0 ? position : index) } as Part
    })
    const structured = info.role === "assistant" && info.error ? errors.get(info.id) : undefined
    const named: Message = structured ? ({ ...info, error: turnError((info as AssistantMessage).error!, structured) } as Message) : info
    return { info: named, parts: parts.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)) }
  })
}

// ── 收件箱里排着的用户输入(`#1669`):照落成后的样子投影,id 相同、时间 = 受理时间 ─────────────────────
export function queuedUserMessage(item: SessionInboxInfo): SessionMessageInfo | undefined {
  if (item.type !== "user") return undefined
  return { ...item.payload, id: item.id, type: "user", time: item.time }
}

// ── 回合改动(REQ-142)────────────────────────────────────────────────────────────────────────────
export function withTurnDiffs(messages: MessageWithParts[], diffs: ReadonlyMap<string, readonly unknown[]>) {
  return messages.map((item) => {
    const found = item.info.role === "user" ? diffs.get(item.info.id) : undefined
    return found ? { ...item, info: { ...item.info, summary: { diffs: [...found] } } as Message } : item
  })
}
/** 回合锚:改动挂在最近一条用户消息(attach);引擎插进回合的 synthetic 用前一条用户消息当 from。 */
export function turnAnchor(messages: readonly MessageWithParts[], source: readonly SessionMessageInfo[]) {
  const attach = messages.findLast((item) => item.info.role === "user")?.info.id
  const index = attach ? source.findIndex((message) => message.id === attach) : -1
  const latest = source[index]
  if (!attach || !latest) return undefined
  if (latest.type === "user") return { from: attach, attach }
  if (latest.type !== "synthetic") return undefined
  for (let at = index - 1; at >= 0; at--) {
    if (source[at]!.type === "idle") return { from: attach, attach }
    if (source[at]!.type === "user") return { from: source[at]!.id, attach }
  }
  return undefined
}

/** todowrite 的输入就是清单(2.x 没有 priority,补 medium)。 */
export function todosOf(part: Part): Todo[] | undefined {
  if (part.type !== "tool" || part.tool !== "todowrite") return undefined
  const input = (part.state as { input?: { todos?: Array<{ content: string; status: string }> } }).input
  return input?.todos?.map((item) => ({ content: item.content, status: item.status, priority: "medium" }))
}
