// `#1910` 2b(ADR-056 决定 2、4):一个服务器一份的引擎同步 store —— 原生 `@opencode/client` 的引导读取 + 一条实时事件流
// (services/engine-events.ts 投影)按目录归约成会话列表与状态、消息/分片、回合改动、待办、待审批/提问/MCP 输入、MCP 状态、
// 路径与分支。取代冻结 app 的 `useServerSync`(global-sync + event-reducer),2d 才接线消费方。
//
// 不丢不重(审批与提问):事件流先订上再引导;引导期间经事件了结的 id 记作墓碑、新到的 id 记作「引导中新来的」,引导结果 =
// 引擎列表去掉墓碑 ∪ 引导中新来的(按 id 去重)。断线重连(server.connected)对每个已开的目录重新引导。
// 归约是对普通对象的就地修改(reduceDirectory),store 用 `produce` 包它;不依赖 effect,在 bun 的服务端 Solid 下也可测。
import { createContext, useContext, type JSX } from "solid-js"
import { createStore, produce, reconcile, type SetStoreFunction } from "solid-js/store"
import type { EngineEvent, FileDiff, FormRequest, McpElicitationRequest, McpStatus, Message, Part, Path, PermissionRequest, Project, QuestionRequest, Session, SessionStatus, Todo, VcsInfo } from "../../shared/engine-types"
import type { EngineClient } from "../services/engine-client"
import { pluginsLoaded } from "../../shared/engine-plugins-loaded"
import { streamEngineEvents } from "../services/engine-events"
import { notifySseReconnected } from "../runtime-recovery"
import { createApprovalEngine, createReceiptLedger, toPermissionRequest, toQuestion } from "../services/engine-approvals"
import { authenticateMcp, createMcpControl, toMcpElicitation, windowMcpSignIns } from "../services/engine-mcp-signin"
import { SCOPE_ANCESTRY_MAX_DEPTH } from "./session-tree"
import { LOCATION_VIEW_RENEW_MS, LOCATION_VIEW_RPC } from "../../../../util/src/codepuppy-location-view"

export type DirectoryState = {
  status: "loading" | "ready" | "error"
  path: Path | undefined
  vcs: VcsInfo | undefined
  session: Session[]
  session_status: Record<string, SessionStatus>
  session_error: Record<string, { name: string; data: { message: string } }>
  session_diff: Record<string, FileDiff[]>
  todo: Record<string, Todo[]>
  permission: Record<string, PermissionRequest[]>
  question: Record<string, QuestionRequest[]>
  elicitation: Record<string, McpElicitationRequest[]>
  /** 提问与连接器提问两个转换器都不认的表单(§4.1);"global" 桶照样按目录收。 */
  form: Record<string, FormRequest[]>
  mcp: Record<string, McpStatus>
  message: Record<string, Message[]>
  part: Record<string, Part[]>
  /** 助手 / 命令 / 技能目录变了就加一(消费方据此重取)。 */
  catalog: number
}

export const emptyDirectory = (): DirectoryState => ({
  status: "loading",
  path: undefined,
  vcs: undefined,
  session: [],
  session_status: {},
  session_error: {},
  session_diff: {},
  todo: {},
  permission: {},
  question: {},
  elicitation: {},
  form: {},
  mcp: {},
  message: {},
  part: {},
  catalog: 0,
})

const byID = <T extends { id: string }>(a: T, b: T) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
function upsert<T extends { id: string }>(list: T[], item: T) {
  const index = list.findIndex((entry) => entry.id === item.id)
  if (index >= 0) list[index] = item
  else list.splice(list.findIndex((entry) => entry.id > item.id) >>> 0, 0, item)
}
const drop = <T extends { id: string }>(record: Record<string, T[]>, key: string, id: string) => {
  if (record[key]) record[key] = record[key]!.filter((entry) => entry.id !== id)
}

