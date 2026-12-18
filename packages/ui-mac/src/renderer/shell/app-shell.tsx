// Code Puppy 窗口外壳(#1911 3A,AC-02 / AC-03 / AC-13;已批样张 #shell-chat / #shell-hub / #shell-automations / #shell-settings)。
//
// 48px 窄栏只放四个模式与头像菜单;每个模式一条 248px 上下文左栏,顶部都是可见的「搜索… ⌘K」。对话工作区访问过
// 就一直挂着,离开时 display:none(草稿、阅读位置、终端不断);模式由 shell/mode 写进既有开合信号,原生视图放置读
// 同一个事实让位。时间线、输入框、右栏与活动胶囊是 3B / 3C / 3D 的内容,经 props 挂进来,外壳不读它们的状态。
import { createEffect, createMemo, createSignal, on, onCleanup, onMount, Show, type Accessor, type JSX } from "solid-js"
import type { DesktopMode } from "../../shared/native-view"
import type { WslServersPlatform } from "../../shared/wsl-types"
import type { UpdaterState } from "../../shared/updater-types"
import { CHECK_FOR_UPDATES_COMMAND } from "../../shared/desktop-menu-contract"
import { AppShell as Frame, type ShellModule } from "../design-system"
import {
  commitSidebarWidth,
  setSidebarWidth,
  SIDEBAR_MIN_WIDTH,
  sidebarCollapsed,
  sidebarMaxWidth,
  sidebarWidth,
  toggleSidebar,
  viewportWidth,
} from "../sidebar/sidebar-state"
import type { CodePuppyProjectsApi, CodePuppySession, ServerInfo } from "../sidebar/use-projects"
import { openExtHubAt, openPackageManagement } from "../extensions/ext-hub-state"
import { extIpc } from "../extensions/ext-ipc"
import { installedRowKey } from "../extensions/ext-hub-state"
import { useCommand } from "../stores/commands"
import { useTheme } from "../stores/theme"
import { CommandPalette } from "../features/command-palette"
import { ExtensionsPage, ExtensionsSidebar, installedEntries, type InstalledEntry } from "../features/extensions"
import { automationAttentionCount, AutomationsPage, AutomationsSidebar, watchAutomations } from "../features/automations"
import { effectiveKeybind, keybindToCombo, registerSettingsSlot, SettingsPage, SettingsSidebar, settingsSection, settingsStore } from "../features/settings"
import { ActivityPill, type ActivityOrigin } from "../features/activity"
import { AccountUsagePage } from "../features/account"
import { ModelsProvidersPage } from "../features/models"
import { MemoryStoragePage } from "../features/memory"
import { RuntimesSettings } from "../features/runtimes"
import { leaveSettings, openSettingsSection, setShellMode, settingsSectionNow, shellMode } from "./mode"
import { ChatSidebar } from "./chat-sidebar"
import { commandItems, extensionItems, fileSource, sessionItems, settingsItems } from "./palette-sources"
import { problemItems } from "./palette-problems"
import { takeProblemAction, unresolvedProblems } from "../codepuppy-ui/problems"
import { RailAccountMenu, UpdaterPill, windowRailMenuApi, type RailMenuApi } from "./rail-menu"
import { TopbarRight } from "./topbar"
import { setTopbarTitleHost } from "../codepuppy-ui/shell-chrome-state"
import { fitColumnsToWindow, sidebarToggledByHand, toggleRightPanel } from "../codepuppy-ui/session-workspace/right-panel-state"
import { WindowNetworkEgressHost } from "../codepuppy-ui/network-egress-card"
import { visibleProjectGroups } from "./chat-sidebar"
import { hiddenProjects } from "../sidebar/sidebar-state"
import "../design-system/components.css"
import "./shell.css"

export const SHELL_MODULES: ReadonlyArray<ShellModule<DesktopMode>> = [
  { id: "chat", label: "对话", icon: "message", shortcut: "Mod+1" },
  { id: "extensions", label: "定制中心", icon: "blocks", shortcut: "Mod+2" },
  { id: "automations", label: "自动化", icon: "clock", shortcut: "Mod+3" },
  // 设置在窄轨底部、头像上方(#shell-chat 窄轨)。
  { id: "settings", label: "设置", icon: "settings", shortcut: "Mod+,", placement: "end" },
]

