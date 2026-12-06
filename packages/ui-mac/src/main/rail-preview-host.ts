import { hardenPreviewSession, hardenPreviewContents } from "./preview-isolation"
// REQ-108(alpha-code#244)—— 右栏文件查看器的 html/pdf 叠放载体(WebContentsView)。
//
// 与 html-preview-host(REQ-096)的关系:**同一套隔离,不同的画布**。
//   · 同一自定义协议(HTML_PREVIEW_SCHEME;handler 按一次性 session 注册,互不寻址);
//   · 同一 session 全 deny 组:权限三面全拒、will-download 拦截、webRequest 零外网、
//     无 preload、导航面全拒、window.open 全拒 —— 逐条与既有 host 相同,一条不放宽(AC3);
//   · 差别只有「画在哪」:不开独立窗口,而是把 WebContentsView 叠放在右栏查看器的内容区
//     (renderer 经 native-view-place 报占位矩形,显隐与坐标由 native-view-coordinator 唯一决定);以及内容来源:workspace 文件经 workspace-file-service 的
//     realpath/symlink/身份守卫供给,不再经 artifact manifest。
//
// PDF(owner 裁决 2026-08-28):用 Chromium 内置 viewer(该 view 单独 plugins:true),
// 一律 `#toolbar=0` 装载(下载/打印按钮整条不存在);纵深:before-input-event 拦
// Cmd/Ctrl+P、Cmd/Ctrl+S,隔离 session 的 will-download 兜底 preventDefault。
// PDF 响应不带 HTML_PREVIEW_CSP(那是 HTML 文档策略,`sandbox` 指令会禁掉 viewer 插件);
// 隔离不靠它 —— 进程/session/网络/导航面与 html 完全同组。
//
// ⚠️ #1227 的黑屏有**两条**独立成因,少修一条仍然全黑,而且两条都不报错:
//   (一) partition 必须带 `persist:`;(二) 网络白名单必须放行 `chrome://resources/`。
// partition 那条:Chromium 的 PDF viewer 是一个内建扩展,
// 而扩展在 **off-the-record(内存态)profile** 里不装载 —— Electron 的无 `persist:` 分区正是
// OTR。症状不是报错,是**看起来正常的黑屏**:mime handler 仍会把 `chrome-extension://
// mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html` 挂上,但真正渲染页面的那个 plugin OOPIF
// 永远建不出来,用户看到 viewer 的深色底 + 空白。实测(见
// docs/architecture/2026-09-03-electron-pdf-viewer-session.md):同一份配置,
// 内存分区 0% 非暗像素 / 两个 frame;`persist:` 分区 93.6% / 三个 frame。
// 隔离面不因此放宽:分区名仍是一次性的(每个 preview 独一份、互不寻址),session 的
// 权限/网络/导航/下载全拒组一条不动;代价只有「落盘」,故 close 时 clearStorageData +
// 删除该分区目录,启动时再扫一遍残留(purgeRailPreviewPartitions)。
//
// Office 版式预览(#1229):第三种载体,**同一套隔离,第三块画布**。宿主页与渲染库是我们
// 自己打包进去的一段代码(out/office-preview/),文档字节只作为**数据**经同源 fetch 交给它;
// 因此这条路的 CSP 换成 OFFICE_PREVIEW_CSP —— `script-src 'self'` 且 `'self'` 下只服务
// OFFICE_PREVIEW_ASSETS 那张固定表,并且**不服务工作区里的任何同伴文件**(与 html 载体的
// 关键差别:版式所需的图片/字体都在容器内部,渲染库自己解)。裸 `sandbox` 在这条路上不能带
// —— 它会连我们自己的脚本一起禁掉(实测控制台只剩 `Blocked script execution … sandboxed`)。
//
// 生命周期(设计 §4 遮挡合同):销毁而非隐藏 —— 返回树/切文件/切面板/收起右栏/切会话/
// 窗口关闭都由 renderer 侧 effect 的 cleanup 触发 close;窗口关闭与 sender 销毁在本模块兜底。

