// 窗口根:自有提供者栈 + 引擎连接门 + 路由 + 菜单命令桥 + 系统通知(#1911 3A,plan 2d-5 的外壳一侧)。
//
// 提供者顺序 = 依赖顺序:宿主(Platform)→ 主题 → 命令 → 对话框 → 页签/布局 → 引擎服务器(含同步 store)→
// 连接门;工作区终端由对话叶按目录各包一份(WorkspaceTerminal)。路由只认 shared/route-manifest 的解析器(routes.ts),外壳不写第二张路由表。
import { MemoryRouter, Route as RouterRoute, useBeforeLeave, useLocation, useNavigate } from "@solidjs/router"
import { createEffect, createMemo, createSignal, onCleanup, onMount, Show, type Accessor, type JSX } from "solid-js"
import type { DesktopTheme } from "../../shared/theme-contract"
import { hrefFor, type Route } from "../../shared/route-manifest"
import type { Platform } from "../services/platform"
import { PlatformProvider, usePlatform } from "../stores/platform"
import { ThemeProvider } from "../stores/theme"
import { CommandProvider, useCommand } from "../stores/commands"
import { DialogProvider } from "../stores/dialog"
import { TabsProvider, TABS_STORAGE } from "../stores/tabs"
import { LayoutProvider } from "../stores/layout"
import { EngineServerProvider, ServerConnection, useServer, type EngineServer } from "../stores/engine-server"
import { useServerSync } from "../stores/engine-sync"
import { useTabs } from "../stores/tabs"
import { TerminalChannelProvider } from "../stores/terminal-channel"
import { Banner, Button, StartupScreen, toast, Toaster } from "../design-system"
import brandMark from "../brand/brand-mark.png"
import { t } from "../i18n"
import type { AuthErrorCode } from "../../preload/types"
import { settingsStore } from "../features/settings"
import { registerAutomationRunOpener } from "../automations/automation-state"
import { handOffRoute } from "../reload-place"
import { setShellMode } from "./mode"
import { notificationFor, remindsFor, soundFor } from "./notifications"
import { playNotificationSound } from "../services/notification-sound"
import { resolveShellRoute } from "./routes"
import { createPluginLeaveGuard, pluginSessionOf, windowPluginSessionBridge, type PluginSessionBridge } from "./session-lifecycle"

export type RootShellProps = {
  platform: Platform
  mac: boolean
  defaultThemeId: string
  themes?: readonly DesktopTheme[]
  engine: EngineServer
  /** 主进程菜单命令(id)的来源;缺省读 `window.api.onMenuCommand`。 */
  onMenuCommand?: (listener: (id: string) => void) => () => void
  /** 点系统通知时回到那个对话:按发出通知的那台服务器的键打开(DESIGN-v033-plugins-preview-office §4.9)。 */
  openSession?: (serverKey: string, directory: string, sessionID: string) => void
  children: JSX.Element
}

export function RootShell(props: RootShellProps) {
  const storage = props.platform.storage()
  return (
    <PlatformProvider value={props.platform}>
      <ThemeProvider defaultThemeId={props.defaultThemeId} themes={props.themes}>
        <CommandProvider mac={props.mac}>
          <DialogProvider>
            <TabsProvider storage={props.platform.storage(TABS_STORAGE.bucket)}>
              <LayoutProvider storage={storage}>
                <EngineServerProvider server={props.engine}>
                  <EngineGate engine={props.engine}>
                    <MenuCommandBridge subscribe={props.onMenuCommand} />
                    <TurnNotifications platform={props.platform} openSession={props.openSession} />
                    <AuthErrorNotice />
                    {props.children}
                  </EngineGate>
                </EngineServerProvider>
                <Toaster />
              </LayoutProvider>
            </TabsProvider>
          </DialogProvider>
        </CommandProvider>
      </ThemeProvider>
    </PlatformProvider>
  )
}

/**
 * 启动这一屏(0.3.7 #startup-screen):窗口启动引导与连接门的「启动中」用的是同一个画面,渲染器启动到工作台出现之间没有第二个画面。
 * `data-engine-gate` 是测试与诊断的钩子;外层不参与布局。
 */
export function EngineStarting(props: { gate?: "starting" | "unreachable"; failed?: boolean; title?: string; detail?: string; actions?: JSX.Element }) {
  return (
    <div class="ui-root ui-engine-gate" data-engine-gate={props.gate ?? "starting"}>
      <StartupScreen mark={brandMark} label={t("codepuppy.engine.starting")} failed={props.failed} title={props.title} detail={props.detail} actions={props.actions} />
    </div>
  )
}

