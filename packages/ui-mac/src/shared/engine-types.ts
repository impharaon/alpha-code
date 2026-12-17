// ADR-056 决定 2 / `#1910` 2b:Code Puppy 自有的引擎领域类型 —— renderer 的 services/stores 与 2d 改写后的消费方
// (时间线、停靠区、审阅、文件栏、侧栏、定制中心、审批卡)只读这里,不再取冻结 v1 SDK(`@opencode-ai/*`)或
// `engine-adapter/contract/*`。形状沿用今天消费方读的那份(0.1.26 界面认的字段),只列被读到的;2.x 引擎自己的类型
// 只按需从 `@opencode/client/promise` 取纯类型。
import { OpenCode as EngineLibrary, type FileDiffInfo, type FormInfo, type McpServer, type OpenCodeClient, type OpenCodeEvent, type PermissionRequest as EnginePermissionRequest, type SessionStructuredError } from "@opencode/client/promise"

// ── 原生引擎客户端 ─────────────────────────────────────────────────────────────────────────────
// 引擎客户端库的标识符只在这里出现一次:renderer/ 的品牌门禁(i18n/locale-regression.test.ts)按大写产品名扫源码,
// 库的 API 名不是界面品牌,所以 renderer 一侧经下面三个别名用它。
export type EngineApi = OpenCodeClient
export type EngineRawEvent = OpenCodeEvent
export const makeEngineApi = (options: Parameters<typeof EngineLibrary.make>[0]): EngineApi => EngineLibrary.make(options)

// ── 服务器连接 ─────────────────────────────────────────────────────────────────────────────────
export namespace ServerConnection {
  type Base = { displayName?: string; label?: string }
  export type HttpBase = { url: string; username?: string; password?: string }
  export type Http = { type: "http"; http: HttpBase; authToken?: boolean } & Base
  export type Sidecar = { type: "sidecar"; http: HttpBase } & ({ variant: "base" } | { variant: "wsl"; distro: string }) & Base
  export type Ssh = { type: "ssh"; host: string; http: HttpBase } & Base
  export type Any = Http | Sidecar | Ssh
  export type Key = string & { _brand: "Key" }
}

/** main 持有的 Code Puppy 自己的目录(引擎工作目录、默认对话目录),项目清单按它筛(`#1669`)。 */
export type EngineInternalDirectories = { scratch: string[]; defaultWorkspace: string[] }

// ── 会话与消息 ─────────────────────────────────────────────────────────────────────────────────
export type Tokens = { total?: number; input: number; output: number; reasoning: number; cache: { read: number; write: number } }

export type FileDiff = FileDiffInfo

export type Session = {
  id: string
  slug: string
  projectID: string
  workspaceID?: string
  directory: string
  path?: string
  parentID?: string
  cost?: number
  tokens?: Tokens
  title: string
  agent?: string
  model?: { id: string; providerID: string; variant?: string }
  version: string
  time: { created: number; updated: number; compacting?: number; archived?: number }
  revert?: { messageID: string; partID?: string; snapshot?: string }
}

/**
 * 一个回合归谁(DESIGN-desktop-execution-feedback §4.1):以终态事件对应的 `idle` 消息为锚,向前找到的持久用户输入带
 * 自动化运行元数据 ⇒ `automation`;不带 ⇒ `user`;锚或输入找不到 ⇒ `unknown`。通用完成提醒只给 `user`,出错提醒不给 `automation`。
 */
export type TurnOwner = "user" | "automation" | "unknown"

export type SessionStatus =
  | { type: "idle" }
  /** `#1946`(DESIGN-v033 §4.8):bootstrap 由 session.active() 得知忙碌时尚无阶段事实,留空直到下一个事件。 */
  | { type: "busy"; phase?: TurnPhase }
  | { type: "retry"; attempt: number; message: string; metadata?: { codepuppyNetLayer: string; codepuppyNetHost?: string } | { codepuppyFailureCode: string }; next: number }

