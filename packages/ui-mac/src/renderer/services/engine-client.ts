// `#1910` 2b(ADR-056 决定 2):renderer 直接经原生 `@opencode/client/promise` 连引擎 —— 服务器连接身份、按目录的
// 类型化客户端(会话增删改、发送、中止、收件箱、文件、目录、模型)。行为逐条沿用 engine-adapter/opencode2/routes.ts 与
// session-cache.ts 的 2.x 做法(`#1668`、`#1669`、`#1692`、REQ-125 C7、REQ-142),去掉 v1 URL 拦截那一层。
// 本模块不读 stores;同一服务器一个原生客户端(shared/engine-types.ts makeEngineApi)(事件流在客户端内共享一条连接,`#1669` G2)。
import type { AgentInfo, CommandInfo, FileSystemEntry, ModelDefaultOutput, ModelListOutput, ProviderListOutput, SessionMessageInfo } from "@opencode/client/promise"
import { SessionID } from "@opencode/schema/session-id"
import { SessionMessage } from "@opencode/schema/session-message"
import { makeEngineApi, type EngineApi } from "../../shared/engine-types"
import { pluginsLoaded } from "../../shared/engine-plugins-loaded"
import type { Agent, Command, EngineInternalDirectories, FileContent, FileNode, MessageWithParts, Part, Path, Project, Provider, ProviderList, ServerConnection as Conn, Session, Todo } from "../../shared/engine-types"
import { SESSION_DEFAULT_AGENT_KEY } from "../../../../ext/host/shared/permission-tier"
import { withoutTitleAlias } from "../../../../ext/host/shared/codepuppy-model-types"
import { baseID, CONTINUE_METADATA_KEY, syntheticText, todosOf, toMessages, toPrompt, toSession, turnAnchor, withTurnDiffs, type PromptPartInput } from "./engine-shapes"

// ── 服务器连接身份 ─────────────────────────────────────────────────────────────────────────────
export const ServerConnection = {
  key(conn: Conn.Any): Conn.Key {
    if (conn.type === "http") return conn.http.url as Conn.Key
    if (conn.type === "ssh") return `ssh:${conn.host}` as Conn.Key
    return (conn.variant === "wsl" ? `wsl:${conn.distro}` : "sidecar") as Conn.Key
  },
  builtin: (conn: Conn.Any) => conn.type === "sidecar" && conn.variant === "base",
  local: (conn?: Conn.Any) =>
    !!conn && (ServerConnection.builtin(conn) || (conn.type === "http" && /^(https?:\/\/)?(localhost|127\.0\.0\.1)(:|\/|$)/.test(conn.http.url))),
  /** Basic 认证头(sidecar / WSL 由 main 给口令;没有口令的连接不带)。 */
  headers(conn: Conn.Any): Record<string, string> {
    const { username, password } = conn.http
    return password ? { Authorization: `Basic ${btoa(`${username ?? "opencode"}:${password}`)}` } : {}
  },
}

export const NO_INTERNAL_DIRECTORIES: EngineInternalDirectories = { scratch: [], defaultWorkspace: [] }

// ── 会话消息窗口(session-cache.ts):取一页时往前补到窗口里有能当回合起点的消息 ────────────────────
export const MESSAGE_PAGE = 200
const startsTurn = (message: SessionMessageInfo) =>
  message.type === "user" || message.type === "shell" || (message.type === "synthetic" && !!message.description?.trim())

