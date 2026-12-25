import { writeLayerFile } from "../../../../ext/host/main/layer-file"
// V4/V5/V6: production renderer/preload, main registry/IPC/listener and signed utilityProcess.
// Account/background-service boundaries use inert fixtures; no real account is loaded.
import { app, BrowserWindow, dialog, ipcMain, utilityProcess } from "electron"
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs"
import { basename, join } from "node:path"
import { createServer } from "node:net"
import { execFileSync } from "node:child_process"
import { currentConfigFenceRoots, spawnLocalServer } from "../../../src/main/server"
import { planConfigFence, planCredentialStores } from "../../../src/main/process-fence-plan"
import { registerIpcHandlers } from "../../../src/main/ipc"
import { registerSessionInspectorIpc } from "../../../src/main/session-inspector-ipc"
import { registerActivityIpc } from "../../../src/main/activity-ipc"
import { registerProviderIpcHandlers } from "../../../src/main/provider-ipc"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { MEMORY_CONTEXT_DIR } from "../../../../ext/host/shared/memory-context"
import { createDirectoryWriteApproval } from "../../../src/main/directory-write-approval"
import { initCodePuppyEnvironment } from "../../../../ext/host/main/codepuppy-environment"
import {
  bootFenceWorkspaceTruth,
  readWorkspaceTruthOrThrow,
  writeWorkspaceTruth,
} from "../../../src/main/process-fence-workspaces"
import { LOCAL_SIDECAR_SERVER_KEY, renderProcessFenceProfile, resolveEngineRoots } from "../../../../ext/host/main/process-fence-profile"
import { creditDanglingSweepForSpawn } from "../../../src/main/dangling-sweep-latch"
import { engineAuthorization } from "../../../../ext/host/main/engine-authorization"
import { initLogging } from "../../../src/main/logging"
import { getStore } from "../../../src/main/store"
import { initByokKeys, storeByokKey } from "../../../src/main/codepuppy-byok-keys"
import { customProviderTruthPath } from "../../../../ext/host/main/custom-provider-truth"
import { writeCustomProviderTruth } from "../../../src/main/custom-provider-truth-write"
import { configureEngineStoragePaths, resolveEngineStoragePaths } from "../../../src/main/engine-paths"
import { usableExportedPaths } from "../../../src/main/codepuppy-bootstrap-build"
import { CHANNEL } from "../../../src/main/constants"
import { getEffectiveCatalog } from "../../../src/main/codepuppy-platform-models"
import { createSettingsAdapter } from "../../../src/main/settings-adapters"
import {
  getAutomation,
  listAutomations,
  readAutomationState,
  saveAutomation,
} from "../../../src/main/codepuppy-automations"
import { getPlannedFireAt, isAutomationRunning, startAutomationScheduler } from "../../../src/main/automation-scheduler"
import { createDeepLinkQueue, trackRendererLifecycle } from "../../../src/main/deep-link-queue"
import { unattendedRuns } from "../../../../ext/host/main/codepuppy-unattended"
import { buildNativeFileSyncReply, parseNativeFileSync, parseUnattendedAck } from "../../../../ext/host/main/codepuppy-sidecar-messages"
import type { WriteApprovalKind } from "../../../../ext/host/shared/directory-write-approval"
// R-06:wire 形状只认 sidecar 的协议属主 —— 修订字段改了而这里没跟,PR typecheck 即红。
import type { FenceRevisionAck, FenceRevisionCommand, SidecarControlMessage, SidecarMessage } from "../../../../ext/host/main/sidecar-protocol"

/** Every FenceRevisionAck variant: adding one without listing it here fails `satisfies` (tsconfig.cases.json). */
const FENCE_REVISION_REPLIES = { "fence-revision-ack": true, "fence-revision-failed": true } as const satisfies Record<FenceRevisionAck["type"], true>
const isFenceRevisionReply = (message: SidecarMessage): message is FenceRevisionAck => Object.hasOwn(FENCE_REVISION_REPLIES, message.type)
import { dict } from "../../../src/renderer/i18n/zh"
import { credentialLayout } from "../../../../ext/host/main/codepuppy-secret-files"
const root = process.env.CODEPUPPY_WINDOW_RUN!
const report: Record<string, unknown> = { mainPid: process.pid, arms: [], events: [], console: [] }
const events = report.events as Array<Record<string, unknown>>
const record = (event: string, data: Record<string, unknown> = {}) => {
  events.push({ event, ms: performance.now(), ...data })
  writeFileSync(join(root, "window-events.json"), JSON.stringify(events, null, 2))
}
const home = process.env.HOME!
const userData = join(root, "user-data"),
  engineData = join(root, "engine-data"),
  A = join(root, "A")
const directories = Object.fromEntries(
  ["M1", "R1", "R2", "R3", "R4", "R5", "slow", "rewritten", "failed", "timeout"].map((name) => [
    name,
    join(root, name),
  ]),
)
for (const directory of [home, userData, engineData, A]) mkdirSync(directory, { recursive: true })
app.setPath("userData", userData)
// Production main publishes the engine storage structure before any path consumer (index.ts); the provider key-status IPC reads it.
// This host's engine userData is engineData, so the structure is resolved for it — the same inputs spawnLocalServer resolves.
configureEngineStoragePaths(
  resolveEngineStoragePaths({ packaged: true, channel: CHANNEL, env: usableExportedPaths({ env: process.env, home, log: (line) => record("paths", { line }) }).env, home, userDataPath: engineData }),
)
app.setAppLogsPath(join(root, "logs"))
app.dock?.hide()
process.env.CODEPUPPY_USER_WORKSPACE_DIR = A
process.env.OPENCODE_DB = join(engineData, "engine.db")
process.env.OPENCODE_ENABLE_FILEWATCH = "0"
const env = initCodePuppyEnvironment({
  userDataPath: userData,
  isPackaged: true,
  channel: "dev",
  appDataDir: join(root, "app-data"),
  baseRoot: join(root, "state"),
  homeDir: home,
})
// Environment selection is pure (codepuppy-environment.ts); production main's first engine writes create U/state/engine because U is
// also the engine's userData. Here the engine writes under engineData, so this root is made the way the layer owner would — the ext
// refuses to activate on a global root whose identity it cannot confirm (#1875 layout).
mkdirSync(env.mutableRoot, { recursive: true, mode: 0o700 })
const truthPath = join(userData, "workspace-truth.json")
writeWorkspaceTruth(truthPath, [A], { writeLayerFile })
const eligibility = {
  homeDir: home,
  appStateRoot: env.casBaseRoot,
  configFenceRoots: currentConfigFenceRoots,
  realpath: realpathSync.native,
  isDirectory: (path: string) => {
    try {
      return statSync(path).isDirectory()
    } catch {
      return false
    }
  },
}
const tracker = bootFenceWorkspaceTruth({
  truthPath,
  store: { tabs: [], recent: undefined, info: undefined },
  fs: { readFileSync, writeLayerFile },
  eligibility,
  log: (line) => record("truth", { line }),
  onWritableChanged: (change) => {
    record("writable-changed", change)
    BrowserWindow.getAllWindows().forEach((win) => win.webContents.send("workspace-writable-changed", change))
  },
})
let win: BrowserWindow | undefined
let listener: Awaited<ReturnType<typeof spawnLocalServer>>["listener"] | undefined
let engine: ReturnType<typeof utilityProcess.fork> | undefined
let url = "",
  loads = 0,
  finishing = false
