// REQ-108(alpha-code#244)—— 右栏文件查看器的跨运行时契约。
// main(workspace-file-service / rail-preview-host)与 renderer(session-rail/files 查看器)
// 共用:预算、拒绝码、IPC 结果形状。零 electron、零 node 依赖(与 html-preview.ts 同纪律)。
//
// 路径纪律:renderer 只持 workspace 相对路径;绝对路径、fd、token 永不过 IPC。
// 所有校验(realpath / symlink / 类型 / 大小 / range)在 main 侧执行,拒绝 fail-closed。

// ---- 预算(实现契约钉死;帧内数字是演示值,这里才是真源)----

/** 文本族(markdown/code/json/csv/text)完整预览预算;超过走「过大 → 节选」。 */
export const FILE_VIEWER_TEXT_MAX_BYTES = 4 * 1024 * 1024
/** 过大文本的开头节选预算。 */
export const FILE_VIEWER_EXCERPT_BYTES = 256 * 1024
/** 图片内联预算(与 artifact 二进制预览上限同值)。 */
export const FILE_VIEWER_IMAGE_MAX_BYTES = 20 * 1024 * 1024
/** html/pdf/office 叠放载体的根文档预算(与既有隔离 HTML host 的 32MB 口径一致)。 */
export const FILE_VIEWER_DOC_MAX_BYTES = 32 * 1024 * 1024
/** 单次 chunk 读取上限(main 侧强制;renderer 请求更大也会被夹到这个值)。 */
export const FILE_VIEWER_CHUNK_BYTES = 256 * 1024
/** 单个读取会话累计可读上限(fail-closed:失控的拉取循环在 main 被停)。 */
export const FILE_VIEWER_READ_TOTAL_CAP = 32 * 1024 * 1024
/** 每个 renderer(sender)同时允许的读取会话数。 */
export const FILE_VIEWER_MAX_READS = 4

// ---- 拒绝码(fail-closed 的枚举;renderer 据此选状态与文案,不解析散文)----

export type FileViewerRefusal =
  /** 路径不是安全的 workspace 相对路径(绝对、穿越、空段、NUL…)。 */
  | "invalid-path"
  | "not-found"
  /** 目录输入(AC4:目录一律拒)。 */
  | "not-a-file"
  /** 叶子是 symlink(AC4:不跟随、不读取、不转交)。 */
  | "symlink"
  /** realpath 解析落在 workspace 之外(含父目录 symlink 逃逸)。 */
  | "escapes-workspace"
  /** 校验与 open 之间文件身份变化(替换竞态,AC4)。 */
  | "identity-changed"
  /** 超出该载体的预算(叠放载体 / 保存副本等整文件动作)。 */
  | "too-large"
  /** 并发会话上限。 */
  | "busy"
  | "read-failed"

// ---- 读取会话(有界 range 读,AC5)----

export type WorkspaceFileOpenResult =
  | { ok: true; readId: string; totalBytes: number }
  | { ok: false; code: FileViewerRefusal }

export type WorkspaceFileChunkResult =
  /** bytes 为空且 eof=true 表示已读完。 */
  | { ok: true; bytes: Uint8Array; eof: boolean }
  | { ok: false; code: FileViewerRefusal }

export type WorkspaceFileActionResult = { ok: true } | { ok: false; code: FileViewerRefusal }

/** 只查状态(不读内容、不开 fd):产物页本机产物行的「文件缺失」与查看器打开时用同一个守卫判定。 */
export type WorkspaceFileStatResult = { ok: true; size: number } | { ok: false; code: FileViewerRefusal }

/** #1922:当前内容的 sha256(与 stat 同一个守卫,只读、流式);「已检查」据此核对文档工具回执。 */
export type WorkspaceFileDigestResult = { ok: true; sha256: string } | { ok: false; code: FileViewerRefusal }

// ---- 右栏叠放预览(html/pdf;WebContentsView)----

/**
 * 叠放载体的形态。`office-*` 三种由 **OOXML 结构检测的结论**决定,绝不由扩展名合成
 * (#1229);它们共用一个宿主页,子类型经 URL query 传给它。
 */
export type RailPreviewKind = "html" | "pdf" | "office-docx" | "office-pptx" | "office-xlsx"

export const RAIL_PREVIEW_KINDS: readonly RailPreviewKind[] = [
  "html",
  "pdf",
  "office-docx",
  "office-pptx",
  "office-xlsx",
]