import * as crypto from "node:crypto"
import * as fs from "node:fs"
import * as path from "node:path"
import * as electronNs from "electron"
import type {
  BrowserWindow as BrowserWindowT,
  Event as ElectronEvent,
  Input,
  IpcMainInvokeEvent,
  RenderProcessGoneDetails,
  Session,
  WebContents,
  WebContentsView as WebContentsViewT,
} from "electron"
import * as logging from "./logging"
import { ASSET_MIME, HTML_PREVIEW_MAX_ASSET_BYTES } from "./html-preview-host"
import { resolveWorkspaceFile } from "./workspace-file-service"
import { resolveArtifact, verifyArtifact } from "./artifact-service"
import { safeResolveInCodePuppy } from "./codepuppy-workdir"
import { nativeViewCoordinator } from "./native-view-coordinator"
import {
  HTML_PREVIEW_CSP,
  HTML_PREVIEW_MAX_BLOCKED_ENTRIES,
  HTML_PREVIEW_SCHEME,
} from "../shared/html-preview"
import {
  OFFICE_PREVIEW_ASSETS,
  OFFICE_PREVIEW_CSP,
  OFFICE_PREVIEW_DOCUMENT_PATH,
  OFFICE_PREVIEW_HOST_PATH,
  OFFICE_PREVIEW_OUT_DIR,
  OFFICE_PREVIEW_PREFIX,
} from "../shared/office-preview"
import {
  FILE_VIEWER_DOC_MAX_BYTES,
  isRailPreviewKind,
  officeSubtypeOfKind,
  type FileViewerRefusal,
  type RailPreviewLoad,
  type RailPreviewOfficeOutcome,
  type RailPreviewStatusChangedEvent,
  type RailPreviewBounds,
  type RailPreviewClosedEvent,
  type RailPreviewCloseReason,
  type RailPreviewKind,
  type RailPreviewOpenResult,
  type RailPreviewStatus,
} from "../shared/file-viewer"

type ElectronFacade = Pick<typeof electronNs, "app" | "ipcMain" | "session"> & {
  WebContentsView: typeof electronNs.WebContentsView
  BrowserWindow: Pick<typeof electronNs.BrowserWindow, "fromWebContents">
}
let electronRef: ElectronFacade = electronNs as ElectronFacade
export function __setRailPreviewElectron(e: ElectronFacade | null) {
  electronRef = e ?? (electronNs as ElectronFacade)
}

type RailPreviewLogFn = (name: string, message: string, extra?: Record<string, unknown>, level?: string) => void
const defaultLogSink: RailPreviewLogFn = (...args) => {
  const w = (logging as { write?: RailPreviewLogFn }).write
  if (typeof w === "function") w(...args)
}
let writeLog: RailPreviewLogFn = defaultLogSink
export function __setRailPreviewLogSink(fn: RailPreviewLogFn | null) {
  writeLog = fn ?? defaultLogSink
}

const BASE_HEADERS: Record<string, string> = {
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
  "Cache-Control": "no-store",
}

/**
 * 分区名前缀。`persist:` 不是可选的 —— 见文件头:内存分区里 Chromium PDF viewer 不装载。
 * 前缀之后是一次性的 previewId,故每个 preview 仍是自己的 session(互不寻址不变)。
 */
export const RAIL_PREVIEW_PARTITION_PREFIX = "persist:codepuppy-rail-preview-"

/** `persist:` 之后的那一段就是 userData/Partitions 下的目录名(Electron 直接以它建目录)。 */
const PARTITION_DIR_PREFIX = RAIL_PREVIEW_PARTITION_PREFIX.slice("persist:".length)

function partitionsRoot(): string | null {
  try {
    return path.join(electronRef.app.getPath("userData"), "Partitions")
  } catch {
    return null
  }
}

/** 落盘代价的收口:preview 关掉就把它的分区目录删掉(best-effort,失败留给启动时的扫尾)。 */
function removePartitionDir(partition: string) {
  const root = partitionsRoot()
  if (!root) return
  const dirName = partition.startsWith("persist:") ? partition.slice("persist:".length) : partition
  if (!dirName.startsWith(PARTITION_DIR_PREFIX)) return
  try {
    fs.rmSync(path.join(root, dirName), { recursive: true, force: true, maxRetries: 3 })
  } catch {
    // 仍被 Chromium 持有 —— 下次启动的 purge 会收掉
  }
}

/**
 * 启动扫尾:上次运行崩溃/强杀会留下分区目录(close 路径没跑到)。只删本模块自己的前缀,
 * 且跳过本次运行仍活着的分区 —— 幂等,可反复调用。
 */