const MODE_TITLE: Record<DesktopMode, string> = { chat: "对话", extensions: "定制中心", automations: "自动化", settings: "设置" }

export type AppShellProps = {
  projects: CodePuppyProjectsApi
  /** 定制中心用的引擎连接(既有定制中心的入参)。 */
  server: Accessor<ServerInfo | undefined>
  /** 当前对话所在项目目录:工具权限、定制中心「本项目」、文件搜索都以它为准。 */
  directory: Accessor<string | undefined>
  /** #2000 item 21 (K2):窗口正在看的目录(首页也有);定制中心的引擎读取只用它。 */
  viewedDirectory?: Accessor<string | undefined>
  activeSessionId?: Accessor<string | undefined>
  /** 对话主区(时间线 + 输入框,3B/3D)。只挂一次,离开对话模式时隐藏而不卸载。 */
  chat: () => JSX.Element
  /** 对话右栏(审查 / 文件 / 终端 / 预览,3B)。 */
  rightRail?: () => JSX.Element
  chatTitle?: Accessor<string | undefined>
  /** 顶栏后台活动胶囊(3C);缺省挂 `ActivityPill`,点来源回到那段对话。 */
  activity?: () => JSX.Element
  /** 顶栏会话「⋯」菜单(导出、统计等,3C)。 */
  sessionMenu?: () => JSX.Element
  onOpenSession: (session: CodePuppySession) => void
  /** ⌘K 里的对话结果;缺省同 `onOpenSession`。 */
  onOpenSearchResult?: (session: CodePuppySession) => void
  /**
   * 活动胶囊「回到对话」的第二步:后台自动化引擎在跑、且它那里有这个会话 ⇒ 经自动化会话的打开方式打开,返回 true;
   * 否则 false(DESIGN-v033-plugins-preview-office §4.9)。缺省视为没有。
   */
  onOpenAutomationSession?: (sessionID: string) => Promise<boolean>
  /** 删对话之前(本机插件会话先结束);抛错就不删。 */
  onBeforeDeleteSession?: (session: CodePuppySession) => Promise<void>
  onNewChat: (directory?: string) => void
  onOpenProject: () => void
  /** 文件结果:在右栏唯一预览位打开(3B)。 */
  onOpenFile?: (directory: string, relPath: string) => void
  /** 项目文件查找(引擎 file.find)。 */
  findFiles?: (directory: string, query: string, signal: AbortSignal) => Promise<readonly string[]>
  onGoBack?: () => void
  onGoForward?: () => void
  mac?: boolean
  railApi?: RailMenuApi
  /** Windows 的 WSL 管理器;有它时「运行环境 → WSL → 打开设置」可用。 */
  wsl?: WslServersPlatform
}