export function isRailPreviewKind(value: unknown): value is RailPreviewKind {
  return typeof value === "string" && (RAIL_PREVIEW_KINDS as readonly string[]).includes(value)
}

/** `office-docx` → `docx`;非 Office 载体返回 null。 */
export function officeSubtypeOfKind(kind: RailPreviewKind): "docx" | "pptx" | "xlsx" | null {
  if (kind === "office-docx") return "docx"
  if (kind === "office-pptx") return "pptx"
  if (kind === "office-xlsx") return "xlsx"
  return null
}

export type RailPreviewBounds = { x: number; y: number; width: number; height: number }

/**
 * 右栏原生预览的缩放(#1926,DESIGN-v033-shell-layout-a11y §4.6)。默认适合宽度;百分比只取 ZOOM_STEPS 里的档位。
 * 属于这一次打开的预览,不持久化、不进历史。
 */
export type RailPreviewZoom = { kind: "fit-width" } | { kind: "percent"; value: ZoomStep }
export const ZOOM_STEPS = [50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300] as const
export type ZoomStep = (typeof ZOOM_STEPS)[number]

/** 只认这两种形状;合法值重新构造一份(多余的键不带出去)。 */
export function railPreviewZoomOf(value: unknown): RailPreviewZoom | undefined {
  if (!value || typeof value !== "object") return undefined
  const zoom = value as { kind?: unknown; value?: unknown }
  if (zoom.kind === "fit-width") return { kind: "fit-width" }
  if (zoom.kind === "percent" && (ZOOM_STEPS as readonly unknown[]).includes(zoom.value)) return { kind: "percent", value: zoom.value as ZoomStep }
  return undefined
}

export type RailPreviewOpenResult =
  | { ok: true; previewId: string }
  | { ok: false; code: FileViewerRefusal }

export type RailPreviewCloseReason = "closed" | "crashed" | "shutdown" | "replaced"

export type RailPreviewClosedEvent = { previewId: string; reason: RailPreviewCloseReason }

/** blockedPaths 语义与 HtmlPreviewStatus 相同:相对路径或外部 origin,绝无 token/绝对路径。 */
/**
 * Office 宿主页的结局(#1229)。叠放层的内容在另一个进程,renderer 的 DOM 里没有它的节点 ——
 * 「画出来了没有」只能由 main 读宿主页写下的结论再转告。`pending` = 还在渲染;
 * `failed` ⇒ 右栏换回文字提取兜底(而不是让用户对着一块空白等)。
 */
export type RailPreviewOfficeOutcome =
  | { status: "pending" }
  /** `missing`(#1964):宿主页上报的缺失能力名,每项截到 64 字符;没有缺失时不带。 */
  | { status: "rendered"; detail: string; missing?: string[] }
  | { status: "failed"; code: string; detail: string }

/** 装载态(#1936):main 由 did-finish-load / did-fail-load 维护,只从 loading 走到其余二者之一。 */
export type RailPreviewLoad = "loading" | "ready" | "failed"

export type RailPreviewStatus =
  | {
      ok: true
      previewId: string
      open: boolean
      blockedPaths: string[]
      load: RailPreviewLoad
      /** 仅 load === "failed" 时存在:Chromium 的错误码与描述。 */
      loadFailure?: { code: number; description: string }
      /** 仅 office 载体存在。 */
      office?: RailPreviewOfficeOutcome
    }
  | { ok: false; reason: string }

/**
 * 状态变了(#1936,取代轮询):main 在装载完成、装载失败、Office 结局落定、被拦路径新增一条时
 * 推送;renderer 收到后读一次状态。
 */
export type RailPreviewStatusChangedEvent = { previewId: string }

/**
 * 右栏原生预览里按下的应用级快捷键(⌘K、⌘1…):预览是独立的 WebContentsView,按键到不了窗口的 renderer,
 * main 转给发起它的 renderer,由 renderer 既有的快捷键匹配器裁决(键位表只有 renderer 一份)。
 */
export type RailPreviewKeyEvent = {
  previewId: string
  key: string
  code: string
  ctrlKey: boolean
  metaKey: boolean
  shiftKey: boolean
  altKey: boolean
}

/** 键盘焦点交给谁:窗口的 renderer(搜索框等要接键),或回到预览本身。 */
export type RailPreviewFocusTarget = "host" | "preview"
