import { connectorLaunchApi } from "./connector-launch-state"
import { isLaunchIdentity } from "../../../util/src/codepuppy-connector-launch"
import { notePluginSessionViewed, sendPluginSessionAction, endViewedPluginSessions } from "../../../ext/host/main/plugin-session-lifecycle"
import { parsePackageSessionMessage } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { parseDirectoryAccessDescriptionInput, parseDirectoryWriteApproval } from "../../../ext/host/shared/directory-write-approval"
import type { createDirectoryWriteApproval } from "./directory-write-approval"
import { execFile } from "node:child_process"
import { stat, writeFile } from "node:fs/promises"
import { basename } from "node:path"
import { app, BrowserWindow, Notification, clipboard, dialog, ipcMain, nativeImage, shell } from "electron"
import { registerMcpViewIpc } from "./mcp-app-ipc"
import { cliInstaller } from "./cli-installer"
import type { IpcMainEvent, IpcMainInvokeEvent } from "electron"
import type { DesktopMenuAction } from "../shared/desktop-menu-contract"
import type { InstalledEditor } from "../shared/editor-apps"

import type {
  AuthMode,
  AuthState,
  FatalRendererError,
  ServerReadyData,
  SidecarGenerationState,
  TitlebarTheme,
  WorkspaceWriteProbeResult,
  WorkspaceWriteProbeRequest,
} from "../preload/types"
import type { DeepLinkBatch } from "./deep-link-queue"
import { getCodePuppyEnvironment } from "../../../ext/host/main/codepuppy-environment"
import { runDesktopMenuAction } from "./desktop-menu-actions"
import { codepuppyUserWorkspaceDir, ensureUserWorkspaceDir } from "./codepuppy-user-workspace"
import { engineInternalDirectories } from "./engine-internal-directories"
import { resolveAppPath } from "./apps"
import { editorCliName } from "./platform"
import { assertAttachmentBudget, createPickedFileAuthorizations } from "./attachment-picker"
import { cancelComposerMediaDuration, composerMediaDuration, registerComposerMedia } from "./composer-media-attachment"
import { videoFfprobe } from "./codepuppy-video-environment"
import { getLogger } from "./logging"
import { stageComposerAttachment } from "./composer-attachment-stage"
import { getStore } from "./store"
import { getPinchZoomEnabled, setPinchZoomEnabled, setTitlebar, updateTitlebar } from "./windows"
import { nativeViewCoordinator } from "./native-view-coordinator"
import type { UpdaterController } from "./updater-controller"
import { createUpdaterSubscriptions } from "./updater-subscriptions"
import { isManagedRunArtifactPath } from "./artifact-external-open"
import { assertGenericStoreAccess, assertGenericStoreName } from "./store-keys"
import { devSwitch } from "../../../ext/host/main/env-injection-guard"
import { registerStartupTimelineIpc } from "./startup-timeline"
import type { FenceWorkspaceTracker } from "./process-fence-workspaces"
import { parseWorkspaceTarget } from "../../../ext/host/main/workspace-write-probe"
import { LOCAL_SIDECAR_SERVER_KEY } from "../../../ext/host/main/process-fence-profile"
import { FILE_VIEWER_IMAGE_MAX_BYTES } from "../shared/file-viewer"

const pickerFilters = (ext?: string[]) => {
  if (!ext || ext.length === 0) return undefined
  return [{ name: "Files", extensions: ext }]
}

export const pickedFiles = createPickedFileAuthorizations() // REQ-033:agent 导入 preview 复用同一授权注册表(codex H1)

