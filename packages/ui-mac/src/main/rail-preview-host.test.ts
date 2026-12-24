// REQ-108(#244)—— 右栏 html/pdf 叠放载体(rail-preview-host)单测。
// AC3 契约:与既有隔离 HTML host 同一 deny 组(权限三面全拒 / will-download 拦截 /
// webRequest 零外网 / 导航面全拒 / 无 preload / 一次性 token),只有画布(WebContentsView
// 叠放 + bounds)与内容来源(workspace 守卫)不同。PDF 专属:plugins 只开本 view、
// #toolbar=0 装载、Cmd+P / Cmd+S 拦截、根文档以外一律 403。

import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, mock, test } from "bun:test"
import * as crypto from "node:crypto"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { mockElectron } from "../../test-component/electron-mock"

// ---- electron 打桩(捕获式 fake;须在 import 被测模块之前)----

class FakeSession {
  partition: string
  beforeRequestHandler: ((details: { url: string }, cb: (r: { cancel: boolean }) => void) => void) | null = null
  listeners = new Map<string, Array<(...args: unknown[]) => void>>()
  clearCalls = 0
  protocolHandlers = new Map<string, (request: Request) => Response | Promise<Response>>()
  unhandled: string[] = []
  permissionRequestHandler: unknown
  permissionCheckHandler: unknown
  devicePermissionHandler: unknown
  protocol = {
    handle: (scheme: string, h: (request: Request) => Response | Promise<Response>) => {
      this.protocolHandlers.set(scheme, h)
    },
    unhandle: (scheme: string) => {
      this.protocolHandlers.delete(scheme)
      this.unhandled.push(scheme)
    },
  }
  webRequest = {
    onBeforeRequest: (h: (details: { url: string }, cb: (r: { cancel: boolean }) => void) => void) => {
      this.beforeRequestHandler = h
    },
  }
  constructor(partition: string) {
    this.partition = partition
  }
  setPermissionRequestHandler(h: unknown) {
    this.permissionRequestHandler = h
  }
  setPermissionCheckHandler(h: unknown) {
    this.permissionCheckHandler = h
  }
  setDevicePermissionHandler(h: unknown) {
    this.devicePermissionHandler = h
  }
  on(event: string, h: (...args: unknown[]) => void) {
    const list = this.listeners.get(event) ?? []
    list.push(h)
    this.listeners.set(event, list)
  }
  emit(event: string, ...args: unknown[]) {
    for (const h of this.listeners.get(event) ?? []) h(...args)
  }
  clearStorageData() {
    this.clearCalls++
    return Promise.resolve()
  }
}

class FakeViewWebContents {
  handlers = new Map<string, Array<(...args: unknown[]) => void>>()
  windowOpenHandler: (() => { action: string }) | null = null
  loadedUrls: string[] = []
  closed = false
  focusCalls = 0
  focus() {
    this.focusCalls++
  }
  on(event: string, h: (...args: unknown[]) => void) {
    const list = this.handlers.get(event) ?? []
    list.push(h)
    this.handlers.set(event, list)
  }
  emit(event: string, ...args: unknown[]) {
    for (const h of this.handlers.get(event) ?? []) h(...args)
  }
  setWindowOpenHandler(h: () => { action: string }) {
    this.windowOpenHandler = h
  }
  loadURL(url: string) {
    this.loadedUrls.push(url)
    return Promise.resolve()
  }
  /** #1936:main 在 did-finish-load 之后 await 宿主页的 settled Promise 一次;用例决定它何时、以何兑现。 */
  scripts: Array<[string, boolean | undefined]> = []
  settled: Promise<unknown> = new Promise(() => {})
  /** #1926:Office 宿主页 `__codepuppyOfficeZoom` 的回答(false = 宿主页还没挂上它)。 */
  officeZoomAnswer: unknown = true
  executeJavaScript(code: string, userGesture?: boolean) {
    this.scripts.push([code, userGesture])
    if (code.includes("__codepuppyOfficeZoom")) return Promise.resolve(this.officeZoomAnswer)
    return this.settled
  }
  /** #1926:页面缩放因子(main 经 setZoomFactor 写)。 */
  zoomFactors: number[] = []
  setZoomFactor(factor: number) {
    this.zoomFactors.push(factor)
  }
  /** #1926:Chromium 内置 PDF 阅读器的扩展 frame;null = 阅读器还没挂上。 */
  viewerFrame: FakeFrame | null = null
  get mainFrame() {
    return { url: this.loadedUrls[0] ?? "", framesInSubtree: [{ url: this.loadedUrls[0] ?? "" }, ...(this.viewerFrame ? [this.viewerFrame] : [])] }
  }
  isDestroyed() {
    return this.closed
  }
  close() {
    this.closed = true
  }
}

class FakeFrame {
  scripts: string[] = []
  constructor(
    public url: string,
    public answer: unknown,
  ) {}
  executeJavaScript(code: string) {
    this.scripts.push(code)
    return Promise.resolve(this.answer)
  }
}

class FakeWebContentsView {
  static instances: FakeWebContentsView[] = []
  opts: { webPreferences: Record<string, unknown> }
  webContents = new FakeViewWebContents()
  bounds: unknown = null
  visible: boolean | null = null
  constructor(opts: { webPreferences: Record<string, unknown> }) {
    this.opts = opts
    FakeWebContentsView.instances.push(this)
  }
  setBounds(b: unknown) {
    this.bounds = b
  }
  setVisible(v: boolean) {
    this.visible = v
  }
}

class FakeSender {
  static nextId = 1
  id = FakeSender.nextId++
  destroyed = false
  focusCalls = 0
  focus() {
    this.focusCalls++
  }
  sent: Array<[string, unknown]> = []
  onceHandlers = new Map<string, Array<() => void>>()
  isDestroyed() {
    return this.destroyed
  }
  send(channel: string, payload: unknown) {
    this.sent.push([channel, payload])
  }
  once(event: string, h: () => void) {
    const list = this.onceHandlers.get(event) ?? []
    list.push(h)
    this.onceHandlers.set(event, list)
  }
  removeListener() {}
}

class FakeWindow {
  destroyed = false
  zoom = 1
  webContents = { getZoomFactor: () => this.zoom }
  children: FakeWebContentsView[] = []
  removed: FakeWebContentsView[] = []
  onceHandlers = new Map<string, Array<() => void>>()
  contentView = {
    addChildView: (v: FakeWebContentsView) => this.children.push(v),
    removeChildView: (v: FakeWebContentsView) => this.removed.push(v),
  }
  isDestroyed() {
    return this.destroyed
  }
  once(event: string, h: () => void) {
    const list = this.onceHandlers.get(event) ?? []
    list.push(h)
    this.onceHandlers.set(event, list)
  }
  removeListener() {}
}

const appState = { packaged: true }
const sessions: FakeSession[] = []
const windowsBySender = new Map<unknown, FakeWindow>()
const ipcHandlers = new Map<string, (...args: unknown[]) => unknown>()
const logLines: string[] = []

const fakeElectron = {
  app: {
    get isPackaged() {
      return appState.packaged
    },
    // 生产用 app.getAppPath() 当锚点(见 officePreviewDir 的注释:__dirname 会随 rollup
    // 拆不拆 chunk 漂移,而漂了只表现为运行时静默 404)。fake 指向 ui-mac 包根,与真实同形。
    getAppPath: () => path.join(import.meta.dir, "..", ".."),
    getPath: (_name: string) => path.join(os.tmpdir(), "codepuppy-rail-preview-test-userdata"),
  },
  session: {
    fromPartition: (partition: string) => {
      const ses = new FakeSession(partition)
      sessions.push(ses)
      return ses
    },
  },
  ipcMain: {
    handle: (channel: string, handler: (...args: unknown[]) => unknown) => {
      ipcHandlers.set(channel, handler)
    },
  },
  WebContentsView: FakeWebContentsView,
  BrowserWindow: {
    fromWebContents: (sender: unknown) => windowsBySender.get(sender) ?? null,
  },
}

mockElectron(() => fakeElectron)
mock.module("./logging", () => ({
  write: (name: string, message: string, extra?: Record<string, unknown>, level?: string) => {
    logLines.push(JSON.stringify([name, message, extra ?? {}, level ?? "info"]))
  },
  getLogger: () => undefined,
  rotateServerLogs: () => {},
}))

const {
  closeAllRailPreviews,
  closeRailPreview,
  configureRailPreviewHighFidelity,
  focusRailPreview,
  openRailPreviewHighFidelity,
  purgeRailPreviewJobs,
  railPreviewPlan,
  openRailPreview,
  openRailPreviewArtifact,
  railPreviewStatus,
  registerRailPreviewIpcHandlers,
  setRailPreviewBounds,
  setRailPreviewVisible,
  __setRailPreviewElectron,
  __setRailPreviewLogSink,
} = await import("./rail-preview-host")
const { HTML_PREVIEW_CSP, HTML_PREVIEW_SCHEME } = await import("../shared/html-preview")
const {
  OFFICE_PREVIEW_ASSETS,
  OFFICE_PREVIEW_CSP,
  OFFICE_PREVIEW_DOCUMENT_PATH,
  OFFICE_PREVIEW_HOST_PATH,
  OFFICE_PREVIEW_OUT_DIR,
} = await import("../shared/office-preview")
const { FILE_VIEWER_DOC_MAX_BYTES } = await import("../shared/file-viewer")
const { nativeViewCoordinator } = await import("./native-view-coordinator")
const { registerDownloadedArtifact } = await import("./artifact-service")
const { artifactIdFor } = await import("../shared/cloud-artifact-descriptor")
const { PROJECT_HIDDEN_DIR } = await import("../../../ext/host/shared/project-hidden-dir")

