// `#1910` 2b:把原生 `api.event.subscribe()` 的 2.x 事件投影成自有事件帧(shared/engine-types.ts EngineFrame),交给
// stores 归约。投影规则逐条沿用 engine-adapter/opencode2/events.ts(`#1668`、`#1669`、F1、F3、U1、REQ-142、I-01),只是
// 不再编码成 v1 SSE 文本:
//   · 直通 pty.*、vcs.branch.updated、reference.updated、mcp status/resources;filesystem.changed → file.watcher.updated;
//   · location.shutdown → server.instance.disposed;agent/command/skill.updated → catalog.updated;project.updated(筛掉
//     Code Puppy 自己的目录);permission.* / form.*(提问、MCP elicitation);
//   · session.execution.* 合成 session.status / idle / error;会话属性变化重取会话;
//   · 消息:流式增量直接转 message.part.delta;结构性事件后按存储重取最近一页,只发有变化的;收件箱排着的先投影,投递时换成落成那条,
//     撤回时删掉;
//     回退提交删掉的逐条 message.removed;回合边界取逐回合 diff(session.diff + 挂回用户消息 + 文件变化)。
import type { SessionMessageInfo } from "@opencode/client/promise"
import { SessionMessage } from "@opencode/schema/session-message"
import { AUTOMATION_RUN_METADATA_KEY } from "../../shared/automation-types"
import type { EngineApi, EngineRawEvent, EngineEvent, EngineInternalDirectories, Part, Session, TurnOwner, TurnPhase } from "../../shared/engine-types"
import { answersOf, toPermissionRequest, toQuestion } from "./engine-approvals"
import { createSessionDirectories, isListedProject, MESSAGE_PAGE, NO_INTERNAL_DIRECTORIES, recentMessages, toProject } from "./engine-client"
import { toMcpElicitation } from "./engine-mcp-signin"
import { markStartupTimeline } from "../startup-timeline"
import { baseID, contentKeys, errorData, partID, queuedUserMessage, todosOf, toMessages, toSession, turnAnchor, withTurnDiffs } from "./engine-shapes"

export type EngineEmit = (directory: string, event: EngineEvent) => void

export const SNAPSHOT_WINDOW = 20
const set = (...items: string[]) => new Set(items)
const sessionEvents = (...names: string[]) => new Set(names.map((name) => `session.${name}`))
export const SNAPSHOT_EVENTS = sessionEvents(
  ...["inbox.enqueued", "inbox.delivered", "inbox.delivery.changed", "step.started", "step.streamed", "step.ended", "step.failed", "text.ended", "reasoning.ended"],
  ...["tool.input.started", "tool.input.ended", "tool.called", "tool.progress", "tool.success", "tool.failed", "synthetic", "skill.activated"],
  ...["shell.started", "shell.ended", "compaction.started", "compaction.ended", "compaction.failed", "message.content.updated"],
  ...["revert.staged", "revert.cleared", "revert.committed"],
)
const SESSION_INFO_EVENTS = sessionEvents(
  ...["renamed", "moved", "archived", "unarchived", "metadata.updated", "agent.selected", "model.selected", "permissions", "forked"],
  ...["revert.staged", "revert.cleared", "revert.committed", "execution.started", "execution.succeeded", "execution.failed", "execution.interrupted"],
)
/** 2.x 不发 session.status / idle:回合以 execution.succeeded|failed|interrupted 收尾,在这里合成。 */
export const TURN_END_EVENTS = set("session.execution.succeeded", "session.execution.failed", "session.execution.interrupted")
export const TURN_DIFF_EVENTS = set("session.step.ended", ...TURN_END_EVENTS)
/** #1994 design §4.6:四类收件箱事件除了投影时间线,也原样交给 sync.on 订阅者(排队栏)。 */
const INBOX_EVENTS = set("session.inbox.enqueued", "session.inbox.delivered", "session.inbox.cancelled", "session.inbox.delivery.changed")
const PASS_THROUGH = set("pty.created", "pty.updated", "pty.exited", "pty.deleted", "vcs.branch.updated", "reference.updated", "mcp.status.changed", "mcp.resources.changed")
const WATCH_EVENTS: Record<string, "add" | "unlink" | "change"> = { added: "add", deleted: "unlink", modified: "change" }
const SHELL_POLL_MS = 250
const STREAM_EVENTS = set("session.text.started", "session.text.delta", "session.reasoning.started", "session.reasoning.delta")
const TOOL_START_EVENTS = set("session.tool.input.started", "session.tool.called")
const shellPreview = (text: string) => (text.length <= 30_000 ? text : "...\n\n" + text.slice(-30_000))