type Deps = {
  /** MCP App views (§4.5): present once the engine supplies the server-bound MCP ports. */
  mcpApps?: Omit<Parameters<typeof registerMcpViewIpc>[0], "isAppRenderer">
  directoryWrites: ReturnType<typeof createDirectoryWriteApproval>
  isAppRenderer(id: number): boolean
  killSidecar: () => Promise<void> | void
  sidecarGenerationState: () => SidecarGenerationState
  /** REQ-159 `#1322`:转给当前 sidecar 的写探针;没有活着的 sidecar 时答 unknown。 */
  probeWorkspaceWrite: (input: WorkspaceWriteProbeRequest) => Promise<WorkspaceWriteProbeResult>
  grantWorkspaceWrite: (input: WorkspaceWriteProbeRequest) => Promise<void>
  relaunch: () => void
  awaitInitialization: () => Promise<ServerReadyData>
  /** `rendererId` is the invoking webContents id: deep-link ownership is keyed on that identity. */
  consumeInitialDeepLinks: (rendererId: number) => Promise<DeepLinkBatch[]> | DeepLinkBatch[]
  /** The renderer confirms one batch id landed; main may drop its copy. Same identity rule. */
  acknowledgeDeepLinks: (rendererId: number, batchId: number) => void
  getDefaultServerUrl: () => Promise<string | null> | string | null
  setDefaultServerUrl: (url: string | null) => Promise<void> | void
  getDisplayBackend: () => Promise<string | null>
  setDisplayBackend: (backend: string | null) => Promise<void> | void
  parseMarkdown: (markdown: string) => Promise<string> | string
  checkAppExists: (appName: string) => Promise<boolean> | boolean
  resolveAppPath: (appName: string) => Promise<string | null>
  /** 「打开文件用」可选的编辑器:本机装了的(#2000)。 */
  installedEditors: () => Promise<InstalledEditor[]>
  updater: UpdaterController
  /** 用户要检查更新:交给窗口里的更新条就地反馈。 */
  requestUpdateCheck: () => void
  setBackgroundColor: (color: string) => void
  exportDebugLogs: () => Promise<string>
  recordFatalRendererError: (error: FatalRendererError) => Promise<void> | void
  /**
   * `#1394`:围栏工作区清单真源的 tracker。renderer 经 store-set / store-delete / store-clear 写 opencode.global.dat 的三个 tab 键,
   * 是那份清单**唯一**合法的更新通路(围栏内的进程到不了 IPC;它能改的只有 store 文件,而那份不再喂给围栏)。
   * 写完 store 再通知它;不是那三个键的写入它自己忽略。
   */
  fenceWorkspaces: Pick<FenceWorkspaceTracker, "userOpened" | "noteRendererStoreSet" | "noteRendererStoreDelete" | "noteRendererStoreClear">
  auth: {
    getState: () => AuthState
    start: () => Promise<void>
    logout: () => Promise<void>
    setMode: (mode: AuthMode) => Promise<void>
    enableProxy: () => void
  }
}

