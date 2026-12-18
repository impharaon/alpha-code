// @refresh reload
// 窗口入口(#1911 3A,ADR-056 决定 1、2):自有提供者栈(RootShell)+ 清单路由(ShellRoutes)+ 窗口外壳(AppShell)。
// 引擎只经原生客户端(services/engine-client.ts)与每个服务器一份同步 store;没有冻结界面、没有适配层。
//
// 对话主区按路由挂一个叶:首页 / 新对话 / 会话工作区;`/:dir` 与会话准入地址按目录落一个新对话草稿。
// 启动引导、深链、恢复入口与各监视器挂在窗口上,与路由无关地常驻。
import * as Sentry from "@sentry/solid"
import { useNavigate, useLocation } from "@solidjs/router"
import { batch, createEffect, createMemo, createResource, createSignal, lazy, Match, on, onCleanup, onMount, Show, Switch, untrack, type Accessor } from "solid-js"
import { render } from "solid-js/web"
import pkg from "../../package.json"
import { hrefFor, type DeepLinkBatch, type DeepLinkDelivery, type Route } from "../shared/route-manifest"
import type { ServerConnection as Conn } from "../shared/engine-types"
import type { EngineInternalDirectories } from "../shared/engine-types"
import { desktopOS } from "./desktop-os"
import { initI18n, t } from "./i18n"
import { initializationData } from "./initialization"
import { webviewZoom } from "./webview-zoom"
import { availableStartupServer, isEphemeralLocalServerUrl, readyWslConnections } from "./wsl/connections"
import { usePlatform, watchWslServers } from "./stores/platform"
import { createEngineServer, ServerConnection, useServer, type EngineServer } from "./stores/engine-server"
import { useServerSync } from "./stores/engine-sync"
import { tabKey, useTabs } from "./stores/tabs"
import { useTheme } from "./stores/theme"
import { useWindowWorkspace } from "./stores/window-workspace"
import { requestComposer } from "./stores/composer-channel"
import type { Platform, PlatformStorage } from "./services/platform"
import { RootShell, ShellRoutes, AppShell, EngineStarting, WorkspaceTerminal, leaveBeforeDelete, setShellMode } from "./shell"
import { recordWorkspaceOpen } from "./codepuppy-ui/workspace-writable"
import { requestPreview } from "./features/preview"
import { SessionInfo } from "./features/memory"
import { settingsStore } from "./features/settings"
import { RestoredMemoryRouter, rememberRoute } from "./reload-place"
import { automationRunOpener, registerAutomationSessionReader, registerRunArtifactOpener } from "./automations/automation-state"
import { createDeepLinkConsumer, createDeepLinkPublisher, deepLinkEvent, makeEventListener } from "./deep-link-bridge"
import { CODEPUPPY_THEME, CODEPUPPY_THEME_ID } from "./theme-codepuppy"
import { markStartupTimeline } from "./startup-timeline"
import { sessionSwitchStarted } from "./session-switch-timing"
import { Button, EmptyState } from "./design-system"
import "./styles.css"
import "./sidebar/sidebar.css"
import "./sidebar/account-popover.css"
import "./codepuppy-ui/composer-reskin.css"
import { ToastViewport, beginStartupQuiet } from "./codepuppy-ui/Toast"
import { CatalogProblemWatcher } from "./codepuppy-ui/catalog-problem-watcher"
import { BackgroundProblemWatcher } from "./codepuppy-ui/background-problem-watcher"
import { ToastRouteFollower } from "./codepuppy-ui/toast-route-follower"
import { ContractFailureBanner } from "./codepuppy-ui/Banner"
import { CodePuppyBoundary } from "./codepuppy-ui/codepuppy-boundary"
import { ContractHealthProvider } from "./codepuppy-ui/providers"
import { McpSignInHost } from "./codepuppy-ui/mcp-sign-in-dialog"
import { PermissionWatcher } from "./codepuppy-ui/permission-watcher"
import { ExtTrustWatcher } from "./codepuppy-ui/ext-trust-watcher"
import { CodePuppyHome } from "./codepuppy-ui/CodePuppyHome"
import { CodePuppyNewSession } from "./codepuppy-ui/codepuppy-new-session"
import { CodePuppySessionWorkspace } from "./codepuppy-ui/session-workspace/codepuppy-session-workspace"
import { SurfaceBoundary } from "./codepuppy-ui/surface-boundary"
import { RuntimeRecoveryHost } from "./codepuppy-ui/RuntimeRecoveryHost"
import { CodePuppyOnboarding } from "./codepuppy-ui/CodePuppyOnboarding"
import { ConnectorAssistantHost } from "./extensions/connector-assistant-host"
import { VideoUploadDialog } from "./extensions/video-upload-dialog"
import { useCodePuppyProjects, type CodePuppyProjectsApi, type CodePuppySession, type ServerInfo } from "./sidebar/use-projects"