/** 一个事件归约进一个目录(就地修改)。 */
export function reduceDirectory(state: DirectoryState, event: EngineEvent) {
  switch (event.type) {
    case "session.created":
    case "session.updated": {
      const info = event.properties.info
      if (info.time.archived) state.session = state.session.filter((item) => item.id !== info.id)
      else upsert(state.session, info)
      return
    }
    case "session.deleted": {
      const id = event.properties.sessionID
      state.session = state.session.filter((item) => item.id !== id)
      for (const message of state.message[id] ?? []) delete state.part[message.id]
      for (const key of ["message", "session_status", "session_error", "session_diff", "todo", "permission", "question", "elicitation", "form"] as const) delete state[key][id]
      return
    }
    case "session.usage.updated": {
      const session = state.session.find((item) => item.id === event.properties.sessionID)
      if (session) Object.assign(session, { cost: event.properties.cost ?? session.cost, tokens: event.properties.tokens ?? session.tokens })
      return
    }
    case "session.status":
      state.session_status[event.properties.sessionID] = event.properties.status
      return
    case "session.idle":
      state.session_status[event.properties.sessionID] = { type: "idle" }
      return
    case "session.error":
      state.session_error[event.properties.sessionID] = event.properties.error
      return
    case "session.diff":
      state.session_diff[event.properties.sessionID] = event.properties.diff
      return
    case "todo.updated":
      state.todo[event.properties.sessionID] = event.properties.todos
      return
    case "message.updated":
      upsert((state.message[event.properties.info.sessionID] ??= []), event.properties.info)
      return
    case "message.removed":
      drop(state.message, event.properties.sessionID, event.properties.messageID)
      delete state.part[event.properties.messageID]
      return
    case "message.part.updated":
      upsert((state.part[event.properties.part.messageID] ??= []), event.properties.part)
      return
    case "message.part.delta": {
      const part = state.part[event.properties.messageID]?.find((item) => item.id === event.properties.partID)
      if (part && (part.type === "text" || part.type === "reasoning")) part.text += event.properties.delta
      return
    }
    case "permission.asked":
      upsert((state.permission[event.properties.sessionID] ??= []), event.properties)
      return
    case "permission.replied":
      drop(state.permission, event.properties.sessionID, event.properties.requestID)
      return
    case "question.asked":
      upsert((state.question[event.properties.sessionID] ??= []), event.properties)
      return
    case "question.replied":
    case "question.rejected":
      drop(state.question, event.properties.sessionID, event.properties.requestID)
      return
    case "elicitation.asked":
      upsert((state.elicitation[event.properties.sessionID] ??= []), { ...event.properties })
      return
    case "elicitation.settled":
      drop(state.elicitation, event.properties.sessionID, event.properties.requestID)
      return
    case "form.asked":
      upsert((state.form[event.properties.sessionID] ??= []), { ...event.properties })
      return
    case "form.settled":
      drop(state.form, event.properties.sessionID, event.properties.requestID)
      return
    case "catalog.updated":
      state.catalog++
      return
  }
}

const SETTLES: Partial<Record<EngineEvent["type"], true>> = { "permission.replied": true, "question.replied": true, "question.rejected": true, "elicitation.settled": true, "form.settled": true }
const ASKS: Partial<Record<EngineEvent["type"], true>> = { "permission.asked": true, "question.asked": true, "elicitation.asked": true, "form.asked": true }
const group = <T extends { id: string; sessionID: string }>(items: readonly T[]) =>
  items.reduce<Record<string, T[]>>((all, item) => ((all[item.sessionID] ??= []).push(item), all), {})

type Child = {
  state: DirectoryState
  setState: SetStoreFunction<DirectoryState>
  loaded: Set<string>
  /** #2000 F6:读过消息、此后事件流一直连着的会话 —— 切回来时 store 里的就是现值,不再整页重读、整份替换。重连时清空。 */
  current: Set<string>
  settled: Set<string>
  asked: Map<string, { sessionID: string; id: string }>
  /** 停靠区登记过的会话(引用计数):引导时连它们的整棵子树一起读回(§4.1)。 */
  trees: Map<string, number>
  /** 最近一次落下的引导快照真的读过子树的会话(取快照那一刻登记着的);晚于快照登记的不在其中。 */
  covered: Set<string>
  booting?: Promise<void>
  /** 每次引导加一;被更新的引导顶替的那次丢掉自己的快照。 */
  generation: number
  /** 引导期间到达的事件按到达顺序暂存,快照落下后立刻重放,免得旧快照盖掉新事件。 */
  buffer?: EngineEvent[]
  /** #2000 F5:引擎关掉了这个目录(空闲回收等)而它当时没在看 —— 不立刻重新引导(那会把它重新起起来),再看它时才引导。 */
  stale?: boolean
}
export type EngineSyncListener = (directory: string, event: EngineEvent) => void