export function purgeRailPreviewPartitions() {
  const root = partitionsRoot()
  if (!root) return
  const live = new Set([...previews.values()].map((r) => r.partition.slice("persist:".length)))
  let entries: string[]
  try {
    entries = fs.readdirSync(root)
  } catch {
    return // 目录还不存在 —— 无残留
  }
  for (const entry of entries) {
    if (!entry.startsWith(PARTITION_DIR_PREFIX) || live.has(entry)) continue
    try {
      fs.rmSync(path.join(root, entry), { recursive: true, force: true, maxRetries: 3 })
    } catch {
      // 下次再说
    }
  }
}

type RailPreviewRecord = {
  previewId: string
  token: string
  kind: RailPreviewKind
  workspaceDir: string
  /** 根文档的 workspace 相对路径(URL 命名空间与 sibling 解析的基准)。 */
  rootRelPath: string
  /** 打开时刻的根文档字节数 —— 服务时复核,盘上被换即 409(swap 防线,与既有 host 同款)。 */
  rootBytes: number
  partition: string
  ses: Session
  view: WebContentsViewT
  win: BrowserWindowT
  sender: WebContents
  closed: boolean
  blockedPaths: string[]
  /** 挂在宿主窗口/发起 renderer 上的清理监听(closeRecord 时摘除,防累积)。 */
  detach?: () => void
  /** Office 宿主页落定的结局(#1229);非 office 载体恒 undefined。 */
  office?: RailPreviewOfficeOutcome
  /** #1936:装载态,只从 loading 走到 ready 或 failed。 */
  load: RailPreviewLoad
  loadFailure?: { code: number; description: string }
}

const previews = new Map<string, RailPreviewRecord>()
const tokens = new Map<string, RailPreviewRecord>()

/** #1936:状态变了就告诉发起它的 renderer(它收到后读一次状态);关闭之后不再推送。 */
function pushStatus(record: RailPreviewRecord) {
  if (record.closed || record.sender.isDestroyed()) return
  const event: RailPreviewStatusChangedEvent = { previewId: record.previewId }
  record.sender.send("rail-preview-status-changed", event)
}

function recordBlocked(record: RailPreviewRecord, entry: string) {
  if (record.blockedPaths.length >= HTML_PREVIEW_MAX_BLOCKED_ENTRIES) return
  if (record.blockedPaths.includes(entry)) return
  record.blockedPaths.push(entry)
  pushStatus(record)
}

function safeOrigin(rawUrl: string): string {
  try {
    return new URL(rawUrl).origin
  } catch {
    return "invalid-url"
  }
}

// ---- 静态服务(协议 handler)----

function deny(status = 404, body = "Not found"): Response {
  return new Response(body, { status, headers: { ...BASE_HEADERS, "Content-Security-Policy": HTML_PREVIEW_CSP } })
}

/**
 * out/office-preview/ 的绝对路径。
 *
 * 刻意**不**用 `__dirname` 推:main 是 rollup 打包产物,本模块可能落在 `out/main/index.js`
 * 里,也可能被拆进 `out/main/chunks/*.js` —— 两者的 `__dirname` 差一层,而差错的表现是
 * 运行时静默 404(宿主页白屏),构建期一点声音都没有。`app.getAppPath()` 在开发与打包
 * (app.asar 根)两种形态下都指向同一个锚点,`out/` 在它下面。
 */
function officePreviewDir(): string {
  return path.join(electronRef.app.getAppPath(), "out", OFFICE_PREVIEW_OUT_DIR)
}

/**
 * Office 载体的静态面:**只有** OFFICE_PREVIEW_ASSETS 里登记的四个文件 + 文档本身。
 * 工作区路径从不出现在 URL 里 —— 文档地址是定长的,由本函数按记录解析回工作区文件。
 */