/** `signal`:调用方(事件流的投影)中止时一并中止这些读(DESIGN-v033-core-reliability §4.1)。 */
export async function recentMessages(api: EngineApi, sessionID: string, options: { limit?: number; cursor?: string; through?: string; signal?: AbortSignal }) {
  const read = options.signal ? { signal: options.signal } : undefined
  if (options.limit === undefined && options.cursor === undefined && options.through === undefined) {
    const all: SessionMessageInfo[] = []
    let cursor: string | undefined
    for (;;) {
      const page = await api.message.list({ sessionID, limit: MESSAGE_PAGE, ...(cursor ? { cursor } : { order: "asc" }) }, read)
      all.push(...page.data)
      if (page.data.length < MESSAGE_PAGE || !page.cursor.next) break
      cursor = page.cursor.next
    }
    return { context: all, ids: new Set(all.map((message) => message.id)), next: undefined }
  }
  const limit = options.limit ?? MESSAGE_PAGE
  const first = await api.message.list({ sessionID, limit, ...(options.cursor ? { cursor: options.cursor } : { order: "desc" }) }, read)
  const page = [...first.data]
  const ids = new Set(page.map((message) => message.id))
  const next = first.data.length >= limit && first.cursor.next ? first.cursor.next : undefined
  const older: SessionMessageInfo[] = []
  let cursor = first.cursor.next ?? undefined
  const needsContext = () => {
    if (options.through && ![...older, ...page].some((message) => message.id === options.through)) return true
    const oldest = page.at(-1)
    return !!oldest && !startsTurn(oldest) && !older.some(startsTurn)
  }
  while (cursor && first.data.length >= limit && needsContext()) {
    const more = await api.message.list({ sessionID, limit: MESSAGE_PAGE, cursor }, read)
    older.push(...more.data)
    if (options.through) for (const message of more.data) ids.add(message.id)
    if (more.data.length < MESSAGE_PAGE || !more.cursor.next) break
    cursor = more.cursor.next
  }
  return { context: [...page, ...older].toReversed(), ids, next }
}

/** 会话 → 目录(2.x 的部分事件不带目录)。按客户端记,见过的不再问。 */
export function createSessionDirectories(api: EngineApi) {
  const known = new Map<string, string>()
  return {
    remember: (sessionID: string, directory: string) => void known.set(sessionID, directory),
    async of(sessionID: string, signal?: AbortSignal) {
      const hit = known.get(sessionID)
      if (hit) return hit
      const session = await api.session.get({ sessionID }, signal ? { signal } : undefined)
      known.set(sessionID, session.location.directory)
      return session.location.directory
    },
  }
}

// ── 目录与身份形状 ─────────────────────────────────────────────────────────────────────────────
export function toProject(project: { id: string; canonical: string; vcs?: string } & Record<string, unknown>): Project {
  const { canonical, ...rest } = project
  return { ...rest, worktree: canonical, vcs: project.vcs === "git" ? "git" : undefined } as Project
}

/** `#1669`:Code Puppy 自己的目录不算项目;默认对话目录有了对话才算。 */
export async function isListedProject(api: EngineApi, project: { id: string; canonical: string }, internal: EngineInternalDirectories, signal?: AbortSignal) {
  if (internal.scratch.includes(project.canonical)) return false
  if (!internal.defaultWorkspace.includes(project.canonical)) return true
  const roots = await api.session.list({ project: project.id as never, parentID: null, archived: false, limit: 1 }, signal ? { signal } : undefined)
  return roots.data.length > 0
}

export function toProviderList(providers: ProviderListOutput["data"], models: ModelListOutput["data"], defaultModel: ModelDefaultOutput["data"] | undefined): ProviderList {
  const listed = models.map((model) => ({ ...model, variants: withoutTitleAlias(model.variants) }))
  const all = new Map<string, Provider>()
  for (const provider of providers) all.set(provider.id, { id: provider.id, name: provider.name, source: "custom", env: [], options: provider.settings ?? {}, models: {} })
  const caps = (list: readonly string[]) => ({ text: list.includes("text"), audio: list.includes("audio"), image: list.includes("image"), video: list.includes("video"), pdf: list.includes("pdf") })
  for (const model of listed) {
    const provider = all.get(model.providerID)
    if (!provider) continue
    const cost = model.cost.find((item) => item.tier === undefined) ?? model.cost[0]
    provider.models[model.id] = {
      id: model.id,
      providerID: model.providerID,
      api: { id: model.modelID, url: "", npm: model.package ?? provider.id },
      name: model.name,
      family: model.family,
      capabilities: {
        temperature: false,
        reasoning: false,
        attachment: model.capabilities.input.some((item) => item !== "text"),
        toolcall: model.capabilities.tools,
        input: caps(model.capabilities.input),
        output: caps(model.capabilities.output),
        interleaved: false,
      },
      cost: { input: cost?.input ?? 0, output: cost?.output ?? 0, cache: { read: cost?.cache.read ?? 0, write: cost?.cache.write ?? 0 } },
      limit: model.limit,
      status: model.status,
      options: model.settings ?? {},
      headers: model.headers ?? {},
      release_date: new Date(model.time.released).toISOString().slice(0, 10),
      variants: Object.fromEntries(model.variants.map((variant) => [variant.id, variant.settings ?? {}])),
    }
  }
  const pick = (id: string) => (defaultModel?.providerID === id ? defaultModel : listed.find((item) => item.providerID === id && item.status !== "deprecated"))
  return {
    all: [...all.values()],
    default: Object.fromEntries(providers.flatMap((provider) => (pick(provider.id) ? [[provider.id, pick(provider.id)!.id]] : []))),
    connected: providers.map((provider) => provider.id),
  }
}