const isNotFound = (error: unknown) => /NotFound/.test((error as { name?: string; _tag?: string })?._tag ?? (error as Error)?.name ?? "")

export type EngineSync = ReturnType<typeof createEngineSync>

export function createEngineSync(input: {
  client: EngineClient
  openLink?: (url: string) => void
  onActivity?: () => void
  /** 测试可注入的退避等待,默认是随 signal 取消的 setTimeout。 */
  sleep?: (ms: number, signal: AbortSignal) => Promise<void>
  /** 测试可注入的周期定时器(看着的目录续租约,#2000 D2);默认 setInterval。 */
  every?: (ms: number, run: () => void) => () => void
}) {
  const { client } = input
  const wait =
    input.sleep ??
    ((ms: number, signal: AbortSignal) =>
      new Promise<void>((resolve) => {
        if (signal.aborted) return resolve()
        const timer = setTimeout(resolve, ms)
        signal.addEventListener("abort", () => (clearTimeout(timer), resolve()), { once: true })
      }))
  const api = client.api
  const ledger = createReceiptLedger(createApprovalEngine(api))
  const mcpControl = createMcpControl(api)
  const signIns = windowMcpSignIns
  /** 这份同步(这一个连接身份)的寿命:连接身份换掉、服务器整体卸下时结束;它发起的登录随之以「已取消」结束、撤出登录窗口。
   *  只是停流(活动服务器换走)不算结束 —— 那时登录照样进行。 */
  const lifetime = new AbortController()
  const children = new Map<string, Child>()
  const listeners = new Set<EngineSyncListener>()
  const [global, setGlobal] = createStore({ connected: false, projects: [] as Project[], sessionNotFound: undefined as { directory: string; sessionID: string } | undefined })
  /** 会话 → 所在目录(路由只带会话 id);打开、列出、事件里见过的会话都记下。 */
  const [located, setLocated] = createStore<Record<string, string>>({})
  /** 每个已打开会话往前翻页的游标(没有 = 已到最早)与在途状态。 */
  const [paging, setPaging] = createStore<Record<string, { next?: string; loading: boolean }>>({})
  const locate = (sessionID: string, directory: string) => {
    if (located[sessionID] !== directory) setLocated(sessionID, directory)
  }

  function child(directory: string) {
    const existing = children.get(directory)
    if (existing) return existing
    const [state, setState] = createStore(emptyDirectory())
    const created: Child = { state, setState, loaded: new Set(), current: new Set(), settled: new Set(), asked: new Map(), trees: new Map(), covered: new Set(), generation: 0 }
    children.set(directory, created)
    void bootstrap(directory)
    return created
  }

  async function bootstrap(directory: string) {
    const target = children.get(directory)
    if (!target) return
    target.stale = false
    const generation = ++target.generation
    target.buffer ??= []
    target.settled = new Set()
    target.asked = new Map()
    const at = { location: { directory } }
    const run = (async () => {
      const [path, sessions, active, permissions, forms, mcp, vcs] = await Promise.allSettled([
        client.path(directory),
        client.session.list({ directory, roots: true }),
        client.session.active(),
        api.permission.request.list(at).then((result) => result.data.map(toPermissionRequest)),
        api.form.list(at).then((result) => result.data),
        mcpControl.list(directory),
        client.vcs.get(directory),
      ])
      const fresh = <T extends { id: string; sessionID: string }>(listed: readonly T[], live: readonly T[]) =>
        group([...new Map([...listed, ...live].filter((item) => !target.settled.has(item.id)).map((item) => [item.id, item])).values()])
      const live = <T,>(list: Record<string, T[]>) => Object.values(list).flat().filter((item) => target.asked.has((item as { id: string }).id))
      if (generation !== target.generation) return
      // §4.1:登记过的会话的子树并进同一个引导代次 —— 重连的重新引导也走这里,子树不会被根列表冲掉;读完再判一次代次。
      const roots = sessions.status === "fulfilled" ? [...target.trees.keys()] : []
      const subtree = roots.length ? await readSubtree(directory, roots) : []
      if (generation !== target.generation) return
      target.covered = new Set(roots)
      for (const listed of subtree) locate(listed.id, listed.directory)
      // 列出来的会话也记下所在目录(#1957):否则第一次点开同一工作区里没开过的会话时,工作区键会短暂变成「未知」,
      // 整个对话工作区连同输入框一起重挂。
      if (sessions.status === "fulfilled") for (const listed of sessions.value) locate(listed.id, listed.directory)
      target.setState(
        produce((draft) => {
          if (path.status === "fulfilled") draft.path = path.value
          if (vcs.status === "fulfilled") draft.vcs = vcs.value
          if (mcp.status === "fulfilled") draft.mcp = mcp.value
          if (sessions.status === "fulfilled") draft.session = [...new Map([...sessions.value, ...subtree].map((item) => [item.id, item])).values()].sort(byID)
          if (active.status === "fulfilled") {
            const busy = new Set(active.value)
            for (const id of Object.keys(draft.session_status)) if (!busy.has(id) && draft.session_status[id]!.type !== "idle") draft.session_status[id] = { type: "idle" }
            for (const id of busy) draft.session_status[id] = { type: "busy" }
          }
          if (permissions.status === "fulfilled") draft.permission = fresh(permissions.value, live(draft.permission))
          if (forms.status === "fulfilled") {
            draft.question = fresh(forms.value.flatMap((form) => toQuestion(form) ?? []), live(draft.question))
            draft.elicitation = fresh(forms.value.flatMap((form) => toMcpElicitation(form) ?? []), live(draft.elicitation))
            const generic = forms.value.flatMap((form): FormRequest[] => (toQuestion(form) || toMcpElicitation(form) ? [] : [{ id: form.id, sessionID: form.sessionID, form }]))
            draft.form = fresh(generic, live(draft.form))
          }
          draft.status = sessions.status === "fulfilled" ? "ready" : "error"
        }),
      )
      replay(directory, target)
      for (const failed of [path, sessions, active, permissions, forms, mcp, vcs]) if (failed.status === "rejected") console.error("[engine] bootstrap read failed", directory, failed.reason)
      await Promise.all([...target.loaded].map((sessionID) => syncSession(directory, sessionID).catch((error) => console.error("[engine] session reload failed", sessionID, error))))
    })()
    target.booting = run
    await run.finally(() => {
      if (target.booting === run) target.booting = undefined
      // 引导中途抛错也不能把事件永远压在缓冲里。
      if (generation === target.generation && target.buffer) replay(directory, target)
    })
  }

  /** 逐层读这些会话的子会话(按 parentID;深度上限 SCOPE_ANCESTRY_MAX_DEPTH,访问集合防环)。读不出的那一支记日志、不中断。 */
  async function readSubtree(directory: string, roots: readonly string[]): Promise<Session[]> {
    const found = new Map<string, Session>()
    const visited = new Set(roots)
    let level = [...roots]
    for (let depth = 0; level.length > 0 && depth < SCOPE_ANCESTRY_MAX_DEPTH; depth += 1) {
      const lists = await Promise.allSettled(level.map((parentID) => client.session.list({ directory, parentID })))
      const next: string[] = []
      lists.forEach((listed, index) => {
        if (listed.status === "rejected") return console.error("[engine] child sessions read failed", level[index], listed.reason)
        for (const session of listed.value) {
          if (visited.has(session.id)) continue
          visited.add(session.id)
          found.set(session.id, session)
          next.push(session.id)
        }
      })
      level = next
    }
    return [...found.values()]
  }

  /** 停靠区绑定会话时登记,并补读这棵子树:引导进行中就等它落下 —— 那次快照读过这棵子树就不再读,没读到(登记晚于它取快照)才补。 */
  function trackTree(directory: string, sessionID: string) {
    const target = child(directory)
    const first = !target.trees.has(sessionID)
    target.trees.set(sessionID, (target.trees.get(sessionID) ?? 0) + 1)
    if (first) queueMicrotask(() => void fillTree(directory, target, sessionID).catch((error) => console.error("[engine] child sessions read failed", sessionID, error)))
    let released = false
    return () => {
      if (released) return
      released = true
      const count = (target.trees.get(sessionID) ?? 1) - 1
      if (count > 0) target.trees.set(sessionID, count)
      else target.trees.delete(sessionID)
    }
  }

  async function fillTree(directory: string, target: Child, sessionID: string) {
    if (target.booting) {
      // 等期间又起了新的引导(重连、实例重建)就接着等,判的是最后落下的那次快照。
      while (target.booting) await target.booting.catch(() => {})
      if (target.covered.has(sessionID)) return
    }
    if (!target.trees.has(sessionID)) return
    const generation = target.generation
    const subtree = await readSubtree(directory, [sessionID])
    if (generation !== target.generation || !target.trees.has(sessionID)) return
    // 只补还不在列表里的会话:已有的记录由事件维护,这里换掉它们的对象会让按记录键控的界面重挂、重新登记、再读一遍。
    const missing = subtree.filter((listed) => !target.state.session.some((session) => session.id === listed.id))
    if (!missing.length) return
    for (const listed of missing) locate(listed.id, listed.directory)
    target.setState(produce((draft) => missing.forEach((listed) => upsert(draft.session, listed))))
  }

  /** 打开一个会话:读消息(收件箱、回合改动一起)与会话信息;不在了记 sessionNotFound。 */
  async function syncSession(directory: string, sessionID: string, limit = 80) {
    const target = child(directory)
    target.loaded.add(sessionID)
    locate(sessionID, directory)
    try {
      const [info, page] = await Promise.all([client.session.get(sessionID), client.session.messages(sessionID, { limit })])
      target.setState(
        produce((draft) => {
          upsert(draft.session, info)
          for (const message of draft.message[sessionID] ?? []) delete draft.part[message.id]
          draft.message[sessionID] = page.messages.map((item) => item.info)
          for (const item of page.messages) draft.part[item.info.id] = item.parts
          if (page.diff) draft.session_diff[sessionID] = page.diff
        }),
      )
      target.current.add(sessionID)
      setPaging(sessionID, { next: page.next, loading: false })
    } catch (error) {
      if (!isNotFound(error)) throw error
      target.loaded.delete(sessionID)
      target.current.delete(sessionID)
      setGlobal("sessionNotFound", { directory, sessionID })
    }
  }

  /** 快照落下之后按到达顺序重放引导期间的事件,然后回到直接归约。 */
  function replay(directory: string, target: Child) {
    const pending = target.buffer ?? []
    target.buffer = undefined
    for (const event of pending) reduceInto(directory, target, event)
  }

  function reduceInto(directory: string, target: Child, event: EngineEvent) {
    target.setState(produce((draft) => reduceDirectory(draft, event)))
    // #2000 F5:正看着的目录立刻重新引导;没在看的只记下,不为它把刚关掉的目录又起起来 —— 再看它时(view)才引导。
    if (event.type === "server.instance.disposed") {
      if (directory === viewing) void bootstrap(directory)
      else target.stale = true
    }
    if (event.type === "mcp.status.changed") void mcpControl.list(directory).then((mcp) => target.setState("mcp", reconcile(mcp)), () => {})
    if (event.type === "vcs.branch.updated") void client.vcs.get(directory).then((vcs) => target.setState("vcs", vcs), () => {})
  }

  /** 只知道会话 id 时打开它:先问引擎它在哪个目录,再读消息。 */
  async function openSession(sessionID: string) {
    const known = located[sessionID]
    const directory = known ?? (await client.directories.of(sessionID).catch((error) => (isNotFound(error) ? undefined : Promise.reject(error))))
    if (!directory) return setGlobal("sessionNotFound", { directory: "", sessionID })
    client.directories.remember(sessionID, directory)
    // #2000 F6:切回一个读过、事件一直跟着的会话不重读(重试走 syncSession,照旧重读)。
    if (children.get(directory)?.current.has(sessionID)) return
    await syncSession(directory, sessionID)
  }

  /** 往前读一页更早的消息,并在已有消息之前。 */
  async function loadOlder(sessionID: string) {
    const directory = located[sessionID]
    const cursor = paging[sessionID]?.next
    if (!directory || !cursor || paging[sessionID]?.loading) return
    setPaging(sessionID, "loading", true)
    try {
      const page = await client.session.messages(sessionID, { before: cursor })
      child(directory).setState(
        produce((draft) => {
          const known = new Set((draft.message[sessionID] ?? []).map((message) => message.id))
          const older = page.messages.filter((item) => !known.has(item.info.id))
          draft.message[sessionID] = [...older.map((item) => item.info), ...(draft.message[sessionID] ?? [])]
          for (const item of older) draft.part[item.info.id] = item.parts
        }),
      )
      setPaging(sessionID, { next: page.next, loading: false })
    } catch (error) {
      setPaging(sessionID, "loading", false)
      throw error
    }
  }

  function apply(directory: string, event: EngineEvent) {
    const info = (event.properties as { info?: Session }).info
    if ((event.type === "session.created" || event.type === "session.updated") && info) locate(info.id, info.directory)
    if (event.type === "server.connected") {
      setGlobal("connected", true)
      // DESIGN-v033-core-reliability §4.1 规则 8:连上了 ⇒ 下次断开从 1 秒重新退避;不是第一次连上 ⇒ 告诉停跑的消费链传输已恢复。
      backoff = 1_000
      if (everConnected) notifySseReconnected()
      // #2000 F6:断过线就可能漏了事件,读过的会话下次打开时重读。
      if (everConnected) for (const target of children.values()) target.current.clear()
      everConnected = true
      void refreshProjects()
      // #2000 F5:引擎关掉过、还没再看的目录不在这里起它,再看它时才引导。
      for (const [known, target] of children) if (!target.stale) void bootstrap(known)
    } else if (event.type === "project.updated") {
      setGlobal("projects", produce((list: Project[]) => upsert(list, event.properties)))
    }
    const target = children.get(directory)
    if (target) {
      const id = (event.properties as { requestID?: string; id?: string }).requestID ?? (event.properties as { id?: string }).id
      if (SETTLES[event.type] && id) target.settled.add(id)
      if (ASKS[event.type] && id) target.asked.set(id, { id, sessionID: (event.properties as { sessionID: string }).sessionID })
      if (target.buffer) target.buffer.push(event)
      else reduceInto(directory, target, event)
    }
    for (const listener of listeners) listener(directory, event)
  }

  /**
   * #2000 D2 / F5:窗口正在看的目录(会话或新对话所在的目录;没有 = undefined)。看着的目录续租约 —— 引擎的空闲清理不收走它;
   * 换到一个被关掉过的目录时才重新引导它。
   */
  let viewing: string | undefined
  let stopRenewing: (() => void) | undefined
  const every =
    input.every ??
    ((ms: number, run: () => void) => {
      const timer = setInterval(run, ms)
      return () => clearInterval(timer)
    })
  function view(directory: string | undefined) {
    if (directory === viewing) return
    viewing = directory
    stopRenewing?.()
    stopRenewing = undefined
    if (!directory) return
    const target = children.get(directory)
    if (target?.stale) void bootstrap(directory)
    const tell = () => api.rpc.call({ rpcID: LOCATION_VIEW_RPC.id, method: LOCATION_VIEW_RPC.methods.viewing, location: { directory } })
    // A folder still loading its plugins refuses the first call, and the next renewal is minutes away.
    const renew = () =>
      void tell()
        .catch(() => pluginsLoaded(() => api.plugin.list({ location: { directory } })).then(tell))
        .catch(() => {})
    renew()
    stopRenewing = every(LOCATION_VIEW_RENEW_MS, renew)
  }

  async function refreshProjects() {
    setGlobal("projects", reconcile(await client.project.list().catch(() => global.projects)))
  }

  let controller: AbortController | undefined
  /** 当前这一条事件流;reconnect() 只中止它,不中止整个循环。 */
  let stream: AbortController | undefined
  let resubscribeNow = false
  let backoff = 1_000
  let everConnected = false
  /** 订事件流;断了按 1s → 10s 退避重订(连上过就从 1s 重来)。重订的 server.connected 触发全部目录重新引导。 */
  function start() {
    if (controller) return
    const own = (controller = new AbortController())
    void (async () => {
      while (!own.signal.aborted) {
        const current = (stream = new AbortController())
        await streamEngineEvents(api, apply, { signal: AbortSignal.any([own.signal, current.signal]), internalDirectories: client.internalDirectories, onActivity: input.onActivity, directories: client.directories }).catch((error) =>
          console.error("[engine] event stream failed", error),
        )
        setGlobal("connected", false)
        if (own.signal.aborted) break
        if (resubscribeNow) {
          resubscribeNow = false
          continue
        }
        const delay = backoff
        backoff = Math.min(backoff * 2, 10_000)
        // reconnect() 在退避中途中止 current ⇒ 立刻醒来重订;醒来即用掉这次重订请求,不留给下一次掉线当快路。
        const wake = AbortSignal.any([own.signal, current.signal])
        await wait(delay, wake)
        resubscribeNow = false
      }
    })()
  }

  /** 非终结:中止当前事件流,由 start() 的循环立即重订;不清 store、不换 client、不触发 dispose(§4.1)。 */
  function reconnect(reason: "stream-stall" | "probe-failures" | "probe-recovered") {
    if (!controller || !stream) return
    console.warn("[engine] event stream resubscribing", reason)
    resubscribeNow = true
    stream.abort()
  }

  return {
    client,
    ledger,
    mcp: {
      ...mcpControl,
      /** #2000 20c:登录交给窗口里唯一的登录窗口去办(失败时它留着给「重试」);这里拿到的是窗口关上时的结果。 */
      authenticate: (directory: string | undefined, name: string, signal?: AbortSignal) =>
        signIns.request({
          name,
          signal: signal ? AbortSignal.any([signal, lifetime.signal]) : lifetime.signal,
          attempt: (hooks) =>
            authenticateMcp(api, {
              name,
              directory,
              signal: hooks.signal,
              openLink: input.openLink ?? (() => {}),
              onAttempt: hooks.onAttempt,
              track: (entry) => (hooks.onSignIn({ url: entry.url, paste: entry.paste, complete: entry.complete }), () => {}),
            }),
        }),
    },
    global,
    start,
    reconnect,
    trackTree,
    view,
    dispose: () => (controller?.abort(), (controller = undefined), view(undefined)),
    /** 这份同步不再用了(连接身份换掉、服务器卸下):停流,并结束它发起的登录。 */
    end: () => (lifetime.abort(), controller?.abort(), (controller = undefined), view(undefined)),
    on(listener: EngineSyncListener) {
      listeners.add(listener)
      return () => void listeners.delete(listener)
    },
    /** 一个目录的 store(第一次打开时引导)。 */
    directory(directory: string) {
      const target = child(directory)
      return { state: target.state, ready: () => target.booting ?? Promise.resolve(), refresh: () => bootstrap(directory) }
    },
    session: {
      sync: syncSession,
      open: openSession,
      /** 会话所在目录(还不知道 = undefined)。 */
      directoryOf: (sessionID: string): string | undefined => located[sessionID],
      /** 会话的运行态,只读已经打开的目录(不为它去引导别的目录;左栏的「正在回答」转圈用,#2000)。 */
      status: (sessionID: string): SessionStatus | undefined => {
        const directory = located[sessionID]
        return directory ? children.get(directory)?.state.session_status[sessionID] : undefined
      },
      /** 会话所在目录的 store(还不知道目录 = undefined)。 */
      state(sessionID: string): DirectoryState | undefined {
        const directory = located[sessionID]
        return directory ? child(directory).state : undefined
      },
      history: {
        more: (sessionID: string) => !!paging[sessionID]?.next,
        loading: (sessionID: string) => !!paging[sessionID]?.loading,
        loadMore: loadOlder,
      },
      loaded: (sessionID: string) => {
        const directory = located[sessionID]
        return !!directory && !!children.get(directory)?.loaded.has(sessionID)
      },
    },
    refreshProjects,
    clearSessionNotFound: () => setGlobal("sessionNotFound", undefined),
    /** 测试与无事件流的场合:把一帧直接归约进来。 */
    apply,
  }
}

const EngineSyncContext = createContext<EngineSync>()

/** 服务器级同步的提供者:client 换了(切服务器)就整份换掉。停流归 EngineServerProvider(用户在浏览的服务器那份不随活动服务器换走而停)。 */
export function EngineSyncProvider(props: { sync: EngineSync; children: JSX.Element }) {
  props.sync.start()
  return <EngineSyncContext.Provider value={props.sync}>{props.children}</EngineSyncContext.Provider>
}

export function useServerSync(): EngineSync {
  const value = useContext(EngineSyncContext)
  if (!value) throw new Error("useServerSync() must be used inside <EngineSyncProvider>")
  return value
}

/** 可选读取:不在提供者里(组件挂载件、外壳单测)= undefined。只给「有就接、没有就不接」的可选能力用。 */
export function useServerSyncIfMounted(): EngineSync | undefined {
  return useContext(EngineSyncContext)
}