__setRailPreviewElectron(fakeElectron as never)
__setRailPreviewLogSink((name, message, extra, level) => {
  logLines.push(JSON.stringify([name, message, extra ?? {}, level ?? "info"]))
})

let root: string
let outside: string

beforeEach(() => {
  root = fs.mkdtempSync(path.join(os.tmpdir(), "rp-root-"))
  outside = fs.mkdtempSync(path.join(os.tmpdir(), "rp-out-"))
  sessions.length = 0
  FakeWebContentsView.instances.length = 0
  logLines.length = 0
})

afterEach(() => {
  closeAllRailPreviews()
  fs.rmSync(root, { recursive: true, force: true })
  fs.rmSync(outside, { recursive: true, force: true })
})

const write = (rel: string, content: string | Buffer) => {
  const abs = path.join(root, rel)
  fs.mkdirSync(path.dirname(abs), { recursive: true })
  fs.writeFileSync(abs, content)
  return abs
}

const BOUNDS = { x: 700, y: 120, width: 380, height: 500 }

function attach() {
  const sender = new FakeSender()
  const win = new FakeWindow()
  windowsBySender.set(sender, win)
  return { sender, win }
}

function tokenOf(view: FakeWebContentsView): string {
  const url = new URL(view.webContents.loadedUrls[0]!)
  return url.hostname
}

async function serve(ses: FakeSession, url: string, init?: RequestInit): Promise<Response> {
  const handler = ses.protocolHandlers.get(HTML_PREVIEW_SCHEME)!
  return await handler(new Request(url, init))
}

describe("open guards (AC4 通道复用:守卫全过才建 view)", () => {
  test("missing / symlink / directory / traversal / oversize are refused with enum codes", () => {
    const { sender } = attach()
    write("real.html", "<html></html>")
    fs.symlinkSync(path.join(root, "real.html"), path.join(root, "link.html"))
    fs.mkdirSync(path.join(root, "dir.html"))
    fs.writeFileSync(path.join(root, "big.pdf"), Buffer.alloc(FILE_VIEWER_DOC_MAX_BYTES + 1))
    expect(openRailPreview(sender as never, root, "missing.html", "html", BOUNDS)).toEqual({
      ok: false,
      code: "not-found",
    })
    expect(openRailPreview(sender as never, root, "link.html", "html", BOUNDS)).toEqual({ ok: false, code: "symlink" })
    expect(openRailPreview(sender as never, root, "dir.html", "html", BOUNDS)).toEqual({ ok: false, code: "not-a-file" })
    expect(openRailPreview(sender as never, root, "../x.html", "html", BOUNDS)).toEqual({
      ok: false,
      code: "invalid-path",
    })
    expect(openRailPreview(sender as never, root, "big.pdf", "pdf", BOUNDS)).toEqual({ ok: false, code: "too-large" })
    expect(FakeWebContentsView.instances).toHaveLength(0)
  })

  test("a sender without a browser window cannot open a preview", () => {
    const orphan = new FakeSender()
    write("a.html", "<html></html>")
    expect(openRailPreview(orphan as never, root, "a.html", "html", BOUNDS)).toEqual({ ok: false, code: "read-failed" })
  })
})