function serveOfficeRequest(record: RailPreviewRecord, rel: string): Response {
  if (rel === OFFICE_PREVIEW_DOCUMENT_PATH) {
    const resolved = resolveWorkspaceFile(record.workspaceDir, record.rootRelPath)
    if (!resolved.ok) {
      recordBlocked(record, OFFICE_PREVIEW_DOCUMENT_PATH)
      return deny()
    }
    if (resolved.file.size !== record.rootBytes) {
      writeLog("rail-preview", "root document changed on disk", { previewId: record.previewId }, "warn")
      return deny(409, "File changed on disk")
    }
    let bytes: Buffer
    try {
      bytes = fs.readFileSync(resolved.file.abs)
    } catch {
      return deny()
    }
    // 文档以 octet-stream 交付:宿主页只把它当字节读,永不让浏览器按类型自行处置。
    return new Response(new Uint8Array(bytes), {
      status: 200,
      headers: {
        ...BASE_HEADERS,
        "Content-Type": "application/octet-stream",
        "Content-Security-Policy": OFFICE_PREVIEW_CSP,
      },
    })
  }

  const assetName = rel.startsWith(`${OFFICE_PREVIEW_PREFIX}/`) ? rel.slice(OFFICE_PREVIEW_PREFIX.length + 1) : null
  const mime = assetName !== null ? OFFICE_PREVIEW_ASSETS[assetName] : undefined
  if (assetName === null || mime === undefined || assetName.includes("/")) {
    recordBlocked(record, rel || "/")
    writeLog("rail-preview", "blocked office asset", { previewId: record.previewId, path: rel }, "warn")
    return deny(403, "Blocked by preview policy")
  }
  let bytes: Buffer
  try {
    bytes = fs.readFileSync(path.join(officePreviewDir(), assetName))
  } catch {
    // 产物不在 = 构建步骤没跑到。诚实 404(右栏会因此换回文字提取兜底),不静默空白。
    writeLog("rail-preview", "office preview asset missing", { previewId: record.previewId, path: assetName }, "error")
    return deny()
  }
  return new Response(new Uint8Array(bytes), {
    status: 200,
    headers: { ...BASE_HEADERS, "Content-Type": mime, "Content-Security-Policy": OFFICE_PREVIEW_CSP },
  })
}

function serveRequest(record: RailPreviewRecord, request: Request): Response {
  if (record.closed || tokens.get(record.token) !== record) return deny()
  if (request.method !== "GET" && request.method !== "HEAD") return deny(405, "Method not allowed")
  let url: URL
  try {
    url = new URL(request.url)
  } catch {
    return deny()
  }
  if (url.protocol !== `${HTML_PREVIEW_SCHEME}:` || url.hostname !== record.token) return deny()
  let pathname: string
  try {
    pathname = decodeURIComponent(url.pathname)
  } catch {
    return deny()
  }
  const rel = pathname.replace(/^\/+/, "")

  if (officeSubtypeOfKind(record.kind) !== null) return serveOfficeRequest(record, rel)

  if (rel === record.rootRelPath) {
    // 根文档:身份/圈禁重证 + 尺寸复核(盘上被换即拒,不静默换内容)。
    const resolved = resolveWorkspaceFile(record.workspaceDir, rel)
    if (!resolved.ok) {
      recordBlocked(record, rel)
      return deny()
    }
    if (resolved.file.size !== record.rootBytes) {
      writeLog("rail-preview", "root document changed on disk", { previewId: record.previewId }, "warn")
      return deny(409, "File changed on disk")
    }
    const contentType = record.kind === "pdf" ? "application/pdf" : "text/html; charset=utf-8"
    const headers: Record<string, string> = { ...BASE_HEADERS, "Content-Type": contentType }
    // CSP 只对 HTML 文档注入(见文件头:`sandbox` 指令会禁掉 PDF viewer 插件)。
    if (record.kind === "html") headers["Content-Security-Policy"] = HTML_PREVIEW_CSP
    let bytes: Buffer
    try {
      bytes = fs.readFileSync(resolved.file.abs)
    } catch {
      return deny()
    }
    return new Response(new Uint8Array(bytes), { status: 200, headers })
  }

  // sibling 资产:仅 html 载体、仅图片/字体白名单(与既有 host 同一份表)、同 workspace 圈禁。
  if (record.kind !== "html") {
    recordBlocked(record, rel || "/")
    return deny(403, "Blocked by preview policy")
  }
  const ext = path.posix.extname(rel).slice(1).toLowerCase()
  const mime = ASSET_MIME[ext]
  if (!mime) {
    recordBlocked(record, rel || "/")
    writeLog("rail-preview", "blocked asset", { previewId: record.previewId, path: rel }, "warn")
    return deny(403, "Blocked by preview policy")
  }
  const resolved = resolveWorkspaceFile(record.workspaceDir, rel)
  if (!resolved.ok) {
    recordBlocked(record, rel)
    return deny()
  }
  if (resolved.file.size > HTML_PREVIEW_MAX_ASSET_BYTES) {
    recordBlocked(record, rel)
    return deny()
  }
  let bytes: Buffer
  try {
    bytes = fs.readFileSync(resolved.file.abs)
  } catch {
    return deny()
  }
  return new Response(new Uint8Array(bytes), {
    status: 200,
    headers: { ...BASE_HEADERS, "Content-Security-Policy": HTML_PREVIEW_CSP, "Content-Type": mime },
  })
}