/**
 * 回合归属(DESIGN-desktop-execution-feedback §4.1):终态事件 `eventID` 对应的 `idle` 消息是锚(引擎以事件 ID 派生它的 ID);
 * 从锚往前找最近一条用户输入 —— 合成的后继输入(回流、后台作业结果)不算,仍归它之前的那条;用户自己的 shell 输入算人工。
 * 那条输入带自动化运行元数据 ⇒ automation;锚不在这一页、或锚前没有输入(例如原输入在送达前被撤回,只剩一次空结算)⇒ unknown。
 */
export function turnOwner(context: readonly SessionMessageInfo[], eventID: unknown): TurnOwner {
  if (typeof eventID !== "string" || !eventID) return "unknown"
  const anchor = SessionMessage.ID.fromEvent(eventID)
  const at = context.findIndex((message) => message.id === anchor && message.type === "idle")
  for (let index = at - 1; at > 0 && index >= 0; index--) {
    const message = context[index]!
    if (message.type === "shell") return "user"
    if (message.type !== "user") continue
    return typeof message.metadata?.[AUTOMATION_RUN_METADATA_KEY] === "string" ? "automation" : "user"
  }
  return "unknown"
}

/**
 * `signal`(DESIGN-v033-core-reliability §4.1,#1919 R1):这条事件流的中止信号。投影里的每次 HTTP 读都带着它,中止即断;
 * 中止之后这个投影器一帧也不再发 —— 迟到的应答写不回已经换了新流的 store。
 */