describe("view creation & lifecycle", () => {
  test("pdf: plugins only on this view, #toolbar=0 fragment, sandboxed, no preload, attached hidden until placed", () => {
    const { sender, win } = attach()
    write("doc.pdf", "%PDF-1.4 fake")
    const result = openRailPreview(sender as never, root, "doc.pdf", "pdf", {
      x: 700.6,
      y: -3,
      width: 380.2,
      height: 500.9,
    })
    expect(result.ok).toBe(true)
    const view = FakeWebContentsView.instances[0]!
    expect(view.opts.webPreferences.plugins).toBe(true)
    expect(view.opts.webPreferences.sandbox).toBe(true)
    expect(view.opts.webPreferences.contextIsolation).toBe(true)
    expect(view.opts.webPreferences.nodeIntegration).toBe(false)
    expect(view.opts.webPreferences.webviewTag).toBe(false)
    expect("preload" in view.opts.webPreferences).toBe(false)
    // #1227:`persist:` 不是风格选择 —— Chromium 的 PDF viewer 是内建扩展,扩展在
    // off-the-record(无 persist: 的内存)profile 里不装载,症状是**看起来正常的黑屏**:
    // mime handler 仍挂上 chrome-extension://…/index.html,真正渲染页面的 plugin OOPIF
    // 永远建不出来。真 Chromium 实测见 docs/architecture/2026-09-03-electron-pdf-viewer-session.md。
    expect(String(view.opts.webPreferences.partition)).toStartWith("persist:codepuppy-rail-preview-")
    expect(win.children).toEqual([view])
    // design §4.3:新视图先隐藏,显隐与坐标只由协调器按放置决定。
    expect({ visible: view.visible, bounds: view.bounds }).toEqual({ visible: false, bounds: { x: 0, y: 0, width: 0, height: 0 } })
    const url = view.webContents.loadedUrls[0]!
    expect(url.startsWith(`${HTML_PREVIEW_SCHEME}://`)).toBe(true)
    // #1926(DESIGN-v033-shell-layout-a11y §4.6):适合宽度 —— 内置阅读器随视图改宽重新适配,缩栏不再裁切。
    expect(url.endsWith("/doc.pdf#toolbar=0&view=FitH")).toBe(true)
  })

  test("the coordinator's placement shows it at CSS bounds × zoom; a mode switch hides it again", () => {
    const { sender, win } = attach()
    write("a.html", "<html></html>")
    const result = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    if (!result.ok) throw new Error("open failed")
    const view = FakeWebContentsView.instances[0]!
    win.zoom = 1.25
    const placement = { mode: "chat", host: "railPreview", targetId: result.previewId, modalOccluded: false, cssBounds: BOUNDS }
    expect(nativeViewCoordinator.place(win as never, placement)).toEqual({ ok: true })
    expect({ visible: view.visible, bounds: view.bounds }).toEqual({ visible: true, bounds: { x: 875, y: 150, width: 475, height: 625 } })
    nativeViewCoordinator.place(win as never, { ...placement, mode: "settings" })
    expect(view.visible).toBe(false)
  })

  test("html: plugins stay off and the url carries no fragment", () => {
    const { sender } = attach()
    write("page.html", "<html><body>hi</body></html>")
    const result = openRailPreview(sender as never, root, "page.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    const view = FakeWebContentsView.instances[0]!
    expect(view.opts.webPreferences.plugins).toBe(false)
    expect(view.webContents.loadedUrls[0]!.includes("#")).toBe(false)
  })

  test("second open from the same sender replaces the first (唯一 preview surface)", () => {
    const { sender, win } = attach()
    write("a.html", "<html></html>")
    write("b.pdf", "%PDF")
    const first = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    expect(first.ok).toBe(true)
    const second = openRailPreview(sender as never, root, "b.pdf", "pdf", BOUNDS)
    expect(second.ok).toBe(true)
    if (!first.ok || !second.ok) return
    expect(win.removed).toHaveLength(1)
    expect(sender.sent).toContainEqual(["rail-preview-closed", { previewId: first.previewId, reason: "replaced" }])
    expect(railPreviewStatus(first.previewId)).toEqual({ ok: false, reason: "unknown or closed preview" })
    expect(railPreviewStatus(second.previewId).ok).toBe(true)
  })

  test("close destroys everything: child view removed, protocol unhandled, storage cleared, token dead", async () => {
    const { sender, win } = attach()
    write("a.html", "<html></html>")
    const result = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    const ses = sessions[0]!
    const view = FakeWebContentsView.instances[0]!
    const token = tokenOf(view)
    expect(closeRailPreview(result.previewId)).toEqual({ ok: true })
    expect(win.removed).toEqual([view])
    expect(ses.unhandled).toEqual([HTML_PREVIEW_SCHEME])
    expect(ses.clearCalls).toBe(1)
    expect(view.webContents.closed).toBe(true)
    // handler 已随 close unhandle —— 该 token 的地址空间整个不存在了(比 404 更强)。
    expect(ses.protocolHandlers.size).toBe(0)
    expect(token.length).toBe(32)
    expect(sender.sent).toContainEqual(["rail-preview-closed", { previewId: result.previewId, reason: "closed" }])
    // 幂等。
    expect(closeRailPreview(result.previewId)).toEqual({ ok: false })
  })

  test("renderer crash closes the preview with reason crashed", () => {
    const { sender } = attach()
    write("a.html", "<html></html>")
    const result = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    FakeWebContentsView.instances[0]!.webContents.emit("render-process-gone", {}, { reason: "crashed" })
    expect(sender.sent).toContainEqual(["rail-preview-closed", { previewId: result.previewId, reason: "crashed" }])
  })

  test("setBounds re-sanitizes, setVisible flips, and both refuse closed previews", () => {
    const { sender } = attach()
    write("a.html", "<html></html>")
    const result = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    const view = FakeWebContentsView.instances[0]!
    expect(setRailPreviewBounds(result.previewId, { x: 1.4, y: 2.6, width: 100.5, height: 0 })).toEqual({ ok: true })
    expect(view.bounds).toEqual({ x: 1, y: 3, width: 101, height: 0 })
    expect(setRailPreviewBounds(result.previewId, { x: Number.NaN, y: 0, width: 1, height: 1 })).toEqual({ ok: false })
    expect(setRailPreviewVisible(result.previewId, false)).toEqual({ ok: true })
    expect(view.visible).toBe(false)
    closeRailPreview(result.previewId)
    expect(setRailPreviewBounds(result.previewId, BOUNDS)).toEqual({ ok: false })
    expect(setRailPreviewVisible(result.previewId, true)).toEqual({ ok: false })
  })
})

describe("session deny group (AC3:与既有隔离 host 同组,一条不放宽)", () => {
  test("permission handlers all deny, downloads are prevented and recorded", () => {
    const { sender } = attach()
    write("a.html", "<html></html>")
    const result = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    const ses = sessions[0]!
    let granted: boolean | undefined
    ;(ses.permissionRequestHandler as (wc: unknown, p: string, cb: (ok: boolean) => void) => void)(
      null,
      "media",
      (ok) => {
        granted = ok
      },
    )
    expect(granted).toBe(false)
    expect((ses.permissionCheckHandler as () => boolean)()).toBe(false)
    expect((ses.devicePermissionHandler as () => boolean)()).toBe(false)
    let prevented = false
    ses.emit("will-download", {
      preventDefault: () => {
        prevented = true
      },
    })
    expect(prevented).toBe(true)
    const status = railPreviewStatus(result.previewId)
    expect(status.ok && status.blockedPaths.includes("download")).toBe(true)
  })

  test("webRequest cancels everything except the preview scheme (packaged: devtools too); origin-only diagnostics", () => {
    const { sender } = attach()
    write("a.html", "<html></html>")
    const result = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    const ses = sessions[0]!
    const judge = (url: string) => {
      let cancelled: boolean | undefined
      ses.beforeRequestHandler!({ url }, (r) => {
        cancelled = r.cancel
      })
      return cancelled
    }
    expect(judge(`${HTML_PREVIEW_SCHEME}://whatever/x.png`)).toBe(false)
    expect(judge("https://evil.example/exfil?full=path")).toBe(true)
    expect(judge("devtools://devtools/bundled")).toBe(true)
    expect(judge("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html")).toBe(true)
    const status = railPreviewStatus(result.previewId)
    expect(status.ok && status.blockedPaths.includes("https://evil.example")).toBe(true)
    expect(status.ok && status.blockedPaths.some((p) => p.includes("full=path"))).toBe(false)
  })

  test("pdf carrier additionally allows the chrome pdf extension and blocks Cmd/Ctrl+P & +S", () => {
    const { sender } = attach()
    write("doc.pdf", "%PDF")
    const result = openRailPreview(sender as never, root, "doc.pdf", "pdf", BOUNDS)
    expect(result.ok).toBe(true)
    const ses = sessions[0]!
    let cancelled: boolean | undefined
    ses.beforeRequestHandler!({ url: "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html" }, (r) => {
      cancelled = r.cancel
    })
    expect(cancelled).toBe(false)
    const wc = FakeWebContentsView.instances[0]!.webContents
    const probe = (input: { meta?: boolean; control?: boolean; key: string }) => {
      let prevented = false
      wc.emit("before-input-event", { preventDefault: () => (prevented = true) }, input)
      return prevented
    }
    expect(probe({ meta: true, key: "p" })).toBe(true)
    expect(probe({ control: true, key: "s" })).toBe(true)
    expect(probe({ key: "p" })).toBe(false)
    expect(probe({ meta: true, key: "a" })).toBe(false)
  })

  // alpha-code#2000 11h / 执行反馈 AC-14:预览拿着键盘焦点时 ⌘K 等应用快捷键到不了窗口 renderer —— main 转给发起它的 renderer。
  describe("app shortcuts pressed inside the preview (#2000 11h)", () => {
    const open = (rel: string, kind: "html" | "pdf") => {
      const { sender } = attach()
      write(rel, kind === "pdf" ? "%PDF" : "<html></html>")
      const result = openRailPreview(sender as never, root, rel, kind, BOUNDS)
      expect(result.ok).toBe(true)
      if (!result.ok) throw new Error("open failed")
      const wc = FakeWebContentsView.instances[0]!.webContents
      const press = (input: Record<string, unknown>) => {
        let prevented = false
        wc.emit("before-input-event", { preventDefault: () => (prevented = true) }, { type: "keyDown", ...input })
        return prevented
      }
      const keys = () => sender.sent.filter(([channel]) => channel === "rail-preview-key").map(([, payload]) => payload)
      return { sender, previewId: result.previewId, press, keys, view: FakeWebContentsView.instances[0]! }
    }

    for (const kind of ["html", "pdf"] as const) {
      test(`${kind}: Cmd+K is delivered to the owning renderer with the physical key, and the page is not blocked`, () => {
        const { press, keys, previewId } = open(kind === "pdf" ? "doc.pdf" : "a.html", kind)
        expect(press({ meta: true, key: "k", code: "KeyK" })).toBe(false)
        expect(keys()).toEqual([
          { previewId, key: "k", code: "KeyK", ctrlKey: false, metaKey: true, shiftKey: false, altKey: false },
        ])
      })
    }

    test("every renderer-owned default keybind reaches the renderer (Cmd+1/2/3, B, Shift+B, period)", () => {
      const { press, keys } = open("a.html", "html")
      for (const [key, code, shift] of [["1", "Digit1", false], ["2", "Digit2", false], ["3", "Digit3", false], ["b", "KeyB", false], ["B", "KeyB", true], [".", "Period", false]] as const)
        press({ meta: true, shift, key, code })
      expect(keys()).toHaveLength(6)
    })

    test("Cmd/Ctrl+P and +S stay blocked and are not forwarded", () => {
      const { press, keys } = open("a.html", "html")
      expect(press({ meta: true, key: "p", code: "KeyP" })).toBe(true)
      expect(press({ control: true, key: "S", code: "KeyS", shift: true })).toBe(true)
      expect(keys()).toEqual([])
    })

    test("page text editing is untouched: Cmd+C/A/V/X/Z/Y and plain typing are neither prevented nor forwarded", () => {
      const { press, keys } = open("a.html", "html")
      for (const key of ["c", "a", "v", "x", "z", "y", "Z"]) expect(press({ meta: true, key })).toBe(false)
      expect(press({ control: true, key: "v" })).toBe(false)
      expect(press({ key: "k" })).toBe(false)
      expect(press({ shift: true, key: "K" })).toBe(false)
      expect(press({ meta: true, key: "k", isAutoRepeat: true })).toBe(false)
      expect(press({ type: "keyUp", meta: true, key: "k" })).toBe(false)
      expect(keys()).toEqual([])
    })

    test("keys the native menu already fires (Cmd+, / Cmd+Shift+S / Cmd+O) are not forwarded a second time", () => {
      const { press, keys } = open("a.html", "html")
      const mac = process.platform === "darwin"
      if (!mac) return
      press({ meta: true, key: ",", code: "Comma" })
      press({ meta: true, shift: true, key: "S", code: "KeyS" })
      press({ meta: true, key: "o", code: "KeyO" })
      expect(keys()).toEqual([])
    })

    test("a closed preview forwards nothing", () => {
      const { press, keys, previewId } = open("a.html", "html")
      closeRailPreview(previewId)
      press({ meta: true, key: "k", code: "KeyK" })
      expect(keys()).toEqual([])
    })

    test("focus handoff: host takes native focus now; preview gets it back as soon as it is shown", () => {
      const { sender, previewId, view } = open("a.html", "html")
      expect(focusRailPreview(sender as never, previewId, "host")).toEqual({ ok: true })
      expect(sender.focusCalls).toBe(1)
      // 强模态藏着预览:先记下,显示出来再给
      expect(setRailPreviewVisible(previewId, false)).toEqual({ ok: true })
      expect(focusRailPreview(sender as never, previewId, "preview")).toEqual({ ok: true })
      expect(view.webContents.focusCalls).toBe(0)
      expect(setRailPreviewVisible(previewId, true)).toEqual({ ok: true })
      expect(view.webContents.focusCalls).toBe(1)
      // 已显示:立即给
      expect(focusRailPreview(sender as never, previewId, "preview")).toEqual({ ok: true })
      expect(view.webContents.focusCalls).toBe(2)
    })

    test("only the renderer that opened the preview can move its focus; ipc validates arguments", async () => {
      registerRailPreviewIpcHandlers()
      const { sender, previewId, view } = open("a.html", "html")
      const stranger = new FakeSender()
      setRailPreviewVisible(previewId, true)
      expect(focusRailPreview(stranger as never, previewId, "preview")).toEqual({ ok: false })
      expect(view.webContents.focusCalls).toBe(0)
      const handle = ipcHandlers.get("rail-preview-focus")!
      expect(await handle({ sender }, previewId, "elsewhere")).toEqual({ ok: false })
      expect(await handle({ sender }, 7, "host")).toEqual({ ok: false })
      expect(await handle({ sender }, previewId, "preview")).toEqual({ ok: true })
      expect(view.webContents.focusCalls).toBe(1)
    })
  })

  test("navigation surface is fully denied (window.open / navigate / redirect / webview)", () => {
    const { sender } = attach()
    write("a.html", "<html></html>")
    openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    const wc = FakeWebContentsView.instances[0]!.webContents
    expect(wc.windowOpenHandler!()).toEqual({ action: "deny" })
    for (const event of ["will-navigate", "will-redirect", "will-attach-webview"]) {
      let prevented = false
      wc.emit(event, { preventDefault: () => (prevented = true) })
      expect({ event, prevented }).toEqual({ event, prevented: true })
    }
  })
})

describe("protocol serving (workspace 守卫供给;根文档 swap 防线;sibling 白名单)", () => {
  test("html root is served with CSP + nosniff; pdf root gets application/pdf without the HTML CSP", async () => {
    const { sender } = attach()
    write("page.html", "<html><body>hi</body></html>")
    const open1 = openRailPreview(sender as never, root, "page.html", "html", BOUNDS)
    expect(open1.ok).toBe(true)
    const htmlSes = sessions[0]!
    const htmlToken = tokenOf(FakeWebContentsView.instances[0]!)
    const htmlResp = await serve(htmlSes, `${HTML_PREVIEW_SCHEME}://${htmlToken}/page.html`)
    expect(htmlResp.status).toBe(200)
    expect(htmlResp.headers.get("Content-Type")).toBe("text/html; charset=utf-8")
    expect(htmlResp.headers.get("Content-Security-Policy")).toBe(HTML_PREVIEW_CSP)
    expect(htmlResp.headers.get("X-Content-Type-Options")).toBe("nosniff")
    expect(await htmlResp.text()).toBe("<html><body>hi</body></html>")

    const { sender: sender2 } = attach()
    write("doc.pdf", "%PDF-1.4 body")
    const open2 = openRailPreview(sender2 as never, root, "doc.pdf", "pdf", BOUNDS)
    expect(open2.ok).toBe(true)
    const pdfSes = sessions[1]!
    const pdfToken = tokenOf(FakeWebContentsView.instances[1]!)
    const pdfResp = await serve(pdfSes, `${HTML_PREVIEW_SCHEME}://${pdfToken}/doc.pdf`)
    expect(pdfResp.status).toBe(200)
    expect(pdfResp.headers.get("Content-Type")).toBe("application/pdf")
    expect(pdfResp.headers.get("Content-Security-Policy")).toBeNull()
    expect(pdfResp.headers.get("X-Content-Type-Options")).toBe("nosniff")
  })

  test("wrong token, wrong method, and traversal are denied", async () => {
    const { sender } = attach()
    write("page.html", "<html></html>")
    openRailPreview(sender as never, root, "page.html", "html", BOUNDS)
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)
    expect((await serve(ses, `${HTML_PREVIEW_SCHEME}://deadbeef/page.html`)).status).toBe(404)
    expect((await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/page.html`, { method: "POST", body: "x" })).status).toBe(
      405,
    )
    // 穿越:白名单扩展名(png)直达路径守卫 → 404;非白名单(txt)在扩展闸就被 403。两者都拒。
    expect((await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/..%2Fsecret.png`)).status).toBe(404)
    expect((await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/..%2Fsecret.txt`)).status).toBe(403)
  })

  test("root document replaced on disk is refused with 409, not silently re-served", async () => {
    const { sender } = attach()
    write("page.html", "<html>original</html>")
    openRailPreview(sender as never, root, "page.html", "html", BOUNDS)
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)
    fs.writeFileSync(path.join(root, "page.html"), "<html>swapped, longer</html>")
    const resp = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/page.html`)
    expect(resp.status).toBe(409)
  })

  test("html siblings: image/font whitelist inside the workspace is served; scripts/styles/symlinks are blocked", async () => {
    const { sender } = attach()
    write("docs/page.html", "<html></html>")
    write("docs/pic.png", Buffer.from([0x89, 0x50, 0x4e, 0x47]))
    write("docs/app.js", "alert(1)")
    fs.writeFileSync(path.join(outside, "evil.png"), "outside")
    fs.symlinkSync(path.join(outside, "evil.png"), path.join(root, "docs/evil.png"))
    const result = openRailPreview(sender as never, root, "docs/page.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    if (!result.ok) return
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)

    const png = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/docs/pic.png`)
    expect(png.status).toBe(200)
    expect(png.headers.get("Content-Type")).toBe("image/png")

    const js = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/docs/app.js`)
    expect(js.status).toBe(403)

    const sym = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/docs/evil.png`)
    expect(sym.status).toBe(404)

    const status = railPreviewStatus(result.previewId)
    expect(status.ok && status.blockedPaths.includes("docs/app.js")).toBe(true)
    expect(status.ok && status.blockedPaths.includes("docs/evil.png")).toBe(true)
  })

  test("pdf carrier serves the root only — even whitelisted image extensions are 403", async () => {
    const { sender } = attach()
    write("doc.pdf", "%PDF")
    write("pic.png", Buffer.from([0x89]))
    openRailPreview(sender as never, root, "doc.pdf", "pdf", BOUNDS)
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)
    expect((await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/pic.png`)).status).toBe(403)
  })
})

