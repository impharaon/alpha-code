import { hardenPreviewSession, hardenPreviewContents, menuAcceleratorSignatures, previewAppShortcut } from "./preview-isolation"
import { menuPlatform } from "./platform"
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
// 一律 `#toolbar=0&view=FitH` 装载(下载/打印按钮整条不存在;#1926 适合宽度,改宽后阅读器自己重新适配);纵深:before-input-event 拦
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
  HUGE_DECK_SLIDES,
  OFFICE_PREVIEW_ASSETS,
  OFFICE_PREVIEW_CSP,
  OFFICE_PREVIEW_DOCUMENT_PATH,
  OFFICE_PREVIEW_HOST_PATH,
  OFFICE_PREVIEW_OUT_DIR,
  OFFICE_PREVIEW_PREFIX,
  isOfficePreviewTarget,
  type HighFidelityOpenResult,
  type OfficePreviewTarget,
  type PptxPreviewPlan,
} from "../shared/office-preview"
import { detectOoxmlContainer } from "../../../ext/host/shared/ooxml"
import {
  DOCUMENT_PREVIEW_JOB_PREFIX,
  isConvertPdfResult,
  type ConvertPdfInput,
} from "../../../util/src/codepuppy-document"
import {
  FILE_VIEWER_DOC_MAX_BYTES,
  isRailPreviewKind,
  officeSubtypeOfKind,
  type FileViewerRefusal,
  type RailPreviewLoad,
  type RailPreviewOfficeOutcome,
  type RailPreviewFocusTarget,
  type RailPreviewKeyEvent,
  type RailPreviewStatusChangedEvent,
  type RailPreviewBounds,
  type RailPreviewClosedEvent,
  type RailPreviewCloseReason,
  type RailPreviewKind,
  type RailPreviewOpenResult,
  type RailPreviewStatus,
  type RailPreviewZoom,
  railPreviewZoomOf,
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
  /** #1964 §4.12:高保真暂存视图 —— 隐藏、不替换当前预览;被认领才成为这个 sender 的当前预览。 */
  staged: boolean
  /** 视图当前是否显示(协调器经 setVisible 决定;新视图先隐藏)。 */
  shown: boolean
  /** renderer 要把键盘焦点还给预览,但视图此刻还被强模态藏着:显示出来时再给。 */
  focusOnShow: boolean
  /** 装载落定(或视图关闭)时回调一次;暂存等待用。 */
  loaded?: (load: RailPreviewLoad) => void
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
  const menuOwned = menuAcceleratorSignatures(menuPlatform())
  // 拦 Cmd/Ctrl+P(打印)与 Cmd/Ctrl+S(保存)—— owner 裁决:viewer 的下载/打印通路全关。
  wc.on("before-input-event", (event: ElectronEvent, input: Input) => {
    if (input.meta || input.control) {
      const key = (input.key ?? "").toLowerCase()
      if (key === "p" || key === "s") return event.preventDefault()
    }
    // 预览拿着键盘焦点时,窗口 renderer 的快捷键(⌘K、⌘1…)收不到按键:转给发起它的 renderer 裁决。
    // 不拦页面(文本编辑键本就不转);原生菜单已经会触发的快捷键也不转(否则命令跑两次)。
    const shortcut = previewAppShortcut(input, menuOwned)
    if (shortcut && !record.closed && !record.sender.isDestroyed()) {
      const forwarded: RailPreviewKeyEvent = { previewId: record.previewId, ...shortcut }
      record.sender.send("rail-preview-key", forwarded)
    }
  })
  // #1936:装载态由这两个事件维护,只从 loading 走一次。子框架失败不算;ERR_ABORTED(-3)是被取消的
  // 那次导航(本视图的导航面全拒),不是这份文档装载失败。
  wc.on("did-finish-load", () => {
    if (record.closed || record.load !== "loading") return
    record.load = "ready"
    record.loaded?.("ready")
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
      record.loaded?.("failed")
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
  record.loaded?.("failed")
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
/** #1964 §4.12:每个 sender 在途的高保真转换;同一 renderer 再开、关预览时取消它(打开代数同样作用于暂存)。 */
const highFidelityInFlight = new WeakMap<WebContents, AbortController>()
const nextOpenGeneration = (sender: WebContents) => {
  const next = (openGeneration.get(sender) ?? 0) + 1
  openGeneration.set(sender, next)
  highFidelityInFlight.get(sender)?.abort()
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

  // 唯一右栏 preview surface:同一 renderer 的旧叠放(含暂存)先销毁(reason=replaced)。
  for (const record of [...previews.values()]) if (record.sender === sender) closeRecord(record, "replaced")
  const record = createPreview(sender, win, workspaceDir, relPath, kind, resolved.file.size, false)
  return { ok: true, previewId: record.previewId }
}

function createPreview(
  sender: WebContents,
  win: BrowserWindowT,
  workspaceDir: string,
  relPath: string,
  kind: RailPreviewKind,
  rootBytes: number,
  staged: boolean,
): RailPreviewRecord {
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
    rootBytes,
    partition,
    ses,
    view: undefined as unknown as WebContentsViewT, // 紧随其后赋值(hardenSession 只用 ses/previewId)
    win,
    sender,
    closed: false,
    blockedPaths: [],
    load: "loading",
    staged,
    shown: false,
    focusOnShow: false,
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
          kind === "pdf" ? "#toolbar=0&view=FitH" : ""
        }`
  // 装载失败由 did-fail-load 落进记录并推送;这里只吞掉 loadURL 自己的 rejection。
  void Promise.resolve(view.webContents.loadURL(target)).catch(() => {})
  writeLog("rail-preview", staged ? "staged" : "opened", { previewId, kind })
  return record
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
  // #1964 §4.12 认领:renderer 的占位换到暂存视图,协调器要显示它 —— 在 main 一步完成换手:暂存视图成为这个
  // sender 的当前预览,之后关掉原来的那个。显隐仍只由协调器决定(ADR-058 决定 3)。
  if (visible === true && record.staged) {
    record.staged = false
    for (const other of [...previews.values()])
      if (other !== record && other.sender === record.sender) closeRecord(other, "replaced")
    writeLog("rail-preview", "staged preview claimed", { previewId })
  }
  record.view.setVisible(visible === true)
  record.shown = visible === true
  if (record.shown && record.focusOnShow) {
    record.focusOnShow = false
    record.view.webContents.focus()
  }
  return { ok: true }
}

/**
 * 键盘焦点在窗口 renderer 与预览之间的交接(应用级快捷键转发之后):
 * host = 搜索框等要接键,把原生焦点给发起它的 renderer;preview = 还给预览,预览被强模态藏着时等它显示出来再给。
 * 只有发起这个预览的 renderer 能动它。
 */
export function focusRailPreview(sender: WebContents, previewId: string, target: RailPreviewFocusTarget): { ok: boolean } {
  const record = previews.get(previewId)
  if (!record || record.closed || record.sender !== sender || sender.isDestroyed()) return { ok: false }
  if (target === "host") {
    record.focusOnShow = false
    sender.focus()
    return { ok: true }
  }
  if (record.shown) record.view.webContents.focus()
  else record.focusOnShow = true
  return { ok: true }
}

/** Chromium 内置 PDF 阅读器(mime handler 扩展)的 origin:它的界面与缩放接口住在这个扩展 frame 里。 */
const PDF_VIEWER_ORIGIN = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/"

/**
 * #1926 PDF 缩放。S1 实测(Electron 42.3.3,DESIGN-v033-shell-layout-a11y §2.7):页面缩放因子不缩 PDF 文档
 * (阅读器反过来把自己的缩放写进因子);阅读器自己的 viewport 接口能缩放,并按比例保留顶端的阅读位置,
 * 不需要重新装载。接口或阅读位置读不到 ⇒ 这一次不缩放,如实回 false(不跳回第 1 页)。
 * 只拼校验后重新序列化的值,不拼任何来自页面或文件的字符串。
 */
function pdfZoomScript(zoom: RailPreviewZoom): string {
  return `(() => {
  const viewport = document.querySelector("pdf-viewer")?.viewport_
  if (!viewport || typeof viewport.setZoom !== "function" || typeof viewport.setFittingType !== "function" || !viewport.position) return false
  const zoom = ${JSON.stringify(zoom)}
  if (zoom.kind === "fit-width") viewport.setFittingType("fit-to-width")
  else viewport.setZoom(zoom.value / 100)
  return true
})()`
}

/**
 * #1926(design §4.6):缩放已装载的原生视图。html / docx / xlsx 的百分比走页面缩放因子;Office 先让宿主页收模式
 * (docx 停掉自己的适配,pptx 由查看器自己缩放,缩放因子保持 1);pdf 走内置阅读器。没有这个视图、还在装载、
 * 宿主页还没挂上缩放入口 ⇒ { ok:false },调用方的工具条留在原值。
 */
export async function setRailPreviewZoom(previewId: string, zoom: RailPreviewZoom): Promise<{ ok: boolean }> {
  const record = previews.get(previewId)
  if (!record || record.closed || record.load !== "ready" || record.view.webContents.isDestroyed()) return { ok: false }
  const wc = record.view.webContents
  try {
    if (record.kind === "pdf") {
      const viewer = wc.mainFrame.framesInSubtree.find((frame) => frame.url.startsWith(PDF_VIEWER_ORIGIN))
      if (!viewer) return { ok: false }
      return { ok: (await viewer.executeJavaScript(pdfZoomScript(zoom))) === true && !record.closed }
    }
    const subtype = officeSubtypeOfKind(record.kind)
    if (subtype !== null) {
      const accepted = await wc.executeJavaScript(
        `typeof window.__codepuppyOfficeZoom === "function" && window.__codepuppyOfficeZoom(${JSON.stringify(zoom)}) === true`,
        false,
      )
      if (accepted !== true || record.closed) return { ok: false }
    }
    wc.setZoomFactor(zoom.kind === "percent" && subtype !== "pptx" ? zoom.value / 100 : 1)
    return { ok: true }
  } catch {
    return { ok: false }
  }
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

// ---- #1964 design §4.12:PPTX 高保真通道(计划、围栏内转换、校验与缓存、暂存视图)----

export type RailPreviewHighFidelity = {
  /** `runtimes-ipc` 的就绪判据;不就绪返回 undefined。 */
  libreoffice: () => { executable: string; pinSha256: string } | undefined
  /** 随包的 Office Python(与文档 `environment` 回答同一来源)。 */
  python: () => string | undefined
  /** `cache/office-preview`(ADR-052 可重建层)。 */
  cacheDir: () => string
  /** `runtimes/document-runtime/jobs`:ext 的预览作业目录只能落在它下面。 */
  jobsDir: () => string
  /** 插件 RPC `codepuppy.document-preview/convertPdf`;结果由这里校验,不信任。 */
  convert: (input: ConvertPdfInput, directory: string, signal: AbortSignal) => Promise<unknown>
}

let highFidelity: RailPreviewHighFidelity | undefined
export function configureRailPreviewHighFidelity(deps: RailPreviewHighFidelity | undefined) {
  highFidelity = deps
}

type ResolvedTarget = { ok: true; abs: string; size: number } | { ok: false }

async function resolvePreviewTarget(target: OfficePreviewTarget): Promise<ResolvedTarget> {
  if (target.kind === "workspace") {
    const resolved = resolveWorkspaceFile(target.directory, target.relPath)
    return resolved.ok && resolved.file.size <= FILE_VIEWER_DOC_MAX_BYTES ? { ok: true, abs: resolved.file.abs, size: resolved.file.size } : { ok: false }
  }
  if (!resolveArtifact(target.directory, target.runId, target.artifactId).ok) return { ok: false }
  const checked = await verifyArtifact(target.directory, target.runId, target.artifactId)
  if (!checked.ok || checked.entry.local.state !== "verified") return { ok: false }
  const runDir = safeResolveInCodePuppy(target.directory, "runs", target.runId)
  if (!runDir) return { ok: false }
  const resolved = resolveWorkspaceFile(runDir, checked.entry.local.savedPath)
  return resolved.ok && resolved.file.size <= FILE_VIEWER_DOC_MAX_BYTES ? { ok: true, abs: resolved.file.abs, size: resolved.file.size } : { ok: false }
}

const sha256Of = (bytes: Uint8Array) => crypto.createHash("sha256").update(bytes).digest("hex")
const cacheNameOf = (sourceSha256: string, pinSha256: string) => `${sourceSha256}.${pinSha256}.pdf`

function cachedPdf(file: string): boolean {
  try {
    // 查看器只装载不超过 FILE_VIEWER_DOC_MAX_BYTES 的文件;更大的缓存装不出来,不算命中。
    if (fs.statSync(file).size > FILE_VIEWER_DOC_MAX_BYTES) return false
    const fd = fs.openSync(file, "r")
    try {
      const head = Buffer.alloc(5)
      return fs.readSync(fd, head, 0, 5, 0) === 5 && head.toString("latin1") === "%PDF-"
    } finally {
      fs.closeSync(fd)
    }
  } catch {
    return false
  }
}

async function readPptx(target: OfficePreviewTarget): Promise<{ ok: true; abs: string; bytes: Uint8Array; slides: number } | { ok: false }> {
  const source = await resolvePreviewTarget(target)
  if (!source.ok) return { ok: false }
  let bytes: Uint8Array
  try {
    bytes = new Uint8Array(fs.readFileSync(source.abs))
  } catch {
    return { ok: false }
  }
  const detection = await detectOoxmlContainer(bytes)
  if (detection.status !== "detected" || detection.subtype !== "pptx") return { ok: false }
  return { ok: true, abs: source.abs, bytes, slides: detection.slides ?? 0 }
}

/** 零成本计划:不下载、不解压、不转换;只读就绪判据、中央目录的幻灯片数与缓存。 */
export async function railPreviewPlan(target: unknown): Promise<PptxPreviewPlan> {
  if (!isOfficePreviewTarget(target)) return { engine: "native", reason: "invalid" }
  const ready = highFidelity?.libreoffice()
  if (!highFidelity || !ready || !highFidelity.python()) return { engine: "native", reason: "runtime-not-ready" }
  const source = await readPptx(target)
  if (!source.ok) return { engine: "native", reason: "invalid" }
  if (source.slides >= HUGE_DECK_SLIDES) return { engine: "native", reason: "huge-deck" }
  const cached = cachedPdf(path.join(highFidelity.cacheDir(), cacheNameOf(sha256Of(source.bytes), ready.pinSha256)))
  return { engine: "pdf", cached, slides: source.slides }
}

/**
 * ext 交回的回执只当线索:作业目录必须是 `jobs/preview-*` 的直接子目录,PDF 经 realpath 后在它之内、以 `%PDF-` 开头、
 * sha256 与回执相同(校验方式照抄 document-runtime 的探针校验)。通过后先写临时文件再原子改名进缓存;
 * 无论通过与否,这次的作业目录都删掉。
 */
function cacheConverted(raw: unknown, jobsDir: string, cacheDir: string, name: string): HighFidelityOpenResult | undefined {
  if (!isConvertPdfResult(raw)) return { ok: false, code: "conversion-failed", detail: "invalid conversion receipt" }
  if (raw.status === "failed")
    return raw.code === "source-changed"
      ? { ok: false, code: "source-changed", detail: raw.detail.slice(0, 200) }
      : { ok: false, code: "conversion-failed", detail: `${raw.code}: ${raw.detail}`.slice(0, 200) }
  let jobRoot: string
  try {
    jobRoot = fs.realpathSync(raw.jobRoot)
    if (path.dirname(jobRoot) !== fs.realpathSync(jobsDir) || !path.basename(jobRoot).startsWith(DOCUMENT_PREVIEW_JOB_PREFIX))
      return { ok: false, code: "conversion-failed", detail: "conversion job is outside the preview job root" }
  } catch {
    return { ok: false, code: "conversion-failed", detail: "conversion job is missing" }
  }
  try {
    const pdf = fs.realpathSync(raw.pdfPath)
    const inside = path.relative(jobRoot, pdf)
    if (path.isAbsolute(inside) || inside === ".." || inside.startsWith(`..${path.sep}`))
      return { ok: false, code: "conversion-failed", detail: "converted PDF escaped its job" }
    if (fs.statSync(pdf).size > FILE_VIEWER_DOC_MAX_BYTES)
      return { ok: false, code: "conversion-failed", detail: "converted PDF is larger than the viewer can open" }
    const bytes = fs.readFileSync(pdf)
    if (!bytes.length || !bytes.subarray(0, 5).equals(Buffer.from("%PDF-")) || sha256Of(bytes) !== raw.pdfSha256)
      return { ok: false, code: "conversion-failed", detail: "converted PDF identity mismatch" }
    fs.mkdirSync(cacheDir, { recursive: true })
    const temporary = path.join(cacheDir, `.${name}.${crypto.randomBytes(6).toString("hex")}.tmp`)
    try {
      fs.writeFileSync(temporary, bytes, { mode: 0o600 })
      fs.renameSync(temporary, path.join(cacheDir, name))
    } catch (error) {
      fs.rmSync(temporary, { force: true })
      return { ok: false, code: "conversion-failed", detail: `cache write failed: ${(error as Error).message}`.slice(0, 200) }
    }
    return undefined
  } catch (error) {
    return { ok: false, code: "conversion-failed", detail: String((error as Error)?.message ?? error).slice(0, 200) }
  } finally {
    fs.rmSync(jobRoot, { recursive: true, force: true })
  }
}

/**
 * 暂存一个**隐藏**的 pdf 视图,不关当前预览(现有打开入口会先关旧的 —— 读者正看着的原生预览就没了)。
 * 每个 sender 至多一个暂存视图,再暂存先销毁上一个。圈禁、预算、会话加固与现有打开同一套。
 */
export function stageRailPreview(
  sender: WebContents,
  input: { root: string; relPath: string; kind: "pdf" },
): RailPreviewRecord | undefined {
  const win = electronRef.BrowserWindow.fromWebContents(sender)
  if (!win) return undefined
  const resolved = resolveWorkspaceFile(input.root, input.relPath)
  if (!resolved.ok || resolved.file.size > FILE_VIEWER_DOC_MAX_BYTES) return undefined
  for (const record of [...previews.values()]) if (record.sender === sender && record.staged) closeRecord(record, "replaced")
  return createPreview(sender, win, input.root, input.relPath, input.kind, resolved.file.size, true)
}

const loadOf = (record: RailPreviewRecord) =>
  new Promise<RailPreviewLoad>((resolve) => {
    if (record.closed) return resolve("failed")
    if (record.load !== "loading") return resolve(record.load)
    record.loaded = resolve
  })

/**
 * 转换 → 校验 → 缓存 → 暂存 → 就绪,才返回暂存视图的 id;缓存命中直接暂存,不调 ext。
 * 发起之后同一 renderer 若已开了别的预览或关了预览,这次作废(在途转换以 AbortSignal 取消,暂存视图销毁)。
 */
export async function openRailPreviewHighFidelity(
  sender: WebContents,
  target: unknown,
  bounds: RailPreviewBounds,
): Promise<HighFidelityOpenResult> {
  if (!isOfficePreviewTarget(target) || !sanitizeBounds(bounds) || !electronRef.BrowserWindow.fromWebContents(sender))
    return { ok: false, code: "invalid" }
  const deps = highFidelity
  const ready = deps?.libreoffice()
  const python = deps?.python()
  if (!deps || !ready || !python) return { ok: false, code: "runtime-not-ready" }
  // 这也是一次打开:还在核验的产物打开等更早的打开就此作废(不在 PDF 底下再冒出一个原生视图);上一个高保真转换一并取消。
  const generation = nextOpenGeneration(sender)
  const controller = new AbortController()
  highFidelityInFlight.set(sender, controller)
  const current = () => !controller.signal.aborted && (openGeneration.get(sender) ?? 0) === generation
  const superseded: HighFidelityOpenResult = { ok: false, code: "invalid", detail: "superseded by a newer preview" }
  try {
    const source = await readPptx(target)
    if (!source.ok) return { ok: false, code: "invalid" }
    if (!current()) return superseded
    const name = cacheNameOf(sha256Of(source.bytes), ready.pinSha256)
    const cacheDir = deps.cacheDir()
    if (!cachedPdf(path.join(cacheDir, name))) {
      let raw: unknown
      try {
        raw = await deps.convert(
          { sourcePath: source.abs, sourceSha256: sha256Of(source.bytes), python, soffice: ready.executable },
          target.directory,
          controller.signal,
        )
      } catch (error) {
        if (!current()) return superseded
        return { ok: false, code: "conversion-failed", detail: String((error as Error)?.message ?? error).slice(0, 200) }
      }
      const failure = cacheConverted(raw, deps.jobsDir(), cacheDir, name)
      if (failure) {
        writeLog("rail-preview", "high fidelity conversion failed", { code: failure.ok ? "" : failure.code }, "warn")
        return failure
      }
    }
    if (!current()) return superseded
    const staged = stageRailPreview(sender, { root: cacheDir, relPath: name, kind: "pdf" })
    if (!staged) return { ok: false, code: "conversion-failed", detail: "cached PDF could not be opened" }
    // 作废(新的打开、关掉预览)落在装载途中:暂存视图立刻销毁,不等它装载完。
    const dispose = () => closeRecord(staged, "closed")
    controller.signal.addEventListener("abort", dispose, { once: true })
    const load = await loadOf(staged)
    controller.signal.removeEventListener("abort", dispose)
    if (load !== "ready" || !current()) {
      closeRecord(staged, "closed")
      return current() ? { ok: false, code: "conversion-failed", detail: staged.loadFailure?.description ?? "staged preview did not load" } : superseded
    }
    return { ok: true, previewId: staged.previewId }
  } finally {
    if (highFidelityInFlight.get(sender) === controller) highFidelityInFlight.delete(sender)
  }
}

/**
 * 启动清扫:上次运行里 ext 已转换完、main 却没来得及收走(取消、崩溃)的 `jobs/preview-*` 作业目录。
 * 只碰预览作业的前缀,文档会话的作业目录不在这里管。
 */
export function purgeRailPreviewJobs() {
  const jobs = highFidelity?.jobsDir()
  if (!jobs) return
  let entries: string[]
  try {
    entries = fs.readdirSync(jobs)
  } catch {
    return
  }
  for (const entry of entries) {
    if (!entry.startsWith(DOCUMENT_PREVIEW_JOB_PREFIX)) continue
    try {
      fs.rmSync(path.join(jobs, entry), { recursive: true, force: true, maxRetries: 3 })
    } catch {
      // 下次再说
    }
  }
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
  electronRef.ipcMain.handle("rail-preview-plan", async (_e: IpcMainInvokeEvent, target: unknown) => await railPreviewPlan(target))
  electronRef.ipcMain.handle(
    "rail-preview-open-high-fidelity",
    async (e: IpcMainInvokeEvent, target: unknown, bounds: unknown) =>
      await openRailPreviewHighFidelity(e.sender, target, bounds as RailPreviewBounds),
  )
  electronRef.ipcMain.handle("rail-preview-close", (_e: IpcMainInvokeEvent, previewId: unknown) =>
    str(previewId) ? closeRailPreview(previewId) : { ok: false as const },
  )
  electronRef.ipcMain.handle("rail-preview-focus", (e: IpcMainInvokeEvent, previewId: unknown, target: unknown) =>
    str(previewId) && (target === "host" || target === "preview")
      ? focusRailPreview(e.sender, previewId, target)
      : { ok: false as const },
  )
  electronRef.ipcMain.handle("rail-preview-set-zoom", async (_e: IpcMainInvokeEvent, previewId: unknown, zoom: unknown) => {
    const valid = railPreviewZoomOf(zoom)
    return str(previewId) && valid ? await setRailPreviewZoom(previewId, valid) : { ok: false as const }
  })
  electronRef.ipcMain.handle("rail-preview-status", (_e: IpcMainInvokeEvent, previewId: unknown) =>
    str(previewId) ? railPreviewStatus(previewId) : ({ ok: false, reason: "invalid arguments" } satisfies RailPreviewStatus),
  )
}

nativeViewCoordinator.register("railPreview", {
  ids: (win) => [...previews.values()].filter((record) => !record.closed && record.win === win).map((record) => record.previewId),
  setBounds: (previewId, bounds) => void setRailPreviewBounds(previewId, bounds),
  setVisible: (previewId, visible) => void setRailPreviewVisible(previewId, visible),
})
