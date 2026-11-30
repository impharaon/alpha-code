import { afterEach, describe, expect, mock, test } from "bun:test"
import { mockElectron } from "../../test-component/electron-mock"

// #1850:打包态的可信渲染页只有 oc://renderer —— 环境里的 ELECTRON_RENDERER_URL 既不被加载,也不进导航判定。
// 走真模块的 createRecoveryWindow / loadRecoveryWindow:导航守卫与加载地址都是生产代码,假的只有 BrowserWindow。
let packaged = false
let protocolHandler: ((request: Request) => Promise<Response>) | undefined
const windows: FakeWindow[] = []

class FakeWebContents {
  handlers = new Map<string, (...args: unknown[]) => void>()
  on(event: string, handler: (...args: unknown[]) => void) {
    this.handlers.set(event, handler)
    return this
  }
  setWindowOpenHandler() {}
}
class FakeWindow {
  webContents = new FakeWebContents()
  loaded: string[] = []
  constructor() {
    windows.push(this)
  }
  loadURL(url: string) {
    this.loaded.push(url)
    return Promise.resolve()
  }
  once() {}
  show() {}
  static getAllWindows() {
    return windows
  }
}

mockElectron(() => ({
  app: {
    get isPackaged() {
      return packaged
    },
    getPath: () => "/nonexistent",
    relaunch: () => {},
    exit: () => {},
  },
  BrowserWindow: FakeWindow,
  protocol: {
    registerSchemesAsPrivileged: () => {},
    isProtocolHandled: () => protocolHandler !== undefined,
    handle: (_scheme: string, handler: (request: Request) => Promise<Response>) => (protocolHandler = handler),
  },
  nativeTheme: { shouldUseDarkColors: false, on: () => {} },
  nativeImage: { createFromPath: () => ({}) },
  net: { fetch: async () => new Response("<html></html>", { status: 200 }) },
  dialog: {},
  shell: {},
}))
mock.module("./logging", () => ({ write: () => {}, exportDebugLogs: async () => "", getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }) }))
mock.module("./store", () => ({ getStore: () => ({ get: () => undefined, set: () => {} }) }))

const { createRecoveryWindow, loadRecoveryWindow, registerRendererProtocol } = await import("./windows")
// a packaged app reads its icons from Resources; bun has no resourcesPath
;(process as { resourcesPath?: string }).resourcesPath ??= "/nonexistent/Resources"

const devOrigin = "http://127.0.0.1:9999"
const navigate = (win: FakeWindow, url: string) => {
  let prevented = false
  win.webContents.handlers.get("will-navigate")!({ preventDefault: () => (prevented = true) }, url)
  return prevented
}

describe("renderer origin trust (#1850)", () => {
  const saved = process.env.ELECTRON_RENDERER_URL
  afterEach(() => {
    if (saved === undefined) delete process.env.ELECTRON_RENDERER_URL
    else process.env.ELECTRON_RENDERER_URL = saved
    packaged = false
  })

  test("packaged: ELECTRON_RENDERER_URL is neither loaded nor trusted for navigation", () => {
    packaged = true
    process.env.ELECTRON_RENDERER_URL = devOrigin
    const win = createRecoveryWindow(() => {}) as unknown as FakeWindow
    loadRecoveryWindow(win as never)
    expect(win.loaded).toEqual(["oc://renderer/recovery.html"])
    expect(navigate(win, `${devOrigin}/index.html`)).toBe(true)
    expect(navigate(win, "oc://renderer/index.html")).toBe(false)
  })

  test("development: the same variable is the renderer origin (control)", () => {
    process.env.ELECTRON_RENDERER_URL = devOrigin
    const win = createRecoveryWindow(() => {}) as unknown as FakeWindow
    loadRecoveryWindow(win as never)
    expect(win.loaded).toEqual([`${devOrigin}/recovery.html`])
    expect(navigate(win, `${devOrigin}/index.html`)).toBe(false)
    expect(navigate(win, "http://127.0.0.1:1/evil.html")).toBe(true)
  })
})

// #1850:打包态的 CSP 没有环境逃生门。走真的 oc:// 协议处理器(文档响应注入 CSP 的那条路)。
test.skipIf(process.platform !== "darwin" && process.platform !== "win32")("packaged: CODEPUPPY_CSP_DISABLE=1 does not remove the renderer CSP", async () => {
  const saved = process.env.CODEPUPPY_CSP_DISABLE
  try {
    packaged = true
    process.env.CODEPUPPY_CSP_DISABLE = "1"
    registerRendererProtocol()
    const response = await protocolHandler!(new Request("oc://renderer/index.html"))
    expect(response.headers.get("Content-Security-Policy")).toBeTruthy()
  } finally {
    if (saved === undefined) delete process.env.CODEPUPPY_CSP_DISABLE
    else process.env.CODEPUPPY_CSP_DISABLE = saved
    packaged = false
  }
})
