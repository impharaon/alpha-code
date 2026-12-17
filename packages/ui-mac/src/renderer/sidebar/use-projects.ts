import { setSessionNetworkTier } from "../codepuppy-ui/network-egress"
// Data layer for the alpha sidebar: the list of projects and, per project, its root
// conversations. We talk to the local engine through the native client (services/engine-client,
// ADR-056 决定 2). We keep a single read client and a single event subscription, and patch a
// Solid store in place so the sidebar stays live.

import { createStore, produce } from "solid-js/store"
import { createEffect, onCleanup, type Accessor } from "solid-js"
import type { EngineEvent, ModelSelection as ModelRef, Session } from "../../shared/engine-types"
import { classifySendFailure, type EngineClient, type SendFailure } from "../services/engine-client"
import { baseID, queuedUserMessage, toMessages } from "../services/engine-shapes"
import type { McpAuthenticator } from "../extensions/package-account-auth"
import type { SidecarGenerationState } from "../../preload/types"
import { projectLabel } from "./route"
import { stageSend, failSends } from "../codepuppy-ui/pending-sends"
import { hiddenProjects } from "./sidebar-state"
import { isUnderSkippedWorktree, shouldSkipWorktree } from "./worktree-filter"
import {
  hasRuntimeRecoveryBridge,
  notifyCatalogUpdated,
  notifySseReconnected,
  subscribeRuntimeRecovery,
} from "../runtime-recovery"
import { markStartupTimeline } from "../startup-timeline"
import { refreshAccountSummary } from "../account-summary"
import { nextEngineRetryDelay } from "../codepuppy-ui/model-picker-logic"
import { tierAgent, v1CommandModelFields, v1PromptModelFields, type PermMode } from "../codepuppy-ui/composer-state"

/**
 * I8:renderer 只拿到引擎源地址;认证头由 main 对引擎源补上(`#1668`)。`events` = 壳层同一服务器的事件流
 * (stores/engine-sync 的 `on`),是唯一的事件来源 —— 没给就没有事件(组件测试自己注入假的);`client` = 该服务器唯一的原生客户端
 * (EngineServer.client),hook 不再自建(DESIGN-v033-core-reliability §4.3)。
 */
export interface ServerInfo {
  baseUrl: string
  fetch?: typeof fetch
  events?: (listener: (directory: string, event: EngineEvent) => void) => () => void
  /** 连接器授权走窗口的同一份登录登记(登录对话框据此显示)。 */
  auth?: McpAuthenticator
  /** 该服务器唯一的原生客户端 = EngineServer.client(key)。 */
  client: EngineClient
}

export interface CodePuppySession {
  id: string
  title: string
  directory: string
  projectID: string
  updated: number
}

export interface CodePuppyProject {
  id: string
  worktree: string
  name: string
  /** Stored avatar color key (project.icon.color), if the server assigned one. */
  color?: string
  /** All directories whose sessions belong to this project: [worktree, ...sandboxes]. opencode
   *  scopes a project's sessions across these (see home.tsx `directories()`), so we must too. */
  directories: string[]
  sessions: CodePuppySession[]
  /** Sessions have been fetched at least once. */
  loaded: boolean
}

export interface CodePuppyProjectsStore {
  projects: CodePuppyProject[]
  ready: boolean
  error: boolean
}