// ---- session / webContents 硬化(逐条对齐 html-preview-host,AC3)----

function hardenSession(ses: Session, record: RailPreviewRecord) {
  hardenPreviewSession(ses, { scheme: HTML_PREVIEW_SCHEME, packaged: electronRef.app.isPackaged, kind: record.kind === "pdf" ? "pdf" : "html", download: () => {
    recordBlocked(record, "download")
    writeLog("rail-preview", "blocked download", { previewId: record.previewId }, "warn")
  }, blocked: (url) => {
    recordBlocked(record, safeOrigin(url))
    writeLog("rail-preview", "blocked request", { previewId: record.previewId, target: safeOrigin(url) }, "warn")
  } })
  ses.protocol.handle(HTML_PREVIEW_SCHEME, (request) => serveRequest(record, request))
}

function hardenViewContents(record: RailPreviewRecord) {
  const wc = record.view.webContents
  hardenPreviewContents(wc, "rail-preview")
  // 拦 Cmd/Ctrl+P(打印)与 Cmd/Ctrl+S(保存)—— owner 裁决:viewer 的下载/打印通路全关。
  wc.on("before-input-event", (event: ElectronEvent, input: Input) => {
    if (!input.meta && !input.control) return
    const key = (input.key ?? "").toLowerCase()
    if (key === "p" || key === "s") event.preventDefault()
  })
  // #1936:装载态由这两个事件维护,只从 loading 走一次。子框架失败不算;ERR_ABORTED(-3)是被取消的
  // 那次导航(本视图的导航面全拒),不是这份文档装载失败。
  wc.on("did-finish-load", () => {
    if (record.closed || record.load !== "loading") return
    record.load = "ready"
    pushStatus(record)
    if (officeSubtypeOfKind(record.kind) !== null) void awaitOfficeSettled(record)
  })
  wc.on(
    "did-fail-load",
    (_event: ElectronEvent, errorCode: number, errorDescription: string, _url: string, isMainFrame: boolean) => {
      if (record.closed || record.load !== "loading" || !isMainFrame || errorCode === -3) return
      record.load = "failed"
      record.loadFailure = {
        code: typeof errorCode === "number" ? errorCode : -1,
        description: String(errorDescription ?? "").slice(0, 200),
      }
      writeLog("rail-preview", "load failed", { previewId: record.previewId, code: record.loadFailure.code }, "error")
      pushStatus(record)
    },
  )
  wc.on("render-process-gone", (_event: ElectronEvent, details: RenderProcessGoneDetails) => {
    writeLog(
      "rail-preview",
      "preview renderer gone",
      { previewId: record.previewId, reason: details?.reason ?? "unknown" },
      "error",
    )
    closeRecord(record, "crashed")
  })
}

// ---- 生命周期 ----

function closeRecord(record: RailPreviewRecord, reason: RailPreviewCloseReason) {
  if (record.closed) return
  record.closed = true
  tokens.delete(record.token)
  previews.delete(record.previewId)
  try {
    record.ses.protocol.unhandle(HTML_PREVIEW_SCHEME)
  } catch {
    // handler 已不在 —— 幂等
  }
  try {
    void record.ses
      .clearStorageData()
      .catch(() => {})
      .finally(() => removePartitionDir(record.partition))
  } catch {
    // best-effort —— 目录仍要试着收掉
    removePartitionDir(record.partition)
  }
  try {
    if (!record.win.isDestroyed()) record.win.contentView.removeChildView(record.view)
  } catch {
    // 窗口已销毁 —— 幂等
  }
  try {
    if (!record.view.webContents.isDestroyed()) record.view.webContents.close()
  } catch {
    // webContents 已关闭 —— 幂等
  }
  try {
    record.detach?.()
  } catch {
    // 宿主已销毁 —— 幂等
  }
  if (!record.sender.isDestroyed()) {
    const event: RailPreviewClosedEvent = { previewId: record.previewId, reason }
    record.sender.send("rail-preview-closed", event)
  }
  writeLog("rail-preview", "closed", { previewId: record.previewId, reason })
}

