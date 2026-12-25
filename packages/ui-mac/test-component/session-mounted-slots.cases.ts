// #1911 3D-2 —— 会话工作区的槽位在**生产外壳里真挂上**(不是各组件单独渲染)。
//
// 挂的是 index.tsx 的那一棵树:RootShell(宿主 → 主题 → 命令 → 对话框 → 页签/布局 → 引擎服务器 + 连接门)
// → ShellRoutes(内存路由,起在本机 sidecar 的会话地址)→ AppShell(顶栏「⋯」= SessionInfo)→ WorkspaceTerminal
// → CodePuppySessionWorkspace。引擎是 fake-engine.fixture(真原生客户端 + 真同步 store,引擎站在 fetch 后面),
// 主进程是 preload 桩。判据只看挂出来的 DOM 与引擎 / 主进程收到的调用。
//
// 宿主是 src/renderer/subprocess-cases.test.ts 的一行(独立子进程,mock 不泄漏)。
// 四组,每组都做过一次变异验证(把生产里对应的那一行拿掉,本组当场变红,改回后全绿):
//   停靠区 = session-composer-dock.tsx 的 `queued={queued()}` 换成 `queued={[]}`;圆环 = 拿掉 `<ContextMeter …/>`;
//   右栏 = 拿掉审查页签的 `count`;离开守卫 = session-lifecycle.ts 拿掉 `event.preventDefault()`。
//   1. 停靠区:排队的后续输入、跑着的子助手卡、MCP 要用户填的表单(SchemaForm)都挂在会话页的输入框上方;
//   2. 输入框区的上下文圆环 + 顶栏「⋯」里的会话统计与 Markdown / JSON 导出;
//   3. 右栏「审查」页签的改动文件数角标、「终端」页签的运行点;
//   4. 从本机插件会话离开时,先等 main 的 pluginSessionLeave 回执,再放行路由。
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"
import type { AccountSummary, AuthState } from "../src/preload/types"
import type { ProviderKeyStatus } from "../../ext/host/shared/codepuppy-model-types"
import type { CodePuppyProjectsApi } from "../src/renderer/sidebar/use-projects"
import { installPreloadStub } from "./preload-stub"
import { createStartupTimeline, registerStartupTimelineIpc, type StartupTimelineRecord } from "../src/main/startup-timeline"
import { effectiveCatalogFixture } from "./effective-catalog.fixture"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const storeRuntime = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => storeRuntime)

class ObserverStub {
  callback: (entries: { target: Element; isIntersecting: boolean }[], observer: ObserverStub) => void
  constructor(callback: ObserverStub["callback"]) {
    this.callback = callback
  }
  observe(el: Element) {
    this.callback([{ target: el, isIntersecting: true }], this)
  }
  unobserve() {}
  disconnect() {}
}
;(globalThis as { IntersectionObserver?: unknown }).IntersectionObserver = ObserverStub
;(globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
  observe() {}
  unobserve() {}
  disconnect() {}
}

// 终端输出流走 WebSocket:这里只需要它能开、能关(运行点看的是工作区里开着的 PTY,不看输出)。
class QuietSocket {
  readyState = 0
  binaryType = "blob"
  private listeners = new Map<string, Array<(event: unknown) => void>>()
  constructor(readonly url: string) {
    queueMicrotask(() => {
      this.readyState = 1
      for (const listener of this.listeners.get("open") ?? []) listener({})
    })
  }
  addEventListener(type: string, listener: (event: unknown) => void) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener])
  }
  removeEventListener() {}
  send() {}
  close() {
    this.readyState = 3
  }
}
;(globalThis as { WebSocket?: unknown }).WebSocket = QuietSocket

