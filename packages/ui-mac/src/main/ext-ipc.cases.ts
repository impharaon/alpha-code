import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { afterEach, beforeEach, describe, expect, mock, spyOn, test } from "bun:test"
import { EventEmitter } from "node:events"
import { mkdirSync, mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { mockElectron } from "../../test-component/electron-mock"

// The production registerExtIpcHandlers; Electron's ipcMain / dialog are doubles that record.
const handlers = new Map<string, (...args: unknown[]) => unknown>()
const dialogCalls: unknown[] = []
const appEvents = new EventEmitter()
let userDataPath = ""
mockElectron(() => ({
  app: {
    isPackaged: false,
    on: appEvents.on.bind(appEvents),
    off: appEvents.off.bind(appEvents),
    getPath: (name: string) => (name === "userData" ? userDataPath : join(userDataPath, name)),
    getVersion: () => "0.0.0-test",
  },
  BrowserWindow: class {
    static fromWebContents() {
      return undefined
    }
  },
  dialog: {
    showOpenDialog: async (options: unknown) => {
      dialogCalls.push(options)
      return { canceled: true, filePaths: [] }
    },
  },
  ipcMain: { handle: (channel: string, handler: (...args: unknown[]) => unknown) => handlers.set(channel, handler), on: () => {} },
  protocol: { registerSchemesAsPrivileged: () => {}, handle: () => {} },
}))
mock.module("./logging", () => ({
  getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }),
  write: () => {},
  rotateServerLogs: () => {},
  exportDebugLogs: async () => undefined,
  tail: () => "",
  serverLogRoots: () => [],
  initLogging: () => {},
  initCrashReporter: () => {},
  startNetLog: async () => {},
}))

const { registerExtIpcHandlers } = await import("./ext-ipc")
const { initCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } = await import("../../../ext/host/main/codepuppy-environment")

