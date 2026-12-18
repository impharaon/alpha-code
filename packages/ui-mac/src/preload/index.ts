import { contextBridge, ipcRenderer, webUtils } from "electron"
import {
  type AuthErrorCode,
  type AuthState,
  type CloudArtifactProgress,
  type CatalogRefreshHealth,
  type CloudRunSavedEvent,
  type CloudRunState,
  type ContractFailure,
  type DeepLinkBatch,
  type ElectronAPI,
  type HtmlPreviewClosedEvent,
  type RailPreviewClosedEvent,
  type RailPreviewKeyEvent,
  type RailPreviewStatusChangedEvent,
  type RendererStartupMarkName,
  type SidecarGenerationState,
  type WorkspaceWritableChanged,
  STARTUP_TIMELINE_CHANNEL,
  type StartupTimelineExtra,
  type WslServersEvent,
} from "./types"
import type { UpdaterState } from "../shared/updater-types"
import type { SessionGrantsEndedEventWire } from "./types"

const updaterCallbacks = new Set<(state: UpdaterState) => void>()
let updaterState: UpdaterState | undefined
let updaterSubscription: Promise<void> | undefined
const updaterHandler = (_: unknown, state: UpdaterState) => {
  updaterState = state
  updaterCallbacks.forEach((callback) => callback(state))
}