Bun.plugin({
  name: "session-mounted-slots-component-test",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

const DIRECTORY = "/tmp/workspace"
const SESSION = "ses_main"
const CHILD = "ses_child"

/* ── 主进程桩:上下文圆环、会话统计 / 导出、插件会话生命周期 ───────────────────── */
const main = {
  exports: [] as Array<{ directory: string; sessionID: string; format: string }>,
  breakdownReads: [] as Array<{ directory: string; sessionID: string }>,
  /** 上下文弹层的全量分项(contextDetail)被读到的次数:只有打开弹层才该有。 */
  detailReads: [] as Array<{ directory: string; sessionID: string }>,
  viewed: [] as Array<string | undefined>,
  leaves: [] as Array<{ sessionId: string; action: string; reason: string }>,
  /** 每次 leave 交回去的回执;用例自己决定什么时候放行。 */
  releaseLeave: () => {},
  /** 输入框挂上的次数(生产的 `renderer.composer.mount` 时序标记)。 */
  composerMounts: 0,
  /** renderer 经 preload 交给 main 的时序记点(原样:名字、渲染时点、附带字段)。 */
  marks: [] as Array<{ name: string; rendererNow: number; extra?: Record<string, unknown> }>,
  /** 模型目录有更新时 main 广播给谁(preload `models.subscribeCatalog`)。 */
  catalogListeners: new Set<() => void>(),
}
function resetMain() {
  main.composerMounts = 0
  main.marks = []
  main.exports = []
  main.breakdownReads = []
  main.detailReads = []
  main.viewed = []
  main.leaves = []
  main.releaseLeave = () => {}
}

const catalog = effectiveCatalogFixture()
const keys = Object.fromEntries(catalog.byokProviders.map((provider) => [provider.id, { configured: false, source: "none" }])) as ProviderKeyStatus
const loggedIn: AuthState = { status: "logged-in", mode: "platform" }
const summary: AccountSummary = {
  balanceFen: 0,
  walletUsedFen: 0,
  plan: {
    id: "pro",
    name: "Pro",
    status: "active",
    window5h: { usedCredits: 0, limitCredits: 100, resetsInMin: 0 },
    window7d: { usedCredits: 0, limitCredits: 100, resetsInMin: 0 },
    renewsAt: "",
    daysLeft: 10,
  },
  usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
  usageSeries: [],
}
installPreloadStub({ catalog, account: summary, providerKeys: keys, auth: loggedIn }, {
  subscribeCatalog: (listener) => {
    main.catalogListeners.add(listener)
    return () => void main.catalogListeners.delete(listener)
  },
}, {
  sessionInspector: {
    contextBreakdown: async (ref: { directory: string; sessionID: string }) => {
      main.breakdownReads.push(ref)
      return { ok: true, usedTokens: 42_000, windowTokens: 128_000 }
    },
    contextDetail: async (ref: { directory: string; sessionID: string }) => {
      main.detailReads.push(ref)
      return { ok: true, usedTokens: 42_000, windowTokens: 128_000, groups: { rules: 600, skills: 0, files: 0, conversation: 41_400 }, sources: [{ kind: "instruction", id: "agents", label: "AGENTS.md", tokens: 600 }] }
    },
    stats: async () => ({
      ok: true,
      messages: 7,
      userTurns: 3,
      toolCalls: 11,
      tokens: { input: 12_000, output: 3_400, cacheRead: 900 },
      startedAt: Date.UTC(2026, 11, 1),
      updatedAt: Date.UTC(2026, 11, 2),
    }),
    exportSession: async (input: { directory: string; sessionID: string; format: string }) => {
      main.exports.push(input)
      return { ok: true, savedTo: `/tmp/out.${input.format === "json" ? "json" : "md"}` }
    },
  },
  pluginSessionViewed: async (sessionId: string | undefined) => void main.viewed.push(sessionId),
  pluginSessionLeave: (input: { sessionId: string; action: string; reason: string }) => {
    main.leaves.push(input)
    return new Promise<void>((resolve) => (main.releaseLeave = resolve))
  },
  onMenuCommand: () => () => {},
  startupTimeline: {
    mark: (name: string, rendererNow: number, extra?: Record<string, unknown>) => {
      main.marks.push({ name, rendererNow, ...(extra ? { extra } : {}) })
      if (name === "renderer.composer.mount") main.composerMounts++
    },
  },
  // 时间线上方的运行时隔离条读本机插件视图;这段对话里没有隔离的插件。
  ext: {
    hostCode: { view: async () => ({ ok: true, value: [] }) },
    onHubViewChanged: () => () => {},
    listInstalls: async () => null,
    configHealth: async () => ({ broken: false }),
  },
  activity: { snapshot: async () => ({ revision: 0, items: [] }), onUpdate: () => () => {}, cancel: async () => ({ ok: true }) },
  // 外壳一挂上就读自动化清单(窄轨「自动化」上的个数);这段对话不涉及自动化。
  automations: {
    list: async () => ({ tasks: [], state: { pausedAll: false }, loginItem: false }),
    onEvent: () => () => {},
    cloudSync: async () => ({ schedules: [], pulled: { pulled: 0 } }),
  },
} as never)

const { RootShell, ShellRoutes, AppShell, WorkspaceTerminal } = await import("../src/renderer/shell")
const { CodePuppySessionWorkspace } = await import("../src/renderer/codepuppy-ui/session-workspace/codepuppy-session-workspace")
const { SessionInfo } = await import("../src/renderer/features/memory")
const { CODEPUPPY_THEME, CODEPUPPY_THEME_ID } = await import("../src/renderer/theme-codepuppy")
const { hrefFor } = await import("../src/shared/route-manifest")
const { useServerSync } = await import("../src/renderer/stores/engine-sync")
const { setRightPanelOpen } = await import("../src/renderer/codepuppy-ui/session-workspace/right-panel-state")
const { createEngineServer } = await import("../src/renderer/stores/engine-server")
const { createEngineClient } = await import("../src/renderer/services/engine-client")
const { RUNTIME_RECOVERY_EVENT } = await import("../src/renderer/runtime-recovery")
const reviewComments = await import("../src/renderer/stores/session-review-comments")
const router = await import("@solidjs/router")
const engineFixture = await import("./fake-engine.fixture")
type EngineRoute = import("./fake-engine.fixture").EngineRoute

/* ── 假引擎上的这一段对话 ───────────────────────────────────────────────────── */
/** 不在 DIRECTORY 里的那段会话(切过去 = 换工作区)。 */
const ELSEWHERE = { session: "ses_elsewhere", directory: "/tmp/elsewhere" }
const session = (id: string, parentID?: string) => ({
  id,
  projectID: "prj_1",
  location: { directory: id === ELSEWHERE.session ? ELSEWHERE.directory : DIRECTORY },
  title: parentID ? "检查依赖" : "整理架构说明",
  ...(parentID ? { parentID } : {}),
  time: { created: 1, updated: 1 },
})
const turn = [
  { id: "msg_u1", type: "user", text: "改一下 a.ts 和 b.ts", time: { created: 1 } },
  { id: "msg_a1", type: "assistant", agent: "build", model: { id: "m", providerID: "p" }, content: [{ type: "text", text: "改好了" }], time: { created: 2 } },
]
const diffs = [
  { file: "src/a.ts", status: "modified", patch: "+a", additions: 1, deletions: 0 },
  { file: "src/b.ts", status: "added", patch: "+b", additions: 1, deletions: 0 },
]
type Scene = {
  inbox: unknown[]
  forms: unknown[]
  active: Record<string, unknown>
  ptys: unknown[]
  diffs: unknown[]
  roots?: string[]
  projects?: unknown[]
  /** 撤回排队输入的请求在这里挂住,直到测试放行(#1994「退回编辑」途中换会话)。 */
  cancelGate?: Promise<void>
  /** U07:撤回排队输入时引擎回这个失败状态(不撤回)。 */
  cancelStatus?: number
  /** 停止这一轮的请求挂在这里,直到测试放行;放行时按 `interruptStatus` 答(缺席 = 成功)。 */
  interruptGate?: Promise<void>
  interruptStatus?: number
  /** 本会话的消息页 / 会话详情读取答这个失败状态(真实中断到达那一刻的随帧读取失败,AC-06)。 */
  messageReadStatus?: number
  sessionReadStatus?: number
  /** 会话里另外落成的消息(在 `turn` 之后);发送进来的那条送达时由用例写进这里。 */
  messages?: unknown[]
  /** 引擎收到的发送:入队(收件箱 + `session.inbox.enqueued`)但不送达,送达由用例推事件。 */
  prompts?: Array<Record<string, unknown>>
  push?: (event: unknown) => void
  /** 发送请求挂在这里,直到测试放行(看清「按下即上屏、还没入队」那一刻)。 */
  promptGate?: Promise<void>
  /** 引擎答得出模型:目录就绪、平台模型清单、会话在用的模型;输入框经原生客户端读到,模型芯片显示模型名。 */
  models?: boolean
  /** 用户自己加的服务商(会话里那一轮用的就是它的模型);缺席 = 还没加。 */
  custom?: { provider: string; model: string; name: string }
}
const defaultScene = (): Scene => ({
  inbox: [{ id: "inb_1", type: "user", payload: { text: "之后再跑一遍测试" }, delivery: "queue", time: { created: 5 } }],
  forms: [
    {
      id: "frm_e",
      sessionID: SESSION,
      title: "需要访问令牌",
      metadata: { kind: "mcp-elicitation", server: "docs", message: "填一个令牌" },
      fields: [{ key: "token", title: "令牌", type: "string" }],
    },
  ],
  active: { [CHILD]: {} },
  diffs,
  ptys: [{ id: "pty_1", title: "Terminal 1", command: "zsh", args: [], cwd: DIRECTORY, status: "running", pid: 1 }],
})

/** 引擎模型清单里的平台模型(与 main 给的有效目录同一份)。 */
const platformModels = catalog.platformModels.map((model) => ({
  id: model.id,
  providerID: catalog.platformProvider.id,
  name: model.name,
  api: { id: catalog.platformProvider.id, type: "aisdk", package: "@ai-sdk/openai-compatible" },
  capabilities: { tools: true, input: ["text"], output: ["text"] },
  request: { headers: {}, body: {} },
  variants: [],
  time: { released: 0 },
  cost: [],
  status: "active",
  enabled: true,
  limit: { context: 128_000, output: 8_192 },
}))

function sceneRoutes(scene: Scene): EngineRoute[] {
  const json = (value: unknown, status = 200) => Response.json(value, { status })
  const customModels = () => (scene.custom ? [{ ...platformModels[0]!, id: scene.custom.model, providerID: scene.custom.provider, name: scene.custom.name, api: { ...platformModels[0]!.api, id: scene.custom.provider } }] : [])
  const modelRoutes: EngineRoute[] = [
    ["GET", /^\/api\/provider\/([^/]+)$/, (_, m) => json({ data: { id: decodeURIComponent(m[1]!) } })],
    ["GET", /^\/api\/provider$/, () =>
      json({ location: { directory: DIRECTORY }, data: [{ id: catalog.platformProvider.id, name: catalog.platformProvider.name }, ...(scene.custom ? [{ id: scene.custom.provider, name: scene.custom.provider }] : [])] })],
    ["GET", /^\/api\/model$/, () => json({ data: [...platformModels, ...customModels()] })],
    ["GET", /^\/api\/session\/([^/]+)$/, (_, m) =>
      scene.sessionReadStatus && m[1] === SESSION
        ? json({ message: "unavailable" }, scene.sessionReadStatus)
        : json({ data: m[1] === CHILD ? session(CHILD, SESSION) : { ...session(m[1]!), model: { providerID: catalog.platformProvider.id, id: catalog.platformModels[0]!.id } } })],
  ]
  return [
    ...(scene.models ? modelRoutes : []),
    ["GET", /^\/api\/session\/active$/, () => json({ data: scene.active })],
    ["POST", /^\/api\/session\/([^/]+)\/interrupt$/, async () => {
      await scene.interruptGate
      return scene.interruptStatus ? json({ message: "busy" }, scene.interruptStatus) : json({})
    }],
    ["GET", /^\/api\/project$/, () => json(scene.projects ?? [])],
    ["GET", /^\/api\/session$/, () => json({ data: [...(scene.roots ?? [SESSION]).map((id) => session(id)), session(CHILD, SESSION)], cursor: {} })],
    ["GET", /^\/api\/session\/([^/]+)\/message$/, (_, m) =>
      scene.messageReadStatus && m[1] === SESSION
        ? json({ message: "unavailable" }, scene.messageReadStatus)
        : json({ data: m[1] === SESSION ? [...turn, ...(scene.messages ?? [])].reverse() : [], cursor: {} })],
    ["POST", /^\/api\/session\/([^/]+)\/prompt$/, async (call: { body: Record<string, unknown> }, m: RegExpMatchArray) => {
      await scene.promptGate
      const body = call.body
      ;(scene.prompts ??= []).push(body)
      const item = { type: "user", payload: { text: body.text }, delivery: body.delivery }
      scene.inbox = [...scene.inbox, { id: body.id, ...item, time: { created: 6 } }]
      scene.push?.({ type: "session.inbox.enqueued", created: 6, location: { directory: DIRECTORY }, data: { sessionID: m[1], inboxID: body.id, item } })
      return json({ data: { id: body.id } })
    }],
    ["GET", /^\/api\/session\/([^/]+)\/inbox$/, (_, m) => json({ data: m[1] === SESSION ? scene.inbox : [] })],
    // 撤回一条排队输入:只改收件箱,不推任何引擎事件 —— 排队栏要靠动作做完后的重读更新。
    ["DELETE", /^\/api\/session\/([^/]+)\/inbox\/([^/]+)$/, async (_, m) => {
      await scene.cancelGate
      if (scene.cancelStatus) return json({ message: "busy" }, scene.cancelStatus)
      scene.inbox = (scene.inbox as Array<{ id: string }>).filter((item) => item.id !== m[2])
      return new Response(null, { status: 204 })
    }],
    // 「退回编辑」撤回后确认这条没送达:没送达的排队项在会话里查不到同 id 的消息(#1994)。
    ["GET", /^\/api\/session\/([^/]+)\/message\/([^/]+)$/, (_, m) => json({ _tag: "MessageNotFoundError", messageID: m[2], message: "not found" }, 404)],
    ["GET", /^\/api\/session\/([^/]+)\/diff$/, (_, m) => json({ data: m[1] === SESSION ? scene.diffs : [] })],
    ["GET", /^\/api\/session\/([^/]+)$/, (_, m) =>
      scene.sessionReadStatus && m[1] === SESSION ? json({ message: "unavailable" }, scene.sessionReadStatus) : json({ data: m[1] === CHILD ? session(CHILD, SESSION) : session(m[1]!) })],
    ["GET", /^\/api\/form$/, () => json({ data: scene.forms })],
    ["GET", /^\/api\/pty$/, () => json({ data: scene.ptys })],
    ["GET", /^\/api\/pty\/([^/]+)$/, (_, m) => json({ data: (scene.ptys as Array<{ id: string }>).find((pty) => pty.id === m[1]) })],
    ["PUT", /^\/api\/pty\/([^/]+)$/, (_, m) => json({ data: (scene.ptys as Array<{ id: string }>).find((pty) => pty.id === m[1]) })],
    ["POST", /^\/api\/pty\/([^/]+)\/connect-token$/, () => json({ data: { ticket: "t1" } })],
  ]
}

const projects = {
  store: { projects: [], ready: true, error: false },
  reload: async () => {},
  createSession: async () => undefined,
  startChat: async () => undefined,
  sdk: () => undefined,
  engineRequest: () => undefined,
  renameSession: async () => false,
  deleteSession: async () => false,
  copySession: async () => undefined,
  ensureDefaultWorkspace: async () => true,
} as unknown as CodePuppyProjectsApi

const disposers: Array<() => void> = []
afterEach(() => {
  while (disposers.length) disposers.pop()!()
  document.body.innerHTML = ""
  resetMain()
})

const tick = () => new Promise((resolve) => setTimeout(resolve, 0))
async function waitFor(assertion: () => void, deadlineMs = 30_000) {
  let failure: unknown
  for (const deadline = Date.now() + deadlineMs; Date.now() < deadline; ) {
    try {
      assertion()
      return
    } catch (error) {
      failure = error
      await new Promise((resolve) => setTimeout(resolve, 5))
    }
  }
  throw failure
}
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, " ").trim() ?? ""
const click = (node: Element | null | undefined) => {
  node?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }))
  node?.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, pointerType: "mouse" }))
  ;(node as HTMLElement | null | undefined)?.click()
}