describe("IPC + hygiene", () => {
  test("handlers validate arguments fail-closed", async () => {
    registerRailPreviewIpcHandlers()
    const { sender } = attach()
    const event = { sender }
    expect(await ipcHandlers.get("rail-preview-open")!(event, root, "a.html", "exe", BOUNDS)).toEqual({
      ok: false,
      code: "invalid-path",
    })
    expect(await ipcHandlers.get("rail-preview-close")!(event, 42)).toEqual({ ok: false })
    expect(await ipcHandlers.get("rail-preview-status")!(event, "")).toEqual({
      ok: false,
      reason: "invalid arguments",
    })
    expect(await ipcHandlers.get("rail-preview-open-artifact")!(event, root, "run_1", "", "html", BOUNDS)).toEqual({
      ok: false,
      code: "invalid-path",
    })
  })

  test("renderer has no direct bounds/visibility channel any more (design §4.3 single writer)", () => {
    registerRailPreviewIpcHandlers()
    expect(ipcHandlers.has("rail-preview-set-bounds")).toBe(false)
    expect(ipcHandlers.has("rail-preview-set-visible")).toBe(false)
  })

  test("token never leaks into logs or IPC results", () => {
    const { sender } = attach()
    write("a.html", "<html></html>")
    const result = openRailPreview(sender as never, root, "a.html", "html", BOUNDS)
    expect(result.ok).toBe(true)
    const token = tokenOf(FakeWebContentsView.instances[0]!)
    expect(JSON.stringify(result).includes(token)).toBe(false)
    expect(logLines.some((line) => line.includes(token))).toBe(false)
  })
})