const DevSurfaceMapInspector = import.meta.env.DEV ? lazy(() => import("./dev/surface-map-inspector")) : () => null

// `#1687` BR-04:启动后 10 秒的静默窗口从 renderer 启动这一刻算起。
beginStartupQuiet()

const root = document.getElementById("root")
if (import.meta.env.DEV && !(root instanceof HTMLElement)) throw new Error(t("error.dev.rootNotFound"))

if (import.meta.env.VITE_SENTRY_DSN) {
  Sentry.init({
    dsn: import.meta.env.VITE_SENTRY_DSN,
    environment: import.meta.env.VITE_SENTRY_ENVIRONMENT ?? import.meta.env.MODE,
    release: import.meta.env.VITE_SENTRY_RELEASE ?? `desktop@${pkg.version}`,
    initialScope: { tags: { platform: "desktop" } },
    integrations: (integrations) =>
      integrations.filter(
        (i) =>
          i.name !== "Breadcrumbs" &&
          !(import.meta.env.OPENCODE_CHANNEL === "prod" && (i.name === "GlobalHandlers" || i.name === "BrowserApiErrors")),
      ),
  })
}

void initI18n()

// 深链:main 解码后的投递进窗口缓冲(队列),事件只负责唤醒;落地组件排空缓冲再导航(deep-link-bridge.ts)。
// 缓冲落定后才回执 main;main 在回执前保留副本,渲染进程重载或崩溃时会重新投递。
const deepLinkBuffer = window as Window & { __codepuppyDeepLinks?: DeepLinkDelivery[] }
const publishDeepLinks = createDeepLinkPublisher(deepLinkBuffer)
const acceptDeepLinks = (batch: DeepLinkBatch) => {
  publishDeepLinks(batch)
  void window.api.acknowledgeDeepLinks(batch.id)
}
void window.api.consumeInitialDeepLinks().then((batches) => batches.forEach(acceptDeepLinks))
window.api.onDeepLink(acceptDeepLinks)

/** 本地内嵌引擎的稳定身份(随机端口不影响它;WSL 是 `wsl:*`)。 */
const LOCAL_SERVER_KEY = "sidecar" as Conn.Key