function sanitizeBounds(bounds: RailPreviewBounds): RailPreviewBounds | null {
  const nums = [bounds?.x, bounds?.y, bounds?.width, bounds?.height]
  if (nums.some((n) => typeof n !== "number" || !Number.isFinite(n))) return null
  return {
    x: Math.max(0, Math.round(bounds.x)),
    y: Math.max(0, Math.round(bounds.y)),
    width: Math.max(0, Math.round(bounds.width)),
    height: Math.max(0, Math.round(bounds.height)),
  }
}

/**
 * 打开一个右栏叠放预览。守卫全过才建 view(loud 拒绝,绝不带病叠放):
 * workspace 圈禁 + symlink/目录拒 + 32MB 预算;每个 sender 至多一个(唯一 preview surface,
 * 新开自动替换旧的)。成功只返回 opaque previewId —— token/URL 不过 IPC。
 */
/**
 * 每个 sender 的打开代数:每次打开(同步入口)与关闭都加一。产物打开要等复核,复核期间同一 renderer 若已开了
 * 别的预览或关掉了预览,这次打开就作废 —— 不建视图,也不替换掉后来的那个。
 */
const openGeneration = new WeakMap<WebContents, number>()
const nextOpenGeneration = (sender: WebContents) => {
  const next = (openGeneration.get(sender) ?? 0) + 1
  openGeneration.set(sender, next)
  return next
}

export function openRailPreview(
  sender: WebContents,
  workspaceDir: string,
  relPath: string,
  kind: RailPreviewKind,
  bounds: RailPreviewBounds,
): RailPreviewOpenResult {
  nextOpenGeneration(sender)
  return openRailPreviewNow(sender, workspaceDir, relPath, kind, bounds)
}

function openRailPreviewNow(
  sender: WebContents,
  workspaceDir: string,
  relPath: string,
  kind: RailPreviewKind,
  bounds: RailPreviewBounds,
): RailPreviewOpenResult {
  const refuse = (code: FileViewerRefusal): RailPreviewOpenResult => {
    writeLog("rail-preview", "open refused", { kind, code }, "warn")
    return { ok: false, code }
  }
  const win = electronRef.BrowserWindow.fromWebContents(sender)
  if (!win) return refuse("read-failed")
  // 占位矩形只做合法性校验;显示与坐标归协调器(native-view-coordinator)。
  if (!sanitizeBounds(bounds)) return refuse("read-failed")

  const resolved = resolveWorkspaceFile(workspaceDir, relPath)
  if (!resolved.ok) return refuse(resolved.code)
  if (resolved.file.size > FILE_VIEWER_DOC_MAX_BYTES) return refuse("too-large")

  // 唯一右栏 preview surface:同一 renderer 的旧叠放先销毁(reason=replaced)。
  for (const record of [...previews.values()]) if (record.sender === sender) closeRecord(record, "replaced")

  const token = crypto.randomBytes(16).toString("hex")
  const previewId = `rp_${crypto.randomBytes(6).toString("hex")}`
  const partition = `${RAIL_PREVIEW_PARTITION_PREFIX}${previewId}`
  const ses = electronRef.session.fromPartition(partition)

  const record: RailPreviewRecord = {
    previewId,
    token,
    kind,
    workspaceDir,
    rootRelPath: relPath,
    rootBytes: resolved.file.size,
    partition,
    ses,
    view: undefined as unknown as WebContentsViewT, // 紧随其后赋值(hardenSession 只用 ses/previewId)
    win,
    sender,
    closed: false,
    blockedPaths: [],
    load: "loading",
  }
  hardenSession(ses, record)

  const view = new electronRef.WebContentsView({
    webPreferences: {
      partition,
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      nodeIntegrationInWorker: false,
      nodeIntegrationInSubFrames: false,
      webviewTag: false,
      devTools: !electronRef.app.isPackaged,
      disableDialogs: true,
      safeDialogs: true,
      spellcheck: false,
      // plugins 只开在 pdf 载体的这个 view 上(内置 Chromium PDF viewer);主窗口不动。
      // Office 载体不需要插件面 —— 它是纯 DOM/canvas 渲染。
      plugins: kind === "pdf",
      // ⚠️ 刻意无 preload —— 与 html-preview-host 同一条铁律:预览上下文零 Code Puppy bridge。
    },
  })
  record.view = view
  hardenViewContents(record)

  win.contentView.addChildView(view)
  const onHostGone = () => closeRecord(record, "closed")
  win.once("closed", onHostGone)
  sender.once("destroyed", onHostGone)
  record.detach = () => {
    win.removeListener("closed", onHostGone)
    sender.removeListener("destroyed", onHostGone)
  }

  previews.set(previewId, record)
  tokens.set(token, record)
  // 新视图先隐藏;显不显示、画在哪由协调器按当前放置决定(design §4.3)。
  nativeViewCoordinator.viewOpened(win)

  const officeSubtype = officeSubtypeOfKind(kind)
  // Office 载体装的是**我们自己的宿主页**,工作区路径根本不进 URL(文档在定长地址上供给);
  // html/pdf 仍然直接装载那份文档本身。
  const target =
    officeSubtype !== null
      ? `${HTML_PREVIEW_SCHEME}://${token}/${OFFICE_PREVIEW_HOST_PATH}?kind=${officeSubtype}`
      : `${HTML_PREVIEW_SCHEME}://${token}/${relPath.split("/").map(encodeURIComponent).join("/")}${
          kind === "pdf" ? "#toolbar=0" : ""
        }`
  // 装载失败由 did-fail-load 落进记录并推送;这里只吞掉 loadURL 自己的 rejection。
  void Promise.resolve(view.webContents.loadURL(target)).catch(() => {})
  writeLog("rail-preview", "opened", { previewId, kind })
  return { ok: true, previewId }
}