export function AppShell(props: AppShellProps) {
  const command = useCommand()
  const theme = useTheme()
  const settings = settingsStore()
  const [paletteOpen, setPaletteOpen] = createSignal(false)
  const [installed, setInstalled] = createSignal<readonly InstalledEntry[]>([])
  const [solicited, setSolicited] = createSignal(false)
  // UX-10:「已是最新 / 检查失败」只回应用户这一次的检查。点「检查更新」(头像菜单或系统菜单)记下一次请求;
  // 下一次「正在检查」接住它(检查早已在跑时由那次结果接住),用完即清 —— 之后后台定时检查的结果不再冒出来。
  let checkRequested = false
  const checkUpdates = () => {
    checkRequested = true
    setSolicited(true)
    rail().checkUpdates()
  }
  // 重启恢复的「已就绪」安装前要先重验一次(main 的 install 先走检查 / 下载):那次检查是用户点「重启安装」要的,
  // 它的「正在检查」与失败都要显示,不能被当成后台检查藏起来。
  const installUpdate = () => {
    checkRequested = true
    setSolicited(true)
    rail().installUpdate()
  }
  const updaterStatus = (status: UpdaterState["status"]) => {
    if (status === "checking") {
      setSolicited(checkRequested)
      checkRequested = false
    } else if (status !== "downloading" && status !== "installing") checkRequested = false
  }
  const rail = () => props.railApi ?? windowRailMenuApi()
  const mac = () => props.mac ?? /mac/i.test(navigator.platform)

  onMount(() => {
    if (settings.phase() !== "ready") void settings.load()
  })

  // 设置页里由 3C 填内容的四节:外壳是组合点,在这里挂、卸载时撤。
  const unregister = [
    registerSettingsSlot("account", () => <AccountUsagePage />),
    registerSettingsSlot("models", () => <ModelsProvidersPage />),
    registerSettingsSlot("memory", (context) => <MemoryStoragePage projectDirectory={context.directory} />),
    registerSettingsSlot("runtimes", () => <RuntimesSettings wsl={props.wsl} onCheckUpdates={checkUpdates} />),
  ]
  onCleanup(() => unregister.forEach((off) => off()))

  const keybind = (id: string) => effectiveKeybind(id, settings.value()?.keybinds)
  const searchShortcut = () => keybindToCombo(keybind("command.palette"))

  const openPalette = () => {
    setPaletteOpen(true)
    const directory = props.directory()
    void (async () => {
      try {
        const [packages, ledger] = await Promise.all([extIpc.installedPackages(), extIpc.listInstalls(directory)])
        setInstalled(installedEntries(packages, ledger, directory) ?? [])
      } catch {
        setInstalled([])
      }
    })()
  }

  command.register("codepuppy.shell", () => [
    { id: "command.palette", title: "搜索与命令", keybind: keybind("command.palette"), hidden: true, onSelect: openPalette },
    { id: "session.new", title: "新建对话", keybind: keybind("session.new"), onSelect: () => props.onNewChat(props.directory()) },
    { id: "project.open", title: "打开项目", keybind: keybind("project.open"), onSelect: () => props.onOpenProject() },
    { id: "settings.open", title: "打开设置", keybind: keybind("settings.open"), onSelect: () => setShellMode("settings") },
    { id: "sidebar.toggle", title: "显示或隐藏左栏", keybind: keybind("sidebar.toggle"), onSelect: toggleSidebarByHand },
    // 右栏只在对话里有;别的模式下按它不悄悄改一个看不见的开关。
    { id: "rail.toggle", title: "显示或隐藏右栏", keybind: keybind("rail.toggle"), disabled: shellMode() !== "chat", onSelect: toggleRightPanel },
    { id: "mode.chat", title: "切到对话", keybind: keybind("mode.chat"), onSelect: () => setShellMode("chat") },
    { id: "mode.extensions", title: "切到定制中心", keybind: keybind("mode.extensions"), onSelect: () => setShellMode("extensions") },
    { id: "mode.automations", title: "切到自动化", keybind: keybind("mode.automations"), onSelect: () => setShellMode("automations") },
    { id: "common.goBack", title: "后退", hidden: !props.onGoBack, onSelect: () => props.onGoBack?.() },
    { id: "common.goForward", title: "前进", hidden: !props.onGoForward, onSelect: () => props.onGoForward?.() },
    { id: CHECK_FOR_UPDATES_COMMAND, title: "检查更新", hidden: true, onSelect: checkUpdates },
  ])

  const openSession = (session: CodePuppySession) => {
    setShellMode("chat")
    props.onOpenSession(session)
  }
  const openSearchResult = (session: CodePuppySession) => {
    setShellMode("chat")
    ;(props.onOpenSearchResult ?? props.onOpenSession)(session)
  }
  /**
   * 活动胶囊「回到对话」(DESIGN-v033-plugins-preview-office §4.9):活动条目的来源只有目录与会话 id,没有服务器。
   * 会话在左栏清单里(清单列的就是用户在浏览的那台)就按它打开;不在(例如归档项目)时先问那台引擎有没有它,有才按它打开;
   * 没有、而后台自动化引擎有 ⇒ 经自动化会话的打开方式打开;两边都没有,才在来源目录开新对话。
   */
  const openOrigin = async (origin: ActivityOrigin) => {
    setShellMode("chat")
    const sessionID = origin.sessionID
    if (!sessionID) return props.onNewChat(origin.directory)
    const listed = props.projects.store.projects.flatMap((project) => project.sessions).find((entry) => entry.id === sessionID)
    if (listed) return props.onOpenSession(listed)
    const client = props.server()?.client
    const found = client ? await client.session.get(sessionID).then(() => true, () => false) : false
    if (found) return props.onOpenSession({ id: sessionID, directory: origin.directory, title: "", projectID: "", updated: 0 })
    if (await (props.onOpenAutomationSession?.(sessionID) ?? Promise.resolve(false)).catch(() => false)) return
    props.onNewChat(origin.directory)
  }
  const activity = () => (props.activity ? props.activity() : <ActivityPill onOpenOrigin={(origin) => void openOrigin(origin)} />)

  const openFile = (directory: string, relPath: string) => {
    setShellMode("chat")
    props.onOpenFile?.(directory, relPath)
  }

  const sources = createMemo(() => [
    { group: "设置" as const, items: () => settingsItems(openSettingsSection) },
    { group: "对话" as const, items: () => sessionItems(visibleProjectGroups(props.projects.store.projects, hiddenProjects()), openSearchResult) },
    ...(props.findFiles && props.onOpenFile ? [fileSource(props.directory, props.findFiles, openFile)] : []),
    {
      group: "扩展" as const,
      items: () =>
        extensionItems(installed(), (item) =>
          item.kind === "package" ? openPackageManagement(item.packageId, item.sections[0], item.packageScope) : openExtHubAt(item.sections[0], installedRowKey(item.type, item.name)),
        ),
    },
    { group: "快捷操作" as const, items: () => [...problemItems(unresolvedProblems(), takeProblemAction, () => setShellMode("chat")), ...commandItems(command.options(), mac())] },
  ])

  /** 用户亲手开合左栏:在对话里,右栏随之让位或回来(#2000:最近一次亲手的操作说了算)。 */
  function toggleSidebarByHand() {
    const chat = shellMode() === "chat"
    toggleSidebar(chat)
    if (chat) sidebarToggledByHand(!sidebarCollapsed())
  }
  /** 左栏此刻收着没有:对话模式里算上按窗口宽度的临时收起,别的模式只看用户的选择(#2000)。 */
  const sidebarHidden = () => sidebarCollapsed(shellMode() === "chat")
  const sidebar = (): JSX.Element => {
    if (sidebarHidden()) return undefined
    switch (shellMode()) {
      case "chat":
        return (
          <ChatSidebar
            projects={props.projects}
            activeSessionId={props.activeSessionId}
            onOpenSession={openSession}
            onBeforeDelete={props.onBeforeDeleteSession}
            onNewChat={props.onNewChat}
            onOpenProject={props.onOpenProject}
            onSearch={openPalette}
            searchShortcut={searchShortcut()}
          />
        )
      case "extensions":
        return <ExtensionsSidebar projectDir={props.directory()} directory={props.viewedDirectory?.()} server={props.server} onSearch={openPalette} searchShortcut={searchShortcut()} />
      case "automations":
        return <AutomationsSidebar onSearch={openPalette} searchShortcut={searchShortcut()} />
      case "settings":
        return (
          <SettingsSidebar
            section={settingsSectionNow()}
            onSelect={openSettingsSection}
            onSearch={openPalette}
            searchShortcut={searchShortcut()}
            onBack={leaveSettings}
            problems={unresolvedProblems().length}
          />
        )
    }
  }

  // #2000(owner 0.3.5:窄窗口里对话列被挤到约 100px):对话列留够最小宽度。窗口宽度每变一次,两侧栏按地方重排
  // (变窄先收右栏、再收左栏,有地方就回来;规则在 right-panel-state)。左栏的临时收起只在对话模式里生效 ——
  // 设置、定制中心靠它导航;切模式不重排,回到对话一切照旧。
  createEffect(on(viewportWidth, fitColumnsToWindow))

  // 窄轨「自动化」上的红色个数 = 上次运行失败的任务数;在哪个模式都跟着清单走。只换自动化那一项,其余按钮不重建。
  onMount(() => onCleanup(watchAutomations()))
  const attention = createMemo(automationAttentionCount)
  const automationsModule = createMemo(() => {
    const count = attention()
    const base = SHELL_MODULES.find((module) => module.id === "automations")!
    return count > 0 ? { ...base, badge: count, badgeLabel: `${count} 个任务上次运行失败` } : base
  })
  const modules = createMemo(() => SHELL_MODULES.map((module) => (module.id === "automations" ? automationsModule() : module)))

  // 对话页的会话面包屑渲染进外框顶栏唯一的标题位(单一顶栏,#574):工作区经 topbarTitleHost 挂进来。
  onCleanup(() => setTopbarTitleHost(undefined))
  const sessionCrumb = () => shellMode() === "chat" && props.activeSessionId?.() !== undefined

  const title = () => {
    const mode = shellMode()
    if (mode === "chat") return props.chatTitle?.() ?? MODE_TITLE.chat
    if (mode === "settings") return `${MODE_TITLE.settings} › ${settingsSection(settingsSectionNow()).label}`
    return MODE_TITLE[mode]
  }

  return (
    <>
      <Frame<DesktopMode>
        modules={modules()}
        mode={shellMode()}
        onModeChange={setShellMode}
        keepAlive={["chat"]}
        subtleMain={shellMode() === "settings"}
        title={
          <>
            <span class="ellipsis" hidden={sessionCrumb()}>
              {title()}
            </span>
            <span class="tb-title-host" hidden={!sessionCrumb()} ref={setTopbarTitleHost} data-codepuppy-topbar-title-host />
          </>
        }
        topbarRight={
          <>
            <UpdaterPill api={rail()} solicited={solicited} setSolicited={setSolicited} onStatus={updaterStatus} onInstall={installUpdate} onRetry={checkUpdates} />
            <TopbarRight chat={shellMode() === "chat"} activity={activity} sessionMenu={props.sessionMenu} />
          </>
        }
        sidebar={sidebar()}
        sidebarWidth={sidebarHidden() ? 0 : sidebarWidth()}
        sidebarResize={{ min: SIDEBAR_MIN_WIDTH, max: () => sidebarMaxWidth(), onMove: setSidebarWidth, onCommit: commitSidebarWidth }}
        rightRail={shellMode() === "chat" ? props.rightRail?.() : undefined}
        railFooter={
          <RailAccountMenu
            api={{ ...rail(), checkUpdates }}
            colorScheme={theme.colorScheme}
            setColorScheme={theme.setColorScheme}
            onOpenSettings={() => setShellMode("settings")}
          />
        }
        pages={{
          chat: () => props.chat(),
          extensions: () => <ExtensionsPage server={props.server} directory={props.viewedDirectory} directories={() => directoriesOf(props.projects)} />,
          automations: () => <AutomationsPage projectDir={props.directory()} />,
          settings: () => (
            <SettingsPage section={settingsSectionNow()} directory={props.directory()} theme={{ colorScheme: theme.colorScheme, setColorScheme: theme.setColorScheme }} />
          ),
        }}
      />
      <CommandPalette open={paletteOpen()} onOpenChange={setPaletteOpen} sources={sources()} />
      {/* 出网批准(DESIGN-v033-plugins-preview-office §4.2):停靠区绑上本机会话观看者时由它列,其它时候(含首页、自动化引擎上的会话)由窗口级宿主列;同一时刻只有一处。 */}
      <Show when={window.api?.networkEgress}>
        {(api) => <WindowNetworkEgressHost api={api()} />}
      </Show>
    </>
  )
}

/** 定制中心「本项目」候选目录:所有项目目录与会话目录(与旧入口同一口径)。 */
function directoriesOf(projects: CodePuppyProjectsApi): readonly string[] {
  return projects.store.projects.flatMap((project) => [...project.directories.filter((directory) => directory !== "/"), ...project.sessions.map((session) => session.directory)])
}