describe("#1229 office 载体:同一套隔离,第三块画布", () => {
  // 宿主页与它的资产是**我们自己的打包产物**,住在 out/office-preview/;测试里就地造一份,
  // 免得判据依赖「有没有跑过 build」这个与被测行为无关的前提(那正是本仓点名过的假红/假绿源)。
  const outDir = path.join(import.meta.dir, "..", "..", "out", OFFICE_PREVIEW_OUT_DIR)
  let madeAssets = false
  beforeAll(() => {
    if (fs.existsSync(path.join(outDir, "app.js"))) return
    fs.mkdirSync(outDir, { recursive: true })
    for (const name of Object.keys(OFFICE_PREVIEW_ASSETS)) fs.writeFileSync(path.join(outDir, name), `/*${name}*/`)
    madeAssets = true
  })
  afterAll(() => {
    if (madeAssets) fs.rmSync(outDir, { recursive: true, force: true })
  })

  test("装载的是宿主页 + 检测出的子类型,工作区路径根本不进 URL", () => {
    const { sender } = attach()
    write("q3.xlsx", "PK\u0003\u0004 fake")
    expect(openRailPreview(sender as never, root, "q3.xlsx", "office-xlsx", BOUNDS).ok).toBe(true)
    const view = FakeWebContentsView.instances[0]!
    const url = new URL(view.webContents.loadedUrls[0]!)
    expect(url.pathname).toBe(`/${OFFICE_PREVIEW_HOST_PATH}`)
    expect(url.search).toBe("?kind=xlsx")
    // 文件名不出现在 URL 里 —— 叠放层的地址不泄露工作区内容。
    expect(view.webContents.loadedUrls[0]!).not.toContain("q3")
    // Office 是纯 DOM/canvas 渲染,不需要插件面。
    expect(view.opts.webPreferences.plugins).toBe(false)
    expect(view.opts.webPreferences.sandbox).toBe(true)
    expect("preload" in view.opts.webPreferences).toBe(false)
    expect(String(view.opts.webPreferences.partition)).toStartWith("persist:codepuppy-rail-preview-")
  })

  test("资产面是定长白名单:表内的给,表外的一律 403 并记账", async () => {
    const { sender } = attach()
    write("a.docx", "PK\u0003\u0004 fake")
    const opened = openRailPreview(sender as never, root, "a.docx", "office-docx", BOUNDS)
    expect(opened.ok).toBe(true)
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)
    for (const name of Object.keys(OFFICE_PREVIEW_ASSETS)) {
      const res = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/__codepuppy_office__/${name}`)
      expect({ name, status: res.status }).toEqual({ name, status: 200 })
      expect(res.headers.get("Content-Security-Policy")).toBe(OFFICE_PREVIEW_CSP)
    }
    for (const bad of ["__codepuppy_office__/other.js", "__codepuppy_office__/sub/app.js", "__codepuppy_office__/../main/index.js"]) {
      const res = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/${bad}`)
      expect({ bad, status: res.status }).toEqual({ bad, status: 403 })
    }
    const status = railPreviewStatus((opened as { previewId: string }).previewId)
    expect(status.ok && status.blockedPaths.length > 0).toBe(true)
  })

  test("文档只在定长地址上供给;按它自己的工作区路径取不到,同伴文件也一概取不到", async () => {
    const { sender } = attach()
    write("a.docx", "DOCXBYTES")
    write("sibling.txt", "SECRET-SIBLING")
    expect(openRailPreview(sender as never, root, "a.docx", "office-docx", BOUNDS).ok).toBe(true)
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)

    const doc = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/${OFFICE_PREVIEW_DOCUMENT_PATH}`)
    expect(doc.status).toBe(200)
    expect(await doc.text()).toBe("DOCXBYTES")
    // html 载体会按根文档路径供给,office 载体**刻意不会** —— 那条路只剩定长地址一条。
    expect((await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/a.docx`)).status).toBe(403)
    expect((await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/sibling.txt`)).status).toBe(403)
  })

  test("盘上被换即 409:文档字节不静默变成另一份", async () => {
    const { sender } = attach()
    write("a.docx", "ORIGINAL")
    expect(openRailPreview(sender as never, root, "a.docx", "office-docx", BOUNDS).ok).toBe(true)
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)
    write("a.docx", "REPLACED-WITH-A-LONGER-PAYLOAD")
    const res = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/${OFFICE_PREVIEW_DOCUMENT_PATH}`)
    expect(res.status).toBe(409)
  })

  test("宿主页产物不在时诚实 404(而不是白屏)—— 构建步骤没跑到要看得见", async () => {
    const { sender } = attach()
    write("a.pptx", "PK fake")
    expect(openRailPreview(sender as never, root, "a.pptx", "office-pptx", BOUNDS).ok).toBe(true)
    const ses = sessions[0]!
    const token = tokenOf(FakeWebContentsView.instances[0]!)
    const missingDir = path.join(outDir, "__absent__")
    // 用一个表内但盘上不存在的名字模拟「打包步骤没跑」:临时把 app.js 挪走。
    const appJs = path.join(outDir, "app.js")
    const stash = `${appJs}.stash`
    fs.renameSync(appJs, stash)
    try {
      const res = await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/__codepuppy_office__/app.js`)
      expect(res.status).toBe(404)
    } finally {
      fs.renameSync(stash, appJs)
      fs.rmSync(missingDir, { recursive: true, force: true })
    }
  })

  test("IPC 只受理已知载体名", () => {
    const handler = ipcHandlers.get("rail-preview-open")!
    const { sender } = attach()
    write("a.docx", "PK fake")
    expect(handler({ sender } as never, root, "a.docx", "office-msword", BOUNDS)).toEqual({
      ok: false,
      code: "invalid-path",
    })
    expect(handler({ sender } as never, root, "a.docx", "office-docx", BOUNDS)).toMatchObject({ ok: true })
  })
})

describe("run artifact in the rail (design §4.3 rail-preview-open-artifact)", () => {
  const RUN = "job_rail_1"
  const sha256 = (data: string) => crypto.createHash("sha256").update(data).digest("hex")
  function seed(name: string, content: string, claim = sha256(content)) {
    const dir = path.join(root, PROJECT_HIDDEN_DIR, "runs", RUN, "artifacts")
    fs.mkdirSync(dir, { recursive: true })
    fs.writeFileSync(path.join(dir, name), content)
    const meta = { name, size: Buffer.byteLength(content), sha256: claim }
    const id = artifactIdFor(RUN, 0, meta)
    const registered = registerDownloadedArtifact(root, RUN, {
      descriptor: {
        schemaVersion: 1,
        id,
        source: "cloud",
        name,
        size: meta.size,
        sha256: claim,
        claimedMime: "text/html",
        trust: "sandboxed",
        role: "primary",
        contentRef: { kind: "http-stream", url: `/v1/cloud/artifacts/${id}/content`, auth: "bearer" },
        verification: { status: "verified" },
        provenance: { producer: "pipeline", jobId: RUN },
      },
      savedPath: `artifacts/${name}`,
      verifiedSha256: sha256(content),
    })
    if (!registered.ok) throw new Error(registered.reason)
    return id
  }

  test("a verified artifact opens in the same isolated carrier and serves its own bytes", async () => {
    const { sender } = attach()
    const id = seed("report.html", "<html><body>run</body></html>")
    const result = await openRailPreviewArtifact(sender as never, root, RUN, id, "html", BOUNDS)
    expect(result.ok).toBe(true)
    const view = FakeWebContentsView.instances[0]!
    expect(view.visible).toBe(false)
    const response = await serve(sessions[0]!, view.webContents.loadedUrls[0]!)
    expect(response.status).toBe(200)
    expect(await response.text()).toBe("<html><body>run</body></html>")
  })

  test("a tampered artifact is refused with the verification reason and nothing is shown", async () => {
    const { sender } = attach()
    const id = seed("report.html", "<html>a</html>")
    fs.writeFileSync(path.join(root, PROJECT_HIDDEN_DIR, "runs", RUN, "artifacts", "report.html"), "<html>b</html>")
    const result = await openRailPreviewArtifact(sender as never, root, RUN, id, "html", BOUNDS)
    expect(result).toMatchObject({ ok: false, code: "artifact-error" })
    expect((result as { reason: string }).reason).toContain("mismatch")
    expect(FakeWebContentsView.instances).toHaveLength(0)
  })

  test("a slow artifact open that finishes after a newer preview opened is dropped and leaves the newer one alive", async () => {
    const { sender } = attach()
    const id = seed("report.html", "<html>slow</html>")
    fs.writeFileSync(path.join(root, "b.html"), "<html>newer</html>")
    const slow = openRailPreviewArtifact(sender as never, root, RUN, id, "html", BOUNDS)
    const newer = openRailPreview(sender as never, root, "b.html", "html", BOUNDS)
    expect(newer.ok).toBe(true)
    const newerId = (newer as { previewId: string }).previewId
    expect(await slow).toEqual({ ok: false, code: "artifact-error", reason: "superseded by a newer preview" })
    expect(railPreviewStatus(newerId)).toMatchObject({ ok: true, open: true })
    expect(FakeWebContentsView.instances).toHaveLength(1)
  })

  test("a high-fidelity open obsoletes an artifact open still being verified: no native view appears under the PDF", async () => {
    const { sender } = attach()
    const id = seed("report.html", "<html>slow</html>")
    const deckBytes = Buffer.from(pptxContainer())
    fs.writeFileSync(path.join(root, "deck.pptx"), deckBytes)
    const work = fs.mkdtempSync(path.join(os.tmpdir(), "rp-hf-gen-"))
    const pin = "d".repeat(64)
    fs.writeFileSync(path.join(work, `${crypto.createHash("sha256").update(deckBytes).digest("hex")}.${pin}.pdf`), "%PDF-1.7\n")
    configureRailPreviewHighFidelity({
      libreoffice: () => ({ executable: path.join(work, "soffice"), pinSha256: pin }),
      python: () => "/bundled/python3",
      cacheDir: () => work,
      jobsDir: () => work,
      convert: async () => {
        throw new Error("a cached PDF needs no conversion")
      },
    })
    try {
      const slow = openRailPreviewArtifact(sender as never, root, RUN, id, "html", BOUNDS)
      const fast = openRailPreviewHighFidelity(sender as never, { kind: "workspace", directory: root, relPath: "deck.pptx" }, BOUNDS)
      expect(await slow).toEqual({ ok: false, code: "artifact-error", reason: "superseded by a newer preview" })
      for (let index = 0; index < 20; index++) {
        for (const view of FakeWebContentsView.instances) view.webContents.emit("did-finish-load")
        await new Promise((resolve) => setImmediate(resolve))
      }
      expect((await fast).ok).toBe(true)
      expect(FakeWebContentsView.instances.map((view) => view.opts.webPreferences.plugins)).toEqual([true])
    } finally {
      configureRailPreviewHighFidelity(undefined)
      fs.rmSync(work, { recursive: true, force: true })
    }
  })

  test("an unknown artifact id carries resolveArtifact's reason verbatim", async () => {
    const { sender } = attach()
    seed("report.html", "<html></html>")
    expect(await openRailPreviewArtifact(sender as never, root, RUN, "nope", "html", BOUNDS)).toEqual({
      ok: false,
      code: "artifact-error",
      reason: "artifact not found",
    })
    expect(FakeWebContentsView.instances).toHaveLength(0)
  })
})

describe("加载态与状态推送(取代轮询)", () => {
  const outDir = path.join(import.meta.dir, "..", "..", "out", OFFICE_PREVIEW_OUT_DIR)
  let madeAssets = false
  beforeAll(() => {
    if (fs.existsSync(path.join(outDir, "app.js"))) return
    fs.mkdirSync(outDir, { recursive: true })
    for (const name of Object.keys(OFFICE_PREVIEW_ASSETS)) fs.writeFileSync(path.join(outDir, name), `/*${name}*/`)
    madeAssets = true
  })
  afterAll(() => {
    if (madeAssets) fs.rmSync(outDir, { recursive: true, force: true })
  })

  const pushes = (sender: FakeSender, previewId: string) =>
    sender.sent.filter(([channel, payload]) => channel === "rail-preview-status-changed" && (payload as { previewId: string }).previewId === previewId)
      .length
  const tick = async () => {
    for (let i = 0; i < 4; i++) await Promise.resolve()
  }
  function open(name: string, content: string, kind: Parameters<typeof openRailPreview>[3]) {
    const { sender } = attach()
    write(name, content)
    const result = openRailPreview(sender as never, root, name, kind, BOUNDS)
    if (!result.ok) throw new Error(`open failed: ${result.code}`)
    const view = FakeWebContentsView.instances.at(-1)!
    return { sender, view, previewId: result.previewId }
  }

  test("装载中 ⇒ loading;did-finish-load ⇒ ready,并推送一次", () => {
    const { sender, view, previewId } = open("a.html", "<html></html>", "html")
    expect(railPreviewStatus(previewId)).toMatchObject({ ok: true, load: "loading" })
    expect(pushes(sender, previewId)).toBe(0)
    view.webContents.emit("did-finish-load")
    expect(railPreviewStatus(previewId)).toMatchObject({ ok: true, load: "ready" })
    expect(railPreviewStatus(previewId)).not.toHaveProperty("loadFailure")
    expect(pushes(sender, previewId)).toBe(1)
  })

  test("主框架 did-fail-load ⇒ failed + 具体原因并推送;子框架失败与 ERR_ABORTED 不算;落定后不再翻转", () => {
    const { sender, view, previewId } = open("a.pdf", "%PDF-1.7", "pdf")
    view.webContents.emit("did-fail-load", {}, -3, "ERR_ABORTED", "x", true)
    view.webContents.emit("did-fail-load", {}, -105, "ERR_NAME_NOT_RESOLVED", "x", false)
    expect(railPreviewStatus(previewId)).toMatchObject({ load: "loading" })
    expect(pushes(sender, previewId)).toBe(0)
    view.webContents.emit("did-fail-load", {}, -6, "ERR_FILE_NOT_FOUND", "x", true)
    expect(railPreviewStatus(previewId)).toMatchObject({
      ok: true,
      load: "failed",
      loadFailure: { code: -6, description: "ERR_FILE_NOT_FOUND" },
    })
    expect(pushes(sender, previewId)).toBe(1)
    view.webContents.emit("did-finish-load")
    expect(railPreviewStatus(previewId)).toMatchObject({ load: "failed" })
    expect(pushes(sender, previewId)).toBe(1)
  })

  test("Office:did-finish-load 之后 await 宿主页的 settled Promise 一次;结局与缺失能力名落进记录并推送", async () => {
    registerRailPreviewIpcHandlers()
    const { sender, view, previewId } = open("deck.pptx", "PK fake", "office-pptx")
    let resolve!: (value: unknown) => void
    view.webContents.settled = new Promise((r) => (resolve = r))
    view.webContents.emit("did-finish-load")
    expect(view.webContents.scripts).toEqual([["window.__codepuppyOfficeSettled", false]])
    expect(railPreviewStatus(previewId)).toMatchObject({ load: "ready", office: { status: "pending" } })
    expect(pushes(sender, previewId)).toBe(1)
    resolve({
      status: "rendered",
      subtype: "pptx",
      detail: "231 slide(s)",
      charts: "settled",
      missing: ["pptx-charts", "x".repeat(100), 42],
    })
    await tick()
    expect(railPreviewStatus(previewId)).toMatchObject({
      office: { status: "rendered", detail: "231 slide(s)", missing: ["pptx-charts", "x".repeat(64)] },
    })
    expect(pushes(sender, previewId)).toBe(2)
    // 读状态不再去宿主页取一遍(轮询的那条读通道退役):脚本仍只执行过那一次。
    await ipcHandlers.get("rail-preview-status")!({ sender }, previewId)
    expect(view.webContents.scripts).toHaveLength(1)
  })

  test("Office 失败结局照原样落进记录;无缺失时不带 missing", async () => {
    const failed = open("a.docx", "PK fake", "office-docx")
    failed.view.webContents.settled = Promise.resolve({ status: "failed", subtype: "docx", code: "RENDER_FAILED", detail: "boom" })
    failed.view.webContents.emit("did-finish-load")
    await tick()
    expect(railPreviewStatus(failed.previewId)).toMatchObject({ office: { status: "failed", code: "RENDER_FAILED", detail: "boom" } })
    const clean = open("b.docx", "PK fake", "office-docx")
    clean.view.webContents.settled = Promise.resolve({ status: "rendered", subtype: "docx", detail: "1 page(s)", charts: "settled", missing: [] })
    clean.view.webContents.emit("did-finish-load")
    await tick()
    const status = railPreviewStatus(clean.previewId)
    expect(status).toMatchObject({ office: { status: "rendered", detail: "1 page(s)" } })
    expect(status.ok && status.office).not.toHaveProperty("missing")
  })

  test("等待随视图销毁而失败 ⇒ 记录保持 pending,不推断成功,也不多推送", async () => {
    const { sender, view, previewId } = open("deck.pptx", "PK fake", "office-pptx")
    view.webContents.settled = Promise.reject(new Error("Render frame was disposed"))
    view.webContents.emit("did-finish-load")
    await tick()
    expect(railPreviewStatus(previewId)).toMatchObject({ load: "ready", office: { status: "pending" } })
    expect(pushes(sender, previewId)).toBe(1)
  })

  test("被拦路径新增一条推送一次;同一路径再被拦不重复推送", async () => {
    const { sender, previewId } = open("deck.pptx", "PK fake", "office-pptx")
    const token = tokenOf(FakeWebContentsView.instances.at(-1)!)
    const ses = sessions.at(-1)!
    await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/__codepuppy_office__/other.js`)
    expect(pushes(sender, previewId)).toBe(1)
    await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/__codepuppy_office__/other.js`)
    expect(pushes(sender, previewId)).toBe(1)
    await serve(ses, `${HTML_PREVIEW_SCHEME}://${token}/__codepuppy_office__/third.js`)
    expect(pushes(sender, previewId)).toBe(2)
  })

  test("关闭之后迟到的装载事件不再推送", () => {
    const { sender, view, previewId } = open("a.html", "<html></html>", "html")
    closeRailPreview(previewId)
    view.webContents.emit("did-finish-load")
    expect(pushes(sender, previewId)).toBe(0)
  })
})