export interface CodePuppyProjectsApi {
  store: CodePuppyProjectsStore
  /** Re-fetch the project list + each project's sessions. Backs the sidebar's error-retry (B11). */
  reload(): Promise<void>
  /** Eagerly create a real session in a project directory and return its id (or undefined on
   *  failure). We create up front — rather than navigating to opencode's draft — because the
   *  draft is a *tab*, and the alpha redesign hides the tab strip, so a draft would have no
   *  representation in our sidebar. Creating means the new chat shows immediately. */
  createSession(worktree: string): Promise<string | undefined>
  /** Create a session AND send the first message (the home composer's submit). `extraParts` are
   *  additional prompt parts (agent/file mentions from the home @ menu, upstream
   *  build-request-parts shapes) appended after the text part (REQ-038). `opts`(REQ-055)是
   *  CodePuppyComposer 的显式提交参数(Model.Ref/agent),未选不传 = 引擎默认。
   *  REQ-085(#259):`existingSessionID` 存在时跳过 `session.create`,直接对该会话重投递首条
   *  消息 —— 供调用方在"session 已建成但消息没发出去"后原地重试,不再每次重试都新建一个孤儿
   *  session。`onSessionCreated` 在**真正新建**的那一刻同步回报新 id(即使随后投递失败也会被
   *  调用),调用方据此记下这个 id 供下一次重试传回。
   *  `#1918`(DESIGN-v033 §4.7):`messageID` 是调用方提交快照铸的 id,重试原样传回即同 id 幂等重发;整条链(含引擎确认
   *  受理)成功才回 `{ sessionID }`,否则回 SendFailure —— 会话、工作区、档位落点没备好也算 `selection-failed`,
   *  因为消息根本没发出去。 */
  startChat(
    worktree: string,
    text: string,
    extraParts: unknown[] | undefined,
    opts: {
      messageID: string
      model?: ModelRef
      /** #1560:用户显式选的模型 —— 只有它随首条消息/命令发出;`model` 只用于建会话。 */
      explicitModel?: ModelRef
      agent?: string
      /** 本条消息的权限档;斜杠命令只带它强制的 agent(`tierAgent`,与普通发送同一张表)。 */
      perm?: PermMode
      existingSessionID?: string
      /** 新会话的 id 由调用方在按下发送时铸好(DESIGN-desktop-execution-feedback §4.3);引擎按它回用,回执丢失时按它精确核对。 */
      sessionID?: string
      onSessionCreated?: (id: string) => void
    },
  ): Promise<{ sessionID: string } | SendFailure>
  /** The live SDK v2 client (undefined until the server is ready). Exposed so alpha composer
   *  surfaces (home slash/@ menus, REQ-038) query command/agent/find with the SAME client + auth
   *  the store uses instead of instantiating a second one. */
  sdk(): EngineClient | undefined
  /** I-01:向同一个引擎源发 Code Puppy 自有的请求(经壳注入的同一个 fetch);引擎还没连上 = undefined。 */
  engineRequest(path: string, init?: RequestInit): Promise<Response> | undefined
  /** Per-session actions via the SDK; the global event stream reconciles the store. Rename/delete
   *  resolve `false` on a transport failure so the caller can surface a toast (B11 row 13); a no-op
   *  (empty title) still resolves `true` — it is a cancel, not a failure to report. */
  renameSession(id: string, title: string): Promise<boolean>
  deleteSession(id: string): Promise<boolean>
  /** Fetch the session's messages and format them as markdown text for copy-to-clipboard. */
  copySession(id: string): Promise<string | undefined>
  /** REQ-071/ADR-025 的 lazy 供给,目标 = 默认对话目录 `~/Alpha` 时才有效(其它路径 main 侧
   *  一律 no-op 返回 false)。返回**是否真的建成**:底层 IPC 失败时返回 `{ ok:false }` 而不
   *  throw,所以调用方必须看返回值,否则失败静默(REQ-126 不变量 5)。 */
  ensureDefaultWorkspace(worktree: string): Promise<boolean>
}

type Client = EngineClient

function toSession(raw: any): CodePuppySession | undefined {
  if (!raw || typeof raw.id !== "string") return undefined
  // Only top-level conversations belong in the sidebar; sub-agent/child sessions are
  // rendered inside their parent's view, matching opencode's sortedRootSessions.
  if (raw.parentID) return undefined
  if (raw.time?.archived) return undefined
  if (typeof raw.title === "string" && raw.title.startsWith("⏱ 自动化")) return undefined
  return {
    id: raw.id,
    title: typeof raw.title === "string" && raw.title.length > 0 ? raw.title : "Untitled",
    directory: raw.directory,
    projectID: typeof raw.projectID === "string" ? raw.projectID : "",
    updated: raw.time?.updated ?? raw.time?.created ?? 0,
  }
}

function sortSessions(list: CodePuppySession[]): CodePuppySession[] {
  return [...list].sort((a, b) => b.updated - a.updated)
}

/** #1099:client 是**经哪条路**建起来的。四条路的时间特征完全不同(尤其 1s 兜底与
 *  1/2/4/8s 封顶退避的自探),混成一条就分不出「慢在哪一步」。只进时间线。 */
type ConnectReason = "bridge-absent" | "runtime-ready" | "generation-event" | "bridge-fallback-timer" | "self-probe"

const GLOBAL_WORKTREE = "/"
const GLOBAL_SESSION_PAGE_SIZE = 200

