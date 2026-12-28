// Office 版式宿主页与装载它的一方之间的约定:页面的地址、文件表、CSP、能画的类型和缩放的形状。纯常量与纯函数,零依赖:
// 宿主页(隔离的视图里)、旧端的 main 与构建脚本都读这一份。

/** Office 宿主页与它的资产在 URL 里的固定前缀。工作区文件永远不经这个前缀供给。 */
export const OFFICE_PREVIEW_PREFIX = "__codepuppy_office__"

/** 宿主页地址(不含 scheme/token)。 */
export const OFFICE_PREVIEW_HOST_PATH = `${OFFICE_PREVIEW_PREFIX}/host.html`

/** 文档字节的固定地址 —— **工作区相对路径从不出现在 URL 里**,由 main 侧按记录解析。 */
export const OFFICE_PREVIEW_DOCUMENT_PATH = `${OFFICE_PREVIEW_PREFIX}/document`

/**
 * 宿主页可以取到的全部文件,连同它们的 Content-Type。
 * **默认拒**:不在这张表里的一律 403 —— 包括工作区里的任何同伴文件(与 html 载体不同,
 * Office 载体不服务同伴资产:版式所需的图片/字体都在容器内部,由渲染库自己解出来)。
 */
export const OFFICE_PREVIEW_ASSETS: Readonly<Record<string, string>> = {
  "host.html": "text/html; charset=utf-8",
  "app.js": "text/javascript; charset=utf-8",
  "pptx.worker.js": "text/javascript; charset=utf-8",
  "sheet.worker.js": "text/javascript; charset=utf-8",
}

/**
 * 宿主页 CSP,`scheme` 是装载它的自定义协议。与 HTML_PREVIEW_CSP 的差别只有两处,且两处都是**为了让我们自己的代码能跑**:
 *   · `script-src 'self'`(那份是 `'none'`)—— 来源仅限上面那张固定表;
 *   · 没有裸 `sandbox` —— 它会禁掉同源脚本本身。
 * 其余一律更严或相同:`connect-src 'self'` 只够取文档字节,出网面为空(`webRequest` 另有一道)。
 */
export const officePreviewCsp = (scheme: string) => [
  "default-src 'none'",
  "script-src 'self'",
  "style-src 'unsafe-inline' 'self'",
  `img-src data: blob: ${scheme}:`,
  `font-src data: ${scheme}:`,
  "connect-src 'self'",
  "worker-src 'self' blob:",
  "media-src 'none'",
  "frame-src 'none'",
  "object-src 'none'",
  "form-action 'none'",
  "base-uri 'none'",
  "frame-ancestors 'none'",
].join("; ")

/** 载体能渲染的 Office 子类型 —— 与 OOXML 检测结论一一对应,绝不由扩展名合成。 */
export const OFFICE_PREVIEW_SUBTYPES = ["docx", "pptx", "xlsx"] as const
export type OfficePreviewSubtype = (typeof OFFICE_PREVIEW_SUBTYPES)[number]

export function isOfficePreviewSubtype(value: unknown): value is OfficePreviewSubtype {
  return typeof value === "string" && (OFFICE_PREVIEW_SUBTYPES as readonly string[]).includes(value)
}

/**
 * 宿主页从自己的 URL 里读子类型。放在 query 而不是路径里,是为了让宿主页与资产表都保持定长。
 * 认不出来的一律返回 null —— 宿主页据此画「读不出」,不猜。
 */
export function officeSubtypeFromSearch(search: string): OfficePreviewSubtype | null {
  const raw = new URLSearchParams(search).get("kind")
  return isOfficePreviewSubtype(raw) ? raw : null
}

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