describe("plugin folder picker — CODEPUPPY_OPEN_DIR (#1850)", () => {
  let ledger: ReturnType<typeof packageStoreFixture> | undefined
  const saved = { open: process.env.CODEPUPPY_OPEN_DIR, global: process.env.CODEPUPPY_GLOBAL_DIR }
  beforeEach(() => {
    userDataPath = mkdtempSync(join(tmpdir(), "ext-ipc-"))
    delete process.env.CODEPUPPY_GLOBAL_DIR
    __resetCodePuppyEnvironmentForTests()
  })
  afterEach(async () => {
    await ledger?.close()
    for (const [name, value] of [["CODEPUPPY_OPEN_DIR", saved.open], ["CODEPUPPY_GLOBAL_DIR", saved.global]] as const) {
      if (value === undefined) delete process.env[name]
      else process.env[name] = value
    }
    __resetCodePuppyEnvironmentForTests()
    handlers.clear()
    dialogCalls.length = 0
    rmSync(userDataPath, { recursive: true, force: true })
  })

  const pickFolder = async (packaged: boolean) => {
    initCodePuppyEnvironment({ userDataPath, isPackaged: packaged, channel: "dev", appDataDir: userDataPath })
    ledger = packageStoreFixture(userDataPath)
    registerExtIpcHandlers(userDataPath, "dev", async () => { throw new Error("no engine in this unit") }, join(userDataPath, "home"), undefined, async () => undefined)
    const folder = join(userDataPath, "planted")
    mkdirSync(folder)
    process.env.CODEPUPPY_OPEN_DIR = folder
    return handlers.get("ext-prepare-plugin-source")!({ sender: { id: 1 } }, { kind: "folder" }) as Promise<{ ok: boolean; canceled?: boolean }>
  }

  test("packaged: the variable is ignored, the folder comes only from the system dialog", async () => {
    expect(await pickFolder(true)).toMatchObject({ ok: false, canceled: true })
    expect(dialogCalls).toHaveLength(1)
  })

  // #1994 R1 #4:每个 `extensions-*` 通道只认产品窗口的主框架;子框架、别的窗口、没接产品窗口判据时一律拒。
  test("#1994 extensions-* handlers reject a subframe, a non-product window and an unwired product check", async () => {
    initCodePuppyEnvironment({ userDataPath, isPackaged: false, channel: "dev", appDataDir: userDataPath })
    ledger = packageStoreFixture(userDataPath)
    registerExtIpcHandlers(userDataPath, "dev", async () => { throw new Error("no engine in this unit") }, join(userDataPath, "home"), undefined, async () => undefined, undefined, undefined, (id) => id === 1)
    const channels = [...handlers.keys()].filter((channel) => channel.startsWith("extensions-"))
    expect(channels.length).toBeGreaterThanOrEqual(10)
    const main = {}
    const product = { sender: { id: 1, mainFrame: main }, senderFrame: main }
    const subframe = { sender: { id: 1, mainFrame: main }, senderFrame: {} }
    const otherWindow = { sender: { id: 2, mainFrame: main }, senderFrame: main }
    for (const channel of channels) {
      await expect(Promise.resolve(handlers.get(channel)!(subframe, {}))).rejects.toThrow("untrusted sender")
      await expect(Promise.resolve(handlers.get(channel)!(otherWindow, {}))).rejects.toThrow("untrusted sender")
    }
    expect(await handlers.get("extensions-status")!(product)).toEqual([])
    handlers.clear()
    registerExtIpcHandlers(userDataPath, "dev", async () => { throw new Error("no engine in this unit") }, join(userDataPath, "home"), undefined, async () => undefined)
    await expect(Promise.resolve(handlers.get("extensions-status")!(product))).rejects.toThrow("untrusted sender")
  })

  // Integration layer: real ledger + IPC identity decoding; convergence is the engine boundary.
  test("reconnect targets only the clicked connector in the requested package scope", async () => {
    initCodePuppyEnvironment({ userDataPath, isPackaged: false, channel: "dev", appDataDir: userDataPath })
    ledger = packageStoreFixture(userDataPath)
    const { seedInstalledPackage } = await import("../../test-component/package-store-fixture")
    const { installedPackages, packageView } = await import("./packages-store/queries")
    const { installPackage } = await import("./packages-store/packages")
    await seedInstalledPackage({ id: "package:two-connectors", kind: "mcp", name: "alpha" }, userDataPath)
    const pkg = installedPackages()[0]!
    const first = pkg.manifest.entries[0]!
    await installPackage(ledger.store, userDataPath, { manifest: { ...pkg.manifest, entries: [first, { ...first, id: "mcp:beta", sourceName: "beta" }] }, scope: "global", readFile: async file => Bun.file(join(pkg.root, file)).bytes() })
    const convergence = await import("./package-mcp-activation")
    const calls: { names: readonly string[]; directory?: string; restart?: boolean }[] = []
    // C2 / AC-12: the convergence reports beta's own observation and a same-named connector of another scope; only beta's counts.
    const spy = spyOn(convergence, "createManagedMcpConvergence").mockImplementation(() => async (names, directory, options) => {
      calls.push({ names, directory, restart: options?.restart })
      return names.flatMap(name => [
        { directory: userDataPath, name, status: "failed", detail: "[codepuppy:spawn_failed] exited 1", owner: { packageId: pkg.manifest.id, scopeKey: "", componentId: "mcp:beta" } },
        { directory: join(userDataPath, "project"), name, status: "connected", owner: { packageId: pkg.manifest.id, scopeKey: "other-scope", componentId: "mcp:beta" } },
      ])
    })
    try {
      registerExtIpcHandlers(userDataPath, "dev", async () => { throw Error("no engine in this unit") }, join(userDataPath, "home"), undefined, async () => undefined, undefined, undefined, id => id === 1)
      const main = {}
      const event = { sender: { id: 1, mainFrame: main }, senderFrame: main }
      const graph = packageView().packageGraphs.find(item => item.packageId === pkg.manifest.id)!
      const target = graph.children.find(item => item.componentId === "mcp:beta")!
      const result = await handlers.get("extensions-reconnect")!(event, { packageId: graph.packageId, scopeKey: "", componentId: target.componentId })
      expect(calls).toEqual([{ names: [target.name], directory: undefined, restart: true }])
      expect(result).toMatchObject({ ok: true, attempts: [{ componentId: "mcp:beta", outcome: "failed", reason: "[codepuppy:spawn_failed] exited 1" }] })
      expect(await handlers.get("extensions-reconnect")!(event, { packageId: graph.packageId, scopeKey: "", componentId: "missing" })).toMatchObject({ ok: false, code: "not_found" })
      expect(calls).toHaveLength(1)
    } finally { spy.mockRestore() }
  })

  test("hub view returns local facts while remote catalog refresh is still pending", async () => {
    initCodePuppyEnvironment({ userDataPath, isPackaged: false, channel: "dev", appDataDir: userDataPath })
    ledger = packageStoreFixture(userDataPath)
    const remote = await import("./remote-catalog")
    let release!: (value: import("./remote-catalog").RemoteCatalogResult) => void
    let reads = 0
    const loadLocal = remote.readLocalCatalog
    const localEntered = Promise.withResolvers<void>()
    const localReady = Promise.withResolvers<Awaited<ReturnType<typeof remote.readLocalCatalog>>>()
    const local = spyOn(remote, "readLocalCatalog").mockImplementation(() => { localEntered.resolve(); return localReady.promise })
    const refresh = spyOn(remote, "refreshRemoteCatalog").mockImplementation(() => {
      reads++
      return new Promise(resolve => { release = resolve })
    })
    try {
      registerExtIpcHandlers(userDataPath, "dev", async () => { throw new Error("no engine in this unit") }, join(userDataPath, "home"), undefined, async () => undefined)
      let painted = false
      const paint = Promise.resolve(handlers.get("ext-hub-view")!({ sender: { id: 1 } })).then(result => { painted = true; return result })
      await localEntered.promise
      expect(painted).toBe(false)
      expect(local).toHaveBeenCalledTimes(1)
      localReady.resolve(await loadLocal(userDataPath, "stable"))
      const result = await paint
      expect(result).toMatchObject({ rows: expect.any(Array) })
      expect(reads).toBe(1)
    } finally {
      release?.({ source: "none", error: "offline", reasonClass: "availability" })
      refresh.mockRestore()
      local.mockRestore()
    }
  })

  test("development: the variable short-circuits the dialog (control)", async () => {
    const result = await pickFolder(false)
    expect(result.canceled).toBeUndefined()
    expect(dialogCalls).toHaveLength(0)
  })
})