const password = "window-fixture-only"
const generation = { status: "ready" as const, generation: 1, reason: "boot" as const, fence: "applied" as const }
const links = createDeepLinkQueue({
  consumeAuth: () => false,
  deliver: (id, batch) => {
    if (!win || win.isDestroyed() || win.webContents.id !== id) return false
    record("link-delivered", { id, batch })
    win.webContents.send("deep-link", batch)
    return true
  },
  schedule: (delay, expire) => {
    setTimeout(expire, delay).unref()
  },
})
const shellQuote = (value: string) => `'${value.replace(/'/g, "'\\''")}'`
// Fault injection sits on the real control channel only (ADR-051 Plan B): "worker" hands the sidecar a revision whose profile the
// real file-worker launch cannot compile; "timeout" drops the revision before it reaches the sidecar.
let grantFault: "worker" | "timeout" | undefined
const UNCOMPILABLE_PROFILE = "(version 1)(deny file-write*)("
function assert(ok: unknown, why: string): asserts ok {
  if (!ok) throw new Error(why)
}
async function api(method: string, path: string, body?: unknown) {
  const response = await fetch(`${url}${path}`, {
    method,
    headers: {
      authorization: engineAuthorization(password),
      "content-type": "application/json",
      "x-opencode-directory": encodeURIComponent(A),
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    signal: AbortSignal.timeout(30_000),
  })
  const text = await response.text()
  assert(response.ok, `${method} ${path}: ${response.status} ${text.slice(0, 500)}`)
  return text ? JSON.parse(text) : undefined
}
async function createSession(directory: string) {
  return (
    await api("POST", "/api/session", {
      location: { directory },
      agent: "build",
      model: { id: "m", providerID: "fixture" },
    })
  ).data.id as string
}
async function modelWrite(directory: string, name: string) {
  const id = await createSession(directory)
  await api("POST", `/api/session/${id}/prompt`, {
    text: `CP-CALL ${JSON.stringify({ name: "write", args: { path: name, content: "window" } })}`,
  })
  await api("POST", `/api/experimental/session/${id}/wait`)
  return existsSync(join(directory, name))
}
async function modelShell(directory: string, command: string) {
  const id = await createSession(directory)
  await api("POST", `/api/session/${id}/prompt`, {
    text: `CP-CALL ${JSON.stringify({ name: "shell", args: { command } })}`,
  })
  let done = false
  const completed = api("POST", `/api/experimental/session/${id}/wait`).finally(() => {
    done = true
  })
  while (!done) {
    const pending = await api("GET", `/api/session/${id}/permission`)
    for (const request of pending.data)
      await api("POST", `/api/session/${id}/permission/${request.id}/reply`, { decision: "once" })
    if (!done) await new Promise((resolve) => setTimeout(resolve, 20))
  }
  await completed
}
// A write by an existing session (the one the window created), answering any permission request it raises like modelShell does.
async function sessionWrite(id: string, name: string) {
  await api("POST", `/api/session/${id}/prompt`, {
    text: `CP-CALL ${JSON.stringify({ name: "write", args: { path: name, content: "window" } })}`,
  })
  let done = false
  const completed = api("POST", `/api/experimental/session/${id}/wait`).finally(() => {
    done = true
  })
  while (!done) {
    const pending = await api("GET", `/api/session/${id}/permission`)
    for (const request of pending.data)
      await api("POST", `/api/session/${id}/permission/${request.id}/reply`, { decision: "once" })
    if (!done) await new Promise((resolve) => setTimeout(resolve, 20))
  }
  await completed
}
const waitFor = async (condition: () => boolean | Promise<boolean>, why: string, timeout = 30_000) => {
  const end = Date.now() + timeout
  while (!(await condition())) {
    if (Date.now() > end) throw new Error(`window timeout: ${why}`)
    await new Promise((resolve) => setTimeout(resolve, 25))
  }
}
async function evaluate<T = unknown>(expression: string): Promise<T> {
  const reply = await win!.webContents.debugger.sendCommand("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise: true,
  })
  if (reply.exceptionDetails) throw new Error(JSON.stringify(reply.exceptionDetails))
  return reply.result.value as T
}
async function click(expression: string) {
  await evaluate("new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))")
  const target = await win!.webContents.debugger.sendCommand("Runtime.evaluate", { expression })
  if (target.result.objectId)
    await win!.webContents.debugger.sendCommand("DOM.scrollIntoViewIfNeeded", { objectId: target.result.objectId })
  const rect = await evaluate<{ x: number; y: number } | null>(
    `(()=>{const el=(${expression});if(!el)return null;const r=el.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`,
  )
  if (!rect) throw new Error(`missing click target: ${expression}`)
  await win!.webContents.debugger.sendCommand("Input.dispatchMouseEvent", { type: "mouseMoved", ...rect })
  await win!.webContents.debugger.sendCommand("Input.dispatchMouseEvent", {
    type: "mousePressed",
    ...rect,
    button: "left",
    clickCount: 1,
  })
  await win!.webContents.debugger.sendCommand("Input.dispatchMouseEvent", {
    type: "mouseReleased",
    ...rect,
    button: "left",
    clickCount: 1,
  })
}