export function createProjector(
  api: EngineApi,
  write: EngineEmit,
  internalDirectories: () => Promise<EngineInternalDirectories> = async () => NO_INTERNAL_DIRECTORIES,
  signal?: AbortSignal,
  /** 会话 → 目录的那一份记账;缺省自建。同步 store 传客户端那一份,事件里见过的会话目录只记一处(§4.1)。 */
  directories: ReturnType<typeof createSessionDirectories> = createSessionDirectories(api),
) {
  const emit: EngineEmit = (directory, event) => {
    if (!signal?.aborted) write(directory, event)
  }
  const read = signal ? { signal } : undefined
  const blocks = new Map<string, string[]>()
  const emitted = new Map<string, string>()
  const sessions = new Map<string, Session>()
  const turnDiffs = new Map<string, readonly unknown[]>()
  const reported = new Map<string, { anchor: string; files: Map<string, string> }>()
  /** F1:运行中工具的进度只在 tool.progress 事件里;按调用 id 记下,投影前并回 running 状态,调用结束即丢。 */
  const progress = new Map<string, Record<string, unknown>>()
  const staged = new Map<string, { boundary: string; doomed: Set<string>; ids: Set<string> }>()
  const queued = new Map<string, Map<string, SessionMessageInfo>>()
  const delivered = new Map<string, Set<string>>()
  /** `#1946`:会话 → 当前回合阶段(只在回合进行中存在);阶段换了才合成一次 session.status。 */
  const phases = new Map<string, TurnPhase>()
  /** `#1946`:本投影器自己确认过的会话状态(进入阶段 ⇒ busy、重试 ⇒ retry、回合结束 ⇒ idle);没确认过的准入前问一次引擎。 */
  const statuses = new Map<string, "idle" | "busy" | "retry">()
  /** `#1946`:会话 → 正在跑的工具调用;还有一个在跑,阶段就停在 running-tool。 */
  const tools = new Map<string, Set<string>>()
  /** 回合已结束(含用户停止)的会话:原轮迟到的流 / 工具帧不把它重新标成生成中,下一轮开始才清(DESIGN-desktop-execution-feedback §4.3)。 */
  const settled = new Set<string>()
  /** 本轮已经出过第一段输出的会话(§4.6 性能区间:第一输出只记一次;每送达一条输入重新计)。 */
  const outputted = new Set<string>()
  /** 会话 → 最近送达的那条输入的 id(= 提交时的 messageID):回合记点按它归到哪一次提交(§4.6)。 */
  const inputs = new Map<string, string>()
  /** §4.6 回合记点:关联值(会话、提交的 messageID)+ 引擎事件时间 eventAt;渲染时点由时间线桥自带。无正文、无路径。 */
  const markTurn = (
    name: "renderer.turn.accepted" | "renderer.turn.delivered" | "renderer.turn.step" | "renderer.turn.first_output" | "renderer.turn.settled",
    sessionID: string,
    created: number | undefined,
    extra: Record<string, unknown>,
  ) => {
    const fields = Object.entries(extra).filter((entry): entry is [string, string] => typeof entry[1] === "string")
    markStartupTimeline(name, { sessionID, ...Object.fromEntries(fields), ...(created === undefined ? {} : { eventAt: created }) })
  }

  const withProgress = (source: readonly SessionMessageInfo[]) =>
    progress.size === 0
      ? source
      : source.map((message) =>
          message.type !== "assistant"
            ? message
            : ({
                ...message,
                content: message.content.map((item) =>
                  item.type === "tool" && item.state.status === "running" && progress.has(item.id) ? { ...item, state: { ...item.state, metadata: { ...progress.get(item.id), ...item.state.metadata } } } : item,
                ),
              } as SessionMessageInfo),
        )
  const remember = (key: string, value: unknown) => {
    const encoded = JSON.stringify(value)
    if (emitted.get(key) === encoded) return false
    emitted.set(key, encoded)
    if (emitted.size > 5_000) emitted.delete(emitted.keys().next().value!)
    return true
  }
  const noteStaged = (sessionID: string, context: readonly SessionMessageInfo[], listed: ReturnType<typeof toMessages>) => {
    const pending = staged.get(sessionID)
    const from = pending ? context.findIndex((message) => message.id === pending.boundary || pending.doomed.has(message.id)) : -1
    if (!pending || from < 0) return
    for (const message of context.slice(from)) pending.doomed.add(message.id)
    for (const { info } of listed) if (pending.doomed.has(baseID(info.id))) pending.ids.add(info.id)
  }

  function todo(directory: string, sessionID: string, part: Part) {
    const todos = todosOf(part)
    if (todos && remember(`todo:${sessionID}`, todos)) emit(directory, { type: "todo.updated", properties: { sessionID, todos } })
  }

  /** F3:助手改了哪些文件从回合改动里出,只报变化;同一回合先报后消失的报 unlink。 */
  function fileChanges(directory: string, sessionID: string, anchor: string, diff: readonly unknown[]) {
    const previous = reported.get(sessionID)
    const before = previous?.anchor === anchor ? previous.files : new Map<string, string>()
    const after = new Map<string, string>()
    for (const entry of diff as Array<{ file?: unknown; status?: unknown; patch?: unknown }>) {
      if (typeof entry.file !== "string" || typeof entry.status !== "string" || !(entry.status in WATCH_EVENTS)) continue
      after.set(entry.file, `${entry.status}\n${String(entry.patch ?? "")}`)
      if (before.get(entry.file) !== after.get(entry.file)) emit(directory, { type: "file.watcher.updated", properties: { file: entry.file, event: WATCH_EVENTS[entry.status]! } })
    }
    for (const file of before.keys()) if (!after.has(file)) emit(directory, { type: "file.watcher.updated", properties: { file, event: "unlink" } })
    reported.set(sessionID, { anchor, files: after })
  }

  async function snapshot(directory: string, sessionID: string, refreshTurnDiff = false) {
    const page = await recentMessages(api, sessionID, { limit: SNAPSHOT_WINDOW, signal })
    for (const message of page.context) if (message.type === "assistant") blocks.set(message.id, contentKeys(message.content))
    const listed = toMessages(sessionID, withProgress(page.context))
    noteStaged(sessionID, page.context, listed)
    const anchor = turnAnchor(listed, page.context)
    if (refreshTurnDiff && anchor) {
      const diff = await api.session.diff({ sessionID, from: anchor.from }, read).catch((error) => void (signal?.aborted || console.error("[engine] turn diff failed", sessionID, anchor.from, error)))
      if (diff) {
        turnDiffs.set(anchor.attach, diff)
        emit(directory, { type: "session.diff", properties: { sessionID, diff } })
        fileChanges(directory, sessionID, anchor.from, diff)
      }
    }
    // DESIGN-desktop-execution-feedback §4.3:时间线只投影已送达的消息;排着的输入由停靠区自己读收件箱呈现,不在两处各显示一次。
    const replaced = delivered.get(sessionID)
    delivered.delete(sessionID)
    for (const { info, parts } of withTurnDiffs(listed, turnDiffs)) {
      const replacing = !!replaced?.has(info.id)
      if (replacing) emit(directory, { type: "message.removed", properties: { sessionID, messageID: info.id } })
      if (remember(`message:${info.id}`, info) || replacing) emit(directory, { type: "message.updated", properties: { info } })
      for (const part of parts) {
        if (remember(`part:${part.id}`, part) || replacing) emit(directory, { type: "message.part.updated", properties: { part } })
        todo(directory, sessionID, part)
      }
    }
    return page.context
  }

  /**
   * 终态事件的回合归属(DESIGN-desktop-execution-feedback §4.1):锚在快照里、锚前却还没有输入(窗口恰好从带说明的合成回流开始,
   * 原输入更早)⇒ 从最新往旧逐页读,直到读到锚之前实际所属的那条输入;整段会话都没有才是 unknown。
   */
  async function settledOwner(sessionID: string, context: readonly SessionMessageInfo[], eventID: unknown): Promise<TurnOwner> {
    const owner = turnOwner(context, eventID)
    if (owner !== "unknown" || typeof eventID !== "string" || !eventID) return owner
    const anchor = SessionMessage.ID.fromEvent(eventID)
    if (!context.some((message) => message.id === anchor && message.type === "idle")) return owner
    const desc: SessionMessageInfo[] = []
    let cursor: string | undefined
    for (;;) {
      const page = await api.message.list({ sessionID, limit: MESSAGE_PAGE, ...(cursor ? { cursor } : { order: "desc" }) }, read)
      desc.push(...page.data)
      const found = turnOwner(desc.toReversed(), eventID)
      if (found !== "unknown" || page.data.length < MESSAGE_PAGE || !page.cursor.next) return found
      cursor = page.cursor.next
    }
  }

  /** 流式块的 part id:块的语义键在该消息里第几个出现;中途接上的先按存储初始化。 */
  async function streamPartID(sessionID: string, messageID: string, key: string) {
    let keys = blocks.get(messageID)
    if (!keys) {
      const message = (await recentMessages(api, sessionID, { through: messageID, signal })).context.find((item) => item.id === messageID)
      keys = message?.type === "assistant" ? contentKeys(message.content) : []
      blocks.set(messageID, keys)
    }
    if (!keys.includes(key)) keys.push(key)
    return partID(messageID, keys.indexOf(key))
  }

  /** 运行中 shell 的输出按字节游标轮询(2.x 没有推送),照 0.1.26 的截法并进进度、重发那个工具 part。 */
  async function streamShell(directory: string, sessionID: string, messageID: string, callID: string, shellID: string) {
    let cursor = 0
    let output = ""
    const id = await streamPartID(sessionID, messageID, `tool:${callID}`)
    while (progress.has(callID) && !signal?.aborted) {
      const page = await api.shell.output({ id: shellID, cursor, location: { directory } }, read).catch((error) => void (progress.has(callID) && !signal?.aborted && console.error("[engine] shell output read failed", shellID, error)))
      if (!page || !progress.has(callID) || signal?.aborted) return
      cursor = page.data.cursor
      if (page.data.output) {
        output = shellPreview(output + page.data.output)
        progress.set(callID, { ...progress.get(callID), output })
        const last = emitted.get(`part:${id}`)
        const part = last ? (JSON.parse(last) as Part) : undefined
        if (part?.type === "tool" && part.state.status === "running") {
          part.state.metadata = { ...part.state.metadata, output }
          if (remember(`part:${id}`, part)) emit(directory, { type: "message.part.updated", properties: { part } })
        }
      }
      await new Promise((resolve) => setTimeout(resolve, SHELL_POLL_MS))
    }
  }

  /** 由事件推下一个阶段;不改阶段 ⇒ undefined。 */
  function nextPhase(sessionID: string, type: string, data: { id?: unknown }, previous: TurnPhase | undefined, since: number): TurnPhase | undefined {
    if (type === "session.execution.started" || type === "session.step.started") {
      tools.delete(sessionID)
      return { kind: "awaiting-first-token", since }
    }
    if (STREAM_EVENTS.has(type)) return previous?.kind === "streaming" ? undefined : { kind: "streaming", since }
    if (TOOL_START_EVENTS.has(type) && typeof data.id === "string") {
      tools.set(sessionID, (tools.get(sessionID) ?? new Set()).add(data.id))
      return previous?.kind === "running-tool" && previous.toolCallID === data.id ? undefined : { kind: "running-tool", since, toolCallID: data.id }
    }
    if ((type === "session.tool.success" || type === "session.tool.failed") && typeof data.id === "string") {
      const running = tools.get(sessionID)
      running?.delete(data.id)
      if (previous?.kind !== "running-tool") return undefined
      // 并发工具:还有在跑的,停在 running-tool(换成最近开始的那个,阶段起点不变);全跑完才回到等首个 token。
      const remaining = running ? [...running].at(-1) : undefined
      if (remaining === undefined) return { kind: "awaiting-first-token", since }
      return previous.toolCallID === data.id ? { kind: "running-tool", since: previous.since, toolCallID: remaining } : undefined
    }
    return undefined
  }
  /** 准入只给确认空闲的会话:重试中、或引导时就在跑(这个投影器还没见过)的会话,排队不改它的状态。 */
  async function confirmedIdle(sessionID: string) {
    const known = statuses.get(sessionID)
    if (known) return known === "idle"
    const active = await api.session.active().catch((error) => void console.error("[engine] active sessions read failed", error))
    if (!active) return false
    const idle = !(sessionID in active)
    statuses.set(sessionID, idle ? "idle" : "busy")
    return idle
  }
  function enter(directory: string, sessionID: string, next: TurnPhase) {
    phases.set(sessionID, next)
    statuses.set(sessionID, "busy")
    emit(directory, { type: "session.status", properties: { sessionID, status: { type: "busy", phase: next } } })
  }
  async function phase(
    directory: string,
    sessionID: string,
    type: string,
    data: { id?: unknown; inboxID?: unknown; assistantMessageID?: unknown; item?: { type?: unknown; delivery?: unknown } },
    created: number | undefined,
  ) {
    const since = created ?? Date.now()
    // 回合结束与重试都由既有合成状态表达;重试之后的下一个事件重新进入阶段。
    if (TURN_END_EVENTS.has(type) || type === "session.retry.scheduled") {
      phases.delete(sessionID)
      tools.delete(sessionID)
      statuses.set(sessionID, type === "session.retry.scheduled" ? "retry" : "idle")
      if (type !== "session.retry.scheduled") {
        settled.add(sessionID)
        outputted.delete(sessionID)
        markTurn("renderer.turn.settled", sessionID, created, { messageID: inputs.get(sessionID), end: type.slice("session.execution.".length) })
        inputs.delete(sessionID)
      }
      return
    }
    if (type === "session.execution.started") {
      settled.delete(sessionID)
      outputted.delete(sessionID)
    }
    // 送达的这条输入开始算它自己的等待:之后的模型步骤、第一输出、结算都归它。
    if (type === "session.inbox.delivered" && typeof data.inboxID === "string") {
      inputs.set(sessionID, data.inboxID)
      outputted.delete(sessionID)
      markTurn("renderer.turn.delivered", sessionID, created, { messageID: data.inboxID })
    }
    // 只有用户的发送准入空闲会话:合成条目(不续跑的切计划、空闲时子任务完成)不一定开回合;忙碌会话的排队条目由停靠区呈现。
    if (type === "session.inbox.enqueued") {
      if (data.item?.type !== "user") return
      markTurn("renderer.turn.accepted", sessionID, created, { messageID: data.inboxID, delivery: data.item.delivery })
      if (phases.has(sessionID) || !(await confirmedIdle(sessionID))) return
      settled.delete(sessionID)
      return enter(directory, sessionID, { kind: "admitted", since })
    }
    if (settled.has(sessionID)) return
    if (type === "session.step.started") markTurn("renderer.turn.step", sessionID, created, { messageID: inputs.get(sessionID), assistantMessageID: data.assistantMessageID })
    // 第一输出 = 本轮第一段文字 / 推理流,或先于它们开始的工具调用(工具先行的回合)。
    const output = STREAM_EVENTS.has(type) ? (type.startsWith("session.text.") ? "text" : "reasoning") : TOOL_START_EVENTS.has(type) ? "tool" : undefined
    if (output && !outputted.has(sessionID)) {
      outputted.add(sessionID)
      markTurn("renderer.turn.first_output", sessionID, created, { messageID: inputs.get(sessionID), kind: output })
    }
    const previous = phases.get(sessionID)
    const next = nextPhase(sessionID, type, data, previous, since)
    if (!next || (next.kind === previous?.kind && next.kind !== "running-tool")) return
    enter(directory, sessionID, next)
  }

  async function sessionInfo(directory: string, sessionID: string, type: "session.created" | "session.updated") {
    const info = toSession(await api.session.get({ sessionID }, read))
    sessions.set(sessionID, info)
    emit(directory, { type, properties: { info } })
  }

  return async function project(event: EngineRawEvent) {
    const frame = event as unknown as { type: string; created?: number; location?: { directory?: string }; data: any }
    const data = frame.data ?? {}
    const type = frame.type
    if (type === "server.connected") return emit("global", { type, properties: {} })
    const sessionID: string | undefined = typeof data.sessionID === "string" ? data.sessionID : undefined
    if (sessionID && frame.location?.directory) directories.remember(sessionID, frame.location.directory)
    // form.created 的会话 id 在 data.form.sessionID(不在顶层):照样记下它的目录;"global" 不是会话。
    const formSession: unknown = type === "form.created" ? data.form?.sessionID : undefined
    if (typeof formSession === "string" && formSession !== "global" && frame.location?.directory) directories.remember(formSession, frame.location.directory)
    const directory = frame.location?.directory ?? (sessionID ? await directories.of(sessionID, signal).catch(() => "global") : "global")

    if (PASS_THROUGH.has(type)) return emit(directory, { type, properties: data } as EngineEvent)
    if (type === "location.shutdown") return emit(directory, { type: "server.instance.disposed", properties: { directory } })
    // `model.updated`:引擎为这个目录重新登记了模型(改项目配置、插件登记服务商、换凭据,不换代)。
    if (type === "agent.updated" || type === "command.updated" || type === "skill.updated" || type === "model.updated") return emit(directory, { type: "catalog.updated", properties: {} })
    if (event.type === "project.updated") {
      if (!(await isListedProject(api, event.data, await internalDirectories(), signal))) return
      return emit(directory, { type: "project.updated", properties: toProject(event.data) })
    }
    if (event.type === "permission.asked") return emit(directory, { type: "permission.asked", properties: toPermissionRequest(event.data) })
    if (type === "permission.replied") return emit(directory, { type, properties: data })
    if (type === "form.created") {
      const question = toQuestion(data.form)
      if (question) return emit(directory, { type: "question.asked", properties: question })
      const elicitation = toMcpElicitation(data.form)
      if (elicitation) return emit(directory, { type: "elicitation.asked", properties: elicitation })
      // §2.3 停止条件的诊断:只记身份与落点,不记正文。
      console.debug("[engine] generic form", { id: data.form.id, sessionID: data.form.sessionID, kind: data.form.metadata?.kind, directory })
      return emit(directory, { type: "form.asked", properties: { id: data.form.id, sessionID: data.form.sessionID, form: data.form } })
    }
    if (type === "form.replied" || type === "form.cancelled") {
      const ids = { sessionID: data.sessionID as string, requestID: data.id as string }
      emit(directory, { type: "elicitation.settled", properties: ids })
      emit(directory, { type: "form.settled", properties: ids })
      return emit(directory, type === "form.replied" ? { type: "question.replied", properties: { ...ids, answers: answersOf(data.answer) } } : { type: "question.rejected", properties: ids })
    }
    if (type === "filesystem.changed") return emit(directory, { type: "file.watcher.updated", properties: { file: data.file, event: data.event } })
    if (!sessionID) return
    await phase(directory, sessionID, type, data, frame.created)
    if (INBOX_EVENTS.has(type)) emit(directory, { type, properties: type === "session.inbox.enqueued" ? { ...data, created: frame.created } : data } as EngineEvent)

    if (type === "session.created") return sessionInfo(directory, sessionID, "session.created")
    if (type === "session.deleted") return emit(directory, { type, properties: { sessionID, ...(sessions.has(sessionID) ? { info: sessions.get(sessionID) } : {}) } })
    if (type === "session.usage.updated") return emit(directory, { type, properties: data })
    if (type === "session.text.started" || type === "session.reasoning.started") {
      const kind = type === "session.text.started" ? "text" : "reasoning"
      const messageID = data.assistantMessageID as string
      const id = await streamPartID(sessionID, messageID, `${kind}:${data.ordinal}`)
      const part = { id, sessionID, messageID, type: kind, text: "", ...(kind === "reasoning" ? { time: { start: frame.created ?? Date.now() } } : {}) } as Part
      if (remember(`part:${id}`, part)) emit(directory, { type: "message.part.updated", properties: { part } })
      return
    }
    if (type === "session.text.delta" || type === "session.reasoning.delta") {
      const kind = type === "session.text.delta" ? "text" : "reasoning"
      const messageID = data.assistantMessageID as string
      const id = await streamPartID(sessionID, messageID, `${kind}:${data.ordinal}`)
      emitted.delete(`part:${id}`)
      return emit(directory, { type: "message.part.delta", properties: { sessionID, messageID, partID: id, field: "text", delta: data.delta } })
    }
    if (type === "session.tool.input.started") await streamPartID(sessionID, data.assistantMessageID, `tool:${data.id}`)
    if (type === "session.tool.progress") {
      progress.set(data.id, data.metadata ?? {})
      if (typeof data.metadata?.shellID === "string") void streamShell(directory, sessionID, data.assistantMessageID, data.id, data.metadata.shellID)
    }
    if (type === "session.tool.success" || type === "session.tool.failed") progress.delete(data.id)
    if (type === "session.revert.staged") {
      const boundary = data.revert.messageID as string
      staged.set(sessionID, { boundary, doomed: new Set(), ids: new Set() })
      const page = await recentMessages(api, sessionID, { through: boundary, signal })
      noteStaged(sessionID, page.context, toMessages(sessionID, page.context))
    }
    if (type === "session.inbox.enqueued") {
      const message = queuedUserMessage({ ...data.item, id: data.inboxID, sessionID, time: { created: frame.created ?? Date.now() } })
      if (message) queued.set(sessionID, (queued.get(sessionID) ?? new Map()).set(message.id, message))
    }
    if (type === "session.inbox.delivered") {
      queued.get(sessionID)?.delete(data.inboxID)
      if (queued.get(sessionID)?.size === 0) queued.delete(sessionID)
      delivered.set(sessionID, (delivered.get(sessionID) ?? new Set()).add(data.inboxID))
    }
    // 排着的输入被撤回(删掉、改回输入框):停靠区随撤回事件移行;时间线本来就没有它。
    if (type === "session.inbox.cancelled" && queued.get(sessionID)?.delete(data.inboxID)) {
      if (queued.get(sessionID)?.size === 0) queued.delete(sessionID)
      // `#1946`:准入后、开跑前撤回了最后一条排着的发送 ⇒ 不会有回合,回到空闲(不是回合结束,不发 session.idle)。
      if (phases.get(sessionID)?.kind === "admitted" && !queued.has(sessionID)) {
        phases.delete(sessionID)
        statuses.set(sessionID, "idle")
        emit(directory, { type: "session.status", properties: { sessionID, status: { type: "idle" } } })
      }
    }
    if (type === "session.revert.cleared") staged.delete(sessionID)
    if (type === "session.revert.committed") {
      const pending = staged.get(sessionID)
      staged.delete(sessionID)
      if (pending && pending.boundary === data.to) for (const messageID of pending.ids) emit(directory, { type: "message.removed", properties: { sessionID, messageID } })
    }
    // DESIGN-desktop-execution-feedback §4.3:回合结束(含真实中断)独立结算忙闲与停止控件 —— 随这一帧的消息页 / 会话详情读取
    // 失败只影响各自的详情(由下一帧快照与重新同步恢复),不把会话卡在「正在停止」或生成中。
    const turnEnd = TURN_END_EVENTS.has(type)
    const settleRead = <T,>(read: Promise<T>) =>
      turnEnd ? read.catch((error) => void (signal?.aborted || console.error("[engine] turn-end read failed", type, sessionID, error))) : read
    const context = SNAPSHOT_EVENTS.has(type) || TURN_DIFF_EVENTS.has(type) ? await settleRead(snapshot(directory, sessionID, TURN_DIFF_EVENTS.has(type))) : undefined
    if (SESSION_INFO_EVENTS.has(type)) await settleRead(sessionInfo(directory, sessionID, "session.updated"))

    if (type === "session.retry.scheduled")
      return emit(directory, { type: "session.status", properties: { sessionID, status: { type: "retry", attempt: data.attempt, ...errorData(data.error?.message ?? ""), next: data.at } } })
    // 归属的逐页读只决定提醒;读失败按归属不明(不发完成提醒),忙闲与停止控件照常结算。
    const owner = turnEnd
      ? await settledOwner(sessionID, context ?? [], (frame as { id?: unknown }).id).catch((error): TurnOwner => {
          if (!signal?.aborted) console.error("[engine] turn owner read failed", type, sessionID, error)
          return "unknown"
        })
      : "unknown"
    if (type === "session.execution.failed") emit(directory, { type: "session.error", properties: { sessionID, error: { name: "UnknownError", data: errorData(data.error?.message ?? "") }, owner } })
    if (TURN_END_EVENTS.has(type)) {
      emit(directory, { type: "session.status", properties: { sessionID, status: { type: "idle" } } })
      emit(directory, { type: "session.idle", properties: { sessionID, owner } })
    }
  }
}