export const toAgents = (agents: readonly AgentInfo[]): Agent[] =>
  agents.map((agent) => ({
    name: agent.id,
    description: agent.description,
    mode: agent.mode,
    hidden: agent.hidden,
    temperature: typeof agent.request.settings.temperature === "number" ? agent.request.settings.temperature : undefined,
    topP: typeof agent.request.settings.topP === "number" ? agent.request.settings.topP : undefined,
    color: agent.color,
    permission: agent.permissions.map((rule) => ({ permission: rule.action, pattern: rule.resource, action: rule.effect })),
    model: agent.model && { providerID: agent.model.providerID, modelID: agent.model.id },
    variant: agent.model?.variant,
    prompt: agent.system,
    options: agent.request.settings,
    steps: agent.steps,
  }))

/** 命令 + 技能(source=skill)+ MCP prompt(`<server>:<prompt>`,按已连服务名认回,source=mcp)。 */
export function toCommands(commands: readonly CommandInfo[], skills: ReadonlyArray<{ id: string; description?: string }>, mcpServers: readonly string[] = []): Command[] {
  const servers = new Set(mcpServers.map((server) => server.replace(/[^a-zA-Z0-9_-]/g, "_")))
  const fromMcp = (name: string) => {
    const colon = name.indexOf(":")
    return colon > 0 && colon < name.length - 1 && name.indexOf(":", colon + 1) < 0 && servers.has(name.slice(0, colon))
  }
  return [
    ...commands.map((command): Command => ({ name: command.name, description: command.description, source: fromMcp(command.name) ? "mcp" : "command", template: "", hints: [] })),
    ...skills.map((skill): Command => ({ name: skill.id, description: skill.description, source: "skill", template: "", hints: [] })),
  ]
}

export const toFileNodes = (directory: string, entries: readonly FileSystemEntry[]): FileNode[] =>
  entries.map((entry) => {
    const path = entry.path.replace(/\/$/, "")
    return { name: path.split("/").at(-1) ?? path, path, absolute: `${directory.replace(/\/$/, "")}/${path}`, type: entry.type, ignored: false }
  })

// ── 发送准入(DESIGN-v033-core-reliability §4.7,`#1918`、`#1932`)─────────────────────────────────────
/** 普通发送恒为 queue;steer 只来自停靠区的「立即插入」(features/session-dock/inbox-queue.ts)。 */
export type PromptDelivery = "queue" | "steer"
export type SendFailure =
  | { kind: "definite"; error: "conflict" | "invalid-request" | "session-not-found" | "selection-failed" }
  | { kind: "ambiguous"; cause: "transport" | "timeout" | "server-error" }
export type PromptAdmission = { admitted: true } | { admitted: false; failure: SendFailure }

/** 引擎按 messageID 幂等、先到者赢(core session.ts):同一份提交重发不会重复入队。 */
export const mintMessageID = (): string => SessionMessage.ID.create()
/** 新会话的 id 在按下发送时就铸好(DESIGN-desktop-execution-feedback §4.3):引擎按已有 id 回用,回执丢失再发同一 id 不会多建一个会话。 */
export const mintSessionID = (): string => SessionID.create()

/** 提交快照(composer 与首页 startChat 共用):内容(含落点)不变复用同一 messageID,一改即重铸。 */
export type PromptSubmission = {
  messageID: string
  sessionID?: string
  directory: string
  snapshot: { text: string; parts: unknown[]; agent?: string; model?: { providerID: string; modelID: string }; variant?: string }
}
export function promptSubmission(previous: PromptSubmission | undefined, next: Omit<PromptSubmission, "messageID">): PromptSubmission {
  const key = (item: Omit<PromptSubmission, "messageID">) => JSON.stringify([item.directory, item.sessionID ?? null, item.snapshot])
  if (previous && key(previous) === key(next)) return previous
  return { ...next, messageID: mintMessageID() }
}