export type RailPreviewArtifactOpenResult = RailPreviewOpenResult | { ok: false; code: "artifact-error"; reason: string }

/**
 * 右栏打开一个已落盘的运行产物(design §4.3):按 (directory, runId, artifactId) 解析 manifest,
 * 全量 sha256 复核为 verified 才交给同一个叠放载体;解析/复核失败原样带回原因,不展示。
 * 载体圈禁在该 run 目录内(html 的同伴资产也只能来自这里)。
 */
export async function openRailPreviewArtifact(
  sender: WebContents,
  directory: string,
  runId: string,
  artifactId: string,
  kind: RailPreviewKind,
  bounds: RailPreviewBounds,
): Promise<RailPreviewArtifactOpenResult> {
  const generation = nextOpenGeneration(sender)
  const resolved = resolveArtifact(directory, runId, artifactId)
  if (!resolved.ok) return { ok: false, code: "artifact-error", reason: resolved.reason }
  const checked = await verifyArtifact(directory, runId, artifactId)
  if (openGeneration.get(sender) !== generation) {
    writeLog("rail-preview", "open superseded", { kind })
    return { ok: false, code: "artifact-error", reason: "superseded by a newer preview" }
  }
  if (!checked.ok) return { ok: false, code: "artifact-error", reason: checked.reason }
  if (checked.entry.local.state !== "verified")
    return { ok: false, code: "artifact-error", reason: `artifact not verified (${checked.entry.local.state})` }
  const runDir = safeResolveInCodePuppy(directory, "runs", runId)
  if (!runDir) return { ok: false, code: "artifact-error", reason: "run directory escapes the project" }
  return openRailPreviewNow(sender, runDir, checked.entry.local.savedPath, kind, bounds)
}

/** 协调器的执行面之一:坐标(已乘缩放、已取整)。renderer 不再直接调用。 */
export function setRailPreviewBounds(previewId: string, bounds: RailPreviewBounds): { ok: boolean } {
  const record = previews.get(previewId)
  const box = sanitizeBounds(bounds)
  if (!record || record.closed || !box) return { ok: false }
  record.view.setBounds(box)
  return { ok: true }
}

/** 协调器的执行面之一:显隐(隐藏不销毁)。renderer 不再直接调用。 */
export function setRailPreviewVisible(previewId: string, visible: boolean): { ok: boolean } {
  const record = previews.get(previewId)
  if (!record || record.closed) return { ok: false }
  record.view.setVisible(visible === true)
  return { ok: true }
}

export function closeRailPreview(previewId: string): { ok: boolean } {
  const record = previews.get(previewId)
  if (!record) return { ok: false }
  nextOpenGeneration(record.sender)
  closeRecord(record, "closed")
  return { ok: true }
}

