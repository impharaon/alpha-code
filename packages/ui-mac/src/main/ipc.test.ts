import { afterEach, describe, expect, mock, test } from "bun:test"
import { EventEmitter } from "node:events"
import { mockElectron } from "../../test-component/electron-mock"

// The production registerIpcHandlers; only Electron's dialog / ipcMain and the windows module are doubles.
let packaged = false
const handlers = new Map<string, (...args: unknown[]) => unknown>()
const dialogCalls: unknown[] = []
const appEvents = new EventEmitter()

mockElectron(() => ({
  app: {
    get isPackaged() {
      return packaged
    },
    getPath: () => "/nonexistent",
    getVersion: () => "0.0.0-test",
    on: appEvents.on.bind(appEvents),
    once: appEvents.once.bind(appEvents),
    off: appEvents.off.bind(appEvents),
  },
  ipcMain: { handle: (channel: string, handler: (...args: unknown[]) => unknown) => handlers.set(channel, handler), on: () => {} },
  dialog: {
    showOpenDialog: async (options: unknown) => {
      dialogCalls.push(options)
      return { canceled: true, filePaths: [] }
    },
  },
  BrowserWindow: class {
    static getAllWindows() {
      return []
    }
  },
}))
mock.module("./windows", () => ({ createMainWindow: () => {}, getPinchZoomEnabled: () => false, setPinchZoomEnabled: () => {}, setTitlebar: () => {}, updateTitlebar: () => {} }))
mock.module("./logging", () => ({ getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }), write: () => {} }))

const { registerIpcHandlers } = await import("./ipc")
const opened: string[] = []
registerIpcHandlers({
  fenceWorkspaces: {
    userOpened: { register: ({ directory }: { directory: string }) => (opened.push(directory), { eligible: false }) },
    noteRendererStoreSet: () => {},
    noteRendererStoreDelete: () => {},
    noteRendererStoreClear: () => {},
  },
  grantWorkspaceWrite: async () => {},
} as unknown as Parameters<typeof registerIpcHandlers>[0])
const invoke = (channel: string, ...args: unknown[]) => handlers.get(channel)!({ sender: { id: 1 } }, ...args)

describe("open-directory-picker — CODEPUPPY_OPEN_DIR (#1850)", () => {
  const saved = process.env.CODEPUPPY_OPEN_DIR
  afterEach(() => {
    if (saved === undefined) delete process.env.CODEPUPPY_OPEN_DIR
    else process.env.CODEPUPPY_OPEN_DIR = saved
    packaged = false
    dialogCalls.length = 0
    opened.length = 0
  })

  test("packaged: the variable is ignored, the user picks in the system dialog", async () => {
    packaged = true
    process.env.CODEPUPPY_OPEN_DIR = "/tmp/x"
    expect(await invoke("open-directory-picker", { defaultPath: "/tmp" })).toBeNull()
    expect(dialogCalls).toHaveLength(1)
    expect(opened).toEqual([])
  })

  test("development: the variable short-circuits the dialog (control)", async () => {
    process.env.CODEPUPPY_OPEN_DIR = "/tmp/x"
    expect(await invoke("open-directory-picker", { defaultPath: "/tmp" })).toBe("/tmp/x")
    expect(dialogCalls).toHaveLength(0)
    expect(opened).toEqual(["/tmp/x"])
  })
})
