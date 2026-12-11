// Markdown 相对图片地址 → 工作区相对路径(0.3.7 #file-preview-md)。纯函数,无 DOM / IPC:它是「图片读取不越出项目」的那道闸,
// 快速测试直接打在这里(markdown-image-path.fast.test.ts)。

/**
 * Markdown 里图片的相对地址 → 工作区相对路径。带协议的、绝对路径、越出项目根的、含控制字符的、指向目录的一律不认;
 * `?` / `#` 后缀去掉,百分号转义按 URL 规则还原(还原后再判,`%2e%2e%2f` 与 `..\` 都按 `../` 处理)。
 */
export function resolveMarkdownImage(markdownPath: string, src: string): string | undefined {
  let path = src.split(/[?#]/, 1)[0] ?? ""
  try {
    path = decodeURIComponent(path)
  } catch {
    return undefined
  }
  path = path.replace(/\\/g, "/")
  if (!path || path.startsWith("/") || /^[a-z][a-z0-9+.-]*:/i.test(path) || /[\u0000-\u001f\u007f]/.test(path)) return undefined
  const segments = path.split("/")
  const last = segments[segments.length - 1]
  if (last === "" || last === "." || last === "..") return undefined
  const parts = markdownPath.split("/").slice(0, -1)
  for (const segment of segments) {
    if (segment === "" || segment === ".") continue
    if (segment === "..") {
      if (parts.length === 0) return undefined
      parts.pop()
    } else parts.push(segment)
  }
  return parts.length > 0 ? parts.join("/") : undefined
}