const DEFINITE_ERRORS: Record<string, Extract<SendFailure, { kind: "definite" }>["error"]> = {
  ConflictError: "conflict",
  InvalidRequestError: "invalid-request",
  SessionNotFoundError: "session-not-found",
}
const isTimeout = (value: unknown) => value instanceof Error && (value.name === "TimeoutError" || value.name === "AbortError")
/** 带类型的引擎错误 ⇒ definite;传输断开、超时、无类型状态码 ⇒ ambiguous(请求可能已被受理)。 */
export function classifySendFailure(error: unknown): SendFailure {
  const definite = error instanceof Error ? DEFINITE_ERRORS[error.name] : undefined
  if (definite) return { kind: "definite", error: definite }
  if (isTimeout(error)) return { kind: "ambiguous", cause: "timeout" }
  const reason = (error as { reason?: unknown } | undefined)?.reason
  if (reason === "Transport") return { kind: "ambiguous", cause: isTimeout((error as { cause?: unknown }).cause) ? "timeout" : "transport" }
  return { kind: "ambiguous", cause: "server-error" }
}

// ── 客户端 ─────────────────────────────────────────────────────────────────────────────────────
const COMMAND_POLL_MS = 200
const at = (directory?: string) => (directory ? { location: { directory } } : {})

export type EngineClientOptions = {
  fetch?: typeof globalThis.fetch
  internalDirectories?: () => Promise<EngineInternalDirectories>
}

export type EngineClient = ReturnType<typeof createEngineClient>