export function railPreviewStatus(previewId: string): RailPreviewStatus {
  const record = previews.get(previewId)
  if (!record) return { ok: false, reason: "unknown or closed preview" }
  const base = {
    ok: true as const,
    previewId,
    open: !record.closed,
    blockedPaths: [...record.blockedPaths],
    load: record.load,
    ...(record.loadFailure ? { loadFailure: { ...record.loadFailure } } : {}),
  }
  return officeSubtypeOfKind(record.kind) === null ? base : { ...base, office: record.office ?? { status: "pending" } }
}

/**
 * 宿主页的结局只接受已知形状:detail 截短、缺失能力名逐项截到 64 字符 ——
 * 宿主页说什么都不会成为 main 的行为。认不出的形状返回 undefined(记录保持 pending)。
 */
function officeOutcomeOf(raw: unknown): RailPreviewOfficeOutcome | undefined {
  if (!raw || typeof raw !== "object") return undefined
  const value = raw as { status?: unknown; code?: unknown; detail?: unknown; missing?: unknown }
  const detail = typeof value.detail === "string" ? value.detail.slice(0, 200) : ""
  if (value.status === "failed")
    return { status: "failed", code: typeof value.code === "string" ? value.code.slice(0, 64) : "RENDER_FAILED", detail }
  if (value.status !== "rendered") return undefined
  const missing = Array.isArray(value.missing)
    ? [...new Set(value.missing.filter((name): name is string => typeof name === "string" && name.length > 0).map((name) => name.slice(0, 64)))].slice(0, 32)
    : []
  return missing.length > 0 ? { status: "rendered", detail, missing } : { status: "rendered", detail }
}

/**
 * #1936(design §4.11):宿主页没有 preload,结局经现有的 executeJavaScript 读通道告知 ——
 * 宿主页挂的 `__codepuppyOfficeSettled` 在落定时兑现,main 在 did-finish-load 之后 await 它一次,
 * 写进记录再推送。视图销毁时这次等待随之失败,记录保持 pending;不设计时器,不推断成功。
 */
async function awaitOfficeSettled(record: RailPreviewRecord): Promise<void> {
  if (record.closed || record.view.webContents.isDestroyed()) return
  let raw: unknown
  try {
    raw = await record.view.webContents.executeJavaScript("window.__codepuppyOfficeSettled", false)
  } catch {
    return
  }
  const outcome = officeOutcomeOf(raw)
  if (record.closed || !outcome) return
  record.office = outcome
  pushStatus(record)
}

export function closeAllRailPreviews() {
  for (const record of [...previews.values()]) closeRecord(record, "shutdown")
}

// ---- IPC ----

const str = (v: unknown): v is string => typeof v === "string" && v.length > 0

export function registerRailPreviewIpcHandlers() {
  electronRef.ipcMain.handle(
    "rail-preview-open",
    (e: IpcMainInvokeEvent, dir: unknown, rel: unknown, kind: unknown, bounds: unknown) =>
      str(dir) && str(rel) && isRailPreviewKind(kind)
        ? openRailPreview(e.sender, dir, rel, kind, bounds as RailPreviewBounds)
        : ({ ok: false, code: "invalid-path" } satisfies RailPreviewOpenResult),
  )
  electronRef.ipcMain.handle(
    "rail-preview-open-artifact",
    async (e: IpcMainInvokeEvent, dir: unknown, runId: unknown, artifactId: unknown, kind: unknown, bounds: unknown) =>
      str(dir) && str(runId) && str(artifactId) && isRailPreviewKind(kind)
        ? await openRailPreviewArtifact(e.sender, dir, runId, artifactId, kind, bounds as RailPreviewBounds)
        : ({ ok: false, code: "invalid-path" } satisfies RailPreviewOpenResult),
  )
  electronRef.ipcMain.handle("rail-preview-close", (_e: IpcMainInvokeEvent, previewId: unknown) =>
    str(previewId) ? closeRailPreview(previewId) : { ok: false as const },
  )
  electronRef.ipcMain.handle("rail-preview-status", (_e: IpcMainInvokeEvent, previewId: unknown) =>
    str(previewId) ? railPreviewStatus(previewId) : ({ ok: false, reason: "invalid arguments" } satisfies RailPreviewStatus),
  )
}

nativeViewCoordinator.register("railPreview", {
  ids: (win) => [...previews.values()].filter((record) => !record.closed && record.win === win).map((record) => record.previewId),
  setBounds: (previewId, bounds) => void setRailPreviewBounds(previewId, bounds),
  setVisible: (previewId, visible) => void setRailPreviewVisible(previewId, visible),
})