// #1964 design §4.12 —— PPTX 高保真通道:零成本计划、ext 转换回执的校验与原子缓存、暂存视图与认领换手、作废。
const { pptxContainer } = await import("../../test-component/office-container.fixture")
const { TextReader, Uint8ArrayWriter, ZipWriter } = await import("@zip.js/zip.js")
const { HUGE_DECK_SLIDES } = await import("../shared/office-preview")

describe("PPTX 高保真:计划、转换校验与缓存、暂存与认领", () => {
  const PIN = "b".repeat(64)
  const PDF = Buffer.from("%PDF-1.7\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n")
  const sha = (bytes: Uint8Array) => crypto.createHash("sha256").update(bytes).digest("hex")

  let work: string
  let cacheDir: string
  let jobsDir: string
  let soffice: string
  let converts: Array<{ input: Record<string, unknown>; directory: string; signal: AbortSignal }>
  let convert: (input: Record<string, unknown>, directory: string, signal: AbortSignal) => Promise<unknown>

  /** ext 的回执形状:在 jobs/preview-<id> 里写一份 PDF。 */
  const converted = (bytes: Buffer = PDF, digest = sha(bytes)) => {
    const job = path.join(jobsDir, `preview-${crypto.randomUUID()}`)
    fs.mkdirSync(path.join(job, "out"), { recursive: true })
    fs.writeFileSync(path.join(job, "out", "deck.pdf"), bytes)
    return { status: "converted", jobRoot: job, pdfPath: path.join(job, "out", "deck.pdf"), pdfSha256: digest }
  }

  async function hugeDeck(slides: number) {
    const output = new Uint8ArrayWriter()
    const writer = new ZipWriter(output, { useWebWorkers: false })
    const main = "ppt/presentation.xml"
    const add = (name: string, text: string) => writer.add(name, new TextReader(text), { dataDescriptor: false, extendedTimestamp: false })
    await add(
      "[Content_Types].xml",
      `<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/${main}" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/></Types>`,
    )
    await add(
      "_rels/.rels",
      `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="${main}"/></Relationships>`,
    )
    await add(main, `<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:sldIdLst/></p:presentation>`)
    for (let index = 1; index <= slides; index++) await add(`ppt/slides/slide${index}.xml`, "<p:sld/>")
    await writer.close()
    return output.getData()
  }

  beforeEach(() => {
    work = fs.mkdtempSync(path.join(os.tmpdir(), "rp-hf-"))
    cacheDir = path.join(work, "cache", "office-preview")
    jobsDir = path.join(work, "document-runtime", "jobs")
    fs.mkdirSync(jobsDir, { recursive: true })
    soffice = path.join(work, "document-runtime", "libreoffice", "soffice")
    converts = []
    convert = async () => converted()
    configureRailPreviewHighFidelity({
      libreoffice: () => ({ executable: soffice, pinSha256: PIN }),
      python: () => "/bundled/python3",
      cacheDir: () => cacheDir,
      jobsDir: () => jobsDir,
      convert: (input, directory, signal) => {
        converts.push({ input: input as Record<string, unknown>, directory, signal })
        return convert(input as Record<string, unknown>, directory, signal)
      },
    })
  })
  afterEach(() => {
    configureRailPreviewHighFidelity(undefined)
    fs.rmSync(work, { recursive: true, force: true })
  })

  const deck = () => write("deck.pptx", Buffer.from(pptxContainer()))
  const target = () => ({ kind: "workspace" as const, directory: root, relPath: "deck.pptx" })
  /** 暂存视图装载落定:fake 的 did-finish-load 由用例触发。 */
  const finishLoads = async () => {
    for (let index = 0; index < 20; index++) {
      for (const view of FakeWebContentsView.instances) view.webContents.emit("did-finish-load")
      await new Promise((resolve) => setImmediate(resolve))
    }
  }

  test("计划:运行时未就绪 ⇒ 原生;坏输入 ⇒ invalid;不是 PPTX ⇒ invalid", async () => {
    deck()
    write("notes.txt", "plain")
    expect(await railPreviewPlan({ kind: "workspace", directory: root })).toEqual({ engine: "native", reason: "invalid" })
    expect(await railPreviewPlan({ kind: "workspace", directory: root, relPath: "notes.txt" })).toEqual({ engine: "native", reason: "invalid" })
    configureRailPreviewHighFidelity(undefined)
    expect(await railPreviewPlan(target())).toEqual({ engine: "native", reason: "runtime-not-ready" })
  })

  test("计划:幻灯片数达到界线 ⇒ 原生(huge-deck);少一张走 PDF 且报告页数;零转换、零写盘", async () => {
    write("big.pptx", Buffer.from(await hugeDeck(HUGE_DECK_SLIDES)))
    write("almost.pptx", Buffer.from(await hugeDeck(HUGE_DECK_SLIDES - 1)))
    expect(await railPreviewPlan({ kind: "workspace", directory: root, relPath: "big.pptx" })).toEqual({ engine: "native", reason: "huge-deck" })
    expect(await railPreviewPlan({ kind: "workspace", directory: root, relPath: "almost.pptx" })).toEqual({
      engine: "pdf",
      cached: false,
      slides: HUGE_DECK_SLIDES - 1,
    })
    expect(converts).toEqual([])
    expect(fs.existsSync(cacheDir)).toBe(false)
  })

  test("打开:转换 → 校验 → 原子写进缓存(名字含源摘要与钉版)→ 删作业目录 → 暂存隐藏视图 → 就绪才返回;计划随后报 cached", async () => {
    const source = deck()
    const { sender, win } = attach()
    const native = openRailPreview(sender as never, root, "deck.pptx", "office-pptx", BOUNDS)
    expect(native.ok).toBe(true)
    const opening = openRailPreviewHighFidelity(sender as never, target(), BOUNDS)
    await finishLoads()
    const result = await opening
    expect(result.ok).toBe(true)
    const digest = sha(fs.readFileSync(source))
    expect(converts.map((call) => ({ ...call.input, directory: call.directory }))).toEqual([
      { sourcePath: fs.realpathSync(source), sourceSha256: digest, python: "/bundled/python3", soffice, directory: root },
    ])
    const cached = path.join(cacheDir, `${digest}.${PIN}.pdf`)
    expect(fs.readFileSync(cached).equals(PDF)).toBe(true)
    expect(fs.readdirSync(cacheDir)).toEqual([path.basename(cached)])
    expect(fs.readdirSync(jobsDir)).toEqual([])
    // 暂存视图是第二个 view:pdf 载体、隐藏、原生预览仍在。
    const staged = FakeWebContentsView.instances[1]!
    expect(staged.opts.webPreferences.plugins).toBe(true)
    expect(staged.visible).toBe(false)
    expect(staged.webContents.loadedUrls[0]!.endsWith("#toolbar=0&view=FitH")).toBe(true)
    expect(win.children).toHaveLength(2)
    if (native.ok) expect(railPreviewStatus(native.previewId).ok).toBe(true)
    expect(await railPreviewPlan(target())).toEqual({ engine: "pdf", cached: true, slides: 3 })
  })

  test("认领:占位换到暂存视图 ⇒ main 一步换下原生预览(reason=replaced),暂存视图成为当前预览", async () => {
    deck()
    const { sender, win } = attach()
    const native = openRailPreview(sender as never, root, "deck.pptx", "office-pptx", BOUNDS)
    const opening = openRailPreviewHighFidelity(sender as never, target(), BOUNDS)
    await finishLoads()
    const result = await opening
    if (!native.ok || !result.ok) throw new Error("open failed")
    expect(nativeViewCoordinator.place(win as never, { mode: "chat", host: "railPreview", targetId: result.previewId, cssBounds: BOUNDS, modalOccluded: false })).toEqual({ ok: true })
    expect(railPreviewStatus(native.previewId).ok).toBe(false)
    expect(sender.sent).toContainEqual(["rail-preview-closed", { previewId: native.previewId, reason: "replaced" }])
    expect(FakeWebContentsView.instances[1]!.visible).toBe(true)
    // 认领之后再开一个普通预览,换下的是这个已认领的视图。
    openRailPreview(sender as never, root, "deck.pptx", "office-pptx", BOUNDS)
    expect(railPreviewStatus(result.previewId).ok).toBe(false)
  })

  test("缓存命中:不调 ext,直接暂存", async () => {
    const source = deck()
    fs.mkdirSync(cacheDir, { recursive: true })
    fs.writeFileSync(path.join(cacheDir, `${sha(fs.readFileSync(source))}.${PIN}.pdf`), PDF)
    const { sender } = attach()
    openRailPreview(sender as never, root, "deck.pptx", "office-pptx", BOUNDS)
    const opening = openRailPreviewHighFidelity(sender as never, target(), BOUNDS)
    await finishLoads()
    expect((await opening).ok).toBe(true)
    expect(converts).toEqual([])
  })

  test("回执不可信:摘要不符 / 不是 PDF / 逃出作业目录 / 作业目录不在 jobs 下 ⇒ 失败、不缓存、作业目录删掉", async () => {
    deck()
    const { sender } = attach()
    const outsideJob = path.join(work, "elsewhere", "preview-x")
    const cases: Array<[string, () => unknown]> = [
      ["identity mismatch", () => converted(PDF, "0".repeat(64))],
      ["identity mismatch", () => converted(Buffer.from("not a pdf"), sha(Buffer.from("not a pdf")))],
      ["escaped", () => {
        const receipt = converted()
        fs.writeFileSync(path.join(outside, "evil.pdf"), PDF)
        return { ...receipt, pdfPath: path.join(outside, "evil.pdf") }
      }],
      ["outside the preview job root", () => {
        fs.mkdirSync(outsideJob, { recursive: true })
        fs.writeFileSync(path.join(outsideJob, "deck.pdf"), PDF)
        return { status: "converted", jobRoot: outsideJob, pdfPath: path.join(outsideJob, "deck.pdf"), pdfSha256: sha(PDF) }
      }],
      ["invalid conversion receipt", () => ({ status: "converted" })],
    ]
    for (const [detail, receipt] of cases) {
      convert = async () => receipt()
      const result = await openRailPreviewHighFidelity(sender as never, target(), BOUNDS)
      expect(result.ok).toBe(false)
      if (!result.ok) expect({ code: result.code, detail: result.detail?.includes(detail) }).toEqual({ code: "conversion-failed", detail: true })
      expect(fs.existsSync(cacheDir) ? fs.readdirSync(cacheDir) : []).toEqual([])
      expect(fs.readdirSync(jobsDir)).toEqual([])
    }
    expect(FakeWebContentsView.instances).toHaveLength(0)
  })

  test("ext 报源文件变了 ⇒ source-changed;ext 抛错 ⇒ conversion-failed;都不暂存", async () => {
    deck()
    const { sender } = attach()
    convert = async () => ({ status: "failed", code: "source-changed", detail: "source changed before conversion" })
    expect(await openRailPreviewHighFidelity(sender as never, target(), BOUNDS)).toMatchObject({ ok: false, code: "source-changed" })
    convert = async () => {
      throw new Error("preview conversion request failed (HTTP 503)")
    }
    expect(await openRailPreviewHighFidelity(sender as never, target(), BOUNDS)).toMatchObject({ ok: false, code: "conversion-failed", detail: "preview conversion request failed (HTTP 503)" })
    expect(FakeWebContentsView.instances).toHaveLength(0)
  })

  test("作废:转换途中同一 renderer 打开了别的预览 ⇒ 在途转换收到取消、不暂存", async () => {
    deck()
    write("a.pdf", "%PDF-1.4")
    const { sender } = attach()
    let release: (value: unknown) => void = () => {}
    convert = (_input, _directory, signal) =>
      new Promise((resolve) => {
        release = resolve
        signal.addEventListener("abort", () => resolve(converted()))
      })
    openRailPreview(sender as never, root, "deck.pptx", "office-pptx", BOUNDS)
    const opening = openRailPreviewHighFidelity(sender as never, target(), BOUNDS)
    await new Promise((resolve) => setImmediate(resolve))
    expect(converts).toHaveLength(1)
    openRailPreview(sender as never, root, "a.pdf", "pdf", BOUNDS)
    expect(converts[0]!.signal.aborted).toBe(true)
    release(undefined)
    expect(await opening).toMatchObject({ ok: false, detail: "superseded by a newer preview" })
    // 只剩那两个普通预览建过的视图,没有暂存视图。
    expect(FakeWebContentsView.instances.map((view) => view.opts.webPreferences.plugins)).toEqual([false, true])
  })

  test("暂存视图装载失败 ⇒ 关掉暂存,原生预览不动", async () => {
    deck()
    const { sender } = attach()
    const native = openRailPreview(sender as never, root, "deck.pptx", "office-pptx", BOUNDS)
    const opening = openRailPreviewHighFidelity(sender as never, target(), BOUNDS)
    for (let index = 0; index < 20 && FakeWebContentsView.instances.length < 2; index++) await new Promise((resolve) => setImmediate(resolve))
    FakeWebContentsView.instances[1]!.webContents.emit("did-fail-load", {}, -6, "file not found", "x", true)
    expect(await opening).toMatchObject({ ok: false, code: "conversion-failed", detail: "file not found" })
    if (native.ok) expect(railPreviewStatus(native.previewId).ok).toBe(true)
    expect(FakeWebContentsView.instances[1]!.webContents.closed).toBe(true)
  })

  test("超过查看器上限的 PDF:转换回执不进缓存;缓存里已有的不算命中", async () => {
    const source = deck()
    const { sender } = attach()
    const oversize = (file: string) => {
      fs.writeFileSync(file, PDF)
      fs.truncateSync(file, FILE_VIEWER_DOC_MAX_BYTES + 1)
    }
    convert = async () => {
      const receipt = converted()
      oversize(receipt.pdfPath)
      return { ...receipt, pdfSha256: sha(fs.readFileSync(receipt.pdfPath)) }
    }
    expect(await openRailPreviewHighFidelity(sender as never, target(), BOUNDS)).toMatchObject({ ok: false, code: "conversion-failed" })
    expect(fs.existsSync(cacheDir) ? fs.readdirSync(cacheDir) : []).toEqual([])
    expect(fs.readdirSync(jobsDir)).toEqual([])
    fs.mkdirSync(cacheDir, { recursive: true })
    oversize(path.join(cacheDir, `${sha(fs.readFileSync(source))}.${PIN}.pdf`))
    expect(await railPreviewPlan(target())).toEqual({ engine: "pdf", cached: false, slides: 3 })
  })

  test("暂存视图还在装载时这次被作废(读者关掉了预览)⇒ 暂存视图立刻销毁,不等它装载完", async () => {
    deck()
    const { sender } = attach()
    const native = openRailPreview(sender as never, root, "deck.pptx", "office-pptx", BOUNDS)
    const opening = openRailPreviewHighFidelity(sender as never, target(), BOUNDS)
    for (let index = 0; index < 20 && FakeWebContentsView.instances.length < 2; index++) await new Promise((resolve) => setImmediate(resolve))
    const staged = FakeWebContentsView.instances[1]!
    expect(staged.webContents.closed).toBe(false)
    if (native.ok) closeRailPreview(native.previewId)
    expect(staged.webContents.closed).toBe(true)
    expect(await opening).toMatchObject({ ok: false, detail: "superseded by a newer preview" })
  })

  test("启动清扫:jobs 下残留的 preview-* 作业目录删掉,别的目录不碰", () => {
    fs.mkdirSync(path.join(jobsDir, "preview-orphan", "pdf"), { recursive: true })
    fs.writeFileSync(path.join(jobsDir, "preview-orphan", "pdf", "source.pdf"), PDF)
    fs.mkdirSync(path.join(jobsDir, "render-session-job"), { recursive: true })
    purgeRailPreviewJobs()
    expect(fs.readdirSync(jobsDir)).toEqual(["render-session-job"])
    configureRailPreviewHighFidelity(undefined)
    expect(() => purgeRailPreviewJobs()).not.toThrow()
  })

  test("IPC:计划与高保真打开都登记;坏参数 fail-closed", async () => {
    registerRailPreviewIpcHandlers()
    const { sender } = attach()
    expect(await ipcHandlers.get("rail-preview-plan")!({ sender }, { kind: "nope" })).toEqual({ engine: "native", reason: "invalid" })
    expect(await ipcHandlers.get("rail-preview-open-high-fidelity")!({ sender }, target(), { x: "bad" })).toEqual({ ok: false, code: "invalid" })
  })
})