/** 回合阶段:由流上既有事件投影,`since` 取进入该阶段的事件时间;界面只显示已等待时长,不设上限或超时动作。 */
export type TurnPhase =
  /** 空闲会话收到 session.inbox.enqueued,到 session.execution.started 之前(忙碌会话的排队条目由停靠区呈现) */
  | { kind: "admitted"; since: number }
  /** session.execution.started / session.step.started,本步尚无 text/reasoning 起始 */
  | { kind: "awaiting-first-token"; since: number }
  /** session.text.started|delta、session.reasoning.started|delta */
  | { kind: "streaming"; since: number }
  /** session.tool.input.started|called → tool.success|failed */
  | { kind: "running-tool"; since: number; toolCallID: string }

/** 用户消息上的模型引用(v1 形状)。输入框/模型选择器选中的是 `ModelSelection`,两者同义不同形。 */
export type ModelRef = { providerID: string; modelID: string; variant?: string }

/** 输入框与模型选择器选中的模型(2.x `/api/model` 的 id 形状)。 */
export type ModelSelection = { id: string; providerID: string; variant?: string }

/** 2.x `/api/model` 的一项:模型选择器读 `variants`、`status`、`limit.context`,输入框读 `capabilities.input`。 */
export type ModelInfo = {
  id: string
  providerID: string
  family?: string
  name: string
  capabilities: { tools: boolean; input: string[]; output: string[] }
  variants: Array<{ id: string; headers: Record<string, string>; body: Record<string, unknown> }>
  status: "alpha" | "beta" | "deprecated" | "active"
  enabled: boolean
  limit: { context: number; input?: number; output: number }
} & Record<string, unknown>

export type UserMessage = {
  id: string
  sessionID: string
  role: "user"
  time: { created: number }
  summary?: { title?: string; body?: string; diffs: FileDiff[] }
  agent: string
  model: ModelRef
}

/** 回合错误卡按 name 与 data 认原因(timeline-model.ts turnErrorOf)。 */
export type MessageError = {
  name: string
  data: { message: string; metadata?: Record<string, unknown>; statusCode?: number; responseBody?: string } & Record<string, unknown>
}

export type AssistantMessage = {
  id: string
  sessionID: string
  role: "assistant"
  time: { created: number; completed?: number }
  error?: MessageError
  parentID: string
  modelID: string
  providerID: string
  variant?: string
  mode: string
  agent: string
  path: { cwd: string; root: string }
  cost: number
  tokens: Tokens
  finish?: string
  /** 压缩摘要回合的助手消息。 */
  summary?: boolean
}

export type Message = UserMessage | AssistantMessage

type PartBase = { id: string; sessionID: string; messageID: string }
export type TextPart = PartBase & { type: "text"; text: string; synthetic?: boolean; metadata?: Record<string, unknown> }
export type ReasoningPart = PartBase & { type: "reasoning"; text: string; time: { start: number; end?: number } }
export type FilePart = PartBase & {
  type: "file"
  mime: string
  filename?: string
  url: string
  source?:
    | { type: "file"; text: { value: string; start: number; end: number }; path: string }
    | { type: "resource"; text: { value: string; start: number; end: number }; clientName: string; uri: string }
}
export type AgentPart = PartBase & { type: "agent"; name: string; source?: { value: string; start: number; end: number } }
export type CompactionPart = PartBase & { type: "compaction"; auto: boolean }

type ToolInput = Record<string, unknown>
export type ToolState =
  | { status: "pending"; input: ToolInput; raw: string }
  | { status: "running"; input: ToolInput; title?: string; metadata?: Record<string, unknown>; time: { start: number } }
  | {
      status: "completed"
      input: ToolInput
      output: string
      title: string
      metadata: Record<string, unknown>
      time: { start: number; end: number }
      attachments?: FilePart[]
    }
  | { status: "error"; input: ToolInput; error: string; metadata?: Record<string, unknown>; time: { start: number; end: number } }