/** 生产 index.tsx 的窗口(只取会话页要用的那几件:外壳、顶栏「⋯」、对话叶、工作区终端)。 */
function SessionWindow(props: { projects: CodePuppyProjectsApi; onNavigate: (navigate: (href: string) => void) => void }) {
  const sync = useServerSync()
  const location = router.useLocation()
  props.onNavigate(router.useNavigate())
  const sessionId = solid.createMemo(() => {
    const match = /\/session\/([^/?]+)/.exec(location.pathname)
    return match ? decodeURIComponent(match[1]!) : undefined
  })
  const directory = () => {
    const id = sessionId()
    return id ? sync.session.directoryOf(id) : undefined
  }
  const sessionRef = solid.createMemo(() => {
    const id = sessionId()
    const dir = directory()
    return id && dir ? { directory: dir, sessionID: id } : undefined
  })
  return AppShell({
    projects: props.projects,
    server: () => undefined,
    directory,
    activeSessionId: sessionId,
    chatTitle: () => "整理架构说明",
    mac: true,
    railApi: { login() {}, logout() {}, openLink() {}, checkUpdates() {}, installUpdate() {}, subscribeUpdater: () => () => {} },
    sessionMenu: () =>
      solidWeb.Show({
        get when() {
          return sessionRef()
        },
        keyed: true,
        children: (ref: { directory: string; sessionID: string }) => SessionInfo({ session: ref, triggerLabel: "会话统计与导出" }),
      }),
    chat: () =>
      WorkspaceTerminal({
        workspace: directory,
        get children() {
          return CodePuppySessionWorkspace({ projects: props.projects })
        },
      }),
    onOpenSession: () => {},
    onNewChat: () => {},
    onOpenProject: () => {},
  })
}

async function mountShell(scene = defaultScene()) {
  const engine = engineFixture.fakeEngine(sceneRoutes(scene))
  const server = createEngineServer({
    defaultServer: "sidecar" as never,
    servers: () => [engineFixture.SIDECAR],
    client: { fetch: engine.fetch },
    openLink: () => {},
  })
  const buckets = new Map<string, ReturnType<typeof engineFixture.memoryStorage>>()
  const storage = (name = "default.dat") => buckets.get(name) ?? (buckets.set(name, engineFixture.memoryStorage()), buckets.get(name)!)
  const platform = {
    os: "macos" as const,
    version: "0.0.0-test",
    openLink: () => {},
    notify: async () => {},
    storage,
    fetch: engine.fetch,
    checkUpdate: async () => ({ updateAvailable: false }),
    installUpdate: async () => {},
    webviewZoom: () => 1,
  }
  // 输入框的模型链经 projects.sdk 的原生客户端读引擎;场景不给模型时保持没有客户端(其余用例不涉及模型)。
  const client = scene.models ? createEngineClient(engineFixture.SIDECAR, { fetch: engine.fetch }) : undefined
  const shellProjects = client ? ({ ...projects, sdk: () => client } as CodePuppyProjectsApi) : projects
  let navigate: (href: string) => void = () => {}
  const history = router.createMemoryHistory()
  history.set({ value: hrefFor.session("sidecar", SESSION) })
  const host = document.createElement("div")
  document.body.append(host)
  const dispose = solidWeb.render(
    () =>
      RootShell({
        platform: platform as never,
        mac: true,
        defaultThemeId: CODEPUPPY_THEME_ID,
        themes: [CODEPUPPY_THEME],
        engine: server,
        onMenuCommand: () => () => {},
        get children() {
          return ShellRoutes({
            router: ((routerProps: Record<string, unknown>) => router.MemoryRouter({ ...routerProps, history } as never)) as never,
            render: () => SessionWindow({ projects: shellProjects, onNavigate: (next) => (navigate = next) }),
          })
        },
      }) as never,
    host,
  )
  disposers.push(() => {
    dispose()
    server.dispose()
  })
  return { host, engine, history, navigate: (href: string) => navigate(href), path: () => history.get() }
}

const workspace = (host: HTMLElement) => host.querySelector("[data-codepuppy-session-dock]")