function createPlatform(): Platform {
  const os = desktopOS() ?? "macos"
  const buckets = new Map<string, PlatformStorage>()
  const storage = (name = "default.dat"): PlatformStorage => {
    const cached = buckets.get(name)
    if (cached) return cached
    const bucket: PlatformStorage = {
      getItem: (key) => window.api.storeGet(name, key),
      setItem: (key, value) => window.api.storeSet(name, key, value),
      removeItem: (key) => window.api.storeDelete(name, key),
    }
    buckets.set(name, bucket)
    return bucket
  }
  return {
    os,
    version: pkg.version,
    openLink: (url) => window.api.openLink(url),
    notify: async (title, description, onClick) => {
      const focused = await window.api.getWindowFocused().catch(() => document.hasFocus())
      if (focused) return
      // `ac#1160`:不给 icon,通知中心用应用自己的图标(远程图标 = 每条通知一次第三方请求)。
      const notification = new Notification(title, { body: description ?? "" })
      notification.onclick = () => {
        void window.api.showWindow()
        void window.api.setWindowFocus()
        onClick?.()
        notification.close()
      }
    },
    storage,
    // I8:发往引擎源的请求由 main 在请求头里补授权,renderer 只用普通 fetch。
    fetch: (input, init) => globalThis.fetch(input, init),
    checkUpdate: () => window.api.updater.check(),
    installUpdate: () => window.api.updater.install(),
    webviewZoom,
    wslServers: os === "windows" ? window.api.wslServers : undefined,
  }
}

// `#1669`:Code Puppy 自己的目录由 main 给(一次运行里不变);问一次,失败了下次再问。
let internalDirectories: Promise<EngineInternalDirectories> | undefined
const askMainForInternalDirectories = () =>
  (internalDirectories ??= window.api.engineInternalDirectories().catch((error: unknown) => {
    internalDirectories = undefined
    throw error
  }))

/** 点系统通知回到那段对话:通知监听在路由之外(RootShell),导航在路由里的窗口(Window)登记;按发出通知的那台服务器打开。 */
let openFromNotification: ((serverKey: string, directory: string, sessionID: string) => void) | undefined

/** 当前对话所在目录:会话按引擎登记的目录,新对话按草稿目录。终端(按目录各一份)、权限、定制中心「本项目」都读它。 */
const [workspaceDirectory, setWorkspaceDirectory] = createSignal<string | undefined>()

render(() => {
  const platform = createPlatform()
  const [sidecar] = createResource(() => window.api.awaitInitialization())
  const [defaultServer] = createResource(async () => {
    const url = await window.api.getDefaultServerUrl().catch(() => null)
    // REQ-040:存下的本地 sidecar 地址必然陈旧(每次随机端口);回落到当次的内嵌引擎。
    if (!url || isEphemeralLocalServerUrl(url)) return null
    return url
  })
  const [wsl, setWsl] = createSignal<Parameters<typeof readyWslConnections>[0]>()
  onCleanup(watchWslServers(platform.wslServers, setWsl))

  onMount(() => {
    markStartupTimeline("renderer.root.mount")
    const openExternal = (event: MouseEvent) => {
      const link = (event.target as HTMLElement).closest("a.external-link") as HTMLAnchorElement | null
      if (!link?.href) return
      event.preventDefault()
      platform.openLink(link.href)
    }
    document.addEventListener("click", openExternal)
    onCleanup(() => document.removeEventListener("click", openExternal))
  })

  const servers = createMemo<readonly Conn.Any[]>(() => {
    const data = initializationData(sidecar)
    const list: Conn.Any[] = []
    // I8:renderer 只拿引擎源地址;口令由 main 补,这里不带。
    if (data) list.push({ displayName: t("desktop.server.local"), type: "sidecar", variant: "base", http: { url: data.url } })
    list.push(...(readyWslConnections(wsl()) as Conn.Any[]))
    return list
  })
  const ready = () => !sidecar.loading && !defaultServer.loading

  // 与引擎连接门的「启动中」同一个画面(0.3.7 #startup-screen):从这里到工作台出现只有一屏。
  const splash = <EngineStarting />

  return (
    <ContractHealthProvider>
      <Show when={ready()} fallback={splash}>
        {(_) => {
          const engine = createEngineServer({
            defaultServer: availableStartupServer(defaultServer.latest, wsl()) as Conn.Key,
            servers,
            client: { fetch: platform.fetch, internalDirectories: askMainForInternalDirectories },
            openLink: platform.openLink,
          })
          onCleanup(() => engine.dispose())
          return (
            <RootShell
              platform={platform}
              mac={platform.os === "macos"}
              defaultThemeId={CODEPUPPY_THEME_ID}
              themes={[CODEPUPPY_THEME]}
              engine={engine}
              openSession={(serverKey, directory, sessionID) => openFromNotification?.(serverKey, directory, sessionID)}
            >
              {/* I-11 / BR-07 与 §4.9:路由起点按挂载时的活动服务器(换服务器的交接,或本页第一次挂载时重载前的位置)。 */}
              <ShellRoutes router={RestoredMemoryRouter} render={(route) => <Window route={route} engine={engine} />} />
            </RootShell>
          )
        }}
      </Show>
    </ContractHealthProvider>
  )
}, root!)

