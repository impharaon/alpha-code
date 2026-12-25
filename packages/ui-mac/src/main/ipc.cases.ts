import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterEach, describe, expect, mock, test } from "bun:test"
import { EventEmitter } from "node:events"
import { mockElectron } from "../../test-component/electron-mock"
import { FILE_VIEWER_IMAGE_MAX_BYTES } from "../shared/file-viewer"

// The production registerIpcHandlers; only Electron's dialog / ipcMain and the windows module are doubles.
let packaged = false
const handlers = new Map<string, (...args: unknown[]) => unknown>()
const dialogCalls: unknown[] = []
const appEvents = new EventEmitter()
// A real repository PNG; Electron itself is the native boundary in this IPC integration test.
const imageBytes = readFileSync(join(import.meta.dir, "../../../../codepuppy-desktop/apps/desktop/icons/dev/32x32.png"))
const copiedImages: unknown[] = []
let savePath: string | undefined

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
  clipboard: { writeImage: (image: unknown) => copiedImages.push(image) },
  nativeImage: { createFromBuffer: (png: Buffer) => ({ isEmpty: () => false, png }) },
  dialog: {
    showSaveDialog: async () => ({ canceled: !savePath, filePath: savePath }),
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
mock.module("./windows", () => ({ createMainWindow: () => {}, getPinchZoomEnabled: () => false, setPinchZoomEnabled: () => {}, setTitlebar: () => {}, updateTitlebar: () => {}, updateZoom: () => {} }))
mock.module("./logging", () => ({ getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }), write: () => {} }))
const openedStores: string[] = []
mock.module("./store", () => ({
  getStore: (name: string) => {
    openedStores.push(name)
    return { store: { k: "v" }, get: () => "v", set: () => {}, delete: () => {}, clear: () => {} }
  },
}))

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

// #1857:六个通用 store 通道都只开 renderer 自己的 store;main 的文件在 getStore 之前就被拒。
describe("generic store IPC — store names (#1857)", () => {
  afterEach(() => {
    openedStores.length = 0
  })
  const calls: Array<[string, (name: string) => unknown[]]> = [
    ["store-get", (name) => [name, "k"]],
    ["store-set", (name) => [name, "k", "v"]],
    ["store-delete", (name) => [name, "k"]],
    ["store-clear", (name) => [name]],
    ["store-keys", (name) => [name]],
    ["store-length", (name) => [name]],
  ]

  test("main-owned files are refused on every channel before a store is opened", async () => {
    for (const [channel, args] of calls)
      for (const name of ["codepuppy-endpoints.json", "catalog-channel-state.json", "codepuppy-auth.json", "opencode.updater"])
        await expect(Promise.resolve().then(() => invoke(channel, ...args(name)))).rejects.toThrow(/generic renderer store name/)
    expect(openedStores).toEqual([])
  })

  test("the renderer's own static and dynamic stores still open on every channel", async () => {
    for (const [channel, args] of calls)
      for (const name of ["opencode.global.dat", "opencode.workspace.abc.0123abcd.dat", "opencode.draft.d-1.42.dat"]) await invoke(channel, ...args(name))
    expect(openedStores).toHaveLength(calls.length * 3)
  })
})

test("image IPC copies native PNG data and saves the same image through the native dialog", async () => {
  expect(await invoke("image-action", "copy", new Uint8Array(imageBytes), "图片.png")).toBe(true)
  expect(copiedImages).toEqual([expect.objectContaining({ png: imageBytes })])
  const scratch = mkdtempSync(join(tmpdir(), "preview-image-"))
  try {
    savePath = join(scratch, "保存.png")
    expect(await invoke("image-action", "save", imageBytes, "图片.png")).toBe(true)
    expect(readFileSync(savePath)).toEqual(imageBytes)
    // Typed-array views must not include bytes outside their view.
    const padded = Buffer.concat([Buffer.from([0]), imageBytes, Buffer.from([0])])
    expect(await invoke("image-action", "save", new Uint8Array(padded.buffer, padded.byteOffset + 1, imageBytes.length), "图片.png")).toBe(true)
    expect(readFileSync(savePath)).toEqual(imageBytes)
    savePath = undefined
    expect(await invoke("image-action", "save", imageBytes, "图片.png")).toBe(true)
    const oversized = new Uint8Array(FILE_VIEWER_IMAGE_MAX_BYTES + 1)
    oversized.set(imageBytes.subarray(0, 8))
    for (const png of ["file:///private/image.png", "data:image/png;base64," + imageBytes.toString("base64"), null, [...imageBytes], new Uint8Array(), imageBytes.subarray(0, 7), new Uint8Array(8), oversized])
      expect(await invoke("image-action", "copy", png, "图片")).toBe(false)
    expect(await invoke("image-action", "open", imageBytes, "图片")).toBe(false)
    expect(copiedImages).toHaveLength(1)
  } finally { savePath = undefined; rmSync(scratch, { recursive: true, force: true }) }
})