/**
 * 订阅引擎事件流并投影;中止即退订。单个事件投影失败只记下,不断流。
 * 中止时正在投影的那一帧不等它读完(它的读已随信号中止,迟到的应答也发不出去),立即返回,好让调用方马上重订。
 */
export async function streamEngineEvents(
  api: EngineApi,
  emit: EngineEmit,
  options: {
    signal: AbortSignal
    internalDirectories?: () => Promise<EngineInternalDirectories>
    /** 事件流上收到任何一帧(含心跳注释帧)。 */
    onActivity?: () => void
    /** 会话 → 目录的记账(客户端那一份)。 */
    directories?: ReturnType<typeof createSessionDirectories>
  },
) {
  const { signal } = options
  const project = createProjector(api, emit, options.internalDirectories, signal, options.directories)
  const aborted = new Promise<void>((resolve) => (signal.aborted ? resolve() : signal.addEventListener("abort", () => resolve(), { once: true })))
  try {
    for await (const event of api.event.subscribe({ signal, onActivity: options.onActivity })) {
      await Promise.race([project(event).catch((error) => void (signal.aborted || console.error("[engine] event projection failed", event.type, error))), aborted])
      if (signal.aborted) return
    }
  } catch (error) {
    if (!signal.aborted) throw error
  }
}