/** 路由里的窗口:外壳 + 对话主区 + 常驻件。 */
function Window(props: { route: Accessor<Route>; engine: EngineServer }) {
  const hostPlatform = usePlatform()
  const navigate = useNavigate()
  const location = useLocation()
  const server = useServer()
  const sync = useServerSync()
  const tabs = useTabs()
  const theme = useTheme()
  const windowWorkspace = useWindowWorkspace()

  // 窗口底色跟主题走(原生窗口在重绘前先用它铺底,避免闪白)。
  createEffect(() => {
    theme.themeId()
    theme.mode()
    const bg = getComputedStyle(document.documentElement).getPropertyValue("--a-bg-canvas").trim()
    if (bg) void window.api.setBackgroundColor(bg)
  })

  // I-11 / BR-07:记下位置,重载后从这里起步。
  createEffect(() => rememberRoute(`${location.pathname}${location.search}`))

  // 侧栏、⌘K「对话」、首页与定制中心用的引擎连接 = 用户在浏览的服务器(primaryKey),事件与连接器授权共用它的同步 store
  // (不另开事件流)。看着后台自动化会话时(活动服务器是自动化引擎),左栏照样是用户自己的项目与会话(DESIGN-v033-plugins-preview-office §4.9)。
  const serverInfo = createMemo<ServerInfo | undefined>(() => {
    const key = server.primaryKey
    const conn = server.list.find((item) => ServerConnection.key(item) === key)
    const client = server.client(key)
    const primary = server.sync(key)
    if (!conn || !client || !primary) return undefined
    return { baseUrl: conn.http.url, fetch: (input, init) => globalThis.fetch(input, init), events: (listener) => primary.on(listener), auth: primary, client }
  })
  const projects = useCodePuppyProjects(serverInfo)
  const serverKey = () => (server.current ? ServerConnection.key(server.current) : undefined)

  // 地址里的服务器与活动服务器不等 = 正在切换(路由出口的规则正把活动服务器换过去),这时不解析会话。
  const sessionId = createMemo(() => {
    const route = props.route()
    return route.kind === "session" && route.serverKey && route.serverKey === serverKey() && route.id ? route.id : undefined
  })
  const draftId = createMemo(() => {
    const route = props.route()
    return route.kind === "newSession" ? route.draftId : undefined
  })
  createEffect(() => {
    const id = sessionId()
    const draft = draftId()
    // DESIGN-v033-core-reliability §4.2(#1920):重连 / 重载期间会话目录还没重新定位时沿用这个会话上次已解析的目录,终端不因此重建。
    const located = id ? sync.session.directoryOf(id) : undefined
    if (id && located) untrack(() => windowWorkspace.rememberSessionDirectory(id, located))
    const directory = id ? (located ?? untrack(() => windowWorkspace.lastSessionDirectory(id))) : draft ? tabs.draft(draft)?.directory : undefined
    setWorkspaceDirectory(directory)
    // 当前页签进 `tabs.recent`:main 的模型目录探针与工作区围栏把它当首屏目录(重载、深链进来的会话也补一个带目录的页签)。
    const key = serverKey()
    const tab = id && key && directory ? ({ type: "session", server: key, sessionId: id, directory } as const) : draft ? tabs.draft(draft) : undefined
    untrack(() => {
      if (tab?.type === "session" && !tabs.all().some((item) => tabKey(item) === tabKey(tab))) tabs.addSessionTab(tab)
      if (tab) tabs.markRecent(tab)
    })
  })

  // #2000 item 21 (K2):窗口正在看的目录只在这里定一次 —— 会话页 / 草稿页是它的目录,首页是首页交来的目录(显式选的,
  // 否则默认对话目录;默认目录还在解析时是 undefined)。看着的目录租约、后台问题观察与定制中心的引擎读取都用这一个值。
  const [homeDirectory, setHomeDirectory] = createSignal<string | undefined>()
  const viewedDirectory = createMemo(() => (props.route().kind === "home" ? homeDirectory() : workspaceDirectory()))
  // #2000 D2 / F5:窗口正在看的目录交给同步 store —— 看着的目录不被空闲回收,被回收过的目录再看到它时才重新引导。
  createEffect(() => sync.view(viewedDirectory()))
  onCleanup(() => sync.view(undefined))

  /** 新对话:给了目录就落一个草稿;没给就回首页(首页输入框默认落默认对话目录,ADR-025)。草稿落在用户在浏览的服务器。 */
  const newChat = (directory?: string, prompt?: string) => {
    setShellMode("chat")
    const key = server.primaryKey
    // 新对话入口是用户显式的重新开始:首页回到默认对话目录(ADR-025),不沿用上次在首页 chip 里选的项目。
    if (!directory) windowWorkspace.chooseHome(undefined)
    if (!directory || !key) return navigate(hrefFor.home())
    const draft = tabs.newDraft({ server: key, directory })
    navigate(hrefFor.newSession(draft.draftID, prompt))
  }
  // P-15 登记点(scripts/project-writable-navigation.tsv):用户亲手打开一个项目 / 会话时,在知道连接身份之后、导航之前
  // 登记这次打开(围栏据此放行写入)。恢复、深链、引擎事件只消费登记,不登记。
  /** R1:用户在某个目录开新对话(左栏项目菜单、打开项目、⌘N、活动胶囊回到来源目录、⌘K 文件结果)。 */
  // 三处都把导航写在登记之后的同一个函数里,P-15 的结构检查才看得见先后。
  const startChat = async (directory?: string) => {
    const key = server.primaryKey
    if (!directory || !key) return newChat(directory)
    await recordWorkspaceOpen(key, directory)
    setShellMode("chat")
    navigate(hrefFor.newSession(tabs.newDraft({ server: key, directory }).draftID))
  }
  /** R2:左栏(与活动胶囊、系统通知)打开一段对话。键取列出或发出这段对话的那个数据源:左栏 = 用户在浏览的服务器,通知 = 发出它的服务器。 */
  const openSession = async (session: CodePuppySession, key: string = server.primaryKey) => {
    sessionSwitchStarted(session.id) // #2000: click → first paint
    await recordWorkspaceOpen(key, session.directory)
    tabs.addSessionTab({ server: key, sessionId: session.id, directory: session.directory })
    navigate(hrefFor.session(key, session.id))
  }
  // 系统通知「回到对话」:切到对话模式,按 R2 同一条路打开(登记 + 导航),用发出通知的那台服务器的键。
  openFromNotification = (key, directory, sessionID) => {
    setShellMode("chat")
    void openSession({ id: sessionID, directory, title: "", projectID: "", updated: 0 }, key)
  }
  onCleanup(() => (openFromNotification = undefined))
  /** R4:⌘K 搜索结果打开一段对话;打开后把焦点交给这段会话的输入框(请求绑定目标会话,旧会话的输入框拿不走,#1959)。 */
  const openSearchResult = async (session: CodePuppySession) => {
    sessionSwitchStarted(session.id) // #2000: click → first paint
    const key = server.primaryKey
    await recordWorkspaceOpen(key, session.directory)
    tabs.addSessionTab({ server: key, sessionId: session.id, directory: session.directory })
    navigate(hrefFor.session(key, session.id))
    requestComposer("focus", { kind: "session", sessionID: session.id })
  }
  const openProject = async () => {
    const picked = await window.api.openDirectoryPicker({ title: t("codepuppy.sidebar.openProject") })
    const directory = Array.isArray(picked) ? picked[0] : picked
    if (directory) await startChat(directory)
  }

  // 会话准入地址(`/:dir/session`,深链「在某目录开新对话」也落这里):在那个目录落草稿,带上预填。
  createEffect(
    on(props.route, (route) => {
      if (route.kind === "session" && !route.id && route.directory) newChat(route.directory, "prompt" in route ? route.prompt : undefined)
    }),
  )

  // 深链(deep-link-bridge.ts):排空窗口缓冲,按序派发;目标就是清单解码出的 href,这里不拼路由。
  // 深链只消费工作区登记,不登记(P-15):打开项目 = 在那个目录开新对话草稿。提示词随 href 的 `?prompt=` 到达新对话页。
  const openDeepLinkProject = (directory: string, go: boolean) => go && newChat(directory)
  const navigateToDeepLink = (href: string) => {
    setShellMode("chat")
    navigate(href)
  }
  const seedDeepLinkPrompt = () => {}
  const consumeDeepLinks = createDeepLinkConsumer({
    enabled: () => serverKey() === LOCAL_SERVER_KEY,
    buffer: () => window,
    openProject: openDeepLinkProject,
    navigate: navigateToDeepLink,
    handoff: seedDeepLinkPrompt,
  })
  onMount(() => {
    makeEventListener(window, deepLinkEvent, consumeDeepLinks)
    consumeDeepLinks()
  })
  // 本地引擎晚于窗口就绪:投递留在缓冲里,引擎一到再唤醒一次。
  createEffect(on(serverKey, () => consumeDeepLinks(), { defer: true }))

  // ⌘K 文件结果:在那个目录的会话预览里打开(预览 store 属于会话工作区,外壳只投递)。
  const findFiles = async (directory: string, query: string, signal: AbortSignal) => {
    const found = await sync.client.file.find(directory, query, { dirs: false, limit: 20 })
    return signal.aborted ? [] : found
  }
  const openFile = (directory: string, relPath: string) => {
    requestPreview({ directory, target: { kind: "WorkspaceFile", relPath } })
    if (workspaceDirectory() === directory) return
    void startChat(directory)
  }
  // 云作业结果里的交付项(DESIGN-v033-plugins-preview-office §4.9):登记在始终挂着的窗口里(首页右栏在会话页不存在),
  // 与 ⌘K 文件结果同一写法 —— 投递一次性预览请求,目录相符的右栏取走、补上工作区身份后打开。
  onCleanup(
    registerRunArtifactOpener(({ directory, target }) => {
      requestPreview({ directory, target })
      setShellMode("chat")
      if (workspaceDirectory() === directory) return
      void startChat(directory)
    }),
  )
  // 自动化结果抽屉读这次运行的同次回复与文件(DESIGN-desktop-execution-feedback §4.2):后台自动化连接的一次性只读客户端,不入清单、不改活动服务器。
  onCleanup(
    registerAutomationSessionReader({
      messages: (connection, sessionID) =>
        server
          .lookup({ type: "http", http: { url: connection.url } })
          .session.messages(sessionID)
          .then((page) => page.messages),
      directory: (connection, sessionID) =>
        server
          .lookup({ type: "http", http: { url: connection.url } })
          .session.get(sessionID)
          .then((session) => session.directory),
    }),
  )
  // 活动胶囊「回到对话」的第二步:用户在浏览的服务器没有这段对话时,看后台自动化引擎有没有;有就经自动化会话的打开方式打开。
  // 连接在点击时读(自动化引擎每次启动换端口);鉴权头由 main 补,renderer 不持有口令。
  const openAutomationSession = async (sessionID: string) => {
    const connection = await window.api.automations.connection().catch(() => undefined)
    const open = automationRunOpener()
    if (!connection || !open) return false
    const engine = server.lookup({ type: "http", http: { url: connection.url } })
    if (!(await engine.session.get(sessionID).then(() => true, () => false))) return false
    open(connection, sessionID)
    return true
  }

  /** 顶栏「⋯」:会话统计与导出(AC-14);只在打开着一段会话时出现。 */
  const sessionRef = createMemo(() => {
    const id = sessionId()
    const directory = id ? sync.session.directoryOf(id) : undefined
    return id && directory ? { directory, sessionID: id } : undefined
  })

  const chatTitle = () => {
    const id = sessionId()
    return id ? sync.session.state(id)?.session.find((item) => item.id === id)?.title : undefined
  }

  const directoryContext = () => {
    const conn = server.current
    return conn?.type === "sidecar" && conn.variant === "base" ? { server: ServerConnection.key(conn), origin: conn.http.url } : undefined
  }

  return (
    <>
      <CodePuppyBoundary name="AppShell">
        <AppShell
          projects={projects}
          server={serverInfo}
          directory={workspaceDirectory}
          viewedDirectory={viewedDirectory}
          wsl={hostPlatform.wslServers}
          activeSessionId={sessionId}
          chatTitle={chatTitle}
          sessionMenu={() => <Show when={sessionRef()} keyed>{(ref) => <SessionInfo session={ref} triggerLabel="会话统计与导出" />}</Show>}
          chat={() => (
            <WorkspaceTerminal workspace={workspaceDirectory}>
              <ChatMain route={props.route} projects={projects} serverKey={serverKey} onNewChat={(directory) => void startChat(directory)} onHomeDirectory={setHomeDirectory} />
            </WorkspaceTerminal>
          )}
          onOpenSession={(session) => void openSession(session)}
          onOpenSearchResult={(session) => void openSearchResult(session)}
          onOpenAutomationSession={openAutomationSession}
          onBeforeDeleteSession={(session) => leaveBeforeDelete(serverKey(), session.id)}
          onNewChat={(directory) => void startChat(directory)}
          onOpenProject={() => void openProject()}
          onOpenFile={openFile}
          findFiles={findFiles}
          onGoBack={() => navigate(-1)}
          onGoForward={() => navigate(1)}
        />
      </CodePuppyBoundary>
      <VideoUploadDialog />
      <CodePuppyBoundary name="McpSignInDialog">
        <McpSignInHost />
      </CodePuppyBoundary>
      <CodePuppyBoundary name="PermissionWatcher">
        <PermissionWatcher
          directory={workspaceDirectory}
          directoryContext={directoryContext()}
          autoApprove={() => settingsStore().value()?.permissions.autoApprove === true}
        />
      </CodePuppyBoundary>
      <CodePuppyBoundary name="CodePuppyOnboarding">
        <CodePuppyOnboarding />
      </CodePuppyBoundary>
      {/* REQ-060 信任门:进入项目会话时检测项目自带可执行扩展 → 按项目同意 → 生效。 */}
      <CodePuppyBoundary name="ExtTrustWatcher">
        <ExtTrustWatcher server={serverInfo} />
      </CodePuppyBoundary>
      <CodePuppyBoundary name="ToastViewport">
        <ToastViewport />
        <ToastRouteFollower />
      </CodePuppyBoundary>
      {/* `#1687`:平台模型目录刷新失败与连不上的工具服务只进「未恢复问题」入口。 */}
      <CodePuppyBoundary name="CatalogProblemWatcher">
        <CatalogProblemWatcher />
      </CodePuppyBoundary>
      <CodePuppyBoundary name="BackgroundProblemWatcher">
        <ConnectorAssistantHost projects={projects} serverKey={serverKey} />
        <BackgroundProblemWatcher server={serverInfo} directory={viewedDirectory} />
      </CodePuppyBoundary>
      <CodePuppyBoundary name="ContractFailureBanner">
        <ContractFailureBanner />
      </CodePuppyBoundary>
      <RuntimeRecoveryHost
        onHome={() => {
          setShellMode("chat")
          navigate(hrefFor.home())
        }}
      />
      <DevSurfaceMapInspector />
    </>
  )
}

