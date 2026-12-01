import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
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
const { initCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } = await import("./codepuppy-environment")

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

  test("development: the variable short-circuits the dialog (control)", async () => {
    const result = await pickFolder(false)
    expect(result.canceled).toBeUndefined()
    expect(dialogCalls).toHaveLength(0)
  })
})