const api: ElectronAPI = {
  mcp: {
    consents: () => ipcRenderer.invoke("mcp-skill-consents"),
    consentAct: (action) => ipcRenderer.invoke("mcp-skill-consent-act", action),
    onConsentsChanged: (listener) => {
      const handler = () => listener()
      ipcRenderer.on("mcp-skill-consents-changed", handler)
      return () => { ipcRenderer.removeListener("mcp-skill-consents-changed", handler) }
    },
    tasks: (sessionID) => ipcRenderer.invoke("mcp-tasks", sessionID),
    cancelTask: (owner) => ipcRenderer.invoke("mcp-task-cancel", owner),
    onTaskChanged: (listener) => {
      const handler = (_event: unknown, task: Parameters<typeof listener>[0]) => listener(task)
      ipcRenderer.on("mcp-task-changed", handler)
      return () => { ipcRenderer.removeListener("mcp-task-changed", handler) }
    },
    toolView: (input) => ipcRenderer.invoke("mcp-tool-view", input),
    toolIcons: (input) => ipcRenderer.invoke("mcp-tool-icons", input),
  },
  nativeView: {
    place: (placement) => ipcRenderer.invoke("native-view-place", placement),
  },
  mcpView: {
    act: (action) => ipcRenderer.invoke("mcp-view-act", action),
    subscribe: (listener) => {
      const handler = (_event: unknown, view: Parameters<typeof listener>[0]) => listener(view)
      ipcRenderer.on("mcp-view-changed", handler)
      return () => { ipcRenderer.removeListener("mcp-view-changed", handler) }
    },
  },
  connectorLaunch: {
    list: (directory) => ipcRenderer.invoke("connector-launch-list", directory),
    retry: (identity) => ipcRenderer.invoke("connector-launch-retry", identity),
    diagnostic: (identity) => ipcRenderer.invoke("connector-launch-diagnostic", identity),
    openNetworkApproval: (identity) => ipcRenderer.invoke("connector-launch-network", identity),
    chooseWorkspace: (identity) => ipcRenderer.invoke("connector-launch-workspace", identity),
    subscribe: (listener) => {
      const handler = (_event: unknown, snapshot: Parameters<typeof listener>[0]) => listener(snapshot)
      ipcRenderer.on("connector-launch-changed", handler)
      return () => { ipcRenderer.removeListener("connector-launch-changed", handler) }
    },
  },
  networkEgress: {
    setTier: (input) => ipcRenderer.invoke("network-egress-set-tier", input),
    listApprovals: (input) => ipcRenderer.invoke("network-egress-list-approvals", input),
    decide: (input) => ipcRenderer.invoke("network-egress-decide", input),
    settings: () => ipcRenderer.invoke("network-egress-settings"),
    revoke: (input) => ipcRenderer.invoke("network-egress-revoke", input),
    subscribe: (listener) => {
      const handler = (_event: unknown, event: Parameters<typeof listener>[0]) => listener(event)
      ipcRenderer.on("network-egress-change", handler)
      return () => ipcRenderer.removeListener("network-egress-change", handler)
    },
  },
  killSidecar: () => ipcRenderer.invoke("kill-sidecar"),
  sidecarGeneration: {
    getState: () => ipcRenderer.invoke("sidecar-generation-state"),
    subscribe: (cb) => {
      const handler = (_: unknown, state: SidecarGenerationState) => cb(state)
      ipcRenderer.on("sidecar-generation", handler)
      void ipcRenderer
        .invoke("sidecar-generation-state")
        .then((state: SidecarGenerationState) => cb(state))
        .catch(() => {})
      return () => ipcRenderer.removeListener("sidecar-generation", handler)
    },
  },
  startupTimeline: {
    mark: (name: RendererStartupMarkName, rendererNow: number, extra?: StartupTimelineExtra) =>
      ipcRenderer.send(STARTUP_TIMELINE_CHANNEL, { name, rendererNow, extra }),
  },
  contracts: {
    health: () => ipcRenderer.invoke("codepuppy-contract-health"),
    subscribe: (cb) => {
      const handler = (_: unknown, failure: ContractFailure) => cb(failure)
      ipcRenderer.on("codepuppy-contract-failure", handler)
      return () => ipcRenderer.removeListener("codepuppy-contract-failure", handler)
    },
  },
  recovery: {
    onIncident: (cb) => {
      const handler = (_: unknown, incident: Parameters<typeof cb>[0]) => cb(incident)
      ipcRenderer.on("codepuppy-recovery-incident", handler)
      return () => ipcRenderer.removeListener("codepuppy-recovery-incident", handler)
    },
    submit: (request) => ipcRenderer.invoke("recovery-submit", request),
    retryEngine: () => ipcRenderer.invoke("recovery-retry-engine"),
  },
  installCli: () => ipcRenderer.invoke("install-cli"),
  awaitInitialization: () => ipcRenderer.invoke("await-initialization"),
  wslServers: {
    getState: () => ipcRenderer.invoke("wsl-servers-get-state"),
    subscribe: (cb) => {
      const handler = (_: unknown, event: WslServersEvent) => cb(event)
      ipcRenderer.on("wsl-servers-event", handler)
      void ipcRenderer.invoke("wsl-servers-subscribe")
      return () => {
        ipcRenderer.removeListener("wsl-servers-event", handler)
        void ipcRenderer.invoke("wsl-servers-unsubscribe")
      }
    },
    probeRuntime: () => ipcRenderer.invoke("wsl-servers-probe-runtime"),
    refreshDistros: () => ipcRenderer.invoke("wsl-servers-refresh-distros"),
    installWsl: () => ipcRenderer.invoke("wsl-servers-install-wsl"),
    installDistro: (name) => ipcRenderer.invoke("wsl-servers-install-distro", name),
    probeAddable: (distros: string[]) => ipcRenderer.invoke("wsl-servers-probe-addable", distros),
    installOpencode: (name) => ipcRenderer.invoke("wsl-servers-install-opencode", name),
    openTerminal: (name) => ipcRenderer.invoke("wsl-servers-open-terminal", name),
    addServer: (distro) => ipcRenderer.invoke("wsl-servers-add", distro),
    removeServer: (id) => ipcRenderer.invoke("wsl-servers-remove", id),
    startServer: (id) => ipcRenderer.invoke("wsl-servers-start", id),
  },
  updater: {
    subscribe: async (cb) => {
      updaterCallbacks.add(cb)
      if (updaterState) cb(updaterState)
      if (!updaterSubscription) {
        ipcRenderer.on("updater-state", updaterHandler)
        updaterSubscription = ipcRenderer.invoke("updater-subscribe")
      }
      await updaterSubscription
      return () => {
        updaterCallbacks.delete(cb)
        if (updaterCallbacks.size > 0) return
        ipcRenderer.removeListener("updater-state", updaterHandler)
        updaterSubscription = undefined
        void ipcRenderer.invoke("updater-unsubscribe")
      }
    },
    check: () => ipcRenderer.invoke("updater-check"),
    install: () => ipcRenderer.invoke("updater-install"),
  },
  consumeInitialDeepLinks: () => ipcRenderer.invoke("consume-initial-deep-links"),
  // REQ-160 AC2(`#1353`):发送前问 main「这句话要不要拦」。**词表不过这条线** —— 只回布尔值,
  // 理由见 main/moderation-ipc.ts。IPC 本身失败(main 还没注册 / 通道坏了)一律当「不拦」:
  // 已批设计 §3 明写「读不到时不拦也不提示」。
  moderation: {
    check: (text) => ipcRenderer.invoke("codepuppy-moderation-check", text).catch(() => false),
  },
  // REQ-236 `#1553` AC2:PDF / Office 附件存一份到会话实例目录的隐藏目录(main/composer-attachment-stage.ts)。
  attachments: {
    media: (file) => ipcRenderer.invoke("composer-media-register", webUtils.getPathForFile(file), file.name, file.size, file.type),
    mediaDuration: (request, path, bytes) => ipcRenderer.invoke("composer-media-duration", request, path, bytes),
    cancelMediaDuration: (request) => ipcRenderer.send("composer-media-duration-cancel", request),
    stage: (directory, name, reader, bytes) => ipcRenderer.invoke("composer-attachment-stage", directory, name, reader, bytes),
  },
  getDefaultServerUrl: () => ipcRenderer.invoke("get-default-server-url"),
  setDefaultServerUrl: (url) => ipcRenderer.invoke("set-default-server-url", url),
  getDisplayBackend: () => ipcRenderer.invoke("get-display-backend"),
  setDisplayBackend: (backend) => ipcRenderer.invoke("set-display-backend", backend),
  parseMarkdownCommand: (markdown) => ipcRenderer.invoke("parse-markdown", markdown),
  checkAppExists: (appName) => ipcRenderer.invoke("check-app-exists", appName),
  resolveAppPath: (appName) => ipcRenderer.invoke("resolve-app-path", appName),
  installedEditors: () => ipcRenderer.invoke("installed-editors"),
  storeGet: (name, key) => ipcRenderer.invoke("store-get", name, key),
  storeSet: (name, key, value) => ipcRenderer.invoke("store-set", name, key, value),
  storeDelete: (name, key) => ipcRenderer.invoke("store-delete", name, key),
  storeClear: (name) => ipcRenderer.invoke("store-clear", name),
  storeKeys: (name) => ipcRenderer.invoke("store-keys", name),
  storeLength: (name) => ipcRenderer.invoke("store-length", name),
  settings: {
    read: () => ipcRenderer.invoke("settings-read"),
    validate: (value) => ipcRenderer.invoke("settings-validate", value),
    write: (input) => ipcRenderer.invoke("settings-write", input),
  },
  extensionStorage: {
    snapshot: () => ipcRenderer.invoke("extension-storage-snapshot"),
    inspect: () => ipcRenderer.invoke("extension-storage-inspect"),
    collect: () => ipcRenderer.invoke("extension-storage-collect"),
  },
  toolPolicy: {
    inventory: (input) => ipcRenderer.invoke("tool-policy-inventory", input),
    setRecord: (input) => ipcRenderer.invoke("tool-policy-set-record", input),
    removeRecord: (input) => ipcRenderer.invoke("tool-policy-remove-record", input),
    reset: (input) => ipcRenderer.invoke("tool-policy-reset", input),
  },

  getWindowCount: () => ipcRenderer.invoke("get-window-count"),
  onMenuCommand: (cb) => {
    const handler = (_: unknown, id: string) => cb(id)
    ipcRenderer.on("menu-command", handler)
    return () => ipcRenderer.removeListener("menu-command", handler)
  },
  onDeepLink: (cb) => {
    const handler = (_: unknown, batch: DeepLinkBatch) => cb(batch)
    ipcRenderer.on("deep-link", handler)
    return () => ipcRenderer.removeListener("deep-link", handler)
  },
  acknowledgeDeepLinks: (batchId) => ipcRenderer.invoke("acknowledge-deep-links", batchId),

  openDirectoryPicker: (opts) => ipcRenderer.invoke("open-directory-picker", opts),
  workspaceDefaultDir: () => ipcRenderer.invoke("codepuppy-workspace-default"),
  workspaceEnsureDefault: (dir) => ipcRenderer.invoke("codepuppy-workspace-ensure", dir),
  engineInternalDirectories: () => ipcRenderer.invoke("codepuppy-engine-internal-directories"),
  workspaceWriteProbe: (input) => ipcRenderer.invoke("workspace-write-probe", input),
  describeDirectoryAccess: (input) => ipcRenderer.invoke("directory-access-describe", input),
  approveDirectoryWrite: (input) => ipcRenderer.invoke("directory-write-approve", input),
  recordWorkspaceOpen: (input) => ipcRenderer.invoke("workspace-open-record", input),
  onWorkspaceWritableChanged: (cb) => {
    const handler = (_: unknown, change: WorkspaceWritableChanged) => cb(change)
    ipcRenderer.on("workspace-writable-changed", handler)
    return () => ipcRenderer.removeListener("workspace-writable-changed", handler)
  },
  openFilePicker: (opts) => ipcRenderer.invoke("open-file-picker", opts),
  readPickedFile: (token, path) => ipcRenderer.invoke("read-picked-file", token, path),
  releasePickedFiles: (token) => ipcRenderer.invoke("release-picked-files", token),
  saveFilePicker: (opts) => ipcRenderer.invoke("save-file-picker", opts),
  openLink: (url) => ipcRenderer.send("open-link", url),
  openPath: (path, app) => ipcRenderer.invoke("open-path", path, app),
  popupAppMenu: () => ipcRenderer.invoke("popup-app-menu"),
  readClipboardImage: () => ipcRenderer.invoke("read-clipboard-image"),
  imageAction: (action, png, name) => ipcRenderer.invoke("image-action", action, png, name),
  writeClipboard: (text: string) => ipcRenderer.invoke("write-clipboard", text) as Promise<boolean>,
  pluginSessionViewed: sessionId => ipcRenderer.invoke("plugin-session-viewed", sessionId),
  pluginSessionLeave: input => ipcRenderer.invoke("plugin-session-leave", input),
  showNotification: (title, body) => ipcRenderer.send("show-notification", title, body),
  getWindowFocused: () => ipcRenderer.invoke("get-window-focused"),
  setWindowFocus: () => ipcRenderer.invoke("set-window-focus"),
  showWindow: () => ipcRenderer.invoke("show-window"),
  relaunch: () => ipcRenderer.send("relaunch"),
  endpoints: () => ipcRenderer.invoke("codepuppy-endpoints"),
  appVersion: () => ipcRenderer.invoke("app-version"),
  buildIdentity: () => ipcRenderer.invoke("build-identity"),
  // REQ-098:环境快照只读通道 —— 刻意不传任何参数(环境由 main 从构建事实解析,renderer 零输入)。
  environment: () => ipcRenderer.invoke("codepuppy-environment"),
  surfaces: {
    reportFailure: (payload) => ipcRenderer.invoke("codepuppy-surface-failure", payload),
  },
  getZoomFactor: () => ipcRenderer.invoke("get-zoom-factor"),
  setZoomFactor: (factor) => ipcRenderer.invoke("set-zoom-factor", factor),
  getPinchZoomEnabled: () => ipcRenderer.invoke("get-pinch-zoom-enabled"),
  setPinchZoomEnabled: (enabled) => ipcRenderer.invoke("set-pinch-zoom-enabled", enabled),
  onPinchZoomEnabledChanged: (cb) => {
    const handler = (_: unknown, enabled: boolean) => cb(enabled)
    ipcRenderer.on("pinch-zoom-enabled-changed", handler)
    return () => ipcRenderer.removeListener("pinch-zoom-enabled-changed", handler)
  },
  onZoomFactorChanged: (cb) => {
    const handler = (_: unknown, factor: number) => cb(factor)
    ipcRenderer.on("zoom-factor-changed", handler)
    return () => ipcRenderer.removeListener("zoom-factor-changed", handler)
  },
  setTitlebar: (theme) => ipcRenderer.invoke("set-titlebar", theme),
  runDesktopMenuAction: (action) => ipcRenderer.invoke("run-desktop-menu-action", action),
  setBackgroundColor: (color: string) => ipcRenderer.invoke("set-background-color", color),
  exportDebugLogs: () => ipcRenderer.invoke("export-debug-logs"),
  recordFatalRendererError: (error) => ipcRenderer.invoke("record-fatal-renderer-error", error),
  auth: {
    getState: () => ipcRenderer.invoke("auth-get-state"),
    start: () => ipcRenderer.invoke("auth-start"),
    logout: () => ipcRenderer.invoke("auth-logout"),
    setMode: (mode) => ipcRenderer.invoke("auth-set-mode", mode),
    enableProxy: () => ipcRenderer.invoke("auth-enable-proxy"),
    subscribe: (cb) => {
      const handler = (_: unknown, state: AuthState) => cb(state)
      ipcRenderer.on("auth-state", handler)
      void ipcRenderer
        .invoke("auth-get-state")
        .then((state: AuthState) => cb(state))
        .catch(() => {})
      return () => ipcRenderer.removeListener("auth-state", handler)
    },
    onError: (cb) => {
      const handler = (_: unknown, e: { code: AuthErrorCode }) => cb(e)
      ipcRenderer.on("auth-error", handler)
      return () => ipcRenderer.removeListener("auth-error", handler)
    },
  },
  ext: {
    persistMcp: (name, server, secretVars) => ipcRenderer.invoke("ext-persist-mcp", name, server, secretVars),
    removeMcp: (name) => ipcRenderer.invoke("ext-remove-mcp", name),
    checkRuntime: (tool, command) => ipcRenderer.invoke("ext-check-runtime", tool, command),
    officeRuntime: () => ipcRenderer.invoke("ext-office-runtime"),
    configHealth: () => ipcRenderer.invoke("ext-config-health"),
    factorySkillIds: () => ipcRenderer.invoke("ext-factory-skill-ids"),
    builtinRead: () => ipcRenderer.invoke("builtin-read"),
    builtinApply: (gov, visibleAgents, confirmBuildDisable) =>
      ipcRenderer.invoke("builtin-apply", gov, visibleAgents, confirmBuildDisable),
    builtinReset: () => ipcRenderer.invoke("builtin-reset"),
    importAgentPreview: (token, filePath) => ipcRenderer.invoke("ext-import-agent-preview", token, filePath),
    importAgentConfirm: (previewId) => ipcRenderer.invoke("ext-import-agent-confirm", previewId),
    // REQ-128 Phase 3:本地 Claude 插件包。通道名与 main 的 `LOCAL_PACKAGE_READ_CHANNELS` /
    // `GATED_WRITE_CHANNELS` 逐字一致(preview / cancel / 列表纯读,只有 confirm 过写闸);
    // 三条读通道**必须**在这里暴露,否则第 3/6 跳在 renderer 结构上到不了。
    installedPackages: () => ipcRenderer.invoke("ext-installed-packages"),
    // D6 片 6b:本机文件条目(列表纯读;开关 / 移除 / 重新加入过写闸)。
    nativeSources: (projectDir) => ipcRenderer.invoke("ext-native-sources", projectDir),
    setNativeSourceState: (intent) => ipcRenderer.invoke("ext-set-native-source-state", intent),
    entityDetail: (ref) => ipcRenderer.invoke("ext-entity-detail", ref),
    installPackage: (packageId) => ipcRenderer.invoke("ext-install-package", packageId),
    setPackageState: (intent) => ipcRenderer.invoke("ext-set-package-state", intent),
    packageAuthorization: (packageId, scopeKey) => ipcRenderer.invoke("ext-package-authorization", packageId, scopeKey),
    savePackageSecrets: (intent) => ipcRenderer.invoke("ext-save-package-secrets", intent),
    remoteCatalog: () => ipcRenderer.invoke("ext-remote-catalog"),
    packageDetail: (catalogId) => ipcRenderer.invoke("ext-package-detail", catalogId),
    curationBlob: (catalogId, kind) => ipcRenderer.invoke("ext-curation-blob", catalogId, kind),
    browseSeed: () => ipcRenderer.invoke("ext-seed-browse"),
    installCatalog: (intent) => ipcRenderer.invoke("ext-install-catalog", intent),
    readBuiltinSkill: (builtinAssetKey) => ipcRenderer.invoke("ext-read-builtin-skill", builtinAssetKey),
    listInstalls: (projectDir) => ipcRenderer.invoke("ext-list-installs", projectDir),
    uninstallV2: (intent) => ipcRenderer.invoke("ext-uninstall-v2", intent),
    uninstallPackage: (packageId) => ipcRenderer.invoke("ext-uninstall-package", packageId),
    packageInstalled: (catalogId) => ipcRenderer.invoke("ext-package-installed", catalogId),
    installedCapabilities: (packageId, scope) => ipcRenderer.invoke("ext-installed-capabilities", packageId, scope),
    setInstallState: (intent) => ipcRenderer.invoke("ext-set-install-state", intent),
    advisoryActive: () => ipcRenderer.invoke("ext-advisory-active"),
    listGenerations: (intent) => ipcRenderer.invoke("ext-list-generations", intent),
    rollback: (intent, genId) => ipcRenderer.invoke("ext-rollback", intent, genId),
    trustCheck: (directory, origin) => ipcRenderer.invoke("ext-trust-check", directory, origin),
    projectResidualsCheck: (projectDir) => ipcRenderer.invoke("ext-project-residuals-check", projectDir),
    projectResidualsClean: (projectDir) => ipcRenderer.invoke("ext-project-residuals-clean", projectDir),
    journalRetainedList: (intent) => ipcRenderer.invoke("ext-journal-retained-list", intent),
    journalRetire: (intent) => ipcRenderer.invoke("ext-journal-retire", intent),
    // REQ-103(#195):governance 只读查询(五维所有权 + 三态)。只透传 projectDir,零写面。
    inventoryView: (projectDir) => ipcRenderer.invoke("ext-inventory-view", projectDir),
    // #408:session-grant 三通道 + 会话结束事件(labs 条目会话级启用;grant 纯 main 内存,零持久面)。
    sessionGrant: (input) => ipcRenderer.invoke("ext-session-grant", input),
    sessionGrantRevoke: (input) => ipcRenderer.invoke("ext-session-grant-revoke", input),
    sessionGrants: () => ipcRenderer.invoke("ext-session-grants"),
    onSessionGrantsEnded: (cb) => {
      const handler = (_: unknown, e: SessionGrantsEndedEventWire) => cb(e)
      ipcRenderer.on("ext-session-grants-ended", handler)
      return () => ipcRenderer.removeListener("ext-session-grants-ended", handler)
    },
    // REQ-234 `#1529`:重载请求(写表通道)+ 三档状态视图 / 安装请求阶段(表外两条)+ 视图变更推送。
    reloadRequest: (input) => ipcRenderer.invoke("ext-reload-request", input),
    hubView: (directory) => ipcRenderer.invoke("ext-hub-view", directory),
    hubRequest: (requestId) => ipcRenderer.invoke("ext-hub-request", requestId),
    sourcesSearch: (query, requestId) => ipcRenderer.invoke("ext-sources-search", query, requestId),
    onSourcesSearchProgress: (cb) => {
      const handler = (_event: Electron.IpcRendererEvent, requestId: string, result: Parameters<typeof cb>[1]) => cb(requestId, result)
      ipcRenderer.on("ext-sources-search-progress", handler)
      return () => ipcRenderer.removeListener("ext-sources-search-progress", handler)
    },
    preparePluginSource: (input) => ipcRenderer.invoke("ext-prepare-plugin-source", input),
    hostCode: {
      preview: request => ipcRenderer.invoke("ext-host-code-preview", request),
      confirm: request => ipcRenderer.invoke("ext-host-code-confirm", request),
      recover: request => ipcRenderer.invoke("ext-host-code-recover", request),
      view: directory => ipcRenderer.invoke("ext-host-code-view", directory),
    },
    installFromSource: (request) => ipcRenderer.invoke("ext-install-from-source", request),
    checkPackageUpdates: (packageId) => ipcRenderer.invoke("ext-check-package-updates", packageId),
    preflightPackageSource: (candidateId) => ipcRenderer.invoke("ext-preflight-package-source", candidateId),
    onHubViewChanged: (cb) => {
      const handler = () => cb()
      ipcRenderer.on("ext-hub-view-changed", handler)
      return () => ipcRenderer.removeListener("ext-hub-view-changed", handler)
    },
  },
  extensions: {
    status: (query) => ipcRenderer.invoke("extensions-status", query),
    install: (reference, scope) => ipcRenderer.invoke("extensions-install", reference, scope),
    saveCredentials: (input) => ipcRenderer.invoke("extensions-save-credentials", input),
    cancelPrerequisite: (input) => ipcRenderer.invoke("extensions-cancel-prerequisite", input),
    reconnect: (input) => ipcRenderer.invoke("extensions-reconnect", input),
    resetOAuthClient: (input) => ipcRenderer.invoke("extensions-reset-oauth-client", input),
    trackOAuthAttempt: (input) => ipcRenderer.invoke("extensions-track-oauth-attempt", input),
    reportOAuthFailure: (input) => ipcRenderer.invoke("extensions-report-oauth-failure", input),
    discoverExternalCandidates: (input) => ipcRenderer.invoke("extensions-discover-external-candidates", input),
    importSelectedCandidates: (input) => ipcRenderer.invoke("extensions-import-selected-candidates", input),
    diagnostics: (query?: { directory?: string }) => ipcRenderer.invoke("extensions-diagnostics", query),
    onStatusChanged: (cb) => {
      const handler = () => cb()
      ipcRenderer.on("ext-hub-view-changed", handler)
      return () => ipcRenderer.removeListener("ext-hub-view-changed", handler)
    },
  },
  account: {
    onRefresh: (cb) => {
      const handler = () => cb()
      ipcRenderer.on("account-refresh", handler)
      return () => ipcRenderer.removeListener("account-refresh", handler)
    },
    summary: () => ipcRenderer.invoke("account-summary"),
    transactions: (limit) => ipcRenderer.invoke("account-transactions", limit),
    dailyUsage: (days) => ipcRenderer.invoke("account-daily-usage", days),
  },
  activity: {
    snapshot: () => ipcRenderer.invoke("activity-snapshot"),
    onUpdate: (cb) => {
      const handler = (_event: unknown, delta: Parameters<typeof cb>[0]) => cb(delta)
      ipcRenderer.on("activity-update", handler)
      return () => { ipcRenderer.removeListener("activity-update", handler) }
    },
    cancel: (id) => ipcRenderer.invoke("activity-cancel", id),
  },
  memory: {
    list: () => ipcRenderer.invoke("memory-list"),
    read: (id) => ipcRenderer.invoke("memory-read", id),
    upsert: (input) => ipcRenderer.invoke("memory-upsert", input),
    delete: (ids) => ipcRenderer.invoke("memory-delete", ids),
    confirmCandidate: (id) => ipcRenderer.invoke("memory-confirm-candidate", id),
    openFolder: () => ipcRenderer.invoke("memory-open-folder"),
    onChange: (cb) => {
      const handler = () => cb()
      ipcRenderer.on("memory-changed", handler)
      return () => { ipcRenderer.removeListener("memory-changed", handler) }
    },
  },
  sessionInspector: {
    contextBreakdown: (ref) => ipcRenderer.invoke("session-context-breakdown", ref),
    contextDetail: (ref) => ipcRenderer.invoke("session-context-detail", ref),
    stats: (ref) => ipcRenderer.invoke("session-stats", ref),
    exportSession: (ref) => ipcRenderer.invoke("session-export", ref),
  },
  storageUsage: () => ipcRenderer.invoke("storage-usage"),
  runtimes: {
    status: () => ipcRenderer.invoke("runtimes-status"),
    installOrUpdate: (id) => ipcRenderer.invoke("runtimes-install", id),
    cancel: (id) => ipcRenderer.invoke("runtimes-cancel", id),
    onChange: (cb) => {
      const handler = () => cb()
      ipcRenderer.on("runtimes-changed", handler)
      return () => { ipcRenderer.removeListener("runtimes-changed", handler) }
    },
  },
  cloud: {
    openBillingPage: (page) => ipcRenderer.invoke("cloud-open-billing-page", page),
    dispatch: (envelope, directory) => ipcRenderer.invoke("cloud-dispatch", envelope, directory),
    upload: (intent) => ipcRenderer.invoke("cloud-upload", intent),
    videoUploads: (identity) => ipcRenderer.invoke("cloud-video-upload-state",identity),
    confirmUpload: (requestId) => ipcRenderer.invoke("cloud-upload-confirm", requestId),
    cancelUpload: (requestId) => ipcRenderer.invoke("cloud-upload-cancel", requestId),
    status: (jobId) => ipcRenderer.invoke("cloud-status", jobId),
    cancel: (jobId) => ipcRenderer.invoke("cloud-cancel", jobId),
    artifacts: (jobId) => ipcRenderer.invoke("cloud-artifacts", jobId),
    accountStatus: (task) => ipcRenderer.invoke("cloud-account-status", task),
    // REQ-092:descriptor-only 下载通道(进度=事件订阅;内容字节永不过 IPC)。
    downloadArtifact: (directory, runId, artifact) =>
      ipcRenderer.invoke("cloud-artifact-download", directory, runId, artifact),
    cancelArtifactDownload: (artifactId) => ipcRenderer.invoke("cloud-artifact-download-cancel", artifactId),
    onArtifactProgress: (cb) => {
      const h = (_e: unknown, p: CloudArtifactProgress) => cb(p)
      ipcRenderer.on("cloud-artifact-progress", h)
      return () => ipcRenderer.removeListener("cloud-artifact-progress", h)
    },
    saveRun: (directory, runId, contract) => ipcRenderer.invoke("cloud-save-run", directory, runId, contract),
    onRunSaved: (cb) => {
      const h = (_e: unknown, e: CloudRunSavedEvent) => cb(e)
      ipcRenderer.on("cloud-run-saved", h)
      return () => ipcRenderer.removeListener("cloud-run-saved", h)
    },
    trackRun: (directory, runId, origin) => ipcRenderer.invoke("cloud-run-track", directory, runId, origin),
    retry: (directory, runId) => ipcRenderer.invoke("cloud-run-retry", directory, runId),
    getRunState: (directory, runId) => ipcRenderer.invoke("cloud-run-state-get", directory, runId),
    onRunState: (cb) => {
      const h = (_e: unknown, state: CloudRunState) => cb(state)
      ipcRenderer.on("cloud-run-state", h)
      return () => ipcRenderer.removeListener("cloud-run-state", h)
    },
    subscribe: (jobId) => ipcRenderer.invoke("cloud-subscribe", jobId),
    unsubscribe: (jobId) => ipcRenderer.invoke("cloud-unsubscribe", jobId),
    gitDiff: (directory) => ipcRenderer.invoke("cloud-git-diff", directory),
    onEvent: (cb) => {
      const h = (_e: unknown, payload: { jobId: string; event: string; data: unknown; id?: string }) => cb(payload)
      ipcRenderer.on("cloud-job-event", h)
      return () => ipcRenderer.removeListener("cloud-job-event", h)
    },
  },
  // REQ-093(#185):run artifact manifest 只读查询(main 侧 artifact-service;无字节、无绝对路径)。
  runArtifacts: {
    list: (directory, runId) => ipcRenderer.invoke("run-artifacts-list", directory, runId),
    inspect: (directory, runId, artifactId) => ipcRenderer.invoke("run-artifact-inspect", directory, runId, artifactId),
    usage: (directory, runId) => ipcRenderer.invoke("run-artifacts-usage", directory, runId),
    projectUsage: (directory) => ipcRenderer.invoke("run-artifacts-usage", directory),
    // REQ-094/095(#186/#187):打开前复核 + 受控内容读取(text 截断 / bytes 限额;守卫在 main)。
    verify: (directory, runId, artifactId) => ipcRenderer.invoke("run-artifact-verify", directory, runId, artifactId),
    read: (directory, runId, ref, opts) => ipcRenderer.invoke("run-artifact-read", directory, runId, ref, opts),
    openExternal: (directory, runId, artifactId) =>
      ipcRenderer.invoke("run-artifact-open-external", directory, runId, artifactId),
    quickLook: (identity) => ipcRenderer.invoke("run-artifact-quick-look", identity),
    saveCopy: (directory, runId, artifactId) =>
      ipcRenderer.invoke("run-artifact-save-copy", directory, runId, artifactId),
  },
  // REQ-096(#188):隔离 HTML preview 控制通道 —— renderer 只拿 opaque previewId;一次性 host
  // 的 URL/token、文件字节与绝对路径永不过 IPC(host 本体 main/html-preview-host.ts)。
  htmlPreview: {
    open: (directory, runId, artifactId) => ipcRenderer.invoke("html-preview-open", directory, runId, artifactId),
    close: (previewId) => ipcRenderer.invoke("html-preview-close", previewId),
    status: (previewId) => ipcRenderer.invoke("html-preview-status", previewId),
    onClosed: (cb) => {
      const handler = (_: unknown, e: HtmlPreviewClosedEvent) => cb(e)
      ipcRenderer.on("html-preview-closed", handler)
      return () => ipcRenderer.removeListener("html-preview-closed", handler)
    },
  },
  // REQ-108(#244):右栏文件查看器 —— workspace 文件有界读取 + html/pdf 叠放载体。
  workspaceFile: {
    openRead: (directory, relPath) => ipcRenderer.invoke("workspace-file-open-read", directory, relPath),
    readChunk: (readId, offset, length) => ipcRenderer.invoke("workspace-file-read-chunk", readId, offset, length),
    closeRead: (readId) => ipcRenderer.invoke("workspace-file-close-read", readId),
    openExternal: (directory, relPath, kind) => ipcRenderer.invoke("workspace-file-open-external", directory, relPath, kind),
    reveal: (directory, relPath) => ipcRenderer.invoke("workspace-file-reveal", directory, relPath),
    saveCopy: (directory, relPath) => ipcRenderer.invoke("workspace-file-save-copy", directory, relPath),
    stat: (directory, relPaths) => ipcRenderer.invoke("workspace-file-stat", directory, relPaths),
    digest: (directory, relPaths) => ipcRenderer.invoke("workspace-file-digest", directory, relPaths),
  },
  railPreview: {
    open: (directory, relPath, kind, bounds) => ipcRenderer.invoke("rail-preview-open", directory, relPath, kind, bounds),
    openArtifact: (directory, runId, artifactId, kind, bounds) =>
      ipcRenderer.invoke("rail-preview-open-artifact", directory, runId, artifactId, kind, bounds),
    close: (previewId) => ipcRenderer.invoke("rail-preview-close", previewId),
    status: (previewId) => ipcRenderer.invoke("rail-preview-status", previewId),
    setZoom: (previewId, zoom) => ipcRenderer.invoke("rail-preview-set-zoom", previewId, zoom),
    onClosed: (cb) => {
      const handler = (_: unknown, e: RailPreviewClosedEvent) => cb(e)
      ipcRenderer.on("rail-preview-closed", handler)
      return () => ipcRenderer.removeListener("rail-preview-closed", handler)
    },
    onStatusChanged: (cb) => {
      const handler = (_: unknown, e: RailPreviewStatusChangedEvent) => cb(e)
      ipcRenderer.on("rail-preview-status-changed", handler)
      return () => ipcRenderer.removeListener("rail-preview-status-changed", handler)
    },
    onKey: (cb) => {
      const handler = (_: unknown, e: RailPreviewKeyEvent) => cb(e)
      ipcRenderer.on("rail-preview-key", handler)
      return () => ipcRenderer.removeListener("rail-preview-key", handler)
    },
    focus: (previewId, target) => ipcRenderer.invoke("rail-preview-focus", previewId, target),
    plan: (target) => ipcRenderer.invoke("rail-preview-plan", target),
    openHighFidelity: (target, bounds) => ipcRenderer.invoke("rail-preview-open-high-fidelity", target, bounds),
  },
  automations: {
    connection: () => ipcRenderer.invoke("automation-engine-connection"),
    list: () => ipcRenderer.invoke("automations-list"),
    save: (task) => ipcRenderer.invoke("automations-save", task),
    edit: (id, edit) => ipcRenderer.invoke("automations-edit", id, edit),
    remove: (id) => ipcRenderer.invoke("automations-delete", id),
    toggle: (id, enabled) => ipcRenderer.invoke("automations-toggle", id, enabled),
    pauseAll: (paused) => ipcRenderer.invoke("automations-pause-all", paused),
    loginItem: (open) => ipcRenderer.invoke("automations-login-item", open),
    runNow: (id) => ipcRenderer.invoke("automations-run-now", id),
    stop: (id, runId) => ipcRenderer.invoke("automations-stop", id, runId),
    recheck: (id, runId) => ipcRenderer.invoke("automations-recheck", id, runId),
    nlLlm: (text, projectDir) => ipcRenderer.invoke("automations-nl-llm", text, projectDir),
    cloudSync: () => ipcRenderer.invoke("automations-cloud-sync"),
    onEvent: (cb) => {
      const h = (_e: unknown, event: Parameters<typeof cb>[0]) => cb(event)
      ipcRenderer.on("automation-event", h)
      return () => ipcRenderer.removeListener("automation-event", h)
    },
  },
  feedback: { submit: (input) => ipcRenderer.invoke("feedback-submit", input) },
  models: {
    subscribeCatalog: (cb) => {
      const handler = () => cb()
      ipcRenderer.on("models-catalog", handler)
      return () => ipcRenderer.removeListener("models-catalog", handler)
    },
    catalog: () => ipcRenderer.invoke("models-catalog"),
    // #1084:目录刷新的最后结局。invoke 取当前值(启动那次刷新早于 renderer 挂载),
    // subscribe 收后续变化;`#1556` 起两份目录各一格,`null` = 那一份最近一次刷新成功。
    refreshHealth: () => ipcRenderer.invoke("codepuppy-catalog-health"),
    refresh: () => ipcRenderer.invoke("models-catalog-refresh"),
    subscribeRefreshHealth: (cb) => {
      const handler = (_: unknown, health: CatalogRefreshHealth) => cb(health)
      ipcRenderer.on("codepuppy-catalog-failure", handler)
      return () => ipcRenderer.removeListener("codepuppy-catalog-failure", handler)
    },
  },
  providers: {
    add: (input) => ipcRenderer.invoke("providers-add", input),
    test: (input) => ipcRenderer.invoke("providers-test", input),
    testSaved: (id, model) => ipcRenderer.invoke("providers-test-saved", id, model),
    listCustom: () => ipcRenderer.invoke("providers-list-custom"),
    keyStatus: () => ipcRenderer.invoke("providers-key-status"),
    setKey: (id, key) => ipcRenderer.invoke("providers-set-key", id, key),
    removeKey: (id) => ipcRenderer.invoke("providers-remove-key", id),
    remove: (id) => ipcRenderer.invoke("providers-remove", id),
  },
}

contextBridge.exposeInMainWorld("api", api)