/** 对话主区:按路由挂首页、新对话或会话工作区。致命渲染错误进 Code Puppy 恢复(SurfaceBoundary)。 */
function ChatMain(props: { route: Accessor<Route>; projects: CodePuppyProjectsApi; serverKey: () => string | undefined; onNewChat: (directory?: string) => void; onHomeDirectory: (directory: string | undefined) => void }) {
  const navigate = useNavigate()
  const tabs = useTabs()
  const sync = useServerSync()
  const route = props.route
  /** 地址里的会话在引擎里已经不存在(被删 / 换了服务器):给一张卡,不留空白页。地址里的服务器还不是活动服务器(正在切换)时不判。 */
  const gone = createMemo(() => {
    const current = route()
    const missing = sync.global.sessionNotFound
    return current.kind === "session" && !!current.id && current.serverKey === props.serverKey() && missing?.sessionID === current.id ? missing : undefined
  })
  return (
    <Switch
      fallback={
        <EmptyState
          icon="circle-alert"
          title="这个地址打不开"
          actions={
            <Button variant="secondary" onClick={() => navigate(hrefFor.home())}>
              回到首页
            </Button>
          }
        />
      }
    >
      <Match when={route().kind === "home"}>
        <SurfaceBoundary surface="home">
          <CodePuppyHome projects={props.projects} serverKey={props.serverKey} onDirectory={(directory) => props.onHomeDirectory(directory)} />
        </SurfaceBoundary>
      </Match>
      <Match when={(() => { const r = route(); return r.kind === "newSession" ? r.draftId : undefined })()} keyed>
        {(draftId) => (
          <SurfaceBoundary surface="newSession">
            <CodePuppyNewSession
              projects={props.projects}
              serverKey={props.serverKey}
              draftId={draftId}
              promoteDraft={(session) => {
                const key = props.serverKey()
                if (!key) return
                // DESIGN-desktop-execution-feedback §4.3:路由与页签同一拍换 —— 先换页签再导航会有一拍「草稿页签已无、路由还在草稿」,
                // 工作区目录跟着置空,对话叶与终端整棵重挂。
                batch(() => {
                  navigate(hrefFor.session(key, session.sessionId), { replace: true })
                  tabs.promoteDraft(draftId, { server: key, sessionId: session.sessionId })
                })
              }}
            />
          </SurfaceBoundary>
        )}
      </Match>
      <Match when={gone()}>
        {(missing) => (
          <EmptyState
            icon="circle-alert"
            title="这个对话已不存在"
            description="它可能已被删除,或在另一台引擎上。"
            actions={
              <>
                <Button variant="secondary" onClick={() => (sync.clearSessionNotFound(), navigate(hrefFor.home()))}>
                  回到首页
                </Button>
                <Button variant="primary" icon="plus" onClick={() => (sync.clearSessionNotFound(), props.onNewChat(missing().directory || undefined))}>
                  新建对话
                </Button>
              </>
            }
          />
        )}
      </Match>
      <Match when={(() => { const r = route(); return r.kind === "session" && !!r.id })()}>
        <SurfaceBoundary surface="session">
          <CodePuppySessionWorkspace projects={props.projects} />
        </SurfaceBoundary>
      </Match>
      <Match when={route().kind === "session"}>{null}</Match>
    </Switch>
  )
}