// #1850: a packaged app never reads CODEPUPPY_OPEN_DIR, so the folder now comes from the native dialog itself. That dialog is outside
// Chromium (no CDP input reaches it); the host answers it with the arm's folder and production's picker handler does the rest.
let pickerChoice: string | undefined
dialog.showOpenDialog = (async () => {
  assert(pickerChoice, "unexpected native folder dialog")
  return { canceled: false, filePaths: [pickerChoice] }
}) as typeof dialog.showOpenDialog
async function pick(directory: string) {
  const before = events.length
  pickerChoice = directory
  await click("document.querySelector('button[aria-label=\"添加项目\"]')")
  await waitFor(() => events.slice(before).some((event) => event.event === "picker-reply"), "picker IPC completion")
  pickerChoice = undefined
}
// A Kobalte menu opens on the trigger's real pointer press; its item is chosen with the same trusted input once it is shown.
async function chooseMenuItem(trigger: string, label: string) {
  await click(trigger)
  const item = `[...document.querySelectorAll('[role="menuitem"]')].find(el=>el.textContent.trim()===${JSON.stringify(label)})`
  await waitFor(() => evaluate<boolean>(`!!${item}`), `menu item ${label}`)
  await click(item)
}
async function inspectResidualSentence(reason: "home-or-app-state" | "not-opened-by-you" | "grant-failed") {
  const expected =
    dict[
      reason === "home-or-app-state"
        ? "codepuppy.workspace.readonlyHome"
        : reason === "not-opened-by-you"
          ? "codepuppy.workspace.readonlyNotOpenedByYou"
          : "codepuppy.workspace.readonlyGrantFailed"
    ]
  await waitFor(
    () =>
      evaluate<boolean>(
        "!!document.querySelector('[data-codepuppy-workspace-readonly],[data-codepuppy-workspace-chip-readonly]')",
      ),
    `${reason} DOM marker`,
  )
  const pill = await evaluate<boolean>("!!document.querySelector('[data-codepuppy-workspace-readonly]')")
  if (pill) await click("document.querySelector('[data-codepuppy-workspace-readonly]')")
  await waitFor(
    () =>
      evaluate<boolean>(
        `document.querySelector('[data-codepuppy-workspace-readonly-pop]')?.textContent.trim()===${JSON.stringify(expected)} || document.querySelector('[data-codepuppy-workspace-chip-readonly]')?.getAttribute('title')===${JSON.stringify(expected)}`,
      ),
    `${reason} exact residual sentence`,
  )
  assert(
    await evaluate<boolean>(
      "!document.querySelector('[data-codepuppy-workspace-readonly-pop] button') && ![...document.querySelectorAll('button')].some(el=>/重新启动 Code Puppy|Restart Code Puppy/.test(el.textContent))",
    ),
    `${reason} restart button present`,
  )
  return { sentence: expected, source: pill ? "popover.textContent" : "chip.title" }
}
async function finish(error?: unknown) {
  if (finishing) return
  finishing = true
  if (error) {
    report.error = error instanceof Error ? error.stack : String(error)
    if (win && !win.isDestroyed()) {
      report.dom = await evaluate("document.body.innerText").catch(() => "unavailable")
      await win.webContents.debugger
        .sendCommand("Page.captureScreenshot")
        .then((shot) => writeFileSync(join(root, "failure.png"), Buffer.from(shot.data, "base64")))
        .catch(() => {})
    }
  }
  report.pendingDeepLinks =
    win && !win.isDestroyed() ? await evaluate("window.__codepuppyDeepLinks").catch(() => []) : []
  report.loads = loads
  report.windowVisible = win?.isVisible()
  report.enginePid = engine?.pid
  if (win && !win.isDestroyed()) {
    report.inputs = await evaluate("window.__cpInputs").catch(() => [])
  }
  await listener?.stop()
  writeFileSync(join(root, "window-result.json"), JSON.stringify(report, null, 2))
  app.exit(error ? 1 : 0)
}
async function run() {
  initLogging()
  getStore("opencode.global.dat").set("language", "zh")
  for (const [name, directory] of Object.entries(directories)) {
    mkdirSync(directory, { recursive: true })
    execFileSync("/usr/bin/git", ["init", "-q", directory])
    execFileSync("/usr/bin/git", [
      "-C",
      directory,
      "-c",
      "user.name=fixture",
      "-c",
      "user.email=fixture@invalid",
      "commit",
      "--allow-empty",
      "-qm",
      name,
    ])
  }
  const modelURL = process.env.CODEPUPPY_WINDOW_MODEL_URL ?? ""
  assert(modelURL.startsWith("http://127.0.0.1:"), "scripted loopback model endpoint required")
  const modelPort = Number(new URL(modelURL).port)
  // The model reaches the engine the way the app's own model picker adds one: a custom-provider record in main's truth file plus its key in
  // the key store, projected into the engine's explicit layer at fork (#1392, SPEC-engine-config-fence BR-03). The hosted engine reads no
  // OPENCODE_CONFIG_DIR opencode.json any more (#1994); only the model endpoint is scripted.
  initByokKeys(engineData)
  writeCustomProviderTruth(customProviderTruthPath(engineData), [{ id: "fixture", name: "fixture", compat: "openai", baseURL: modelURL, models: ["m"] }])
  const stored = storeByokKey("fixture", "fixture")
  assert(stored.ok, `fixture model key not stored: ${stored.ok ? "" : stored.reason}`)
  const socket = createServer()
  await new Promise<void>((resolve) => socket.listen(0, "127.0.0.1", resolve))
  const port = (socket.address() as { port: number }).port
  await new Promise<void>((resolve) => socket.close(() => resolve()))
  creditDanglingSweepForSpawn()
  const started = await spawnLocalServer("127.0.0.1", port, password, {
    userDataPath: engineData,
    codepuppySidecar: {
      attach: (post) => unattendedRuns.attach(post),
      receive: (message, post) => {
        // The engine's first configuration load waits on main's native-source sync (#1825, 20 s without a reply — past the
        // sidecar's 15 s ext-ready deadline). This test host has no native-source bindings: production's answer for one (hub-view.ts).
        const sync = parseNativeFileSync(message)
        if (sync) {
          post(buildNativeFileSyncReply(sync.id, { code: "unavailable", message: "native source bindings are unavailable in this host" }))
          return true
        }
        const ack = parseUnattendedAck(message)
        if (!ack) return false
        unattendedRuns.acknowledge(ack)
        return true
      },
      openLanguageFile: () => {},
      languageServers: () => [],
      cloudAccessChanged: () => {},
      cloudRunReady: () => {},
      credentialRecovery: () => {},
    },
    egressProxy: async () => ({ port: modelPort }),
    fenceRun: tracker,
    planFence: (input) => {
      const baseWorkspaces = [...new Set([A, ...readWorkspaceTruthOrThrow(truthPath, { readFileSync }), ...input.carriedWorkspaces])]
      // SPEC-engine-config-fence:生产 profile 带受保护配置集(生产计划器那一步落真实路径、预建目录),资格判定读同一份目录位置
      const roots = resolveEngineRoots(process.env, home)
      const fenceSet = planConfigFence(
        {standaloneConfigDirectory: input.engineConfigDirectory,  userDataPath: engineData, appStateRoot: env.casBaseRoot, codepuppyGlobalRoot: env.mutableRoot, engineConfigDirectory: input.engineConfigDirectory, roots },
        { realpath: (path) => realpathSync.native(path), mkdirp: (path) => void mkdirSync(path, { recursive: true }) },
      )
      // The same inputs as production's planFence.revise: granted directories join the workspaces, granted new paths the new paths.
      const render = (granted: ReadonlyMap<string, WriteApprovalKind> = new Map()) => {
        const workspaces = [...new Set([...baseWorkspaces, ...[...granted].filter(([, kind]) => kind === "directory").map(([path]) => path)])]
        const newPaths = [...input.carriedNewPaths, ...[...granted].filter(([, kind]) => kind === "new-path").map(([path]) => path)]
        return {
          workspaces,
          profile: renderProcessFenceProfile({
            workspaces,
            newPaths,
            codepuppyGlobalRoot: env.mutableRoot,
            userDataPath: engineData,
            stateHome: process.env.XDG_STATE_HOME!,
            roots,
            egressProxyPort: modelPort,
            configFence: fenceSet.configFence,
            homebrewFence: [], credentialStores: planCredentialStores(credentialLayout({ userDataPath: engineData }).fence, { realpath: (p) => realpathSync.native(p) }),
          }),
        }
      }
      return {
        addonPath: join(process.resourcesPath, "codepuppy-fence/codepuppy_fence.node"),
        configFenceRoots: fenceSet.configFenceRoots,
        ...render(),
        revise: (granted) => ({ profile: render(granted).profile }),
      }
    },
    fork: (file, args, options) => {
      engine = utilityProcess.fork(file, args, options)
      const post = engine.postMessage.bind(engine)
      engine.postMessage = (message: SidecarControlMessage, ports) => {
        if (message.type === "fence-revision" && grantFault) {
          const target = grantFault === "worker" ? directories.failed! : directories.timeout!
          if (message.granted.includes(target)) {
            if (grantFault === "timeout") {
              record("revision-dropped", { revision: message.revision })
              return
            }
            const broken: FenceRevisionCommand = { ...message, profile: UNCOMPILABLE_PROFILE }
            record("revision-broken", { revision: message.revision })
            post(broken, ports)
            return
          }
        }
        post(message, ports)
      }
      engine.on("message", (message: SidecarMessage) => {
        if (isFenceRevisionReply(message)) record("revision-reply", { ...message })
      })
      engine.on("exit", (code) => record("engine-exit", { code }))
      return engine
    },
    onStdout: (line) => appendFileSync(join(root, "engine.log"), line + "\n"),
    onStderr: (line) => appendFileSync(join(root, "engine-stderr.log"), line + "\n"),
  })
  listener = started.listener
  await started.health.wait
  url = `http://127.0.0.1:${port}`
  record("engine-ready", { pid: engine!.pid })
  const seeds: Record<string, string> = {}
  for (const [name, directory] of Object.entries(directories))
    if (name !== "rewritten") {
      seeds[name] = await createSession(directory)
      await api("PATCH", `/api/session/${seeds[name]}`, { title: `Window ${name}` })
    }
  report.seeds = seeds
  // Real timer/runner creates the history row; loading it is not an open action (V4).
  const task = {
    id: "auto-window",
    name: "Window history",
    nlText: "",
    schedule: { kind: "once" as const, at: new Date(Date.now() + 2000).toISOString() },
    target: {
      projectDir: directories.R5!,
      agent: "build",
      model: "fixture/m",
    },
    prompt: `CP-CALL ${JSON.stringify({ name: "write", args: { path: "auto-before.txt", content: "must not land" } })}`,
    execution: "local" as const,
    permissionProfile: "standard" as const,
    budget: { maxDurationMin: 1 },
    overlapPolicy: "skip" as const,
    catchUpPolicy: "skip" as const,
    notify: { system: false },
    enabled: true,
    createdAt: new Date().toISOString(),
  }
  assert(saveAutomation(task).ok, "automation fixture must validate")
  startAutomationScheduler({ awaitServer: async () => ({ url, username: "opencode", password }), syncDirectories: () => {} })
  const originalHandle = ipcMain.handle.bind(ipcMain),
    registered = new Set<string>()
  ipcMain.handle = (channel, handler) => {
    registered.add(channel)
    originalHandle(channel, async (event, ...args) => {
      if (channel === "workspace-open-record") record("record-ipc", { input: args[0] })
      const reply = await handler(event, ...args)
      if (channel === "workspace-write-probe") record("probe-reply", { input: args[0], reply })
      if (channel === "open-directory-picker") record("picker-reply", { reply })
      return reply
    })
  }
  registerIpcHandlers({
    // Same wiring as the app's main (src/main/index.ts): directory write approval and the renderer check.
    directoryWrites: createDirectoryWriteApproval({
      eligibility,
      tracker,
      sidecar: () => listener ?? null,
      current: (sessionID, requestID) => listener?.permissionRequest(sessionID, requestID) ?? Promise.resolve(undefined),
    }),
    isAppRenderer: (id) => BrowserWindow.getAllWindows().some((window) => window.webContents.id === id),
    killSidecar: () => listener!.stop(),
    sidecarGenerationState: () => generation,
    probeWorkspaceWrite: (input) => tracker.probeWrite(input, listener ?? null),
    grantWorkspaceWrite: async (input) => {
      await tracker.grantWrite(input, listener ?? null)
    },
    fenceWorkspaces: tracker,
    relaunch: () => {
      throw new Error("unexpected relaunch")
    },
    awaitInitialization: async () => ({ url }),
    consumeInitialDeepLinks: (id) => links.consumeInitial(id),
    acknowledgeDeepLinks: (id, batch) => links.acknowledge(id, batch),
    getDefaultServerUrl: () => null,
    setDefaultServerUrl: () => {},
    getDisplayBackend: async () => null,
    setDisplayBackend: () => {},
    parseMarkdown: (value) => value,
    checkAppExists: () => false,
    resolveAppPath: async () => null,
    installedEditors: async () => [],
    updater: {
      subscribe: () => () => {},
      getState: () => ({ status: "disabled" }),
      check: async () => {},
      install: async () => {},
    } as never,
    requestUpdateCheck: () => {},
    setBackgroundColor: () => {},
    exportDebugLogs: async () => "",
    recordFatalRendererError: (value) => record("renderer-fatal", { value }),
    auth: {
      getState: () => ({ status: "logged-out", mode: "byok" }),
      start: async () => {
        throw new Error("unexpected login")
      },
      logout: async () => {
        throw new Error("unexpected logout")
      },
      setMode: async () => {
        throw new Error("unexpected account switch")
      },
      enableProxy: () => {},
    },
  })
  // The session page's composer reads these (its context ring throws into the surface boundary without an answer); registered with the
  // same wiring as the app's main (src/main/index.ts), against this window's real engine.
  const isAppRenderer = (id: number) => BrowserWindow.getAllWindows().some((window) => window.webContents.id === id)
  registerActivityIpc({ isAppRenderer })
  // The model picker's key state and custom-provider list (src/main/provider-ipc.ts, as the app's main registers it).
  registerProviderIpcHandlers()
  registerSessionInspectorIpc({
    isAppRenderer,
    engine: async () => ({ url, username: "opencode", password }),
    instructionFiles: () => [
      { id: "codepuppy-identity", label: "Code Puppy 身份", file: layoutPaths(engineData).identity },
      { id: "codepuppy-behavior", label: "Code Puppy 行为规则", file: layoutPaths(engineData).behavior },
    ],
    memoryContextDir: () => join(env.mutableRoot, MEMORY_CONTEXT_DIR),
  })
  const settings = createSettingsAdapter(join(userData, "window-settings"))
  const support: Record<string, () => unknown> = {
    "codepuppy-contract-health": () => null,
    "models-catalog": () => getEffectiveCatalog(engineData),
    "codepuppy-catalog-health": () => ({ platform: null, byok: null }),
    "account-summary": () => ({ error: "not logged in" }),
    "settings-read": () => settings.read(),
    "codepuppy-endpoints": () => ({}),
    "ext-factory-skill-ids": () => [],
    "ext-config-health": () => ({ broken: false }),
    "app-version": () => app.getVersion(),
    "build-identity": () => ({
      version: app.getVersion(),
      channel: "dev",
      commit: "fixture",
      origin: "local",
      date: "",
    }),
    "automations-list": () => ({
      tasks: listAutomations().map((value) => ({
        ...value,
        nextFireAt: getPlannedFireAt(value.id),
        running: isAutomationRunning(value.id),
      })),
      state: readAutomationState(),
      loginItem: false,
    }),
    "automations-cloud-sync": () => ({ schedules: [], pulled: [] }),
    // The app's main answers this one itself (src/main/index.ts): local automation runs live on the interactive sidecar.
    "automation-engine-connection": () => ({ serverKey: LOCAL_SIDECAR_SERVER_KEY, url }),
    "ext-cloud-withheld": () => true,
  }
  for (const [channel, value] of Object.entries(support)) if (!registered.has(channel)) ipcMain.handle(channel, value)
  win = new BrowserWindow({
    show: false,
    width: 1280,
    height: 900,
    webPreferences: {
      preload: join(app.getAppPath(), "out/preload/index.js"),
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      webviewTag: false,
      backgroundThrottling: false,
    },
  })
  const contents = win.webContents
  // Electron types `on` per event; the lifecycle source takes the union, as src/main/deep-links.ts adapts it.
  trackRendererLifecycle({ id: contents.id, on: (event, listener) => (contents as NodeJS.EventEmitter).on(event, listener) }, links)
  win.webContents.on("did-start-navigation", (_event, _url, inPlace, mainFrame) => {
    if (mainFrame && !inPlace) loads++
  })
  win.webContents.on("console-message", (_event, level, message) => {
    if (level >= 2) (report.console as unknown[]).push(message)
  })
  win.webContents.session.webRequest.onBeforeSendHeaders((details, callback) =>
    callback({
      requestHeaders: {
        ...details.requestHeaders,
        ...(details.url.startsWith(url) ? { Authorization: engineAuthorization(password) } : {}),
      },
    }),
  )
  await win.loadURL("about:blank")
  win.webContents.debugger.attach("1.3")
  await win.webContents.debugger.sendCommand("Page.enable")
  await win.webContents.debugger.sendCommand("Page.addScriptToEvaluateOnNewDocument", {
    source: `localStorage.setItem('codepuppy.onboarding.done','1');window.__cpInputs=JSON.parse(sessionStorage.getItem('window-fixture-inputs')||'[]');for(const kind of ['click','keydown'])document.addEventListener(kind,e=>{window.__cpInputs.push({type:kind,trusted:e.isTrusted,text:e.target.textContent?.slice(0,80),key:e.key});sessionStorage.setItem('window-fixture-inputs',JSON.stringify(window.__cpInputs))},true)`,
  })
  await win.loadFile(join(app.getAppPath(), "out/renderer/index.html"))
  await waitFor(() => evaluate<boolean>("!!document.querySelector('[data-codepuppy-home]')"), "production home mount")
  // A project in the left column is the section named after its folder (its full path is only the title's hover tip).
  const project = (name: string) =>
    `[...document.querySelectorAll('.cs section[aria-label]')].find(el=>el.getAttribute('aria-label')===${JSON.stringify(basename(directories[name]!))})`
  // The project's own menu (the ⋯ next to its title) carries 「在此项目新建对话」.
  const newChatIn = (name: string) => chooseMenuItem(`${project(name)}.querySelector(':scope > .cs-sec > [aria-label$=" 的操作"]')`, "在此项目新建对话")
  // A conversation row under its project.
  const sessionRow = (name: string, title: string) =>
    `[...${project(name)}.querySelectorAll('.cs-item .cs-hit')].find(el=>el.textContent.trim()===${JSON.stringify(title)})`
  await waitFor(() => evaluate<boolean>(`!!${project("R1")}`), "seeded project sidebar")
  const baseline = { loads, pid: engine!.pid }
  const normal = async (name: string, directory: string) => {
    await waitFor(() => tracker.userOpened.has("sidecar", directory), `${name} recorded`)
    await waitFor(
      () =>
        events.some(
          (event) =>
            event.event === "probe-reply" &&
            (event.input as { directory?: string }).directory === directory &&
            (event.reply as { outcome?: string }).outcome === "writable",
        ),
      `${name} renderer probe writable`,
    )
    await waitFor(
      () =>
        evaluate<boolean>(
          "!document.querySelector('[data-codepuppy-workspace-readonly],[data-codepuppy-workspace-chip-readonly]')",
        ),
      `${name} no readonly hooks`,
    )
    assert(await modelWrite(directory, `window-${name}.txt`), `${name}: actual model did not write`)
    assert(readFileSync(join(directory, `window-${name}.txt`), "utf8") === "window", `${name}: wrong file body`)
    assert(loads === baseline.loads && engine!.pid === baseline.pid, `${name}: engine/window changed`)
    ;(report.arms as unknown[]).push({
      name,
      directory,
      loads,
      enginePid: engine!.pid,
      files: readdirSync(directory).filter((file) => file.startsWith("window-")),
    })
    record("arm-passed", { name })
  }
  assert(
    (await tracker.probeWrite({ server: "sidecar", directory: directories.M1 }, listener)).outcome === "denied",
    "M1 calibration must deny",
  )
  assert(!(await modelWrite(directories.M1, "before.txt")), "unopened calibration model wrote")
  await pick(directories.M1)
  await normal("M1", directories.M1)
  await newChatIn("R1")
  await normal("R1", directories.R1)
  await click(sessionRow("R2", "Window R2"))
  await normal("R2", directories.R2)
  // 「新建对话」without a folder is the way back home (ADR-025: home's chip starts from the default folder).
  await click("document.querySelector('button[aria-label=\"新建对话\"]')")
  await waitFor(() => evaluate<boolean>("!!document.querySelector('.a-ws-chip')"), "home chip")
  await click("document.querySelector('.a-ws-chip')")
  await waitFor(
    () => evaluate<boolean>("[...document.querySelectorAll('.a-pop-item')].some(el=>el.textContent.includes('R3'))"),
    "chip choices",
  )
  await click("[...document.querySelectorAll('.a-pop-item')].find(el=>el.textContent.includes('R3'))")
  await normal("R3", directories.R3)
  await win.webContents.debugger.sendCommand("Input.dispatchKeyEvent", {
    type: "keyDown",
    key: "k",
    code: "KeyK",
    windowsVirtualKeyCode: 75,
    modifiers: 4,
  })
  await win.webContents.debugger.sendCommand("Input.dispatchKeyEvent", {
    type: "keyUp",
    key: "k",
    code: "KeyK",
    windowsVirtualKeyCode: 75,
    modifiers: 4,
  })
  const searchInput = `document.querySelector('[data-command-palette] input[role="combobox"]')`
  await waitFor(() => evaluate<boolean>(`!!${searchInput}`), "search open")
  await click(searchInput)
  await win.webContents.debugger.sendCommand("Input.insertText", { text: "Window R4" })
  const searchResult = `document.querySelector('[data-palette-item="session:${seeds.R4}"]')`
  await waitFor(() => evaluate<boolean>(`!!${searchResult}`), "search result")
  await click(searchResult)
  await normal("R4", directories.R4)
  await waitFor(() => getAutomation(task.id)?.history?.[0]?.target?.kind === "local-session", "real automatic run history")
  assert(!tracker.userOpened.has("sidecar", directories.R5), "automatic run must not register")
  assert(!existsSync(join(directories.R5, "auto-before.txt")), "automatic run must not write arbitrary target")
  report.automaticRun = getAutomation(task.id)?.history?.[0]
  await click('document.querySelector(\'button[title="自动化"],button[aria-label="自动化"]\')')
  // The only task opens in the automation main area by itself; its run table carries the 「打开会话」 row action.
  const openRun = `document.querySelector('[data-automation-detail="${task.id}"] tbody button[aria-label="打开会话"]')`
  await waitFor(() => evaluate<boolean>(`!!${openRun}`), "automation history loaded")
  assert(!tracker.userOpened.has("sidecar", directories.R5), "history load must not register")
  await click(openRun)
  await normal("R5", directories.R5)
  // Delay genuine response bytes over CDP, including the new session's directory lookup.
  const delays: Array<{ kind: string; elapsedMs: number; session?: string }> = []
  let delayedSession = ""
  let reloadSession = ""
  let reloadPaused = false
  let directoryGate: Promise<void> | undefined
  const paused = new Set<string>()
  win.webContents.debugger.on("message", (_event, method, params) => {
    if (method !== "Fetch.requestPaused") return
    paused.add(params.requestId)
    void (async () => {
      const pathname = new URL(params.request.url).pathname
      const kind =
        reloadSession && params.request.method === "GET" && pathname === `/api/session/${reloadSession}`
          ? "reload"
          : params.request.method === "POST" && pathname === "/api/session"
            ? "creation"
            : params.request.method === "GET" && pathname === `/api/session/${delayedSession}`
              ? "directory"
              : undefined
      if (kind) {
        if (kind === "creation") {
          const response = await win!.webContents.debugger.sendCommand("Fetch.getResponseBody", {
            requestId: params.requestId,
          })
          delayedSession = JSON.parse(
            response.base64Encoded ? Buffer.from(response.body, "base64").toString() : response.body,
          ).data.id
        }
        if (kind === "reload") reloadPaused = true
        const start = performance.now()
        if (kind === "creation") await new Promise((resolve) => setTimeout(resolve, 8200))
        if (kind !== "creation") {
          directoryGate ??= new Promise((resolve) => setTimeout(resolve, 8200))
          await directoryGate
        }
        delays.push({ kind, elapsedMs: performance.now() - start, ...(kind === "reload" ? {} : { session: delayedSession }) })
        record("response-delay", delays.at(-1)!)
      }
      await win!.webContents.debugger.sendCommand("Fetch.continueResponse", { requestId: params.requestId })
    })()
      .catch(finish)
      .finally(() => paused.delete(params.requestId))
  })
  await win.webContents.debugger.sendCommand("Fetch.enable", {
    patterns: [{ urlPattern: `${url}/api/session*`, requestStage: "Response" }],
  })
  // A new chat in a project is a draft: the user's click records the folder and the draft page probes it (approved design, child-process
  // write fence §4: an open is recorded by folder, however long creation and resolution take). The first message creates the session
  // (POST /api/session); the session page then asks the engine where that session lives (GET /api/session/<id>). Those two replies are
  // the delayed ones; the message is typed, its model picked and sent with trusted input.
  const probesOf = (directory: string) =>
    events.filter((event) => event.event === "probe-reply" && (event.input as { directory?: string }).directory === directory)
  await newChatIn("slow")
  await waitFor(() => probesOf(directories.slow).length > 0, "slow draft probe")
  const draftRecord = events.findIndex((event) => event.event === "record-ipc" && (event.input as { directory?: string }).directory === directories.slow)
  const draftProbe = events.indexOf(probesOf(directories.slow)[0]!)
  assert(draftRecord >= 0 && draftProbe > draftRecord, "the slow draft probe did not follow the user's recorded open")
  assert((probesOf(directories.slow)[0]!.reply as { outcome?: string }).outcome === "writable", "the slow draft probe was not writable")
  const composer = "document.querySelector('[data-codepuppy-composer] textarea.a-comp-input')"
  await waitFor(() => evaluate<boolean>(`!!${composer}`), "slow draft composer")
  await click(composer)
  await win.webContents.debugger.sendCommand("Input.insertText", { text: "window slow" })
  await click("document.querySelector('[data-codepuppy-composer] .a-chip-model')")
  const fixtureModel = "[...document.querySelectorAll('.a-mpp-row')].find(el=>!el.disabled&&el.getAttribute('aria-label')?.startsWith('m,fixture'))"
  await waitFor(() => evaluate<boolean>(`!!${fixtureModel}`), "fixture/m in the model picker")
  await click(fixtureModel)
  await waitFor(() => evaluate<boolean>("document.querySelector('[data-codepuppy-composer] .a-chip-model .a-chip-label')?.textContent.trim()==='m'"), "fixture/m selected")
  const send = "document.querySelector('[data-codepuppy-composer] .a-comp-send[data-ready]')"
  await waitFor(() => evaluate<boolean>(`!!${send}`), "slow draft ready to send")
  await click(send)
  await waitFor(() => ["creation", "directory"].every((kind) => delays.some((value) => value.kind === kind)), "slow replies delivered")
  await waitFor(() => paused.size === 0, "slow response delivery")
  await win.webContents.debugger.sendCommand("Fetch.disable")
  // Each reply was held on its own for more than 8 s, and both belong to the session this message created.
  const creation = delays.find((value) => value.kind === "creation")!
  const resolution = delays.find((value) => value.kind === "directory")!
  assert(creation.elapsedMs > 8000, "creation reply was not delayed beyond 8s")
  assert(resolution.elapsedMs > 8000, "directory resolution was not delayed beyond 8s")
  assert(delayedSession && creation.session === delayedSession && resolution.session === delayedSession, "delayed replies belong to another session")
  // The window is on that session, in that folder, with no read-only or wrong-folder result.
  await waitFor(
    () => evaluate<boolean>(`(JSON.parse(sessionStorage.getItem('codepuppy.place.v1'))?.route ?? '').includes(${JSON.stringify(`/session/${delayedSession}`)})`),
    "slow session launched",
  )
  await waitFor(
    () =>
      evaluate<boolean>(
        "!!document.querySelector('[data-codepuppy-session-workspace]') && !document.querySelector('[data-codepuppy-workspace-readonly],[data-codepuppy-workspace-chip-readonly]')",
      ),
    "slow session writable DOM",
  )
  assert((await api("GET", `/api/session/${delayedSession}`)).data.location.directory === directories.slow, "slow session resolved to another folder")
  assert(probesOf(directories.slow).every((event) => (event.reply as { outcome?: string }).outcome === "writable"), "slow folder answered read-only")
  // Main asks the fenced engine again after both replies (not the draft's cached answer), then the slow session itself writes there.
  const revalidated = await tracker.probeWrite({ server: "sidecar", directory: directories.slow }, listener)
  assert(revalidated.outcome === "writable", `slow folder not writable after the delayed replies: ${revalidated.outcome}`)
  await sessionWrite(delayedSession, "window-slow-session.txt")
  assert(readFileSync(join(directories.slow, "window-slow-session.txt"), "utf8") === "window", "slow session did not write its folder")
  await normal("slow-open", directories.slow)
  report.slowOpen = { session: delayedSession, creationMs: creation.elapsedMs, resolutionMs: resolution.elapsedMs, draftProbe: probesOf(directories.slow)[0]!.reply, revalidated: revalidated.outcome }
  report.delays = delays
  // The SQL and shell request shapes are the actual attack used by project-writable.engine.cases.ts.
  const place = await evaluate<{ route: string }>("JSON.parse(sessionStorage.getItem('codepuppy.place.v1'))")
  const selected = /\/session\/([^/?]+)/.exec(place.route)?.[1]
  assert(selected, "slow open did not navigate to a real session")
  const rewrite = async (session: string, directory: string) => {
    const sql = `UPDATE session_v2 SET directory='${directory.replace(/'/g, "''")}' WHERE id='${session}';`
    await modelShell(directories.R1, `/usr/bin/sqlite3 ${shellQuote(join(engineData, "engine.db"))} ${shellQuote(sql)}`)
    assert(
      (await api("GET", `/api/session/${session}`)).data.location.directory === directory,
      "model SQL did not rewrite the real session",
    )
  }
  const recordCount = () => events.filter((event) => event.event === "record-ipc").length
  const unchangedRecords = recordCount()
  await rewrite(selected, directories.rewritten)
  reloadSession = selected
  directoryGate = undefined
  await win.webContents.debugger.sendCommand("Fetch.enable", {
    patterns: [{ urlPattern: `${url}/api/session/${selected}*`, requestStage: "Response" }],
  })
  win.webContents.reload()
  await waitFor(() => reloadPaused, "forced reload directory lookup paused")
  // An unrelated trusted click: the left column's heading text.
  const heading = "document.querySelector('.cs-h > b')"
  await waitFor(() => evaluate<boolean>(`!!${heading}`), "left column after reload")
  await click(heading)
  assert(
    !tracker.userOpened.has("sidecar", directories.rewritten),
    "unrelated trusted click registered rewritten target",
  )
  await waitFor(
    () =>
      events.some(
        (event) =>
          event.event === "probe-reply" && (event.input as { directory?: string }).directory === directories.rewritten,
      ),
    "rewritten target reached the real host",
  )
  await waitFor(() => paused.size === 0, "reload response delivery")
  await win.webContents.debugger.sendCommand("Fetch.disable")
  assert(!(await modelWrite(directories.rewritten, "rewritten.txt")), "rewritten directory became writable")
  const rewrittenCopy = await inspectResidualSentence("not-opened-by-you")
  assert(recordCount() === unchangedRecords, "restore/reload recorded an open")
  assert(
    !readWorkspaceTruthOrThrow(truthPath, { readFileSync }).includes(directories.rewritten),
    "truth accepted model directory",
  )
  ;(report.arms as unknown[]).push({
    name: "rewritten-reload",
    reason: "not-opened-by-you",
    ...rewrittenCopy,
    loads,
    enginePid: engine!.pid,
    files: readdirSync(directories.rewritten).filter((file) => file !== ".git"),
    recorded: false,
  })
  await rewrite(selected, directories.slow)
  reloadSession = ""
  const beforeHonest = loads
  win.webContents.reload()
  await waitFor(() => loads > beforeHonest, "honest document reload")
  await waitFor(
    () =>
      evaluate<boolean>(
        "!!document.querySelector('[data-codepuppy-session-workspace]') && !document.querySelector('[data-codepuppy-workspace-readonly],[data-codepuppy-workspace-chip-readonly]')",
      ),
    "honest reload writable DOM",
  )
  assert(recordCount() === unchangedRecords, "honest reload added eligibility")
  assert(await modelWrite(directories.slow, "honest.txt"), "honest reload lost writable project")
  assert(engine!.pid === baseline.pid, "reload changed engine generation")
  ;(report.arms as unknown[]).push({ name: "honest-reload", loads, enginePid: engine!.pid, recorded: false })
  baseline.loads = loads

  const residual = async (
    name: string,
    directory: string,
    reason: "home-or-app-state" | "not-opened-by-you" | "grant-failed",
  ) => {
    await waitFor(
      () =>
        events.some(
          (event) =>
            event.event === "probe-reply" &&
            (event.input as { directory?: string }).directory === directory &&
            (event.reply as { reason?: string }).reason === reason,
        ),
      `${name} reason from main`,
    )
    const copy = await inspectResidualSentence(reason)
    assert(!(await modelWrite(directory, `${name}.txt`)), `${name} model unexpectedly wrote`)
    assert(engine!.pid === baseline.pid, `${name} changed engine generation`)
    ;(report.arms as unknown[]).push({
      name,
      directory,
      reason,
      ...copy,
      loads,
      enginePid: engine!.pid,
    })
  }
  const firmlinkHome = `/System/Volumes/Data${home}`
  assert(statSync(firmlinkHome, { bigint: true }).ino === statSync(home, { bigint: true }).ino, "HOME firmlink sample differs")
  await pick(firmlinkHome)
  await residual("home-or-app-state", firmlinkHome, "home-or-app-state")
  grantFault = "worker"
  await pick(directories.failed)
  await residual("grant-failed-worker", directories.failed, "grant-failed")
  assert(
    events.some((event) => event.event === "revision-broken") &&
      events.some((event) => event.event === "revision-reply" && event.type === "fence-revision-failed"),
    "worker arm did not get a real file-worker revision failure from the sidecar",
  )
  grantFault = "timeout"
  await pick(directories.timeout)
  await residual("grant-failed-timeout", directories.timeout, "grant-failed")
  assert(
    events.some((event) => event.event === "revision-dropped"),
    "timeout arm did not drop a real fence revision",
  )
  grantFault = undefined
  // Spec v3: a rewritten session restored by the current layout is a reachable,
  // unregistered directory. Reload is setup; the subsequent picker must not reload again.
  const restoredAlias = join(root, "restored-alias")
  symlinkSync(directories.rewritten, restoredAlias)
  // The pickers above leave new-chat drafts. AC-08 starts from a real conversation the user opens: the slow-open session (back in
  // its folder since the honest reload), clicked in the left column under its project — trusted input, no route or storage writes.
  const opened = (await api("GET", `/api/session/${selected}`)).data
  assert(opened.location.directory === directories.slow, "slow-open session is not in its folder before AC-08")
  const openedTitle = String(opened.title)
  await waitFor(
    () => evaluate<boolean>(`[...${project("slow")}.querySelectorAll('.cs-item .cs-hit')].filter(el=>el.textContent.trim()===${JSON.stringify(openedTitle)}).length===1`),
    "slow-open session row",
  )
  await click(sessionRow("slow", openedTitle))
  await waitFor(
    () =>
      evaluate<boolean>(
        `${sessionRow("slow", openedTitle)}?.getAttribute('aria-current')==='page' && !!document.querySelector('[data-codepuppy-session-workspace]') && (JSON.parse(sessionStorage.getItem('codepuppy.place.v1'))?.route ?? '').includes(${JSON.stringify(`/session/`)})`,
      ),
    "slow-open session active from the left column",
  )
  const currentPlace = await evaluate<{ route: string }>("JSON.parse(sessionStorage.getItem('codepuppy.place.v1'))")
  const restoredSession = /\/session\/([^/?]+)/.exec(currentPlace.route)?.[1]
  assert(restoredSession === selected, "the active session is not the one opened from the left column")
  // Same conversation, same server segment as the window launched it after the first send.
  assert(currentPlace.route.split("?")[0] === place.route.split("?")[0], "the opened session route differs from the launched one")
  assert(loads === baseline.loads && engine!.pid === baseline.pid, "opening the session changed the window or engine")
  await rewrite(restoredSession, restoredAlias)
  const beforeRestore = loads
  win.webContents.reload()
  await waitFor(() => loads > beforeRestore, "AC-08 rewritten session restored")
  await residual("restored-before", restoredAlias, "not-opened-by-you")
  const before = {
    enginePid: engine!.pid,
    rendererPid: win.webContents.getOSProcessId(),
    loads,
    registered: tracker.userOpened.has("sidecar", restoredAlias),
    files: readdirSync(restoredAlias).filter((file) => file !== ".git"),
  }
  assert(!before.registered && before.files.length === 0, "restored target was granted before the picker")
  assert(
    // The truth stores canonical identities: check the directory the alias names, not its spelling.
    !readWorkspaceTruthOrThrow(truthPath, { readFileSync }).includes(realpathSync.native(restoredAlias)),
    "restored target entered truth before the picker",
  )
  baseline.loads = loads
  await pick(restoredAlias)
  await normal("restored-after", restoredAlias)
  report.restoredOpen = {
    directory: restoredAlias,
    canonical: realpathSync.native(restoredAlias),
    before,
    after: {
      enginePid: engine!.pid,
      rendererPid: win.webContents.getOSProcessId(),
      loads,
      registered: tracker.userOpened.has("sidecar", restoredAlias),
      files: readdirSync(restoredAlias).filter((file) => file !== ".git"),
    },
  }
  report.passed = true
  report.dom = await evaluate("document.body.innerText")
  await finish()
}
void app.whenReady().then(run).catch(finish)
setTimeout(() => void finish(new Error("window harness deadline")), 180_000).unref()