describe("停靠区挂在会话页的输入框上方(真外壳 + 假引擎)", () => {
  test("排队的后续输入、跑着的子助手卡、MCP 表单都在 dock 里,dock 里有输入框", async () => {
    const { host } = await mountShell()
    await waitFor(() => expect(workspace(host)).not.toBeNull())
    const dock = () => workspace(host)!
    await waitFor(() => expect(dock().querySelector('section[aria-label="排队的输入"]')).not.toBeNull())
    expect(text(dock().querySelector('section[aria-label="排队的输入"]'))).toContain("之后再跑一遍测试")
    await waitFor(() => expect(dock().querySelector('[aria-label="子助手:检查依赖"]')).not.toBeNull())
    await waitFor(() => expect(text(dock())).toContain("需要访问令牌"))
    // SchemaForm:表单字段与「由『docs』发起」页脚都在同一张卡里。
    const form = dock().querySelector("form")
    expect(form, "MCP 提问应渲染成表单").not.toBeNull()
    expect(text(form)).toContain("令牌")
    expect(text(dock())).toContain("由「docs」发起")
    // U09:卡片都在封顶可滚的待处理那一块里,输入框不在 —— 卡片再多也挤不走输入框(几何由
    // session-workspace.browser.test.ts 在真浏览器里量)。
    const pending = dock().querySelector("[data-codepuppy-session-pending]")
    expect(pending?.contains(dock().querySelector('section[aria-label="排队的输入"]'))).toBe(true)
    expect(pending?.contains(dock().querySelector('[aria-label="子助手:检查依赖"]'))).toBe(true)
    expect(pending?.contains(form)).toBe(true)
    const composer = dock().querySelector("[contenteditable], textarea")
    expect(composer, "dock 里应有输入框").not.toBeNull()
    expect(pending?.contains(composer)).toBe(false)
  })

  test("排队栏「移除」做完立刻重读收件箱,不等下一条引擎事件", async () => {
    const { host } = await mountShell()
    await waitFor(() => expect(workspace(host)?.querySelector('section[aria-label="排队的输入"]')).toBeTruthy())
    // #1994:每行只有一个「⋯」(`click` 已按指针按下 / 抬起的顺序打开菜单、选中);关掉的菜单带 data-closed 留在 DOM 里。
    click(workspace(host)!.querySelector('section[aria-label="排队的输入"] [aria-label="排队消息操作"]'))
    await waitFor(() => expect(document.querySelector("[role='menu']:not([data-closed])")).not.toBeNull())
    click([...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")].find((item) => text(item) === "移除"))
    await waitFor(() => expect(workspace(host)!.querySelector('section[aria-label="排队的输入"]')).toBeNull())
  })

  // #1994 design §4.6:取消成功之后才读输入框的草稿,原文接在草稿后面写回并聚焦;不靠重挂输入框(那会盖掉草稿)。
  // 反向验证:dock 不接 composer 登记的草稿口(退回走 requestEdit 重挂)⇒ 草稿被原文盖掉,本条转红。
  test("#1994 排队消息「退回编辑」:与输入框此刻的草稿合并、写回并聚焦", async () => {
    const { host } = await mountShell()
    await waitFor(() => expect(workspace(host)?.querySelector('section[aria-label="排队的输入"]')).toBeTruthy())
    const input = () => workspace(host)!.querySelector<HTMLTextAreaElement>("textarea")!
    await waitFor(() => expect(workspace(host)?.querySelector("textarea")).not.toBeNull())
    input().value = "另外按城市再拆一层"
    input().dispatchEvent(new Event("input", { bubbles: true }))
    click(workspace(host)!.querySelector('section[aria-label="排队的输入"] [aria-label="排队消息操作"]'))
    await waitFor(() => expect(document.querySelector("[role='menu']:not([data-closed])")).not.toBeNull())
    click([...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")].find((item) => text(item) === "退回编辑"))
    await waitFor(() => expect(input().value).toBe("另外按城市再拆一层\n之后再跑一遍测试"))
    await waitFor(() => expect(workspace(host)!.querySelector('section[aria-label="排队的输入"]')).toBeNull())
    expect(document.activeElement).toBe(input())
  })

  // `#2026` + AC-06:只有附件、没有文字的排队消息 —— 排队栏写附件的文件名(不是空行);退回编辑时附件随草稿回到输入框。
  // 引擎收件箱里正文是空串,媒体附件在 payload.files(发送时的 data: URI 被引擎拆成 mime + data)。
  test("AC-06 an attachment-only queued message shows its file names, and 退回编辑 puts the attachments back into the composer", async () => {
    const encode = (value: unknown) => btoa(String.fromCharCode(...new TextEncoder().encode(JSON.stringify(value))))
    const media = { kind: "video", path: "/Users/tester/Movies/会议录像.mp4", name: "会议录像.mp4", bytes: 4096, durationMs: 60_000 }
    const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
    const files = [
      { name: "codepuppy-media.json", mime: "text/plain", data: encode(media), source: { type: "inline" } },
      { name: "白板.png", mime: "image/png", data: PNG, source: { type: "inline" } },
    ]
    const { host } = await mountShell({ ...defaultScene(), inbox: [{ id: "inb_media", type: "user", payload: { text: "", files }, delivery: "queue", time: { created: 5 } }] })
    const bar = () => workspace(host)?.querySelector('section[aria-label="排队的输入"]')
    await waitFor(() => expect(bar()?.textContent).toContain("会议录像.mp4、白板.png"))
    await waitFor(() => expect(workspace(host)?.querySelector("textarea")).not.toBeNull())
    const input = () => workspace(host)!.querySelector<HTMLTextAreaElement>("textarea")!
    input().value = "先看这两个"
    input().dispatchEvent(new Event("input", { bubbles: true }))
    click(bar()!.querySelector('[aria-label="排队消息操作"]'))
    await waitFor(() => expect(document.querySelector("[role='menu']:not([data-closed])")).not.toBeNull())
    click([...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")].find((item) => text(item) === "退回编辑"))
    await waitFor(() => expect(bar()).toBeNull())
    const names = () => [...workspace(host)!.querySelectorAll(".a-comp-att .a-comp-att-name")].map((el) => el.textContent)
    await waitFor(() => expect(names()).toEqual(["会议录像.mp4", "白板.png"]))
    expect(input().value).toBe("先看这两个")
    // 草稿暂存是窗口级的:收尾时清空这份草稿,不把附件留给下一条用例的同一个会话。
    for (const remove of [...workspace(host)!.querySelectorAll(".a-comp-att .a-comp-att-x")]) click(remove)
    input().value = ""
    input().dispatchEvent(new Event("input", { bubbles: true }))
    await waitFor(() => expect(names()).toEqual([]))
  })
})

describe("切换会话各自保留未发送的草稿", () => {
  const OTHER = "ses_other"
  const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
  const input = (host: HTMLElement) => workspace(host)?.querySelector<HTMLTextAreaElement>("textarea") ?? null
  const typeDraft = (el: HTMLTextAreaElement, value: string) => {
    el.value = value
    el.dispatchEvent(new Event("input", { bubbles: true }))
  }
  const pasteImage = (el: HTMLTextAreaElement) => {
    const data = new DataTransfer()
    data.items.add(new File([Uint8Array.from(atob(PNG), (c) => c.charCodeAt(0))], "草稿截图.png", { type: "image/png" }))
    el.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, clipboardData: data }))
  }
  const thumbs = (host: HTMLElement) => workspace(host)?.querySelectorAll(".a-att-thumb").length ?? 0
  /** 换会话:离开守卫先等 main 的回执(同上一组),放行后路由才落到目标会话。 */
  const switchTo = async (shell: Awaited<ReturnType<typeof mountShell>>, sessionID: string) => {
    const left = main.leaves.length
    shell.navigate(hrefFor.session("sidecar", sessionID))
    await waitFor(() => expect(main.leaves.length).toBe(left + 1))
    main.releaseLeave()
    await waitFor(() => expect(shell.path()).toBe(hrefFor.session("sidecar", sessionID)))
  }

  test("新窗口第一次切到没打开过的会话 B、再切到别的项目里的会话,每次回来 A 的文字与附件都在,B 的也在,一条都没发出", async () => {
    const shell = await mountShell({ ...defaultScene(), inbox: [], forms: [], roots: [SESSION, OTHER, ELSEWHERE.session] })
    await waitFor(() => expect(input(shell.host) !== null).toBe(true))
    typeDraft(input(shell.host)!, "QA 第一会话草稿")
    pasteImage(input(shell.host)!)
    await waitFor(() => expect(thumbs(shell.host)).toBe(1))

    await switchTo(shell, OTHER)
    await waitFor(() => expect(input(shell.host)?.value).toBe(""))
    typeDraft(input(shell.host)!, "QA 第二会话草稿")

    await switchTo(shell, SESSION)
    await waitFor(() => expect(input(shell.host)?.value).toBe("QA 第一会话草稿"))
    await waitFor(() => expect(thumbs(shell.host)).toBe(1))

    // 换到别的项目:整个对话工作区随工作区重建,草稿不跟着丢。
    await switchTo(shell, ELSEWHERE.session)
    await waitFor(() => expect(input(shell.host)?.value).toBe(""))
    await switchTo(shell, SESSION)
    await waitFor(() => expect(input(shell.host)?.value).toBe("QA 第一会话草稿"))
    await waitFor(() => expect(thumbs(shell.host)).toBe(1))

    await switchTo(shell, OTHER)
    await waitFor(() => expect(input(shell.host)?.value).toBe("QA 第二会话草稿"))
    expect(thumbs(shell.host)).toBe(0)
    expect(shell.engine.calls.filter((call) => /\/prompt$/.test(call.path))).toEqual([])
    // #2000 F6:换会话只读圆环的水位(切到的会话读到了),从不读上下文弹层的全量分项。
    await waitFor(() => expect(main.breakdownReads.some((ref) => ref.sessionID === OTHER)).toBe(true))
    expect(main.detailReads).toEqual([])
  })

  // U07:过去排队行的动作失败只进控制台 —— 用户点了「移除」,行还在,什么也没说。
  test("U07 排队行「移除」没做成:行留着,就地说没移除", async () => {
    const shell = await mountShell({ ...defaultScene(), forms: [], roots: [SESSION], cancelStatus: 500 })
    const bar = () => workspace(shell.host)?.querySelector('section[aria-label="排队的输入"]')
    await waitFor(() => expect(bar()).toBeTruthy())
    click(bar()!.querySelector('[aria-label="排队消息操作"]'))
    await waitFor(() => expect(document.querySelector("[role='menu']:not([data-closed])")).not.toBeNull())
    click([...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")].find((item) => text(item) === "移除"))
    await waitFor(() => expect(shell.engine.calls.some((call) => call.method === "DELETE" && /\/inbox\/inb_1$/.test(call.path))).toBe(true))
    await waitFor(() => expect(text(bar()!.querySelector(".ui-queue-i [role='alert']"))).toBe("没能移除"))
    expect(text(bar())).toContain("之后再跑一遍测试")
  })

  // #1994:撤回在途时换到会话 B —— 原文回到发起它的会话 A(接在 A 的暂存草稿后),不写进 B 的输入框。
  // 反向验证:dock 不按发起会话分辨、照旧读写眼前的输入框 ⇒ B 的输入框被写成「B 的草稿 + 原文」,本条转红。
  test("#1994 「退回编辑」撤回途中换会话:原文回到发起的会话,眼前会话的输入框不动", async () => {
    let release!: () => void
    const shell = await mountShell({ ...defaultScene(), forms: [], roots: [SESSION, OTHER], cancelGate: new Promise<void>((resolve) => (release = resolve)) })
    await waitFor(() => expect(workspace(shell.host)?.querySelector('section[aria-label="排队的输入"]')).toBeTruthy())
    await waitFor(() => expect(input(shell.host) !== null).toBe(true))
    typeDraft(input(shell.host)!, "A 的草稿")
    click(workspace(shell.host)!.querySelector('section[aria-label="排队的输入"] [aria-label="排队消息操作"]'))
    await waitFor(() => expect(document.querySelector("[role='menu']:not([data-closed])")).not.toBeNull())
    click([...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")].find((item) => text(item) === "退回编辑"))
    await waitFor(() => expect(shell.engine.calls.some((call) => /\/inbox\/inb_1$/.test(call.path))).toBe(true))

    await switchTo(shell, OTHER)
    // B 的输入框(窗口级暂存里可能还留着上一条用例给 B 的草稿,所以不假设它是空的,直接改写)。
    await waitFor(() => expect(input(shell.host) !== null && input(shell.host)!.value !== "A 的草稿").toBe(true))
    typeDraft(input(shell.host)!, "B 的草稿")
    release()
    await waitFor(() => expect(shell.engine.calls.some((call) => /\/message\/inb_1$/.test(call.path))).toBe(true))
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(input(shell.host)?.value).toBe("B 的草稿")

    await switchTo(shell, SESSION)
    await waitFor(() => expect(input(shell.host)?.value).toBe("A 的草稿\n之后再跑一遍测试"))
  })

  // #2000 F6:同一项目里换会话,输入框不重挂 —— 各会话的草稿在同一个输入框里换入换出。
  // 两段会话是本条自己的(窗口级暂存里没有别的用例留下的草稿)。红在 c5f1408d28:输入框按会话身份重挂,每换一次挂一次。
  test("同一项目里 A→B→A→B:输入框只挂一次,A 的文字与附件换回来,B 不出现 A 的", async () => {
    const A = "ses_f6_a"
    const B = "ses_f6_b"
    const shell = await mountShell({ ...defaultScene(), inbox: [], forms: [], roots: [SESSION, A, B] })
    await waitFor(() => expect(input(shell.host) !== null).toBe(true))
    await switchTo(shell, A)
    await waitFor(() => expect(input(shell.host)?.value).toBe(""))
    typeDraft(input(shell.host)!, "A 的草稿")
    pasteImage(input(shell.host)!)
    await waitFor(() => expect(thumbs(shell.host)).toBe(1))

    await switchTo(shell, B)
    await waitFor(() => expect(input(shell.host)?.value).toBe(""))
    expect(thumbs(shell.host)).toBe(0)
    typeDraft(input(shell.host)!, "B 的草稿")

    await switchTo(shell, A)
    await waitFor(() => expect(input(shell.host)?.value).toBe("A 的草稿"))
    await waitFor(() => expect(thumbs(shell.host)).toBe(1))
    await switchTo(shell, B)
    await waitFor(() => expect(input(shell.host)?.value).toBe("B 的草稿"))
    expect(thumbs(shell.host)).toBe(0)
    expect(main.composerMounts).toBe(1)
    expect(shell.engine.calls.filter((call) => /\/prompt$/.test(call.path))).toEqual([])
  })

  test("超过两万字的未发送草稿,切到别的会话再回来一字不少(输入框本身不限长)", async () => {
    const shell = await mountShell({ ...defaultScene(), inbox: [], forms: [], roots: [SESSION, OTHER] })
    await waitFor(() => expect(input(shell.host) !== null).toBe(true))
    const long = "季度经营明细逐行核对。".repeat(2_000) + "最后这句是用户的真正要求"
    expect(long.length > 20_000).toBe(true)
    typeDraft(input(shell.host)!, long)

    // 草稿暂存是窗口级的,上一条用例留下的别的会话草稿还在;这里只关心 A 的这一段回来时完整。
    await switchTo(shell, OTHER)
    await switchTo(shell, SESSION)
    await waitFor(() => expect(input(shell.host)?.value.length).toBe(long.length))
    expect(input(shell.host)?.value === long).toBe(true)
    expect(shell.engine.calls.filter((call) => /\/prompt$/.test(call.path))).toEqual([])
  })
})

describe("输入框区的上下文圆环与顶栏「⋯」", () => {
  test("圆环按本会话读 main 的上下文用量;顶栏「⋯」给统计,导出 Markdown / JSON 都交给 main", async () => {
    const { host } = await mountShell()
    await waitFor(() => expect(host.querySelector(".cp-context__trigger")).not.toBeNull())
    const ring = host.querySelector(".cp-context__trigger")!
    expect(workspace(host)!.contains(ring), "圆环应挂在会话页输入框区").toBe(true)
    expect(ring.getAttribute("aria-label")).toBe("上下文 33%")
    expect(main.breakdownReads.at(-1)).toEqual({ directory: DIRECTORY, sessionID: SESSION })

    const menu = host.querySelector('[aria-label="会话统计与导出"]')
    expect(menu, "顶栏应有会话「⋯」").not.toBeNull()
    expect(workspace(host)!.contains(menu)).toBe(false)
    click(menu)
    await waitFor(() => expect(text(document.querySelector(".cp-session-info"))).toContain("你的提问"))
    const info = document.querySelector(".cp-session-info")!
    expect(text(info)).toContain("工具调用11")
    // #2000:用量按万写,界面上不写「token」「词元」;缓存命中只关乎计费细节,不列。
    expect(text(info)).toContain("输入用量1.2 万")
    expect(text(info)).toContain("输出用量3,400")
    expect(text(info)).not.toMatch(/token|词元|缓存/i)
    const button = (label: string) => [...info.querySelectorAll("button")].find((node) => text(node) === label)
    click(button("导出 Markdown"))
    await waitFor(() => expect(main.exports).toHaveLength(1))
    click(button("导出 JSON"))
    await waitFor(() => expect(main.exports).toHaveLength(2))
    expect(main.exports).toEqual([
      { directory: DIRECTORY, sessionID: SESSION, format: "markdown" },
      { directory: DIRECTORY, sessionID: SESSION, format: "json" },
    ])
  })
})

// #2000 样张 #shell-settings:「停止回答」有快捷键(默认 ⌘.),与输入框的停止按钮同一条路径;没在回答时按它什么都不发。
describe("停止回答的快捷键", () => {
  const press = () => document.dispatchEvent(new KeyboardEvent("keydown", { key: ".", metaKey: true, bubbles: true, cancelable: true }))
  const interrupts = (engine: { calls: Array<{ path: string }> }) => engine.calls.filter((call) => call.path === `/api/session/${SESSION}/interrupt`)
  test("回答进行中按 ⌘. 停下这一轮;空闲时按它不发停止", async () => {
    const idle = await mountShell()
    await waitFor(() => expect(workspace(idle.host)?.querySelector(".a-comp-send")).toBeTruthy())
    press()
    for (let round = 0; round < 10; round++) await tick()
    expect(interrupts(idle.engine)).toEqual([])
    disposers.pop()!()

    const scene = defaultScene()
    scene.active = { [SESSION]: {} }
    const busy = await mountShell(scene)
    await waitFor(() => expect(workspace(busy.host)?.querySelector(".a-comp-stop")).toBeTruthy())
    press()
    await waitFor(() => expect(interrupts(busy.engine)).toHaveLength(1))
  })
})

// SPEC-desktop-execution-feedback AC-06(DESIGN §4.3,样张 #conversation):按下停止即见「正在停止」;停止没成功时停止按钮回来,
// 仍可再停;停止成功后等原轮结束才回到发送。变异验证:撤掉输入框的 stopping 状态 ⇒ 按下之后仍是停止按钮,本组第一条断言转红。
describe("AC-06 停止生成的即时反馈与失败恢复", () => {
  const SLOW = 15_000
  const stopButton = (host: HTMLElement) => workspace(host)?.querySelector<HTMLButtonElement>(".a-comp-stop")
  const stoppingButton = (host: HTMLElement) => workspace(host)?.querySelector<HTMLButtonElement>("[data-stopping]")
  test("按下即「正在停止」;停止失败恢复停止按钮;再停成功,原轮结束后回到发送", async () => {
    let release!: () => void
    const scene: Scene = { ...defaultScene(), models: true, interruptGate: new Promise<void>((next) => (release = next)), interruptStatus: 503 }
    const { host, engine } = await mountShell(scene)
    const frame = (type: string) => engine.push({ type, location: { directory: DIRECTORY }, data: { sessionID: SESSION } })
    await waitFor(() => expect(workspace(host)?.querySelector("textarea")).toBeTruthy(), SLOW)
    frame("session.execution.started")
    await waitFor(() => expect(stopButton(host)).toBeTruthy(), SLOW)
    click(stopButton(host)!)
    await tick()
    expect(stoppingButton(host)?.getAttribute("aria-label")).toBe("正在停止")
    expect(stoppingButton(host)?.disabled).toBe(true)
    expect(stopButton(host)).toBeFalsy()

    release()
    await waitFor(() => expect(stopButton(host)).toBeTruthy(), SLOW)
    expect(stoppingButton(host)).toBeFalsy()

    scene.interruptGate = undefined
    scene.interruptStatus = undefined
    click(stopButton(host)!)
    await waitFor(() => expect(engine.calls.filter((call) => call.path === `/api/session/${SESSION}/interrupt`)).toHaveLength(2))
    await tick()
    expect(stoppingButton(host)).toBeTruthy()
    frame("session.execution.interrupted")
    await waitFor(() => expect(workspace(host)?.querySelector(".a-comp-send:not(.a-comp-stop):not([data-stopping])")).toBeTruthy(), SLOW)
  })

  // 真实中断到了,但随这一帧的消息页 / 会话详情读取失败:停止与忙闲照样结算,用户能发下一条;详情由各自既有的读取恢复。
  // 变异验证:回合结束时随帧读取失败就整帧放弃(不发空闲)⇒ 停在「正在停止」,两条都红。
  for (const failing of ["messageReadStatus", "sessionReadStatus"] as const) {
    test(`真实中断到达时${failing === "messageReadStatus" ? "消息页" : "会话详情"}读取 503:不卡在「正在停止」,可以发下一条`, async () => {
      const scene: Scene = { ...defaultScene(), models: true }
      const { host, engine } = await mountShell(scene)
      const frame = (type: string) => engine.push({ type, location: { directory: DIRECTORY }, data: { sessionID: SESSION } })
      await waitFor(() => expect(workspace(host)?.querySelector("textarea")).toBeTruthy(), SLOW)
      frame("session.execution.started")
      await waitFor(() => expect(stopButton(host)).toBeTruthy(), SLOW)
      click(stopButton(host)!)
      await waitFor(() => expect(engine.calls.filter((call) => call.path === `/api/session/${SESSION}/interrupt`)).toHaveLength(1))
      await tick()
      expect(stoppingButton(host)).toBeTruthy()
      scene[failing] = 503
      frame("session.execution.interrupted")
      await waitFor(() => expect(workspace(host)?.querySelector(".a-comp-send:not(.a-comp-stop):not([data-stopping])")).toBeTruthy(), SLOW)
      const input = workspace(host)!.querySelector<HTMLTextAreaElement>("textarea")!
      input.value = "下一条"
      input.dispatchEvent(new Event("input", { bubbles: true }))
      await waitFor(() => expect(workspace(host)?.querySelector<HTMLButtonElement>(".a-comp-send:not(.a-comp-stop)")?.disabled).toBe(false), SLOW)
    })
  }
})

// SPEC-desktop-execution-feedback AC-06(DESIGN §4.3):空闲时发送先上屏;引擎入队但还没送达时只在排队栏显示一次,撤回后两处都没有,
// 送达后只在时间线显示一次。时间线与停靠区同时挂着,按用户看得见的两处计数。
// 变异验证:乐观气泡不按同 id 让位 ⇒ 入队后显示两次;撤回不撤乐观气泡 ⇒ 撤回后时间线还留一条。
describe("AC-06 待送输入在时间线与排队栏之间只显示一处", () => {
  const SLOW = 15_000
  const SENT = "空闲时发的一句"
  const timelineCount = (host: HTMLElement) => [...host.querySelectorAll("[data-codepuppy-timeline-row='user']")].filter((row) => text(row).includes(SENT)).length
  const queueCount = (host: HTMLElement) =>
    [...(workspace(host)?.querySelectorAll('section[aria-label="排队的输入"] li.ui-queue-i') ?? [])].filter((row) => text(row).includes(SENT)).length
  const displays = (host: HTMLElement) => ({ timeline: timelineCount(host), queue: queueCount(host) })
  async function sendWhileIdle() {
    let release!: () => void
    const scene: Scene = { ...defaultScene(), models: true, inbox: [], promptGate: new Promise<void>((next) => (release = next)) }
    const shell = await mountShell(scene)
    scene.push = (event) => shell.engine.push(event as never)
    const input = () => workspace(shell.host)!.querySelector<HTMLTextAreaElement>("textarea")!
    await waitFor(() => expect(workspace(shell.host)?.querySelector("textarea")).toBeTruthy(), SLOW)
    input().value = SENT
    input().dispatchEvent(new Event("input", { bubbles: true }))
    const send = () => workspace(shell.host)?.querySelector<HTMLButtonElement>(".a-comp-send:not(.a-comp-stop)")
    await waitFor(() => expect(send()?.disabled).toBe(false), SLOW)
    click(send()!)
    // 按下即上屏:还没入队,只在时间线。
    await waitFor(() => expect(displays(shell.host)).toEqual({ timeline: 1, queue: 0 }), SLOW)
    release()
    // 引擎入队、还没送达:只在排队栏。
    await waitFor(() => expect(scene.prompts).toHaveLength(1), SLOW)
    await waitFor(() => expect(displays(shell.host)).toEqual({ timeline: 0, queue: 1 }), SLOW)
    return { ...shell, scene, id: String(scene.prompts![0]!.id) }
  }

  test("入队一处(排队栏)→ 撤回零处", async () => {
    const { host } = await sendWhileIdle()
    click(workspace(host)!.querySelector('section[aria-label="排队的输入"] [aria-label="排队消息操作"]'))
    await waitFor(() => expect(document.querySelector("[role='menu']:not([data-closed])")).not.toBeNull())
    click([...document.querySelectorAll("[role='menu']:not([data-closed]) [role='menuitem']")].find((item) => text(item) === "移除"))
    await waitFor(() => expect(displays(host)).toEqual({ timeline: 0, queue: 0 }), SLOW)
    for (let round = 0; round < 10; round++) await tick()
    expect(displays(host)).toEqual({ timeline: 0, queue: 0 })
  })

  test("入队一处(排队栏)→ 引擎撤回事件零处", async () => {
    const { host, engine, scene, id } = await sendWhileIdle()
    scene.inbox = []
    engine.push({ type: "session.inbox.cancelled", location: { directory: DIRECTORY }, data: { sessionID: SESSION, inboxID: id } })
    await waitFor(() => expect(displays(host)).toEqual({ timeline: 0, queue: 0 }), SLOW)
  })

  test("入队一处(排队栏)→ 送达一处(时间线)", async () => {
    const { host, engine, scene, id } = await sendWhileIdle()
    scene.inbox = []
    scene.messages = [{ id, type: "user", text: SENT, time: { created: 6 } }]
    engine.push({ type: "session.inbox.delivered", location: { directory: DIRECTORY }, data: { sessionID: SESSION, inboxID: id } })
    await waitFor(() => expect(displays(host)).toEqual({ timeline: 1, queue: 0 }), SLOW)
    for (let round = 0; round < 10; round++) await tick()
    expect(displays(host)).toEqual({ timeline: 1, queue: 0 })
  })
})

// DESIGN-desktop-execution-feedback §4.6(性能区间):同一会话连续两次发送,第一轮工具先行。按下、受理、送达、模型步骤、第一输出、结算
// 每个记点都带各自的 messageID;引擎侧记点带事件时间 eventAt(渲染时点另在 rendererNow);原样交给 main 的校验器零 invalid、
// 字段不被剔,记录里没有正文与路径。
// 变异验证:第一输出只认文字流 ⇒ 工具先行那轮的 first_output 记在后来的文字上(kind/eventAt 红);结算不带 messageID ⇒ 两轮都红。
describe("§4.6 回合记点按提交归因", () => {
  const SLOW = 15_000
  test("同一会话连发两条(第一轮工具先行):每个记点带各自 messageID 与事件时间,main 全收", async () => {
    const scene: Scene = { ...defaultScene(), models: true, inbox: [] }
    const { host, engine } = await mountShell(scene)
    scene.push = (event) => engine.push(event as never)
    const frame = (type: string, created: number, data: Record<string, unknown> = {}) =>
      engine.push({ type, created, location: { directory: DIRECTORY }, data: { sessionID: SESSION, ...data } })
    const send = () => workspace(host)?.querySelector<HTMLButtonElement>(".a-comp-send:not(.a-comp-stop):not([data-stopping])")
    async function sendIdle(body: string) {
      await waitFor(() => expect(workspace(host)?.querySelector("textarea")).toBeTruthy(), SLOW)
      const input = workspace(host)!.querySelector<HTMLTextAreaElement>("textarea")!
      input.value = body
      input.dispatchEvent(new Event("input", { bubbles: true }))
      await waitFor(() => expect(send()?.disabled).toBe(false), SLOW)
      const before = scene.prompts?.length ?? 0
      click(send()!)
      await waitFor(() => expect(scene.prompts?.length).toBe(before + 1), SLOW)
      return String(scene.prompts![before]!.id)
    }
    const turn = async (id: string, at: number, firstOutput: "tool" | "text") => {
      scene.inbox = []
      frame("session.inbox.delivered", at + 1, { inboxID: id })
      frame("session.execution.started", at + 2)
      frame("session.step.started", at + 3, { assistantMessageID: `${id}_a`, agent: "build", model: { id: "m", providerID: "p" }, started: at + 3 })
      if (firstOutput === "tool") frame("session.tool.called", at + 4, { assistantMessageID: `${id}_a`, id: `${id}_call`, tool: "read", input: {} })
      frame("session.text.started", at + 5, { assistantMessageID: `${id}_a`, ordinal: 0 })
      frame("session.execution.succeeded", at + 6)
      await waitFor(() => expect(main.marks.some((mark) => mark.name === "renderer.turn.settled" && mark.extra?.messageID === id)).toBe(true), SLOW)
    }

    const first = await sendIdle("先读一下配置文件")
    await turn(first, 1_000, "tool")
    const second = await sendIdle("再总结一句")
    await turn(second, 2_000, "text")
    expect(second).not.toBe(first)

    // 原样过 main 的 IPC 校验与脱敏(生产的 registerStartupTimelineIpc + createStartupTimeline)。
    const records: StartupTimelineRecord[] = []
    const timeline = createStartupTimeline({ now: () => 0, timeOrigin: 0 })
    timeline.initialize((record) => records.push(record))
    const listeners: Array<(event: unknown, payload: unknown) => void> = []
    registerStartupTimelineIpc({ on: (_channel, listener) => listeners.push(listener) }, timeline.mark)
    for (const mark of main.marks) listeners[0]!(null, mark)
    expect(records.filter((record) => record.name === "main.renderer_ipc.invalid")).toEqual([])

    const engineSide = (id: string) =>
      Object.fromEntries(
        records
          .filter((record) => record.name.startsWith("renderer.turn.") && record.messageID === id)
          .map((record) => [record.name, { sessionID: record.sessionID, eventAt: record.eventAt, ...(record.kind === undefined ? {} : { kind: record.kind }) }]),
      )
    expect(engineSide(first)).toEqual({
      "renderer.turn.accepted": { sessionID: SESSION, eventAt: 6 },
      "renderer.turn.delivered": { sessionID: SESSION, eventAt: 1_001 },
      "renderer.turn.step": { sessionID: SESSION, eventAt: 1_003 },
      "renderer.turn.first_output": { sessionID: SESSION, eventAt: 1_004, kind: "tool" },
      "renderer.turn.settled": { sessionID: SESSION, eventAt: 1_006 },
    })
    expect(engineSide(second)).toEqual({
      "renderer.turn.accepted": { sessionID: SESSION, eventAt: 6 },
      "renderer.turn.delivered": { sessionID: SESSION, eventAt: 2_001 },
      "renderer.turn.step": { sessionID: SESSION, eventAt: 2_003 },
      "renderer.turn.first_output": { sessionID: SESSION, eventAt: 2_005, kind: "text" },
      "renderer.turn.settled": { sessionID: SESSION, eventAt: 2_006 },
    })
    // 按下与受理结局(composer 记点)同一 messageID;每条都带渲染时点。
    for (const id of [first, second])
      expect(records.filter((record) => record.name.startsWith("renderer.send.") && record.messageID === id).map((record) => record.name).sort()).toEqual(["renderer.send.settled", "renderer.send.submitted"])
    const turnRecords = records.filter((record) => record.name.startsWith("renderer.send.") || record.name.startsWith("renderer.turn."))
    expect(turnRecords.every((record) => typeof record.rendererNow === "number" && record.source === "renderer")).toBe(true)
    const serialized = JSON.stringify(records)
    for (const leaked of ["先读一下配置文件", "再总结一句", DIRECTORY]) expect(serialized).not.toContain(leaked)
  })
})

describe("右栏页签的角标与运行点", () => {
  // ADR-058 / SPEC §3.1:右栏默认收起,用户点顶栏右栏开关或可预览项才展开;角标与运行点长在展开后的页签上。
  beforeEach(() => setRightPanelOpen(true))
  afterEach(() => setRightPanelOpen(false))
  const tab = (host: HTMLElement, label: string) => [...host.querySelectorAll(".pv-rail-root .ui-tab")].find((node) => text(node).startsWith(label))
  test("审查 = 本回合改动的文件数,终端 = 工作区开着终端时亮点", async () => {
    // 没有排队输入:排着的那条会被当成最新的用户消息,本回合改动挂不到它上面(见 test.ts 头注的观察)。
    const scene = defaultScene()
    scene.inbox = []
    const { host } = await mountShell(scene)
    await waitFor(() => expect(tab(host, "审查")?.querySelector(".ui-badge.count")).toBeTruthy())
    expect(text(tab(host, "审查")!.querySelector(".ui-badge.count"))).toBe("2")
    await waitFor(() => expect(tab(host, "终端")?.querySelector('[aria-label="运行中"]')).toBeTruthy())
  })

  test("反例:没改文件、没开终端 ⇒ 两个都不画", async () => {
    const scene = defaultScene()
    scene.ptys = []
    scene.diffs = []
    const { host, engine } = await mountShell(scene)
    await waitFor(() => expect(engine.calls.some((call) => call.path === `/api/session/${SESSION}/diff`)).toBe(true))
    for (let round = 0; round < 10; round++) await tick()
    expect(tab(host, "审查")!.querySelector(".ui-badge.count")).toBeNull()
    await waitFor(() => expect(engine.calls.some((call) => call.path === "/api/pty")).toBe(true))
    expect(tab(host, "终端")!.querySelector('[aria-label="运行中"]')).toBeNull()
  })
})

describe("#1958 输入框里的审查评论标签跳回审查页签的那一行", () => {
  const PATCH = ["--- a/src/a.ts", "+++ b/src/a.ts", "@@ -1,2 +1,2 @@", " keep", "-old", "+new", ""].join("\n")
  const KEY = `sidecar\u0000${DIRECTORY}\u0000${SESSION}`
  afterEach(() => {
    for (const comment of reviewComments.sessionReviewComments.list(KEY)) reviewComments.sessionReviewComments.remove(KEY, comment.id)
    setRightPanelOpen(false)
  })
  test("右栏收着:点标签 ⇒ 右栏展开在「审查」页签,该文件展开,焦点落在评论的那一行", async () => {
    const scene = defaultScene()
    scene.inbox = []
    scene.diffs = [{ file: "src/a.ts", status: "modified", patch: PATCH, additions: 1, deletions: 1 }]
    // 审查面只在版本管理下的项目里列改动。
    scene.projects = [{ id: "prj_1", canonical: DIRECTORY, vcs: "git", name: "workspace", time: { created: 0, updated: 0 }, sandboxes: [] }]
    const { host } = await mountShell(scene)
    await waitFor(() => expect(workspace(host)).not.toBeNull())
    reviewComments.sessionReviewComments.add(KEY, {
      file: "src/a.ts",
      side: "new",
      line: 2,
      kind: "add",
      snippet: "new",
      source: { turnMessageID: "msg_u1", diffFingerprint: reviewComments.reviewDiffFingerprint(PATCH) },
      note: "改成新的",
    })
    const chip = () => host.querySelector("[data-review-comment-chip]")
    await waitFor(() => expect(chip()).not.toBeNull())
    await waitFor(() => expect(chip()!.hasAttribute("data-outdated"), "本回合、本 patch:不是旧版本").toBe(false))
    expect(host.querySelector(".pv-rail-root"), "右栏起初收着").toBeNull()

    click(chip()!.querySelector("button.chip-main"))
    const reviewTab = () => [...host.querySelectorAll(".pv-rail-root .ui-tab")].find((node) => text(node).startsWith("审查"))
    await waitFor(() => expect(reviewTab()?.getAttribute("aria-selected")).toBe("true"))
    await waitFor(() => expect(host.querySelector('[data-review-file="src/a.ts"]')?.classList.contains("a-rvw-file--open")).toBe(true))
    await waitFor(() => {
      const focused = document.activeElement as HTMLElement | null
      expect(focused?.classList.contains("a-rvw-dl--add")).toBe(true)
      expect(text(focused)).toContain("new")
    })

    // 右栏开着、停在别的页签:再点一次 ⇒ 切回「审查」,焦点回到那一行。
    const filesTab = () => [...host.querySelectorAll(".pv-rail-root .ui-tab")].find((node) => text(node).startsWith("文件"))
    click(filesTab())
    await waitFor(() => expect(filesTab()?.getAttribute("aria-selected")).toBe("true"))
    ;(document.activeElement as HTMLElement | null)?.blur()
    click(chip()!.querySelector("button.chip-main"))
    await waitFor(() => expect(reviewTab()?.getAttribute("aria-selected")).toBe("true"))
    await waitFor(() => expect((document.activeElement as HTMLElement | null)?.classList.contains("a-rvw-dl--add")).toBe(true))
  })
})

describe("离开本机插件会话先等 SessionEnd 回执", () => {
  test("导航被拦在会话上,main 回执落下后才去首页", async () => {
    const shell = await mountShell()
    await waitFor(() => expect(main.viewed).toContain(SESSION))
    shell.navigate(hrefFor.home())
    await waitFor(() => expect(main.leaves).toHaveLength(1))
    expect(main.leaves[0]).toEqual({ sessionId: SESSION, action: "leave", reason: "clear" })
    for (let round = 0; round < 10; round++) await tick()
    expect(shell.path(), "回执前不离开").toBe(hrefFor.session("sidecar", SESSION))
    expect(workspace(shell.host), "回执前会话页还在").not.toBeNull()
    main.releaseLeave()
    await waitFor(() => expect(shell.path()).toBe(hrefFor.home()))
    expect(main.leaves).toHaveLength(1)
  })
})

// owner 0.3.5 实机:输入框在发送前后、回答完之后一闪一闪 —— 模型芯片左边冒出灰色转圈,整行跟着跳。
// 回合里会话的运行阶段每变一次(开始、出字、调工具、答完)、标题每改一次,会话快照都换一个新对象;输入框不能因此重读模型。
describe("回答进行中与答完,输入框的模型区不闪", () => {
  test("开始回答、出字、调工具、答完、起标题:模型芯片一直是模型名,不出「正在读取」转圈行,引擎模型清单不重读", async () => {
    const scene = defaultScene()
    scene.models = true
    const { host, engine } = await mountShell(scene)
    const dock = () => workspace(host)
    const name = catalog.platformModels[0]!.name
    const chip = () => text(dock()?.querySelector(".a-chip-model .a-chip-label"))
    await waitFor(() => expect(chip()).toBe(name))
    await waitFor(() => expect(dock()?.querySelector(".a-comp-model-status, .a-comp-model-alert")).toBeNull())
    const modelReads = () => engine.calls.filter((call) => call.method === "GET" && call.path === "/api/model").length
    const readsBefore = modelReads()

    // 每次 DOM 变化都记下这一刻输入框里看得见的:模型芯片的字、有没有状态行、是不是停止按钮。
    const seen: string[] = []
    const note = () => {
      const row = dock()?.querySelector(".a-comp-model-status, .a-comp-model-alert")
      const entry = `${chip()} | ${row ? text(row) : "-"} | ${dock()?.querySelector(".a-comp-stop") ? "停止" : "发送"}`
      if (seen.at(-1) !== entry) seen.push(entry)
    }
    note()
    // happy-dom 只用 WeakRef 指着观察者回调;拿住它直到 disconnect 的是本包测试预载(scripts/test-preload.ts ⑤)。
    const observer = new MutationObserver(note)
    observer.observe(host, { subtree: true, childList: true, characterData: true, attributes: true })
    const frame = (type: string, data: Record<string, unknown> = {}) => engine.push({ type, location: { directory: DIRECTORY }, data: { sessionID: SESSION, ...data } })
    // 负载下渲染慢:按状态等,不按固定的拍数;期限放宽。
    const SLOW = 15_000
    try {
      frame("session.execution.started")
      await waitFor(() => expect(dock()?.querySelector(".a-comp-stop")).toBeTruthy(), SLOW)
      for (const [type, data] of [
        ["session.text.started", {}],
        ["session.tool.called", { id: "call_1" }],
        ["session.tool.success", { id: "call_1" }],
        ["session.text.started", {}],
        ["session.step.ended", {}],
        ["session.execution.succeeded", {}],
      ] as const) {
        frame(type, data)
        for (let round = 0; round < 10; round++) await tick()
      }
      await waitFor(() => expect(dock()?.querySelector(".a-comp-send:not(.a-comp-stop)")).toBeTruthy(), SLOW)
      // 起标题:引擎投影会为它去读一次会话,读到才写进 store。等这次读发生,再等输入框安静下来、停在答完的样子。
      const sessionReads = () => engine.calls.filter((call) => call.method === "GET" && call.path === `/api/session/${SESSION}`).length
      const readsBeforeRename = sessionReads()
      frame("session.renamed", { title: "整理架构说明(定稿)" })
      await waitFor(() => expect(sessionReads()).toBeGreaterThan(readsBeforeRename), SLOW)
      let quiet = { length: -1, since: 0 }
      await waitFor(() => {
        if (quiet.length !== seen.length) quiet = { length: seen.length, since: Date.now() }
        expect(seen.at(-1)).toBe(`${name} | - | 发送`)
        expect(Date.now() - quiet.since).toBeGreaterThanOrEqual(300)
      }, SLOW)
    } finally {
      observer.disconnect()
    }
    expect(seen).toEqual([`${name} | - | 发送`, `${name} | - | 停止`, `${name} | - | 发送`])
    expect(modelReads(), "回合里不该重读引擎模型清单").toBe(readsBefore)
  })
})

// 会话中途加了自己的服务商(或平台模型目录更新、引擎换代):时间线上那一轮写模型名,不是一串编号 —— 不用换会话。
// 回合进行中不重读(上面那条);重读只跟着「模型清单真的变了」的信号走。
describe("时间线上的模型名跟着引擎的模型清单走", () => {
  test("模型目录更新、引擎换代就绪,都在原地换成新的模型名", async () => {
    const scene = defaultScene()
    scene.models = true
    const { host } = await mountShell(scene)
    // 用户那一行下面的小字:「档位 · 模型 · 时间」。
    const footnote = () => text(host.querySelector("[data-codepuppy-timeline-row='user'] .a-tl-user-meta")).split(" · ")
    await waitFor(() => expect(footnote()).toContain("m"))

    // 用户加了服务商 p(那一轮用的是它的模型 m);main 广播模型目录有更新。
    scene.custom = { provider: "p", model: "m", name: "我的模型" }
    for (const listener of main.catalogListeners) listener()
    await waitFor(() => expect(footnote()).toContain("我的模型"))

    // 改了服务商设置,引擎换了一代并就绪:模型名跟着换。
    scene.custom = { provider: "p", model: "m", name: "我的模型(新)" }
    window.dispatchEvent(new CustomEvent(RUNTIME_RECOVERY_EVENT, { detail: { generation: 2, status: "ready", reason: "structural" } }))
    await waitFor(() => expect(footnote()).toContain("我的模型(新)"))
  })
  // 引擎为这个目录重新登记了模型(改了项目配置、插件登记了服务商、换了凭据 —— 引擎不换代),引擎发 `model.updated`。
  test("引擎为这个目录重新登记模型(model.updated):原地换成新的模型名", async () => {
    const scene = defaultScene()
    scene.models = true
    const { host, engine } = await mountShell(scene)
    const footnote = () => text(host.querySelector("[data-codepuppy-timeline-row='user'] .a-tl-user-meta")).split(" · ")
    await waitFor(() => expect(footnote()).toContain("m"))
    scene.custom = { provider: "p", model: "m", name: "项目里配的模型" }
    engine.push({ type: "model.updated", location: { directory: DIRECTORY }, data: {} })
    await waitFor(() => expect(footnote()).toContain("项目里配的模型"))
  })
})