export function registerIpcHandlers(deps: Deps) {
  if (deps.mcpApps) registerMcpViewIpc({ ...deps.mcpApps, isAppRenderer: deps.isAppRenderer })
  const updaterSubscriptions = createUpdaterSubscriptions()
  const sessionViewers = new Set<number>()
  app.once("will-quit", updaterSubscriptions.clear)
  registerStartupTimelineIpc(ipcMain)
  // 菜单「安装 CLI…」与设置·运行环境共用的命令行入口(cli-installer.ts);只给 app 自己的窗口装。
  ipcMain.handle("install-cli", (event) => {
    if (!deps.isAppRenderer(event.sender.id)) throw new Error("install-cli: not an app window")
    return cliInstaller.install()
  })
  ipcMain.handle("connector-launch-list", (_event, directory: unknown) => typeof directory === "string" ? connectorLaunchApi.list(directory) : [])
  ipcMain.handle("connector-launch-retry", (_event, identity: unknown) => isLaunchIdentity(identity) ? connectorLaunchApi.retry(identity) : { ok: false, error: "not-current" })
  ipcMain.handle("connector-launch-diagnostic", (_event, identity: unknown) => isLaunchIdentity(identity) ? connectorLaunchApi.diagnostic(identity) : { ok: false, error: "not-current" })
  ipcMain.handle("connector-launch-network", (_event, identity: unknown) => isLaunchIdentity(identity) ? connectorLaunchApi.openNetworkApproval(identity) : { ok: false, error: "not-current" })
  ipcMain.handle("connector-launch-workspace", (_event, identity: unknown) => isLaunchIdentity(identity) ? connectorLaunchApi.chooseWorkspace(identity) : { ok: false, error: "not-current" })
  app.once("will-quit", connectorLaunchApi.subscribe((snapshot) => {
    for (const window of BrowserWindow.getAllWindows()) window.webContents.send("connector-launch-changed", snapshot)
  }))

  // REQ-098(AC#6):环境快照只读 IPC —— 回调零参数(不读任何 renderer 输入),返回启动时冻结的
  // 快照;不存在任何对应写面(环境只由 main 的构建事实解析,见 codepuppy-environment.ts)。
  ipcMain.handle("codepuppy-environment", () => getCodePuppyEnvironment())
  ipcMain.handle("plugin-session-viewed", (event: IpcMainInvokeEvent, sessionId: unknown) => {
    if (sessionId !== undefined && (typeof sessionId !== "string" || !sessionId)) return
    notePluginSessionViewed(event.sender.id, sessionId)
    if (sessionViewers.has(event.sender.id)) return
    sessionViewers.add(event.sender.id)
    event.sender.once("destroyed", () => { sessionViewers.delete(event.sender.id); notePluginSessionViewed(event.sender.id, undefined) })
  })
  ipcMain.handle("plugin-session-leave", (_event: IpcMainInvokeEvent, input: unknown) => {
    const message = parsePackageSessionMessage(typeof input === "object" && input ? { ...input, type: "codepuppy.plugin.session", id: 0 } : input)
    if (!message || message.action !== "leave") throw Error("runtime-failed: invalid package session leave")
    return sendPluginSessionAction(message)
  })
  ipcMain.handle("kill-sidecar", () => deps.killSidecar())
  ipcMain.handle("sidecar-generation-state", () => deps.sidecarGenerationState())
  // The probe consumes eligibility; only the concrete open-action channel may register it.
  ipcMain.handle("workspace-write-probe", (_event: IpcMainInvokeEvent, value: unknown) => {
    const target = parseWorkspaceTarget(value)
    return target ? deps.probeWorkspaceWrite(target) : ({ outcome: "unknown", grant: "ineligible", detail: "invalid workspace target" } satisfies WorkspaceWriteProbeResult)
  })
  const appRenderer = (event: IpcMainInvokeEvent) => deps.isAppRenderer(event.sender.id) && (event.senderFrame === event.sender.mainFrame)
  ipcMain.handle("directory-access-describe", (event: IpcMainInvokeEvent, value: unknown) => {
    const input = parseDirectoryAccessDescriptionInput(value)
    if (!input || !appRenderer(event)) throw new Error("invalid directory approval source")
    event.sender.once("destroyed", () => deps.directoryWrites.forgetRenderer(event.sender.id))
    return deps.directoryWrites.describeDirectoryAccess(input, event.sender.id)
  })
  ipcMain.handle("directory-write-approve", (event: IpcMainInvokeEvent, value: unknown) => {
    const input = parseDirectoryWriteApproval(value)
    if (!input || !appRenderer(event)) return { outcome: "conflict" }
    return deps.directoryWrites.approveDirectoryWrite(input, event.sender.id)
  })
  ipcMain.handle("workspace-open-record", (_event: IpcMainInvokeEvent, value: unknown) => {
    const target = parseWorkspaceTarget(value)
    if (!target) return { recorded: false }
    const result = deps.fenceWorkspaces.userOpened.register(target)
    return result.eligible ? { recorded: true } : { recorded: false, reason: result.reason }
  })
  ipcMain.handle("await-initialization", () => deps.awaitInitialization())
  ipcMain.handle("consume-initial-deep-links", (event: IpcMainInvokeEvent) =>
    deps.consumeInitialDeepLinks(event.sender.id),
  )
  // The batch id comes from the renderer, so it is untrusted input: anything but an integer is
  // dropped, and the queue itself only retires a batch that was handed to THIS webContents.
  ipcMain.handle("acknowledge-deep-links", (event: IpcMainInvokeEvent, batchId: unknown) => {
    if (typeof batchId !== "number" || !Number.isInteger(batchId)) return
    deps.acknowledgeDeepLinks(event.sender.id, batchId)
  })
  ipcMain.handle("get-default-server-url", () => deps.getDefaultServerUrl())
  ipcMain.handle("set-default-server-url", (_event: IpcMainInvokeEvent, url: string | null) =>
    deps.setDefaultServerUrl(url),
  )
  ipcMain.handle("get-display-backend", () => deps.getDisplayBackend())
  ipcMain.handle("set-display-backend", (_event: IpcMainInvokeEvent, backend: string | null) =>
    deps.setDisplayBackend(backend),
  )
  ipcMain.handle("parse-markdown", (_event: IpcMainInvokeEvent, markdown: string) => deps.parseMarkdown(markdown))
  ipcMain.handle("check-app-exists", (_event: IpcMainInvokeEvent, appName: string) => deps.checkAppExists(appName))
  ipcMain.handle("resolve-app-path", (_event: IpcMainInvokeEvent, appName: string) => deps.resolveAppPath(appName))
  ipcMain.handle("installed-editors", () => deps.installedEditors())
  ipcMain.handle("updater-subscribe", (event) => {
    const id = event.sender.id
    updaterSubscriptions.set(
      id,
      deps.updater.subscribe((state) => {
        if (event.sender.isDestroyed()) return updaterSubscriptions.delete(id)
        event.sender.send("updater-state", state)
      }),
    )
    event.sender.once("destroyed", () => updaterSubscriptions.delete(id))
  })
  ipcMain.handle("updater-unsubscribe", (event) => updaterSubscriptions.delete(event.sender.id))
  ipcMain.handle("updater-check", () => deps.updater.check())
  ipcMain.handle("updater-install", () => deps.updater.install())
  ipcMain.handle("set-background-color", (_event: IpcMainInvokeEvent, color: string) => deps.setBackgroundColor(color))
  ipcMain.handle("export-debug-logs", () => deps.exportDebugLogs())
  ipcMain.handle("record-fatal-renderer-error", (_event: IpcMainInvokeEvent, error: FatalRendererError) =>
    deps.recordFatalRendererError(error),
  )
  ipcMain.handle("auth-get-state", () => deps.auth.getState())
  ipcMain.handle("auth-start", () => deps.auth.start())
  ipcMain.handle("auth-logout", async () => { await endViewedPluginSessions("logout"); return deps.auth.logout() })
  ipcMain.handle("auth-set-mode", (_event: IpcMainInvokeEvent, mode: AuthMode) => deps.auth.setMode(mode))
  ipcMain.handle("auth-enable-proxy", () => deps.auth.enableProxy())
  ipcMain.handle("store-get", async (_event: IpcMainInvokeEvent, name: string, key: string) => {
    assertGenericStoreAccess(name, key)
    try {
      const store = getStore(name)
      const value = store.get(key)
      if (value === undefined || value === null) return null
      return typeof value === "string" ? value : JSON.stringify(value)
    } catch {
      return null
    }
  })
  ipcMain.handle("store-set", (_event: IpcMainInvokeEvent, name: string, key: string, value: string) => {
    assertGenericStoreAccess(name, key)
    getStore(name).set(key, value)
    // `#1394`:renderer 的 tab 状态是围栏工作区清单的唯一合法输入 —— 写完 store 再告诉真源(下一代 fork 才生效)。
    deps.fenceWorkspaces.noteRendererStoreSet(name, key, value)
  })
  ipcMain.handle("store-delete", (_event: IpcMainInvokeEvent, name: string, key: string) => {
    assertGenericStoreAccess(name, key)
    getStore(name).delete(key)
    deps.fenceWorkspaces.noteRendererStoreDelete(name, key)
  })
  ipcMain.handle("store-clear", (_event: IpcMainInvokeEvent, name: string) => {
    assertGenericStoreAccess(name)
    getStore(name).clear()
    deps.fenceWorkspaces.noteRendererStoreClear(name)
  })
  ipcMain.handle("store-keys", (_event: IpcMainInvokeEvent, name: string) => {
    assertGenericStoreName(name)
    const store = getStore(name)
    return Object.keys(store.store)
  })
  ipcMain.handle("store-length", (_event: IpcMainInvokeEvent, name: string) => {
    assertGenericStoreName(name)
    const store = getStore(name)
    return Object.keys(store.store).length
  })

  ipcMain.handle(
    "open-directory-picker",
    async (_event: IpcMainInvokeEvent, opts?: { multiple?: boolean; title?: string; defaultPath?: string }) => {
      // alpha-code: CODEPUPPY_OPEN_DIR short-circuits the native dialog with a fixed
      // directory (used to auto-open a default project / for headless verification); a packaged
      // app never reads it (#1850), the user always picks.
      // REQ-071/ADR-025:全部目录选择器统一默认落 ~/Alpha(调用方显式 defaultPath 优先)。
      // 打开选择器即「首次需要」→ lazy 供给;供给失败(如同名文件占位)退回系统默认,不阻断。
      const fixed = devSwitch("CODEPUPPY_OPEN_DIR", app.isPackaged)
      const result = fixed ? { canceled: false, filePaths: [fixed] } : await dialog.showOpenDialog({
        properties: ["openDirectory", ...(opts?.multiple ? ["multiSelections" as const] : []), "createDirectory"],
        title: opts?.title ?? "Choose a folder",
        defaultPath: opts?.defaultPath ?? ensureUserWorkspaceDir() ?? undefined,
      })
      if (result.canceled) return null
      const grants = result.filePaths.map((directory) => {
        const registered = deps.fenceWorkspaces.userOpened.register({ server: LOCAL_SIDECAR_SERVER_KEY, directory })
        return registered.eligible ? deps.grantWorkspaceWrite({ server: registered.server, directory: registered.directory }) : Promise.resolve()
      })
      // O1: preserve the picker's upper bound while a slow grant continues in the current generation.
      let timer: ReturnType<typeof setTimeout> | undefined
      await Promise.race([Promise.all(grants), new Promise<void>((resolve) => { timer = setTimeout(resolve, 1000) })]).finally(() => clearTimeout(timer))
      return opts?.multiple ? result.filePaths : result.filePaths[0]
    },
  )

  // REQ-071/ADR-025:~/Alpha 默认工作目录 —— 路径查询(不建)与 lazy 供给(仅对默认目录生效)。
  ipcMain.handle("codepuppy-workspace-default", () => codepuppyUserWorkspaceDir())
  ipcMain.handle("codepuppy-workspace-ensure", (_event: IpcMainInvokeEvent, dir?: unknown) => {
    const ensured = ensureUserWorkspaceDir(typeof dir === "string" ? dir : undefined)
    return ensured ? { ok: true, dir: ensured } : { ok: false }
  })
  ipcMain.handle("codepuppy-engine-internal-directories", () => engineInternalDirectories(app.getPath("userData")))

  ipcMain.handle(
    "open-file-picker",
    async (
      event: IpcMainInvokeEvent,
      opts?: { multiple?: boolean; title?: string; defaultPath?: string; extensions?: string[] },
    ) => {
      const result = await dialog.showOpenDialog({
        properties: ["openFile", ...(opts?.multiple ? ["multiSelections" as const] : [])],
        title: opts?.title ?? "Choose a file",
        defaultPath: opts?.defaultPath,
        filters: pickerFilters(opts?.extensions),
      })
      if (result.canceled) return null
      const files = await Promise.all(
        result.filePaths.map(async (filePath) => ({
          path: filePath,
          name: basename(filePath),
          size: (await stat(filePath)).size,
        })),
      )
      assertAttachmentBudget(files)
      const token = pickedFiles.add(event.sender.id, result.filePaths)
      return { token, files }
    },
  )

  ipcMain.handle("read-picked-file", async (event: IpcMainInvokeEvent, token: string, filePath: string) => {
    return pickedFiles.read(event.sender.id, token, filePath)
  })

  ipcMain.handle("release-picked-files", (event: IpcMainInvokeEvent, token: string) => {
    pickedFiles.release(event.sender.id, token)
  })

  // REQ-236 `#1553` AC2:PDF / Office 附件在用户选择、拖入、粘贴时存进会话实例目录的隐藏目录(composer-attachment-stage.ts)。
  ipcMain.handle("composer-media-register", (event, filePath: unknown, name: unknown, bytes: unknown, mime: unknown) =>
    registerComposerMedia(event.sender.id, filePath, name, bytes, mime),
  )
  ipcMain.handle("composer-media-duration", (event, request: unknown, filePath: unknown, bytes: unknown) => {
    // A closed window is no longer a consumer: its waits end, a download another consumer still needs continues.
    const sender = event.sender
    const gone = () => cancelComposerMediaDuration(sender.id)
    sender.once("destroyed", gone)
    return composerMediaDuration(sender.id, request, filePath, bytes, videoFfprobe(), (line) => getLogger()?.warn(line)).finally(() => {
      if (!sender.isDestroyed()) sender.removeListener("destroyed", gone)
    })
  })
  ipcMain.on("composer-media-duration-cancel", (event, request: unknown) => cancelComposerMediaDuration(event.sender.id, request))
  ipcMain.handle("composer-attachment-stage", (_event, directory: unknown, name: unknown, reader: unknown, bytes: unknown) =>
    stageComposerAttachment(directory, name, reader, bytes),
  )

  ipcMain.handle(
    "save-file-picker",
    async (_event: IpcMainInvokeEvent, opts?: { title?: string; defaultPath?: string }) => {
      const result = await dialog.showSaveDialog({
        title: opts?.title ?? "Save file",
        defaultPath: opts?.defaultPath,
      })
      if (result.canceled) return null
      return result.filePath ?? null
    },
  )

  ipcMain.on("open-link", (_event: IpcMainEvent, url: string) => {
    // Only hand web/mail links to the OS. A renderer-supplied file:// or custom app scheme could
    // invoke a local protocol handler, so anything else is dropped (C13).
    let scheme = ""
    try {
      scheme = new URL(url).protocol
    } catch {
      return
    }
    if (scheme !== "https:" && scheme !== "http:" && scheme !== "mailto:") return
    void shell.openExternal(url)
  })

  // C25:`open -a <app>` 是渲染层可达的任意应用启动原语(如 app=Terminal 会直接执行 path 参数)。
  // 收紧为编辑器/查看器白名单;白名单外降级为系统默认打开(不 exec,行为仍可用)。
  const ALLOWED_OPEN_APPS = new Set([
    "Visual Studio Code",
    "Cursor",
    "Zed",
    "Sublime Text",
    "TextEdit",
    "Xcode",
    "IntelliJ IDEA",
    "WebStorm",
    "PyCharm",
    "Finder",
  ])
  ipcMain.handle("open-path", async (_event: IpcMainInvokeEvent, path: string, app?: string) => {
    if (isManagedRunArtifactPath(path)) throw new Error("managed run artifacts require run-artifact-open-external")
    if (!app || !ALLOWED_OPEN_APPS.has(app)) return shell.openPath(path)
    // REQ-076 T2:win32 上 display 名不是可执行名("Visual Studio Code" ≠ code.exe)——
    // 经 seam 映射 CLI 名 + apps.resolveAppPath(where + .cmd→.exe)落成真实 .exe 后 execFile
    // (参数数组、无 shell,拒注入面);无对应物/未安装 → shell.openPath 诚实回退(ADR-026)。
    if (process.platform === "win32") {
      const cli = editorCliName(app)
      const exe = cli ? await resolveAppPath(cli) : null
      if (!exe) return shell.openPath(path)
      await new Promise<void>((resolve, reject) => {
        execFile(exe, [path], (err) => (err ? reject(err) : resolve()))
      })
      return
    }
    await new Promise<void>((resolve, reject) => {
      const [cmd, args] =
        process.platform === "darwin" ? (["open", ["-a", app, path]] as const) : ([app, [path]] as const)
      execFile(cmd, args, (err) => (err ? reject(err) : resolve()))
    })
  })

  ipcMain.handle("read-clipboard-image", () => {
    const image = clipboard.readImage()
    if (image.isEmpty()) return null
    const buffer = image.toPNG().buffer
    const size = image.getSize()
    return { buffer, width: size.width, height: size.height }
  })

  ipcMain.handle("image-action", async (_event, action: unknown, png: unknown, name: unknown) => {
    if ((action !== "copy" && action !== "save") || !(png instanceof Uint8Array) || png.byteLength < 8 || png.byteLength > FILE_VIEWER_IMAGE_MAX_BYTES) return false
    const buffer = Buffer.from(png)
    if (!buffer.subarray(0, 8).equals(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]))) return false
    const image = nativeImage.createFromBuffer(buffer)
    if (image.isEmpty()) return false
    if (action === "copy") { clipboard.writeImage(image); return true }
    const picked = await dialog.showSaveDialog({ title: "保存图片", defaultPath: basename(typeof name === "string" && name ? name : "图片").replace(/\.[^.]+$/, "") + ".png", filters: [{ name: "PNG 图片", extensions: ["png"] }] })
    if (picked.canceled || !picked.filePath) return true
    await writeFile(picked.filePath, buffer)
    return true
  })
  // Write text to the system clipboard from the main process. Unlike the renderer's async Clipboard
  // API, this needs no transient user activation, so alpha actions (e.g. "复制对话") copy reliably.
  ipcMain.handle("write-clipboard", (_event, text: string) => {
    clipboard.writeText(typeof text === "string" ? text : String(text ?? ""))
    return true
  })

  ipcMain.on("show-notification", (_event: IpcMainEvent, title: string, body?: string) => {
    new Notification({ title, body }).show()
  })

  ipcMain.handle("get-window-count", () => BrowserWindow.getAllWindows().length)

  ipcMain.handle("get-window-focused", (event: IpcMainInvokeEvent) => {
    const win = BrowserWindow.fromWebContents(event.sender)
    return win?.isFocused() ?? false
  })

  ipcMain.handle("set-window-focus", (event: IpcMainInvokeEvent) => {
    const win = BrowserWindow.fromWebContents(event.sender)
    win?.focus()
  })

  ipcMain.handle("show-window", (event: IpcMainInvokeEvent) => {
    const win = BrowserWindow.fromWebContents(event.sender)
    win?.show()
  })

  ipcMain.on("relaunch", () => {
    deps.relaunch()
  })

  ipcMain.handle("get-zoom-factor", (event: IpcMainInvokeEvent) => event.sender.getZoomFactor())
  ipcMain.handle("set-zoom-factor", (event: IpcMainInvokeEvent, factor: number) => {
    event.sender.setZoomFactor(factor)
    const win = BrowserWindow.fromWebContents(event.sender)
    if (!win) return
    updateTitlebar(win)
    nativeViewCoordinator.reapply(win)
  })
  ipcMain.handle("get-pinch-zoom-enabled", () => getPinchZoomEnabled())
  ipcMain.handle("set-pinch-zoom-enabled", (_event: IpcMainInvokeEvent, enabled: boolean) => {
    setPinchZoomEnabled(enabled)
  })
  ipcMain.handle("set-titlebar", (event: IpcMainInvokeEvent, theme: TitlebarTheme) => {
    const win = BrowserWindow.fromWebContents(event.sender)
    if (!win) return
    setTitlebar(win, theme)
  })
  ipcMain.handle("run-desktop-menu-action", (event: IpcMainInvokeEvent, action: DesktopMenuAction) => {
    runDesktopMenuAction(BrowserWindow.fromWebContents(event.sender), action, {
      checkForUpdates: deps.requestUpdateCheck,
      relaunch: deps.relaunch,
    })
  })
}

export function sendMenuCommand(win: BrowserWindow, id: string) {
  win.webContents.send("menu-command", id)
}