/** `display` = ADR-041 的来源快照,原样从 `state.metadata.codepuppyDisplay` 搬来。 */
export type ToolPart = PartBase & { type: "tool"; callID: string; tool: string; display?: unknown; state: ToolState; metadata?: Record<string, unknown> }

export type Part = TextPart | ReasoningPart | FilePart | AgentPart | CompactionPart | ToolPart
export type MessageWithParts = { info: Message; parts: Part[] }

export type Todo = { content: string; status: string; priority: string }

// ── 项目、目录、目录树 ─────────────────────────────────────────────────────────────────────────
export type Project = {
  id: string
  worktree: string
  vcs?: "git"
  name?: string
  icon?: { url?: string; override?: string; color?: string }
  commands?: { start?: string }
  time: { created: number; updated?: number; initialized?: number }
  sandboxes: string[]
}

export type Path = { home: string; state: string; config: string; worktree: string; directory: string }
export type FileNode = { name: string; path: string; absolute: string; type: "file" | "directory"; ignored: boolean }
export type FileContent =
  | { type: "text"; content: string }
  | { type: "binary"; content: string; encoding: "base64"; mimeType: string }
export type VcsInfo = { branch?: string; default_branch?: string }

// ── 目录:助手、命令、模型 ─────────────────────────────────────────────────────────────────────
export type Agent = {
  name: string
  description?: string
  mode: string
  hidden?: boolean
  temperature?: number
  topP?: number
  color?: string
  permission: Array<{ permission: string; pattern: string; action: string }>
  model?: { providerID: string; modelID: string }
  variant?: string
  prompt?: string
  options: Record<string, unknown>
  steps?: number
}

export type Command = { name: string; description?: string; source: "command" | "mcp" | "skill"; template: string; hints: string[] }

export type ProviderModel = {
  id: string
  providerID: string
  api: { id: string; url: string; npm: string }
  name: string
  family?: string
  capabilities: {
    temperature: boolean
    reasoning: boolean
    attachment: boolean
    toolcall: boolean
    input: Record<"text" | "audio" | "image" | "video" | "pdf", boolean>
    output: Record<"text" | "audio" | "image" | "video" | "pdf", boolean>
    interleaved: boolean
  }
  cost: { input: number; output: number; cache: { read: number; write: number } }
  limit: unknown
  status?: string
  options: Record<string, unknown>
  headers: Record<string, string>
  release_date: string
  variants: Record<string, Record<string, unknown>>
}
export type Provider = { id: string; name: string; source: string; env: string[]; options: Record<string, unknown>; models: Record<string, ProviderModel> }
export type ProviderList = { all: Provider[]; default: Record<string, string>; connected: string[] }

// ── MCP ────────────────────────────────────────────────────────────────────────────────────────
/** 2.x 状态五种;failed 带 Code Puppy 登记码时 `code` 读回(`#1724`,定制中心据 `dependency_missing` 给「重新安装」)。 */
export type McpStatus = McpServer["status"] & { code?: string }

/** 进行中的 MCP 登录(OAuth)。 */
/** 一次连接器登录,由窗口里唯一的登录窗口去办(#2000 20c):打开时与「重试」时各跑一次尝试,关上时把结果交回发起方。 */
export interface McpSignInRequest {
  readonly id: string
  readonly name: string
  /** 跑一次尝试;浏览器那边开始等待时经 `onSignIn` 交出地址与「交回回调地址」。 */
  attempt(hooks: {
    signal: AbortSignal
    onAttempt?: (attempt: { integrationID: string; attemptID: string }) => void
    onSignIn: (entry: { url: string; paste: boolean; complete: (url: string) => Promise<void> }) => void
  }): Promise<McpStatus>
  /** 窗口关上:发起方拿到这个结果。 */
  settle(status: McpStatus): void
}
export interface McpSignIns {
  list(): readonly McpSignInRequest[]
  subscribe(listener: () => void): () => void
}