export function createEngineClient(conn: Conn.Any, options: EngineClientOptions = {}) {
  const origin = conn.http.url.replace(/\/+$/, "")
  const api = makeEngineApi({ baseUrl: origin, fetch: options.fetch, headers: ServerConnection.headers(conn) })
  const directories = createSessionDirectories(api)
  const internalDirectories = options.internalDirectories ?? (async () => NO_INTERNAL_DIRECTORIES)

  async function allSessions(input: Parameters<EngineApi["session"]["list"]>[0]) {
    const out: Awaited<ReturnType<EngineApi["session"]["list"]>>["data"] = []
    let cursor: string | undefined
    for (;;) {
      const page = await api.session.list({ ...input, limit: 200, cursor })
      out.push(...page.data)
      if (page.data.length < 200 || !page.cursor.next) return out
      cursor = page.cursor.next
    }
  }

  /** 档位随每条消息走:不带 = 会话钉住的默认助手(#1776 S-11),钉住的不在了取列表第一项。 */
  async function selectAgent(sessionID: string, agent: string | undefined) {
    if (agent) return void (await api.session.switchAgent({ sessionID, agent }))
    const session = await api.session.get({ sessionID })
    if (!session.agent) return
    const location = { directory: session.location.directory }
    await pluginsLoaded(() => api.plugin.list({ location }))
    const agents = (await api.agent.list({ location })).data
    const fallback = agents.find((item) => item.id === session.metadata?.[SESSION_DEFAULT_AGENT_KEY]) ?? agents[0]
    if (fallback && fallback.id !== session.agent) await api.session.switchAgent({ sessionID, agent: fallback.id })
  }
  const selectModel = async (sessionID: string, model?: { providerID: string; modelID: string }, variant?: string) => {
    if (model) await api.session.switchModel({ sessionID, model: { providerID: model.providerID, id: model.modelID, ...(variant ? { variant } : {}) } })
  }

  /** 精确读这一条消息(DESIGN-desktop-execution-feedback §4.3):读到 ⇒ 已落成;查无此条或读失败都只是「没证实」,不当作没受理。 */
  const messageLanded = (sessionID: string, messageID: string) =>
    api.session.message.get({ sessionID, messageID }).then(
      () => true,
      () => false,
    )

  /** 歧义失败后的只读对账:收件箱含该 id、会话里精确读到同 id 的消息、或对账期间事件流上出现它的入队/投递 ⇒ 已受理。绝不重发。 */
  async function admittedAfterAll(sessionID: string, messageID: string) {
    const watch = new AbortController()
    let seen = false
    void (async () => {
      for await (const event of api.event.subscribe({ types: ["session.inbox.enqueued", "session.inbox.delivered"], signal: watch.signal })) {
        const data = (event as { data?: { sessionID?: unknown; inboxID?: unknown } }).data
        if (data?.sessionID === sessionID && data.inboxID === messageID) return void (seen = true)
      }
    })().catch(() => undefined)
    try {
      const inbox = await api.session.inbox.list({ sessionID }).catch(() => [])
      if (inbox.some((item) => item.id === messageID)) return true
      return (await messageLanded(sessionID, messageID)) || seen
    } finally {
      watch.abort()
    }
  }

  /** 命令那个回合的助手消息;命令没开回合或回合没产出助手消息 ⇒ undefined。 */
  async function commandReply(sessionID: string, after: string | undefined, signal?: AbortSignal): Promise<MessageWithParts | undefined> {
    for (;;) {
      signal?.throwIfAborted()
      const running = sessionID in (await api.session.active())
      const page = await recentMessages(api, sessionID, { limit: 20 })
      const fresh = page.context.filter((message) => after === undefined || message.id > after)
      const assistant = fresh.find((message) => message.type === "assistant")
      const found = assistant && toMessages(sessionID, page.context).find((item) => item.info.id === assistant.id && item.info.role === "assistant")
      if (found) return found
      if (!running || fresh.some((message) => message.type === "idle")) return undefined
      await new Promise((resolve) => setTimeout(resolve, COMMAND_POLL_MS))
    }
  }

  const session = {
    /** `project`:按项目 id 列(工作树 + 沙箱目录的会话都在内),只读库,不为这个目录起引擎实例(#2000 F1)。 */
    async list(input: { project?: string; directory?: string; roots?: boolean; parentID?: string; search?: string } = {}): Promise<Session[]> {
      const sessions = await allSessions({
        ...(input.project ? { project: input.project as never } : input.directory ? { directory: input.directory } : {}),
        ...(input.roots ? { parentID: null } : input.parentID ? { parentID: input.parentID as never } : {}),
        ...(input.search ? { search: input.search } : {}),
      })
      return sessions.map(toSession)
    },
    get: async (sessionID: string) => toSession(await api.session.get({ sessionID })),
    /** 只读核实一次提交是否已受理(收件箱 / 精确读消息 / 核实期间的事件,§4.3);读不到 ≠ 没受理。绝不重发。 */
    landed: (sessionID: string, messageID: string) => admittedAfterAll(sessionID, messageID),
    /** `id` 由调用方预先铸好时,引擎按它回用:同一 id 再建回的是同一个会话(core `Session.create`)。 */
    create: async (input: { id?: string; directory?: string; parentID?: string; title?: string }) =>
      toSession(
        await api.session.create({
          ...(input.id ? { id: input.id as never } : {}),
          ...at(input.directory),
          ...(input.parentID ? { parentID: input.parentID } : {}),
          ...(input.title ? { title: input.title } : {}),
        }),
      ),
    async update(sessionID: string, input: { title?: string; archived?: boolean }) {
      await api.session.update({ sessionID, ...input })
      return toSession(await api.session.get({ sessionID }))
    },
    remove: (sessionID: string) => api.session.remove({ sessionID }),
    fork: async (sessionID: string, before?: string) => toSession(await api.session.fork({ sessionID, ...(before ? { before } : {}) })),
    abort: (sessionID: string) => api.session.interrupt({ sessionID }),
    /** 忙闲:2.x 只给在跑的会话。 */
    active: async () => Object.keys(await api.session.active()),
    /** 发送(不等回复):档位与模型先落到会话,「继续」落成带 CONTINUE 标记的真用户消息。不抛错:失败按 SendFailure 分类,
     *  歧义失败先只读对账(§4.7)。调用方只在 `admitted: true` 之后清草稿。 */
    async promptAsync(
      sessionID: string,
      body: { messageID: string; delivery: PromptDelivery; agent?: string; model?: { providerID: string; modelID: string }; variant?: string; parts: PromptPartInput[] },
    ): Promise<PromptAdmission> {
      try {
        await selectAgent(sessionID, body.agent)
        await selectModel(sessionID, body.model, body.variant)
      } catch (error) {
        // 会话已不存在要照实报出来:调用方据此放弃这个会话(首页重建),而不是一直对着它重试。
        const failure = classifySendFailure(error)
        if (failure.kind === "definite" && failure.error === "session-not-found") return { admitted: false, failure }
        return { admitted: false, failure: { kind: "definite", error: "selection-failed" } }
      }
      const target = { sessionID, id: body.messageID, delivery: body.delivery }
      try {
        const synthetic = syntheticText(body.parts)
        if (synthetic !== undefined) await api.session.prompt({ ...target, text: synthetic, metadata: { [CONTINUE_METADATA_KEY]: true } })
        else {
          const { text, files, agents } = toPrompt(body.parts)
          await api.session.prompt({ ...target, text, ...(files.length ? { files } : {}), ...(agents.length ? { agents } : {}) })
        }
        return { admitted: true }
      } catch (error) {
        const failure = classifySendFailure(error)
        if (failure.kind === "ambiguous" && (await admittedAfterAll(sessionID, body.messageID))) return { admitted: true }
        return { admitted: false, failure }
      }
    },
    /** 斜杠命令(技能经 prompt 的 `skills`);回这条命令那个回合的助手消息,composer 据它对上来源 chip。 */
    async command(sessionID: string, body: { command: string; arguments?: string; agent?: string; model?: string; variant?: string }, signal?: AbortSignal) {
      await selectAgent(sessionID, body.agent)
      const [providerID, ...rest] = body.model?.split("/") ?? []
      if (providerID && rest.length) await selectModel(sessionID, { providerID, modelID: rest.join("/") }, body.variant)
      const location = { directory: await directories.of(sessionID) }
      await pluginsLoaded(() => api.plugin.list({ location }))
      const skills = await api.skill.list({ location })
      if (skills.data.some((skill) => skill.id === body.command)) {
        const admitted = await api.session.prompt({ sessionID, text: body.arguments ?? "", skills: [{ id: body.command }], delivery: "queue" })
        return commandReply(sessionID, admitted.id, signal)
      }
      const newest = (await api.message.list({ sessionID, limit: 1, order: "desc" })).data[0]?.id
      await api.session.command({ sessionID, name: body.command, text: body.arguments ?? "", delivery: "queue" })
      return commandReply(sessionID, newest, signal)
    },
    async shell(sessionID: string, command: string, agent?: string) {
      await selectAgent(sessionID, agent)
      await api.session.shell({ sessionID, command })
    },
    summarize: (sessionID: string) => api.session.compact({ sessionID }),
    async revert(sessionID: string, messageID: string) {
      await api.session.revert.stage({ sessionID, messageID })
      return toSession(await api.session.get({ sessionID }))
    },
    async unrevert(sessionID: string) {
      await api.session.revert.clear({ sessionID })
      return toSession(await api.session.get({ sessionID }))
    },
    /** 最近 `limit` 条(或全部)+ 最近一个回合的改动;`before` 翻更早的页。取不到改动不让会话打不开。排着的输入不在这里:
     *  停靠区自己读收件箱,时间线只投影已送达的消息(DESIGN-desktop-execution-feedback §4.3)。 */
    async messages(sessionID: string, input: { limit?: number; before?: string } = {}) {
      const page = await recentMessages(api, sessionID, { limit: input.limit, cursor: input.before })
      const listed = toMessages(sessionID, page.context).filter((item) => page.ids.has(baseID(item.info.id)))
      if (input.before) return { messages: listed, next: page.next }
      const anchor = turnAnchor(listed, page.context)
      const diff = anchor ? await api.session.diff({ sessionID, from: anchor.from }).catch((error) => void console.error("[engine] turn diff failed", sessionID, error)) : undefined
      const messages = anchor && diff ? withTurnDiffs(listed, new Map([[anchor.attach, diff]])) : listed
      return { messages, next: page.next, diff: diff ?? undefined }
    },
    /** 清单 = 最近一次 todowrite 的输入;从最近一页往前找到即停(`#1692`)。 */
    async todo(sessionID: string): Promise<Todo[]> {
      let cursor: string | undefined
      for (;;) {
        const page = await recentMessages(api, sessionID, { limit: MESSAGE_PAGE, cursor })
        const last = toMessages(sessionID, page.context).flatMap((item) => item.parts).findLast((part: Part) => part.type === "tool" && part.tool === "todowrite")
        const todos = last && todosOf(last)
        if (todos) return todos
        if (!page.next) return []
        cursor = page.next
      }
    },
    diff: (sessionID: string, from: string) => api.session.diff({ sessionID, from }),
  }

  const project = {
    async list() {
      const [projects, internal] = await Promise.all([api.project.list(), internalDirectories()])
      const listed = await Promise.all(projects.map((item) => isListedProject(api, item, internal)))
      return projects.filter((_, index) => listed[index]).map((item) => toProject(item))
    },
    async current(directory?: string) {
      const location = await api.location.get(at(directory))
      const found = (await api.project.list()).find((item) => item.id === location.project.id)
      return toProject(found ?? { id: location.project.id, canonical: location.project.canonical, time: { created: 0, updated: 0 }, sandboxes: [] })
    },
    update: async (projectID: string, input: { name?: string; icon?: never; commands?: never }) => toProject(await api.project.update({ projectID, ...input })),
  }

  async function path(directory?: string): Promise<Path> {
    const location = await api.location.get(at(directory))
    return { home: "", state: "", config: "", worktree: location.project.canonical, directory: location.directory }
  }

  const catalog = {
    agents: async (directory?: string) => toAgents((await api.agent.list(at(directory))).data),
    async commands(directory?: string) {
      const [commands, skills, servers] = await Promise.all([
        api.command.list(at(directory)),
        api.skill.list(at(directory)),
        api.mcp.list(at(directory)).then((list) => list.data.filter((server) => server.status.status === "connected").map((server) => server.name), () => []),
      ])
      return toCommands(commands.data, skills.data, servers)
    },
    skills: async (directory?: string) => (await api.skill.list(at(directory))).data,
    async providers(directory?: string) {
      const [providers, models, fallback] = await Promise.all([api.provider.list(at(directory)), api.model.list(at(directory)), api.model.default(at(directory)).catch(() => undefined)])
      return toProviderList(providers.data, models.data, fallback?.data)
    },
    async models(directory?: string) {
      const listed = await api.model.list(at(directory))
      return { ...listed, data: listed.data.map((model) => ({ ...model, variants: withoutTitleAlias(model.variants) })) }
    },
  }

  const file = {
    async list(directory: string, sub = ""): Promise<FileNode[]> {
      const listed = await api.file.list({ ...at(directory), ...(sub ? { path: sub } : {}) })
      // 条目 path 恒相对请求的 location(项目根),不相对 sub:基准永远是项目根,否则子目录名会被拼两次(#1942)。
      return toFileNodes(directory, listed.data)
    },
    async read(directory: string, filePath: string, signal?: AbortSignal): Promise<FileContent> {
      const url = `${origin}/api/fs/read/${filePath.split("/").map(encodeURIComponent).join("/")}?location%5Bdirectory%5D=${encodeURIComponent(directory)}`
      const response = await (options.fetch ?? globalThis.fetch)(url, { headers: ServerConnection.headers(conn), signal })
      if (!response.ok) throw Object.assign(new Error(`File not found: ${filePath}`), { name: "NotFoundError", status: response.status })
      const mime = response.headers.get("content-type")?.split(";")[0]?.trim() ?? "application/octet-stream"
      const bytes = new Uint8Array(await response.arrayBuffer())
      if (mime.startsWith("text/") || mime === "application/json") return { type: "text", content: new TextDecoder().decode(bytes) }
      let binary = ""
      for (const byte of bytes) binary += String.fromCharCode(byte)
      return { type: "binary", content: btoa(binary), encoding: "base64", mimeType: mime }
    },
    async find(directory: string, query: string, input: { dirs?: boolean; limit?: number } = {}) {
      const found = await api.file.find({ ...at(directory), query, ...(input.dirs === undefined ? {} : { type: input.dirs ? ("directory" as const) : ("file" as const) }), ...(input.limit ? { limit: input.limit } : {}) })
      return found.data.flatMap((entry) => (entry.path === "/" || entry.path === "" ? [] : [entry.path]))
    },
    status: async (directory: string) => (await api.vcs.status(at(directory))).data,
  }

  const vcs = {
    async get(directory: string) {
      const data = (await api.vcs.get(at(directory))).data as { branch?: { current?: string; default?: string } }
      return { branch: data.branch?.current, default_branch: data.branch?.default }
    },
    diff: async (directory: string, mode: "working" | "branch" | "committed" = "working") => (await api.vcs.diff({ ...at(directory), mode })).data,
  }

  return {
    api,
    origin,
    connection: conn,
    directories,
    internalDirectories,
    health: async () => ({ healthy: true as const, version: (await api.server.info()).version }),
    path,
    session,
    project,
    catalog,
    file,
    vcs,
  }
}