/** 远程引擎连不上时那一行:它的地址(主机:端口);解析不了就原样。 */
/**
 * 「连不上引擎」那一行显示的 `主机:端口`。只切出地址里的主机段做展示(去掉协议、账号、路径、查询与默认端口),
 * 不在这里再解析一遍网址 —— 路由与深链的解码只有清单一个主人(route-authority-ratchet)。
 */
function addressOf(conn: { http: { url: string } } | undefined) {
  if (!conn) return undefined
  const url = conn.http.url
  const scheme = /^([a-z][a-z0-9+.-]*):\/\//i.exec(url)
  if (!scheme) return url
  const authority = url.slice(scheme[0].length).split(/[/?#]/, 1)[0] ?? ""
  const host = authority.slice(authority.lastIndexOf("@") + 1).toLowerCase()
  const port = scheme[1]!.toLowerCase() === "https" ? ":443" : scheme[1]!.toLowerCase() === "http" ? ":80" : undefined
  const shown = port && host.endsWith(port) ? host.slice(0, -port.length) : host
  return shown || url
}

/**
 * 引擎连接门(DESIGN-v033-core-reliability §4.1):首次就绪前显示启动屏;从未就绪且连不上,同一屏换成标题和一个恢复按钮 ——
 * 看的是本机内置引擎就「重新启动」,别的引擎「重试」;有别的服务器时多一个「换到 …」(0.3.7 #startup-failed)。
 * I-A1:某服务器首次就绪之后,探活或事件流出状况都**不再卸载**工作台(路由、首页选择、草稿、终端都留着),只在上方显示非阻断横幅,
 * 文案与动作同上。只有切服务器与引擎换代的整页重载会重建工作台。
 * UX-06:「重启本地引擎」只重启引擎进程(main 的 retry-engine,与设置页、输入框状态行同一条路),不退出重开整个应用 ——
 * 横幅之所以不卸载工作台,就是为了草稿与终端留着;只在看的是本机内置引擎时给(看后台自动化会话时不给 —— 那台
 * 引擎不归这个按钮管)。点了的按钮原地转圈,结果回来再恢复。
 */
export function EngineGate(props: {
  engine: EngineServer
  /** 只重启本机引擎进程;缺省走 main 的 retry-engine。 */
  restartEngine?: () => Promise<boolean>
  children: JSX.Element
}) {
  const [restarting, setRestarting] = createSignal(false)
  const [checking, setChecking] = createSignal(false)
  onMount(() => onCleanup(props.engine.pollHealth()))
  const connection = () => props.engine.connection()
  const others = () => props.engine.list.filter((conn) => ServerConnection.key(conn) !== props.engine.key)
  const retry = async () => {
    setChecking(true)
    try {
      await props.engine.checkHealth()
    } finally {
      setChecking(false)
    }
  }
  const restart = async () => {
    setRestarting(true)
    try {
      const restartEngine = props.restartEngine ?? (() => window.api.recovery.retryEngine())
      const restarted = await restartEngine().catch(() => false)
      if (!restarted) toast.error("没能重启本地引擎", "请再试一次。")
      await props.engine.checkHealth()
    } finally {
      setRestarting(false)
    }
  }
  const actions = () => (
    <>
      <Button variant="secondary" icon="refresh" loading={checking()} onClick={() => void retry()}>
        重试
      </Button>
      {/* 只有本机内置引擎能被重启(retry-engine 重启的就是它);后台自动化引擎也走本机回环地址,但那不是它。 */}
      <Show when={props.engine.current && ServerConnection.builtin(props.engine.current)}>
        <Button variant="primary" loading={restarting()} onClick={() => void restart()}>
          重启本地引擎
        </Button>
      </Show>
      <Show when={others()[0]}>
        {(next) => (
          <Button variant="ghost" onClick={() => props.engine.choose(ServerConnection.key(next()))}>
            {`换到 ${next().displayName ?? next().http.url}`}
          </Button>
        )}
      </Show>
    </>
  )
  const builtin = () => !!props.engine.current && ServerConnection.builtin(props.engine.current)
  const unreachable = () => connection().phase === "unreachable"
  return (
    <Show
      when={connection().everReady}
      fallback={
        <EngineStarting
          gate={unreachable() ? "unreachable" : "starting"}
          failed={unreachable()}
          title={builtin() ? "本地引擎未能启动" : "连不上引擎"}
          detail={builtin() ? undefined : addressOf(props.engine.current)}
          actions={
            <>
              <Show when={others()[0]}>
                {(next) => (
                  <Button variant="ghost" onClick={() => props.engine.choose(ServerConnection.key(next()))}>
                    {`换到 ${next().displayName ?? next().http.url}`}
                  </Button>
                )}
              </Show>
              <Show
                when={builtin()}
                fallback={
                  <Button variant="primary" icon="refresh" loading={checking()} onClick={() => void retry()}>
                    重试
                  </Button>
                }
              >
                <Button variant="primary" icon="refresh" loading={restarting()} onClick={() => void restart()}>
                  重新启动
                </Button>
              </Show>
            </>
          }
        />
      }
    >
      <Show when={connection().phase === "reconnecting"}>
        <div class="ui-engine-reconnect" data-engine-gate="reconnecting">
          <Banner tone="warning" actions={actions()}>
            {props.engine.current?.displayName ? `连不上引擎 · ${props.engine.current.displayName}` : "连不上引擎"}
          </Banner>
        </div>
      </Show>
      {props.children}
    </Show>
  )
}

const AUTH_ERROR_COPY = {
  provider_error: "codepuppy.auth.errProvider",
  invalid_callback: "codepuppy.auth.errCallback",
  state_mismatch: "codepuppy.auth.errState",
  exchange_failed: "codepuppy.auth.errExchange",
  contract_incompatible: "codepuppy.auth.errContract",
} as const satisfies Record<AuthErrorCode, string>

/**
 * U03:浏览器里登录回来却没成(取消、过期、网络、版本不兼容)时说清楚,并给「重新登录」。
 * main 一直广播 `auth-error`,但没有任何界面接它 —— 用户点完登录,应用毫无反应。版本不兼容时再登一次也不会成,不给重试。
 */
export function AuthErrorNotice(props: { subscribe?: (listener: (e: { code: AuthErrorCode }) => void) => () => void; signIn?: () => void }) {
  const subscribe = props.subscribe ?? ((listener: (e: { code: AuthErrorCode }) => void) => window.api.auth.onError(listener))
  const signIn = () => (props.signIn ?? (() => void window.api.auth.start()))()
  onCleanup(
    subscribe((event) => {
      const detail = t(AUTH_ERROR_COPY[event.code] ?? "codepuppy.auth.errCallback")
      if (event.code === "contract_incompatible") return void toast.error(t("codepuppy.auth.failed"), detail)
      toast.error(t("codepuppy.auth.failed"), detail, { label: t("codepuppy.auth.retry"), onClick: signIn })
    }),
  )
  return null
}

/** 主进程菜单(新建对话、打开设置、侧栏开关、前进后退…)派发到同一个命令服务。 */
function MenuCommandBridge(props: { subscribe?: (listener: (id: string) => void) => () => void }) {
  const command = useCommand()
  const subscribe = props.subscribe ?? ((listener: (id: string) => void) => window.api.onMenuCommand(listener))
  onCleanup(subscribe((id) => command.trigger(id, "menu")))
  return null
}

function TurnNotifications(props: { platform: Platform; openSession?: (serverKey: string, directory: string, sessionID: string) => void }) {
  const sync = useServerSync()
  const server = useServer()
  const settings = settingsStore()
  onCleanup(
    sync.on((directory, event) => {
      const parentOf = (sessionID: string) => sync.directory(directory).state.session.find((session) => session.id === sessionID)?.parentID
      if (!remindsFor(event, parentOf)) return
      const current = settings.value()
      void playNotificationSound(soundFor(event, current?.sounds))
      const notice = notificationFor(event, current?.notifications)
      if (!notice) return
      // 监听的是活动服务器的同步 store:记下发出通知时的那台服务器,按它打开(不拼到别的服务器的地址上)。
      const serverKey = server.key
      void props.platform.notify(notice.title, notice.body, () => props.openSession?.(serverKey, directory, notice.sessionID))
    }),
  )
  return null
}

/**
 * 每个工作区(服务器 + 目录)一份终端会话;换工作区时按键重建,旧的随之释放。
 * 只包对话叶(会话 / 新对话 / 首页),不包路由:键一变,被包住的子树整棵重建 —— 包住路由就等于每开一个会话把路由重置回起点。
 */
export function WorkspaceTerminal(props: { workspace: Accessor<string | undefined>; children: JSX.Element }) {
  const platform = usePlatform()
  const engine = useServer()
  const mac = platform.os === "macos"
  const key = createMemo(() => {
    const directory = props.workspace()
    const conn = engine.current
    return directory && conn ? `${ServerConnection.key(conn)}\n${conn.http.url}\n${directory}` : undefined
  })
  return (
    <Show when={key()} keyed fallback={props.children}>
      {(_) => (
        <TerminalChannelProvider endpoint={{ url: engine.current!.http.url, directory: props.workspace()!, fetch: platform.fetch }} mac={mac} openLink={platform.openLink}>
          {props.children}
        </TerminalChannelProvider>
      )}
    </Show>
  )
}

/**
 * 路由:一条通配路由,地址经 route-manifest 解析;需要改写的地址(`/:dir`、旧会话地址)就地导航,其余交给 render。
 * `router` 缺省用内存路由(桌面应用没有地址栏);集成方可传入带重载恢复的同型路由。
 */
export function ShellRoutes(props: { render: (route: Accessor<Route>) => JSX.Element; router?: typeof MemoryRouter }) {
  const Router = props.router ?? MemoryRouter
  return (
    <Router>
      <RouterRoute path="*all" component={() => <RouteOutlet render={props.render} />} />
    </Router>
  )
}

function RouteOutlet(props: { render: (route: Accessor<Route>) => JSX.Element }) {
  const location = useLocation()
  const navigate = useNavigate()
  const server = useServer()
  const tabs = useTabs()
  const outcome = createMemo(() => resolveShellRoute(location.pathname, location.search, server.list.map((conn) => ServerConnection.key(conn))))
  createEffect(() => {
    const next = outcome()
    if (next.kind === "redirect") navigate(next.href, { replace: true })
  })
  // 自动化面板「打开运行会话」(DESIGN-v033-plugins-preview-office §4.9,§10 R28):换活动服务器会卸载本路由,所以不在这里 navigate,
  // 先把目标地址交接给重挂的路由,再加入后台自动化引擎(add 设为活动、不改用户在浏览的服务器)。键由面板在点击那一刻读到的连接算出:
  // 自动化引擎每次启动换端口,换了端口就是另一个键。
  onCleanup(
    registerAutomationRunOpener((connection, sessionID) => {
      setShellMode("chat")
      const key = connection.serverKey as typeof server.key
      const href = hrefFor.session(key, sessionID)
      if (key === server.key) return navigate(href)
      handOffRoute(key, href)
      server.setActive(key)
    }),
  )
  const route = createMemo<Route | undefined>((previous) => {
    const next = outcome()
    return next.kind === "render" ? next.route : previous
  })
  // 一条规则:路由所指的服务器就是活动服务器。会话地址用它的服务器,新对话草稿用草稿的服务器,首页用用户在浏览的服务器;
  // 那台在清单里、又不是活动服务器 ⇒ 把当前地址交接给重挂的路由,再改活动服务器。不在清单里的键照旧交给「对话已不存在」处理。
  createEffect(() => {
    const current = route()
    if (!current) return
    const target = current.kind === "session" ? current.serverKey : current.kind === "newSession" ? tabs.draft(current.draftId)?.server : current.kind === "home" ? server.primaryKey : undefined
    if (!target || target === server.key) return
    const conn = server.list.find((item) => ServerConnection.key(item) === target)
    if (!conn) return
    const key = ServerConnection.key(conn)
    handOffRoute(key, `${location.pathname}${location.search}`)
    server.setActive(key)
  })
  return (
    <>
      <PluginSessionLifecycle />
      <Show when={route()}>{(current) => props.render(current)}</Show>
    </>
  )
}

/** 路由内:上报正在看的本机插件会话,并守住离开(等 SessionEnd 回执,见 session-lifecycle.ts)。 */
export function PluginSessionLifecycle(props: { bridge?: PluginSessionBridge }) {
  const location = useLocation()
  const bridge = props.bridge ?? windowPluginSessionBridge()
  const warn = (error: unknown) => console.warn("runtime-failed: package session view", error)
  createEffect(() => void bridge.viewed(pluginSessionOf(location.pathname)).catch(warn))
  onCleanup(() => void bridge.viewed(undefined).catch(warn))
  useBeforeLeave(createPluginLeaveGuard({ current: () => location.pathname, leave: (input) => bridge.leave(input) }))
  return null
}