export type ElicitationOption = { readonly value: string; readonly label: string }
type FieldBase = { readonly key: string; readonly title?: string; readonly description?: string; readonly required?: boolean }
export type ElicitationField =
  | (FieldBase & {
      readonly type: "string"
      readonly format?: "email" | "uri" | "date" | "date-time"
      readonly minLength?: number
      readonly maxLength?: number
      readonly pattern?: string
      readonly placeholder?: string
      readonly default?: string
      readonly options?: readonly ElicitationOption[]
    })
  | (FieldBase & { readonly type: "number" | "integer"; readonly minimum?: number; readonly maximum?: number; readonly default?: number })
  | (FieldBase & { readonly type: "boolean"; readonly default?: boolean })
  | (FieldBase & {
      readonly type: "multiselect"
      readonly options: readonly ElicitationOption[]
      readonly minItems?: number
      readonly maxItems?: number
      readonly default?: readonly string[]
    })
  | { readonly key: string; readonly type: "external"; readonly url: string; readonly title?: string; readonly description?: string }

/** `sessionID` 为 "global" 表示不归某个会话(连接或列工具时问的),归它所在的目录。 */
export type McpElicitationRequest = {
  readonly id: string
  readonly sessionID: string
  readonly server: string
  readonly title: string
  readonly message?: string
  readonly fields: readonly ElicitationField[]
}
export type ElicitationValue = string | number | boolean | readonly string[]
export type McpElicitationSettled = { readonly sessionID: string; readonly requestID: string }
/**
 * 提问与连接器提问两个转换器都不认的表单(DESIGN-v033-plugins-preview-office §4.1):`id`、`sessionID` 抄自 `form`
 * (同步 store 按顶层的 id 与 sessionID 记账),`form` 原样携带引擎的 Form.Info,不改协议。`sessionID` 可为 "global"。
 */
export type FormRequest = { readonly id: string; readonly sessionID: string; readonly form: FormInfo }
export type FormSettled = { readonly sessionID: string; readonly requestID: string }
export type McpElicitationReply =
  | { readonly action: "accept"; readonly content: Readonly<Record<string, ElicitationValue>> }
  | { readonly action: "decline" }
  | { readonly action: "cancel" }

// ── 审批与提问 ─────────────────────────────────────────────────────────────────────────────────
/** 引擎交出的待审请求(审批卡、定制中心读的形状)。 */
export type PermissionRequest = {
  id: string
  sessionID: string
  permission: string
  patterns: string[]
  metadata: Record<string, unknown>
  always: string[]
  tool?: { messageID: string; callID: string }
}

/**
 * 2.x 审批请求 → 自有形状(I7a):action → permission、resources → patterns、save → always;工具来源 → tool。
 * 能力轴(没有 metadata.policy)的 subagent → task、shell → bash(审批卡据此画委派卡与命令卡)。
 * main(`directory-write-approval` 的回复前重读)与 renderer(事件投影、引导读取)共用这一份。
 */
export function toPermissionRequest(request: EnginePermissionRequest): PermissionRequest {
  const capability = request.metadata?.policy === undefined
  return {
    id: request.id,
    sessionID: request.sessionID,
    permission: capability && request.action === "subagent" ? "task" : capability && request.action === "shell" ? "bash" : request.action,
    patterns: request.resources,
    always: request.save ?? [],
    metadata: request.metadata ?? {},
    tool: request.source?.type === "tool" ? { messageID: request.source.messageID, callID: request.source.id } : undefined,
  }
}

export type PermissionDecision = "once" | "always" | "reject"

/** 审批面消费的请求:`fingerprint` = 交出时的快照指纹(sha256),决定提交时据它判陈旧。 */
export type ApprovalRequest = {
  id: string
  sessionID: string
  fingerprint: string
  subject: { kind: "agent"; id: string }
  action: string
  resources: string[]
  scope: { kind: "session"; sessionID: string }
  expiresAt: null
  save?: string[]
  metadata?: Record<string, unknown>
  source?: ApprovalSource
}