export function useCodePuppyProjects(
  server: Accessor<ServerInfo | undefined>,
  // #594 测试注入口:自探节奏与探测器。生产走默认(/global/health + 1s/2s/4s/8s 封顶退避)。
  probeOverrides?: {
    delayFor?: (attempt: number) => number
    probe?: (info: ServerInfo) => Promise<boolean>
  },
): CodePuppyProjectsApi {
  const [store, setStore] = createStore<CodePuppyProjectsStore>({ projects: [], ready: false, error: false })

  // The active read client + a generation token. Imperative actions (createSession) use the
  // current client; async store writes bail if a newer effect run has superseded them.
  let client: Client | undefined
  let generation = 0

  // --- store-level matching (no client needed) -----------------------------------------------
  // Prefer matching a session to its project by projectID (carried on every Session and every
  // session event) — it is exact. Directory is the fallback (a session's directory may be the
  // worktree OR any sandbox; the worktree itself always appears in `directories`).
  const indexByProjectID = (projectID?: string) =>
    projectID ? store.projects.findIndex((p) => p.id === projectID) : -1
  const indexByDirectory = (directory?: string) =>
    directory ? store.projects.findIndex((p) => p.directories.includes(directory)) : -1
  const worktreeIndex = (worktree: string) => store.projects.findIndex((p) => p.worktree === worktree)

  // --- data loads (need a client) ------------------------------------------------------------
  async function loadSessions(projectID: string) {
    const c = client
    if (!c) return
    const gen = generation
    try {
      // By project id: the project's sessions across all its directories (worktree + sandboxes), so new
      // chats created in any of them show up. The engine answers it from its database; a directory-scoped
      // read would first open that folder (an engine instance and every connector of it) just to learn the
      // id the project list already gave us (#2000 F1).
      // roots:true → server returns only top-level conversations (we discard children client-side
      // anyway), shrinking the payload for projects with many sub-agent sessions (A3).
      const data = await c.session.list({ project: projectID, roots: true })
      if (gen !== generation) return
      const sessions = sortSessions(data.map(toSession).filter(Boolean) as CodePuppySession[])
      const i = indexByProjectID(projectID)
      if (i < 0) return
      setStore(
        "projects",
        i,
        produce((p: CodePuppyProject) => {
          p.sessions = sessions
          p.loaded = true
        }),
      )
    } catch {
      /* leave previous sessions in place on transient failure */
    }
  }

  // opencode assigns every non-Git directory to one internal project (`worktree: "/"`), while
  // retaining the user's real directory on each session. We must never call session.list for `/`:
  // that endpoint creates a root Instance and restores the recursive watcher/git/skills scan B4
  // removed. The experimental global index is database-backed and gives us the same root-session
  // metadata without instantiating `/`; page it completely, then retain only this internal project.
  // 普通目录在左栏里按**确切目录**各成一个项目(project-display.ts),归档也只记那一个目录;所以这里按确切目录
  // 判,不按前缀 —— 否则归档父目录 /tmp/p 会把独立的 /tmp/p/c 一起藏掉,恢复 /tmp/p/c 后它两边都找不到(#1925)。
  const hiddenLooseDirectory = (directory: string | undefined) => !!directory && shouldSkipWorktree(directory, hiddenProjects())

  async function loadGlobalSessions(projectID: string) {
    const c = client
    if (!c) return
    const gen = generation
    const sessions: CodePuppySession[] = []
    try {
      // 不带目录 = 引擎按库分页列全部(不建 `/` 实例);只留这个内部项目的。Code Puppy 自己的目录(引擎的临时工作目录)
      // 不是用户的项目,它上面的会话不进左栏(#2000 F1)。
      const [listed, internal] = await Promise.all([c.session.list({ roots: true }), c.internalDirectories().catch(() => undefined)])
      if (gen !== generation) return
      for (const raw of listed) {
        if (raw.projectID !== projectID) continue
        if (hiddenLooseDirectory(raw.directory)) continue
        if (internal?.scratch.includes(raw.directory)) continue
        const session = toSession(raw)
        if (session) sessions.push(session)
      }
      const i = store.projects.findIndex((p) => p.id === projectID && p.worktree === GLOBAL_WORKTREE)
      if (i < 0) return
      setStore(
        "projects",
        i,
        produce((p: CodePuppyProject) => {
          p.sessions = sortSessions(sessions)
          p.loaded = true
        }),
      )
    } catch {
      /* leave previous sessions in place on transient failure */
    }
  }

  async function loadProjects() {
    const c = client
    if (!c) return
    const gen = generation
    try {
      // See loadSessions: a non-2xx response does NOT throw (throwOnError defaults false); it
      // resolves with { error, data: undefined }. Without this guard an HTTP error would reconcile
      // to an empty list and render the misleading "No projects" empty state.
      const data = await c.project.list().catch(() => undefined)
      if (gen !== generation) return
      if (!data) {
        setStore("error", true)
        return
      }
      // B4(S17 T5)数据层过滤:macOS home 根与用户归档(hidden)的 worktree 不进 store。
      // "/" 是唯一例外:只保留成内部哨兵,以承接非 Git 会话的真实 directory;它不走
      // per-project session.list,也不直接渲染。谓词与语义见 worktree-filter.ts。
      const incoming = (data as any[]).filter(
        (p) =>
          typeof p?.worktree === "string" &&
          (p.worktree === GLOBAL_WORKTREE || !shouldSkipWorktree(p.worktree, hiddenProjects())),
      )
      // Reconcile: keep existing session lists for projects that persist, add new ones.
      setStore("projects", (prev) => {
        const byID = new Map(prev.map((p) => [p.id, p]))
        return incoming.map((raw): CodePuppyProject => {
          const existing = byID.get(raw.id)
          return {
            id: raw.id,
            worktree: raw.worktree,
            name: raw.name && raw.name.length > 0 ? raw.name : projectLabel(raw.worktree),
            color: raw.icon?.color,
            directories: [raw.worktree, ...(Array.isArray(raw.sandboxes) ? raw.sandboxes : [])],
            sessions: existing?.sessions ?? [],
            loaded: existing?.loaded ?? false,
          }
        })
      })
      // #1099:首拉项目列表返回 = 侧栏启动 draft 的发车时刻(它 gate 在 `store.ready` 上)。
      // 只记**第一次**翻真:此后每次 reload 都会重写这个字段,记进去就是启动时间线里的噪声。
      if (!store.ready) markStartupTimeline("renderer.projects.store_ready", { projects: incoming.length })
      setStore("ready", true)
      setStore("error", false)
      // 普通项目沿用 project scope;全局哨兵只查数据库级全局索引,绝不实例化根目录 `/`。
      await Promise.all(
        incoming.map((raw) =>
          raw.worktree === GLOBAL_WORKTREE ? loadGlobalSessions(raw.id) : loadSessions(raw.id),
        ),
      )
    } catch {
      if (gen === generation) setStore("error", true)
    }
  }

  // A session changed for some project — reload the owning project's sessions (robust: re-fetches
  // reality rather than trusting one event). If we don't know the project yet (a brand-new project,
  // e.g. the user opened a fresh directory from home and sent the first message), refetch the
  // project list, which both surfaces the new project and reloads its sessions.
  async function reloadForSession(projectID?: string, directory?: string) {
    const i = indexByProjectID(projectID)
    if (i >= 0) {
      const project = store.projects[i]
      if (project.worktree === GLOBAL_WORKTREE && hiddenLooseDirectory(directory)) return
      return project.worktree === GLOBAL_WORKTREE ? loadGlobalSessions(project.id) : loadSessions(project.id)
    }
    const j = indexByDirectory(directory)
    if (j >= 0) {
      const project = store.projects[j]
      return project.worktree === GLOBAL_WORKTREE ? loadGlobalSessions(project.id) : loadSessions(project.id)
    }
    // B4:被剔除(垃圾/hidden)项目的会话事件不得触发 loadProjects —— load 会再次剔除,否则每个
    // 事件都白打一次 project.list(循环)。
    if (isUnderSkippedWorktree(directory, hiddenProjects())) return
    return loadProjects()
  }

  function upsertSession(raw: any) {
    const session = toSession(raw)
    if (!session) {
      // Child/archived sessions are not shown; if a previously-shown session became one, drop it.
      if (raw?.id) removeSession(raw.id, raw?.projectID, raw?.directory)
      return
    }
    let i = indexByProjectID(session.projectID)
    if (i < 0) i = indexByDirectory(session.directory)
    if (i < 0) {
      // B4:同 reloadForSession —— 被剔除项目的会话事件直接忽略,防 loadProjects 循环。
      if (isUnderSkippedWorktree(session.directory, hiddenProjects())) return
      // Session for a project we don't know yet → refetch the project list (new project appears).
      void loadProjects()
      return
    }
    // The global sentinel is shared by every loose directory, so projectID alone would otherwise
    // bypass the existing hidden/root event guard and repopulate an archived or unsafe directory.
    if (store.projects[i].worktree === GLOBAL_WORKTREE && hiddenLooseDirectory(session.directory))
      return
    setStore(
      "projects",
      i,
      produce((p: CodePuppyProject) => {
        const idx = p.sessions.findIndex((s) => s.id === session.id)
        if (idx >= 0) p.sessions[idx] = session
        else p.sessions.push(session)
        p.sessions = sortSessions(p.sessions)
      }),
    )
  }

  function removeSession(id: string, projectID?: string, directory?: string) {
    const apply = (i: number) =>
      setStore(
        "projects",
        i,
        produce((p: CodePuppyProject) => {
          p.sessions = p.sessions.filter((s) => s.id !== id)
        }),
      )
    let i = indexByProjectID(projectID)
    if (i < 0) i = indexByDirectory(directory)
    if (i >= 0) {
      apply(i)
      return
    }
    store.projects.forEach((p, idx) => {
      if (p.sessions.some((s) => s.id === id)) apply(idx)
    })
  }

  // REQ-071/ADR-025 lazy 供给:目标是默认工作目录 ~/Alpha 时先建它。
  //
  // REQ-126 不变量 5(#656):这条 IPC **不 throw** —— 失败返回 `{ ok:false }`(main/ipc.ts 的
  // codepuppy-workspace-ensure)。旧实现只有 try/catch、连返回值都不看,于是"目录没建成"这件事在渲染侧
  // 完全不可见;而引擎侧并没有兜底 —— `session.create` 不做目录存在性校验(opencode 直接拿路由目录
  // 组装并发布 session),照样会建出一个开在不存在目录上的坏会话。
  //
  // 但 `{ok:false}` 有**两种**含义:main 的 ensureUserWorkspaceDir 对**非默认路径**一律 no-op 返回
  // null(合法,不是失败)。所以先比对默认对话目录:不是它就是「无需供给」的成功,是它才真调供给并
  // 如实回报结果。调用方于是可以无差别地「false 就别往下走」。
  //
  // 两次 IPC 的失败**必须分开处理**,不能共用一个 try(收敛轮的真 bug:合在一起时,查询 reject 会
  // 落到同一个 catch 返回 false,把**普通项目**的会话创建也一起挡掉):
  //   · 查询失败 → 无从判断"是不是默认目录",分类不了就不拦(return true),放行普通路径;
  //   · 已确认目标就是默认对话目录、供给失败 → 必须拦(return false),由调用方 toast。
  async function ensureDefaultWorkspace(worktree: string): Promise<boolean> {
    let defaultDir: string | undefined
    try {
      defaultDir = await window.api.workspaceDefaultDir()
    } catch {
      return true
    }
    if (!defaultDir || worktree !== defaultDir) return true
    try {
      const result = await window.api.workspaceEnsureDefault(worktree)
      return result?.ok === true
    } catch {
      return false
    }
  }

  async function createSession(worktree: string): Promise<string | undefined> {
    const c = client
    if (!c) return undefined
    try {
      // 供给失败就不要建会话:引擎不校验目录存在性,建出来的是一个开在不存在目录上的坏会话。
      // 调用方(侧栏「+」)已有 toast。
      if (!(await ensureDefaultWorkspace(worktree))) return undefined
      const data = await c.session.create({ directory: worktree })
      // Make sure the project is expanded-able / present, then insert immediately (don't wait for
      // the SSE round-trip). The global event will arrive too; upsert dedupes by id.
      if (worktreeIndex(worktree) < 0) await loadProjects()
      upsertSession(data)
      return data.id
    } catch {
      return undefined
    }
  }

  // Start a chat from the home composer: create a session AND fire the first message, so submitting
  // on home behaves like Codex/ChatGPT (type → enter → you're in the conversation). The model/agent
  // default to the server's (we don't have opencode's model context here); promptAsync is the same
  // call opencode's own composer makes (prompt-input/submit.ts). Returns the new session id.
  //
  // "/name args" parity (REQ-038): the session composer intercepts a leading /command that matches a
  // CUSTOM command and sends it via session.command (submit.ts:77-100) — plain promptAsync would
  // deliver the slash line as literal text. Mirror that here so the home slash menu's refilled
  // commands actually execute.
  //
  // REQ-085(#259):session 建成之后 command/promptAsync 失败时,函数整体仍返回 undefined ——
  // 那个 session 是个没有首条消息的孤儿。若调用方原地重试,朴素重跑这个函数会再建一个新
  // session,留下越来越多打不开的空壳(AC3 明令禁止"重试产生重复 Session")。修法两件:
  // ① `opts.existingSessionID` 存在时跳过 `ensureDefaultWorkspace`/`session.create`/
  // `upsertSession`,直接对该会话重投递消息;② 每次真正新建 session 都经
  // `opts.onSessionCreated` 同步回报——即使随后投递失败也会被调用——调用方据此记下这个 id,
  // 下次重试原样传回来复用,而不是再建一个。
  /**
   * 建会话(DESIGN-desktop-execution-feedback §4.3):带预铸 id 时引擎按它回用;建会话的回执丢了就精确读回同一个 id,
   * 在同一目录落成才算建好。带类型的拒绝与读不回的歧义分开报,歧义时调用方保留 id,再发不会多建一个会话。
   */
  async function createLanded(c: EngineClient, worktree: string, sessionID: string | undefined): Promise<Awaited<ReturnType<EngineClient["session"]["create"]>> | SendFailure> {
    try {
      return await c.session.create({ id: sessionID, directory: worktree })
    } catch (error) {
      const failure = classifySendFailure(error)
      if (failure.kind === "definite" || !sessionID) return failure
      const landed = await c.session.get(sessionID).catch(() => undefined)
      return landed && landed.directory === worktree ? landed : failure
    }
  }

  async function startChat(
    worktree: string,
    text: string,
    extraParts: unknown[] | undefined,
    opts: {
      messageID: string
      model?: ModelRef
      /** #1560:用户显式选的模型 —— 只有它随首条消息/命令发出;`model` 只用于建会话。 */
      explicitModel?: ModelRef
      agent?: string
      /** 本条消息的权限档;斜杠命令只带它强制的 agent(`tierAgent`,与普通发送同一张表)。 */
      perm?: PermMode
      existingSessionID?: string
      sessionID?: string
      onSessionCreated?: (id: string) => void
    },
  ): Promise<{ sessionID: string } | SendFailure> {
    const c = client
    const submittedServer = serverInfo?.baseUrl
    const notReady: SendFailure = { kind: "definite", error: "selection-failed" }
    if (!c) return notReady
    try {
      let id: string
      if (opts?.existingSessionID) {
        id = opts.existingSessionID
      } else {
        // 同上:供给失败不建会话,由 CodePuppyComposer 的 `codepuppy.composer.sendFailed` toast 呈现。
        if (!(await ensureDefaultWorkspace(worktree))) return notReady
        const data = await createLanded(c, worktree, opts.sessionID)
        if ("kind" in data) return data
        id = data.id
        // 建会话时的模型(未显式选也要让新会话落在当前选中的模型上,#1560)。
        if (opts?.model) await c.api.session.switchModel({ sessionID: id, model: { providerID: opts.model.providerID, id: opts.model.id, ...(opts.model.variant ? { variant: opts.model.variant } : {}) } }).catch(() => undefined)
        if (worktreeIndex(worktree) < 0) await loadProjects()
        upsertSession(data)
        opts?.onSessionCreated?.(id)
      }
      const body = text.trim()
      // #2021:正文空着、只附了视频或录音的首条消息也要投递;只有正文和附件都没有(新建空对话)才不发。
      if (body || extraParts?.length) {
        if (opts?.perm) await setSessionNetworkTier({ serverKey: submittedServer, directory: worktree, sessionID: id }, opts.perm)
        let ranCommand = false
        const [head, ...tail] = body.split(" ")
        if (head?.startsWith("/")) {
          const name = head.slice(1)
          // a transport throw here must NOT abort the send — fall through to promptAsync (codex audit)
          const cmds = await c.catalog.commands(worktree).catch(() => undefined)
          if (cmds?.some((x) => x.name === name)) {
            ranCommand = true
            // REQ-236 E5:命令带档位 agent;缺席时引擎以默认助手运行,「只读」「请求审批」被绕过。
            const tier = opts?.perm ? tierAgent(opts.perm) : undefined
            // 发送即上屏:命令行先以原文上屏,引擎展开后的那条消息到达即认领它(messageID 只用来接上首页的那条与计时)。
            const undo = stageSend(id, [{ type: "text", text: body }], { messageID: opts.messageID, agent: tier, command: true })
            const command = await c.session
              .command(id, { command: name, arguments: tail.join(" "), ...(tier ? { agent: tier } : {}), ...v1CommandModelFields(opts?.explicitModel) })
              .then(() => undefined, classifySendFailure)
            if (command) {
              undo()
              return command
            }
          }
        }
        if (!ranCommand) {
          const parts = [{ type: "text", text: body }, ...(extraParts ?? [])]
          const undo = stageSend(id, parts, opts)
          const prompted = await c.session.promptAsync(id, {
            messageID: opts.messageID,
            delivery: "queue",
            ...(opts?.agent ? { agent: opts.agent } : {}),
            ...v1PromptModelFields(opts?.explicitModel),
            parts: parts as never,
          }).catch((error: unknown) => {
            undo()
            throw error
          })
          // A sidecar generation boundary can sever admission before the request resolves. An unconfirmed
          // failure keeps the user's draft (and its messageID) in the home composer and surfaces its
          // existing send failure state instead of silently navigating as though the prompt were accepted.
          if (!prompted.admitted) {
            undo()
            return prompted.failure
          }
        }
      }
      return { sessionID: id }
    } catch {
      return notReady
    }
  }

  // --- session actions (SDK; the global event stream reconciles the store) -------------------
  async function renameSession(id: string, title: string): Promise<boolean> {
    const c = client
    if (!c) return false
    if (!title.trim()) return true // empty = cancel, not a failure to surface
    try {
      await c.session.update(id, { title: title.trim() })
      return true
    } catch {
      // hard failure (transport): the caller toasts; the session.updated event won't fire
      return false
    }
  }
  async function deleteSession(id: string): Promise<boolean> {
    const c = client
    if (!c) return false
    try {
      await c.session.remove(id)
      return true
    } catch {
      // hard failure: nothing was deleted and no session.deleted event will reconcile → caller toasts
      return false
    }
  }
  async function copySession(id: string): Promise<string | undefined> {
    const c = client
    if (!c) return undefined
    try {
      // DESIGN-desktop-execution-feedback §4.3 保留义务:共享消息读只给已送达的,复制另读收件箱补上排着的输入。先读收件箱、
      // 再读消息页:中间恰好送达的那条读消息页时已在,不会两边都错过;两边都有的按 id 只留已送达那份。
      const inbox = await c.api.session.inbox.list({ sessionID: id }).catch(() => [])
      const { messages } = await c.session.messages(id)
      const delivered = new Set(messages.map((m) => baseID(m.info.id)))
      const queued = toMessages(id, inbox.flatMap((item) => (delivered.has(item.id) ? [] : (queuedUserMessage(item) ?? []))))
      const blocks: string[] = []
      for (const m of [...messages, ...queued]) {
        const role = m.info.role
        const text = m.parts
          .flatMap((p) => (p.type === "text" ? [p.text] : []))
          .join("\n")
          .trim()
        if (!text) continue
        blocks.push(`## ${role === "user" ? "用户" : "助手"}\n${text}`)
      }
      return blocks.length > 0 ? blocks.join("\n\n") : undefined
    } catch {
      return undefined
    }
  }

  // --- live updates: one cross-directory event stream ----------------------------------------
  // 每帧 = (目录, 事件);壳层给了同一服务器的事件流(`serverInfo.events`)就挂上去,否则自己订一条原生事件流。
  function onEvent(directory: string, event: EngineEvent) {
    const properties = event.properties as { sessionID?: string; info?: Session }
    switch (event.type) {
      case "server.connected":
        void loadProjects()
        break
      case "session.error":
        if (properties.sessionID) failSends(properties.sessionID)
        break
      case "session.created":
      case "session.updated":
        upsertSession(properties.info)
        break
      case "session.deleted":
        removeSession(properties.sessionID ?? properties.info?.id ?? "", properties.info?.projectID, properties.info?.directory ?? directory)
        break
      case "session.idle":
        void reloadForSession(undefined, directory)
        // #1739:一轮对话结束,余额与 7 日用量已变 —— 取一次账户现值。
        refreshAccountSummary()
        break
      case "project.updated":
        void loadProjects()
        break
      case "catalog.updated":
        // #882:只是唤醒;marker 探针仍是唯一的就绪证明(docs/architecture/2026-08-10-catalog-readiness-signals.md)。
        if (directory && directory !== "global") notifyCatalogUpdated(directory)
        break
    }
  }

  async function subscribe() {
    const c = client
    if (!c) return
    const gen = generation
    const abort = abortRef
    const shared = serverInfo?.events
    if (!shared) return
    const stop = shared((directory, event) => {
      if (gen === generation) onEvent(directory, event)
    })
    abort.signal.addEventListener("abort", stop, { once: true })
  }

  let abortRef = new AbortController()
  let serverInfo: ServerInfo | undefined
  let connectedSidecarGeneration = -1
  let bridgeFallbackTimer: ReturnType<typeof setTimeout> | undefined
  let runtimeStateReceived = false
  let runtimeState: SidecarGenerationState | undefined

  // #1099(REQ-109):`reason` 只进时间线,不参与任何判断。冷启动这一拍**可能等满 1 秒**
  // (下面那条 `bridgeFallbackTimer`:从未收到 generation 状态时按 1s 兜底才建 client),
  // 而这段等待此前在时间线里完全不存在 —— 它正落在 `root.mount → composer.mount` 的空白里。
  const connect = (info: ServerInfo, sidecarGeneration: number, reason: ConnectReason) => {
    const gen = ++generation
    abortRef.abort()
    abortRef = new AbortController()
    connectedSidecarGeneration = sidecarGeneration
    client = info.client
    markStartupTimeline("renderer.projects.connect", { reason, generation: sidecarGeneration })

    void loadProjects()
    void subscribe()
    return gen
  }

  // #594 闩死点一:client 重建不能无限期押在「ready 事件必达」上 —— #577 一类 producer 事故
  // 会让 ready 永不到达(preload 回放的 recovering 又把 1s 兜底永久解除武装);failed 终态
  // (#577)则明确 ready 不会再来,而引擎可能随后活了。收到 recovering/failed 后武装有界自探:
  // 封顶退避探引擎健康(server.info),可达即按 generation 现值乐观重建 client;ready 事件到达
  // 或 client 已重建则自探退役。自探只在健康探测真实通过后才重建 —— failed 绝不被当成 ready。
  const probeDelayFor = probeOverrides?.delayFor ?? nextEngineRetryDelay
  const probeEngine =
    probeOverrides?.probe ??
    (async (info: ServerInfo): Promise<boolean> => {
      try {
        return await Promise.race([info.client.health().then(() => true), new Promise<boolean>((resolve) => setTimeout(() => resolve(false), 2_000))])
      } catch {
        return false
      }
    })
  let selfProbeTimer: ReturnType<typeof setTimeout> | undefined
  let selfProbeAttempt = 0
  // R1 Minor2:root 卸载后在途的 health fetch 仍会 settle,旧闭包不得在无 owner 后 connect。
  let selfProbeDisposed = false
  // R1 Major1:自探建立的连接是 provisional 的 —— respawn 先发 recovering 后 kill 旧进程
  // (graceful stop 最长数秒),自探可能被仍占端口的旧 sidecar 应答;交界处失败的
  // loadProjects 无人重跑。记 provisional,让同代权威 ready 仍强制刷新一次。
  let provisionalClient = false

  const stopSelfProbe = () => {
    clearTimeout(selfProbeTimer)
    selfProbeTimer = undefined
    selfProbeAttempt = 0
  }

  const scheduleSelfProbe = () => {
    clearTimeout(selfProbeTimer)
    selfProbeTimer = setTimeout(() => void runSelfProbe(), probeDelayFor(selfProbeAttempt++))
  }

  const runSelfProbe = async () => {
    if (selfProbeDisposed) return
    if (client) return stopSelfProbe() // ready 已到、client 已重建 → 自探退役
    if (!serverInfo) return scheduleSelfProbe() // server info 未就绪(冷启动竞态)→ 稍后再探
    const reachable = await probeEngine(serverInfo)
    if (selfProbeDisposed || client) return // 卸载 / 探测期间 ready 已重建 → 不再动作
    if (!reachable || !serverInfo) return scheduleSelfProbe()
    stopSelfProbe()
    provisionalClient = true
    connect(serverInfo, runtimeState?.generation ?? connectedSidecarGeneration, "self-probe")
    // R1 Blocker2:重建 client 只修好数据层;composer/picker 的读取链可能早已停跑
    // (recovering 后无循环在等,而新 SSE 首连不触发 notifySseReconnected)。发本地
    // 传输恢复通知把全部消费链唤醒 —— 这正是它们已订阅的「传输已恢复」信号。
    notifySseReconnected("self-probe")
  }

  const unsubscribeRuntime = subscribeRuntimeRecovery((state) => {
    runtimeStateReceived = true
    if (state.status === "recovering" || (runtimeState && state.generation > runtimeState.generation)) failSends()
    runtimeState = state
    clearTimeout(bridgeFallbackTimer)
    if (state.status === "recovering") {
      // A respawn may change the runtime/config identity, so the client is invalidated. (Token renewal
      // no longer respawns the engine — REQ-236 `#1562` — so there is no continuity case to preserve.)
      generation++
      client = undefined
      abortRef.abort()
      stopSelfProbe()
      scheduleSelfProbe()
      return
    }
    if (state.status === "failed") {
      // #577 终态:本代 ready 不会再来。执行面保持关闭(不盲目重建 client),
      // 只靠自探自证 —— 引擎真实可达才重建。
      stopSelfProbe()
      scheduleSelfProbe()
      return
    }
    // ready 与 injection-failed(#613)都证明引擎可达 —— 注入失败只丢配置不丢引擎,
    // 数据层照常连接;「配置未生效」的区分呈现归 picker 横幅。
    stopSelfProbe()
    if (!serverInfo) return
    // R1 Major1:同代已有 client 只在「权威连接」时跳过;自探建的 provisional 连接可能
    // 应答自将死的旧进程,权威 ready 必须强制刷新一次(重建 client + 重拉 + 重订阅)。
    if (state.generation === connectedSidecarGeneration && client && !provisionalClient) return
    provisionalClient = false
    connect(serverInfo, state.generation, "generation-event")
  })

  createEffect(() => {
    serverInfo = server()
    if (!serverInfo) return
    if (!hasRuntimeRecoveryBridge()) {
      connect(serverInfo, 0, "bridge-absent")
      return
    }
    if (runtimeState?.status === "ready" || runtimeState?.status === "injection-failed") {
      // #613:injection-failed = 引擎可达(健康线已过)但配置丢失 —— 数据层按可达连接,
      // 否则「终态先到、server 后到」的窗口里 client 永不建立(自探已停、无新事件)。
      if (!client || runtimeState.generation !== connectedSidecarGeneration) {
        provisionalClient = false
        connect(serverInfo, runtimeState.generation, "runtime-ready")
      }
      return
    }
    // recovering/failed 由自探兜底(scheduleSelfProbe)接管重建,不在此处盲连;
    // 下面的 1s 兜底只覆盖「从未收到任何 generation 状态」。
    if (runtimeStateReceived) return
    clearTimeout(bridgeFallbackTimer)
    bridgeFallbackTimer = setTimeout(() => {
      if (serverInfo && !client) connect(serverInfo, connectedSidecarGeneration, "bridge-fallback-timer")
    }, 1_000)
  })

  onCleanup(() => {
    generation++
    client = undefined
    abortRef.abort()
    clearTimeout(bridgeFallbackTimer)
    selfProbeDisposed = true
    stopSelfProbe()
    unsubscribeRuntime()
  })

  return {
    store,
    reload: () => loadProjects(),
    createSession,
    startChat,
    sdk: () => client,
    engineRequest: (path, init) => (client && serverInfo ? (serverInfo.fetch ?? fetch)(new URL(path, serverInfo.baseUrl), init) : undefined),
    renameSession,
    deleteSession,
    copySession,
    ensureDefaultWorkspace,
  }
}
