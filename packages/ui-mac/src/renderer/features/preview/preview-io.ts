// 预览取字节(唯一与 window.api 读内容的地方):工作区文件走有界分块读(相对路径 + 一次性 readId),
// 运行产物走 `runArtifacts.read`(main 侧守卫与上限)。SVG 只经 DOMPurify 的 SVG 配置净化后以 <img> 被动解码。
import createDOMPurify from "dompurify"
import { FILE_VIEWER_CHUNK_BYTES, FILE_VIEWER_READ_TOTAL_CAP, type FileViewerRefusal } from "../../../shared/file-viewer"

export type BytesResult = { ok: true; bytes: Uint8Array } | { ok: false; reason: string }

export type WorkspaceReadApi = Pick<Window["api"]["workspaceFile"], "openRead" | "readChunk" | "closeRead">

const REFUSAL_TEXT: Record<FileViewerRefusal, string> = {
  "invalid-path": "路径不合法",
  "not-found": "文件不存在",
  "not-a-file": "这不是文件",
  symlink: "这是一个符号链接,出于安全不打开",
  "escapes-workspace": "文件在项目之外",
  "identity-changed": "文件在打开过程中被替换了",
  "too-large": "文件太大,无法在预览中打开",
  busy: "同时打开的文件太多,请稍后重试",
  "read-failed": "读取失败",
}

export function refusalText(code: FileViewerRefusal) {
  return REFUSAL_TEXT[code]
}

/** 读取被调用方取消(切文件、切源码、卸载)时的结果:不再读,已开的读取句柄照常关闭。 */
export const READ_CANCELLED = "已取消"

/**
 * 有界读完一个工作区文件;超过读取总上限按「太大」拒绝,不截断冒充完整。
 * `signal` 取消后不再开新读取,分块之间也停下并关闭已开的句柄(main 侧同时打开的读取有上限)。
 */
export async function readWorkspaceBytes(
  api: WorkspaceReadApi,
  directory: string,
  relPath: string,
  maxBytes = FILE_VIEWER_READ_TOTAL_CAP,
  signal?: AbortSignal,
): Promise<BytesResult> {
  if (signal?.aborted) return { ok: false, reason: READ_CANCELLED }
  const opened = await api.openRead(directory, relPath)
  if (!opened.ok) return { ok: false, reason: refusalText(opened.code) }
  try {
    if (opened.totalBytes > maxBytes) return { ok: false, reason: refusalText("too-large") }
    const bytes = new Uint8Array(opened.totalBytes)
    let offset = 0
    while (offset < opened.totalBytes) {
      if (signal?.aborted) return { ok: false, reason: READ_CANCELLED }
      const chunk = await api.readChunk(opened.readId, offset, Math.min(FILE_VIEWER_CHUNK_BYTES, opened.totalBytes - offset))
      if (!chunk.ok) return { ok: false, reason: refusalText(chunk.code) }
      if (chunk.bytes.length === 0) break
      bytes.set(chunk.bytes, offset)
      offset += chunk.bytes.length
      if (chunk.eof) break
    }
    return { ok: true, bytes: offset === bytes.length ? bytes : bytes.slice(0, offset) }
  } finally {
    await api.closeRead(opened.readId)
  }
}

export function workspaceReadApi(): WorkspaceReadApi {
  return {
    openRead: (directory, relPath) => window.api.workspaceFile.openRead(directory, relPath),
    readChunk: (readId, offset, length) => window.api.workspaceFile.readChunk(readId, offset, length),
    closeRead: (readId) => window.api.workspaceFile.closeRead(readId),
  }
}

export async function readArtifactBytes(directory: string, runId: string, artifactId: string): Promise<BytesResult> {
  const result = await window.api.runArtifacts.read(directory, runId, { artifactId }, { mode: "bytes" })
  if (!result.ok) return { ok: false, reason: result.reason }
  if (result.kind !== "bytes") return { ok: false, reason: "读取结果不是二进制内容" }
  return { ok: true, bytes: result.bytes }
}

let svgPurifier: ReturnType<typeof createDOMPurify> | undefined

/** 净化 SVG:只留 SVG 元素与属性,去脚本、事件、外链引用与 foreignObject。 */
export function sanitizeSvg(text: string): string {
  svgPurifier ??= createDOMPurify(window)
  return svgPurifier.sanitize(text, {
    USE_PROFILES: { svg: true, svgFilters: true },
    FORBID_TAGS: ["foreignObject", "script", "a", "use", "image"],
    FORBID_ATTR: ["href", "xlink:href"],
  })
}

/** 字节 → 一次性对象 URL;调用方负责在卸载时 revoke。 */
export function objectUrlOf(bytes: Uint8Array, mime: string) {
  return URL.createObjectURL(new Blob([bytes as BlobPart], { type: mime }))
}