// #1926(DESIGN-v033-shell-layout-a11y §4.6):预览缩放只作用于已打开、已装载的原生视图。默认适合宽度;百分比按 ZOOM_STEPS。
// html / xlsx 走页面缩放因子;docx 先让宿主页停掉自己的适配再走缩放因子;pptx 交给查看器自己的缩放(缩放因子保持 1);
// pdf 的页面缩放因子不缩文档(S1 实测),改由内置阅读器自己的缩放接口执行,阅读位置由阅读器保留。
describe("#1926 rail-preview-set-zoom", () => {
  const outDir = path.join(import.meta.dir, "..", "..", "out", OFFICE_PREVIEW_OUT_DIR)
  let madeAssets = false
  beforeAll(() => {
    if (fs.existsSync(path.join(outDir, "app.js"))) return
    fs.mkdirSync(outDir, { recursive: true })
    for (const name of Object.keys(OFFICE_PREVIEW_ASSETS)) fs.writeFileSync(path.join(outDir, name), `/*${name}*/`)
    madeAssets = true
  })
  afterAll(() => {
    if (madeAssets) fs.rmSync(outDir, { recursive: true, force: true })
  })

  const PDF_VIEWER = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html"
  const setZoom = async (previewId: unknown, zoom: unknown) =>
    await ipcHandlers.get("rail-preview-set-zoom")!({ sender: new FakeSender() }, previewId, zoom)
  function ready(name: string, content: string, kind: Parameters<typeof openRailPreview>[3]) {
    registerRailPreviewIpcHandlers()
    const { sender } = attach()
    write(name, content)
    const result = openRailPreview(sender as never, root, name, kind, BOUNDS)
    if (!result.ok) throw new Error(`open failed: ${result.code}`)
    const view = FakeWebContentsView.instances.at(-1)!
    view.webContents.emit("did-finish-load")
    return { view, previewId: result.previewId }
  }

  test("html:百分比写页面缩放因子,适合宽度回到 1", async () => {
    const { view, previewId } = ready("a.html", "<html></html>", "html")
    expect(await setZoom(previewId, { kind: "percent", value: 150 })).toEqual({ ok: true })
    expect(await setZoom(previewId, { kind: "fit-width" })).toEqual({ ok: true })
    expect(view.webContents.zoomFactors).toEqual([1.5, 1])
  })

  test("没有这个视图、视图已关、还在装载:{ ok:false },什么都不缩放", async () => {
    registerRailPreviewIpcHandlers()
    expect(await setZoom("rp_missing", { kind: "percent", value: 150 })).toEqual({ ok: false })
    const { sender } = attach()
    write("b.html", "<html></html>")
    const loading = openRailPreview(sender as never, root, "b.html", "html", BOUNDS)
    if (!loading.ok) throw new Error("open failed")
    const view = FakeWebContentsView.instances.at(-1)!
    expect(await setZoom(loading.previewId, { kind: "percent", value: 150 })).toEqual({ ok: false })
    view.webContents.emit("did-finish-load")
    closeRailPreview(loading.previewId)
    expect(await setZoom(loading.previewId, { kind: "percent", value: 150 })).toEqual({ ok: false })
    expect(view.webContents.zoomFactors).toEqual([])
  })

  test("参数校验:形状不对、百分比不在档位里、previewId 不是字符串 ⇒ { ok:false },不执行任何脚本", async () => {
    const { view, previewId } = ready("c.docx", "PK", "office-docx")
    const before = view.webContents.scripts.length
    for (const zoom of [
      null,
      "fit-width",
      { kind: "percent", value: 133 },
      { kind: "percent", value: "100" },
      { kind: "percent", value: "100);alert(1" },
      { kind: "zoom", value: 100 },
    ])
      expect(await setZoom(previewId, zoom)).toEqual({ ok: false })
    expect(await setZoom(42, { kind: "fit-width" })).toEqual({ ok: false })
    expect(view.webContents.scripts.length).toBe(before)
    expect(view.webContents.zoomFactors).toEqual([])
  })

  test("docx:宿主页先收模式(只拿到重新序列化的合法值),再写缩放因子;适合宽度时因子回到 1", async () => {
    const { view, previewId } = ready("d.docx", "PK", "office-docx")
    expect(await setZoom(previewId, { kind: "percent", value: 125, extra: "</script>" })).toEqual({ ok: true })
    const sent = view.webContents.scripts.at(-1)![0]
    expect(sent).toContain('{"kind":"percent","value":125}')
    expect(sent).not.toContain("extra")
    expect(await setZoom(previewId, { kind: "fit-width" })).toEqual({ ok: true })
    expect(view.webContents.scripts.at(-1)![0]).toContain('{"kind":"fit-width"}')
    expect(view.webContents.zoomFactors).toEqual([1.25, 1])
  })

  test("宿主页还没挂上缩放入口(仍在渲染):{ ok:false },缩放因子不动", async () => {
    const { view, previewId } = ready("e.docx", "PK", "office-docx")
    view.webContents.officeZoomAnswer = false
    expect(await setZoom(previewId, { kind: "percent", value: 150 })).toEqual({ ok: false })
    expect(view.webContents.zoomFactors).toEqual([])
  })

  test("pptx:缩放交给查看器(宿主页收到所选值),页面缩放因子保持 1;xlsx:宿主页收模式,缩放因子随百分比", async () => {
    const pptx = ready("f.pptx", "PK", "office-pptx")
    expect(await setZoom(pptx.previewId, { kind: "percent", value: 200 })).toEqual({ ok: true })
    expect(pptx.view.webContents.scripts.at(-1)![0]).toContain('{"kind":"percent","value":200}')
    expect(pptx.view.webContents.zoomFactors).toEqual([1])
    const xlsx = ready("g.xlsx", "PK", "office-xlsx")
    expect(await setZoom(xlsx.previewId, { kind: "percent", value: 150 })).toEqual({ ok: true })
    expect(xlsx.view.webContents.zoomFactors).toEqual([1.5])
  })

  test("pdf:缩放经内置阅读器的扩展 frame 执行,不写页面缩放因子;阅读器没挂上或接口不在 ⇒ { ok:false }", async () => {
    const { view, previewId } = ready("h.pdf", "%PDF-1.7", "pdf")
    expect(await setZoom(previewId, { kind: "percent", value: 200 })).toEqual({ ok: false })
    view.webContents.viewerFrame = new FakeFrame(PDF_VIEWER, true)
    expect(await setZoom(previewId, { kind: "percent", value: 200 })).toEqual({ ok: true })
    expect(await setZoom(previewId, { kind: "fit-width" })).toEqual({ ok: true })
    expect(view.webContents.viewerFrame.scripts[0]).toContain('{"kind":"percent","value":200}')
    expect(view.webContents.viewerFrame.scripts[1]).toContain('{"kind":"fit-width"}')
    view.webContents.viewerFrame.answer = false
    expect(await setZoom(previewId, { kind: "percent", value: 50 })).toEqual({ ok: false })
    expect(view.webContents.zoomFactors).toEqual([])
    expect(view.webContents.scripts.some(([code]) => code.includes("viewport"))).toBe(false)
  })
})