export type ApprovalCommand = { decisionID: string; decision: PermissionDecision; requestFingerprint: string; message?: string }

export type ApprovalReceipt = {
  requestID: string
  sessionID: string
  requestFingerprint: string
  decisionID: string
  decision: PermissionDecision
  message?: string
  committedAt: number
  resolvedRequestIDs: string[]
}

/** 审批或提问来自哪次工具调用。 */
export type ApprovalSource = { type: "tool"; messageID: string; callID: string }

export type QuestionInfo = {
  question: string
  header: string
  options: Array<{ label: string; description: string }>
  multiple?: boolean
  custom?: boolean
}

export type QuestionRequest = {
  id: string
  sessionID: string
  questions: QuestionInfo[]
  tool?: { messageID: string; callID: string }
}

// ── 事件(services 投影、stores 归约)─────────────────────────────────────────────────────────
export type EngineEventMap = {
  "server.connected": Record<string, never>
  "server.instance.disposed": { directory: string }
  "catalog.updated": Record<string, never>
  "project.updated": Project
  "session.created": { info: Session }
  "session.updated": { info: Session }
  "session.deleted": { sessionID: string; info?: Session }
  "session.status": { sessionID: string; status: SessionStatus }
  "session.idle": { sessionID: string; owner: TurnOwner }
  "session.error": { sessionID: string; error: MessageError; owner: TurnOwner }
  "session.usage.updated": { sessionID: string; cost?: number; tokens?: Tokens }
  "session.diff": { sessionID: string; diff: FileDiff[] }
  "message.updated": { info: Message }
  "message.removed": { sessionID: string; messageID: string }
  "message.part.updated": { part: Part }
  "message.part.delta": { sessionID: string; messageID: string; partID: string; field: "text"; delta: string }
  "todo.updated": { sessionID: string; todos: Todo[] }
  /** #1994 design §4.6:收件箱事件原样转给 sync.on 订阅者(排队栏);`created` 取自引擎事件帧。 */
  "session.inbox.enqueued": { sessionID: string; inboxID: string; item: { type: string; payload?: unknown; delivery: "steer" | "queue" }; created?: number }
  "session.inbox.delivered": { sessionID: string; inboxID: string }
  "session.inbox.cancelled": { sessionID: string; inboxID: string }
  "session.inbox.delivery.changed": { sessionID: string; inboxID: string; delivery: "steer" | "queue" }
  "permission.asked": PermissionRequest
  "permission.replied": { sessionID: string; requestID: string; reply: string }
  "question.asked": QuestionRequest
  "question.replied": { sessionID: string; requestID: string; answers: string[][] }
  "question.rejected": { sessionID: string; requestID: string }
  "elicitation.asked": McpElicitationRequest
  "elicitation.settled": McpElicitationSettled
  "form.asked": FormRequest
  "form.settled": FormSettled
  "mcp.status.changed": Record<string, unknown>
  "mcp.resources.changed": Record<string, unknown>
  "file.watcher.updated": { file: string; event: "add" | "unlink" | "change" }
  "vcs.branch.updated": Record<string, unknown>
  "reference.updated": Record<string, unknown>
  "pty.created": Record<string, unknown>
  "pty.updated": Record<string, unknown>
  "pty.exited": Record<string, unknown>
  "pty.deleted": Record<string, unknown>
}
export type EngineEventType = keyof EngineEventMap
export type EngineEvent = { [T in EngineEventType]: { type: T; properties: EngineEventMap[T] } }[EngineEventType]
/** directory 为 "global" 表示不属于某个目录。 */
export type EngineFrame = { directory: string; event: EngineEvent }

export type EngineStructuredError = SessionStructuredError
