// SPEC-desktop-execution-feedback AC-03 / DESIGN §4.2 第 2 条:自动化结果抽屉里点一个同次文件,预览请求绑定原会话
// (服务器 + 会话 + 这次运行的落点目录)。这里挂 index.tsx 的生产外壳(RootShell → ShellRoutes → AppShell → WorkspaceTerminal →
// CodePuppySessionWorkspace),引擎是 fake-engine.fixture,判据只看原会话右栏真的取走了请求、在唯一预览位打开了那个文件:
//   · 绑定本会话、目录对 ⇒ 右栏切到预览,请求取走;
//   · 绑定别的会话 ⇒ 不取,请求留着;
//   · 绑定本会话、目录是任务后来改到的项目 ⇒ 不取(所以落点必须是这次运行的目录)。
// 宿主是 src/renderer/subprocess-cases.test.ts 的一行(独立子进程,mock 不泄漏)。
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"
import type { AccountSummary, AuthState } from "../src/preload/types"
import type { ProviderKeyStatus } from "../../ext/host/shared/codepuppy-model-types"
import type { CodePuppyProjectsApi } from "../src/renderer/sidebar/use-projects"
import { installPreloadStub } from "./preload-stub"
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
  name: "automation-run-preview-component-test",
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


const DIRECTORY = "/tmp/automation-a"
const SESSION = "ses_auto"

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
  /** 模型目录有更新时 main 广播给谁(preload `models.subscribeCatalog`)。 */
  catalogListeners: new Set<() => void>(),
}
function resetMain() {
  main.composerMounts = 0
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
  // 预览位打开那个文件时会经 main 守卫去读;这里文件不在,如实回「找不到」(判据只看预览位是不是打开了这个来源)。
  workspaceFile: {
    openRead: async () => ({ ok: false, code: "not-found" }),
    closeRead: async () => {},
    stat: async (_directory: string, relPaths: string[]) => relPaths.map(() => ({ ok: false, code: "not-found" })),
    digest: async (_directory: string, relPaths: string[]) => relPaths.map(() => ({ ok: false, code: "not-found" })),
  },
  pluginSessionViewed: async (sessionId: string | undefined) => void main.viewed.push(sessionId),
  pluginSessionLeave: (input: { sessionId: string; action: string; reason: string }) => {
    main.leaves.push(input)
    return new Promise<void>((resolve) => (main.releaseLeave = resolve))
  },
  onMenuCommand: () => () => {},
  startupTimeline: { mark: (name: string) => void (name === "renderer.composer.mount" && main.composerMounts++) },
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
const { createEngineServer } = await import("../src/renderer/stores/engine-server")
const router = await import("@solidjs/router")
const engineFixture = await import("./fake-engine.fixture")
type EngineRoute = import("./fake-engine.fixture").EngineRoute

/* ── 假引擎上的这一段会话 ───────────────────────────────────────────────────── */
const session = (id: string) => ({ id, projectID: "prj_1", location: { directory: DIRECTORY }, title: "每日站会摘要", time: { created: 1, updated: 1 } })
function sceneRoutes(): EngineRoute[] {
  const json = (value: unknown, status = 200) => Response.json(value, { status })
  return [
    ["GET", /^\/api\/session\/active$/, () => json({ data: {} })],
    ["GET", /^\/api\/project$/, () => json([])],
    ["GET", /^\/api\/session$/, () => json({ data: [session(SESSION)], cursor: {} })],
    ["GET", /^\/api\/session\/([^/]+)\/message$/, () => json({ data: [], cursor: {} })],
    ["GET", /^\/api\/session\/([^/]+)\/inbox$/, () => json({ data: [] })],
    ["GET", /^\/api\/session\/([^/]+)\/diff$/, () => json({ data: [] })],
    ["GET", /^\/api\/session\/([^/]+)$/, (_, m) => json({ data: session(m[1]!) })],
    ["GET", /^\/api\/form$/, () => json({ data: [] })],
    ["GET", /^\/api\/pty$/, () => json({ data: [] })],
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

async function mountShell() {
  const engine = engineFixture.fakeEngine(sceneRoutes())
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
  const shellProjects = projects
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

const preview = await import("../src/renderer/features/preview/file-request")
const railTab = (host: HTMLElement) => host.querySelector(".pv-rail-root")?.getAttribute("data-rail-tab")
const target = { kind: "WorkspaceFile" as const, relPath: "standup/2026-12-10.md" }

describe("自动化同次文件:预览请求只交给原会话的右栏(真外壳 + 假引擎)", () => {
  afterEach(() => void preview.takePreview(preview.pendingPreview()?.directory, preview.pendingPreview()?.session))

  test("绑定本会话、目录是这次运行的落点 ⇒ 原会话右栏取走请求,在唯一预览位打开那个文件", async () => {
    const shell = await mountShell()
    await waitFor(() => expect(shell.host.querySelector("[data-codepuppy-session-dock]")).not.toBeNull())
    preview.requestPreview({ directory: DIRECTORY, target, session: { serverKey: "sidecar", sessionID: SESSION } })
    await waitFor(() => expect(railTab(shell.host)).toBe("preview"))
    expect(preview.pendingPreview()).toBeUndefined()
    expect(shell.host.querySelector("[data-preview-source='WorkspaceFile']")).not.toBeNull()
  })

  test("绑定别的会话 ⇒ 这个会话的右栏不取,请求留给原会话", async () => {
    const shell = await mountShell()
    await waitFor(() => expect(shell.host.querySelector("[data-codepuppy-session-dock]")).not.toBeNull())
    preview.requestPreview({ directory: DIRECTORY, target, session: { serverKey: "sidecar", sessionID: "ses_other" } })
    await tick()
    await tick()
    expect(preview.pendingPreview()?.session?.sessionID).toBe("ses_other")
    expect(railTab(shell.host)).not.toBe("preview")
  })

  test("绑定本会话、目录却是任务后来改到的项目 ⇒ 不取(落点必须是这次运行的目录)", async () => {
    const shell = await mountShell()
    await waitFor(() => expect(shell.host.querySelector("[data-codepuppy-session-dock]")).not.toBeNull())
    preview.requestPreview({ directory: "/tmp/automation-b", target, session: { serverKey: "sidecar", sessionID: SESSION } })
    await tick()
    await tick()
    expect(preview.pendingPreview()?.directory).toBe("/tmp/automation-b")
    expect(railTab(shell.host)).not.toBe("preview")
  })
})
