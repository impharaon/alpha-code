// 工作区相对路径的唯一证明(DESIGN-v033-plugins-preview-office §4.11):审查跳转、时间线打开文件、正文链接共用这一处。
const DRIVE_LETTER_RE = /^[A-Za-z]:/

/**
 * 把「在面板打开」目标证明为安全的 workspace-relative 路径(review 面板货币):
 * 只接受 ①位于 identity.directory 之下的绝对路径(剥前缀)②本就相对的路径;
 * 归一(\→/)后不得残留 ".."/"."/空段/盘符/绝对残留。无法证明 → undefined,
 * 消费侧零动作(pill/diffsum 同门;不把工作区外的路径递进 jumpToReview)。
 */
export function reviewPathOf(path: string, directory: string): string | undefined {
  const normalized = path.replaceAll("\\", "/")
  const root = directory.replaceAll("\\", "/").replace(/\/+$/, "")
  let relative: string | undefined
  if (root && normalized.startsWith(`${root}/`)) relative = normalized.slice(root.length + 1)
  else if (!normalized.startsWith("/") && !DRIVE_LETTER_RE.test(normalized)) relative = normalized
  if (!relative) return undefined
  if (DRIVE_LETTER_RE.test(relative)) return undefined
  const segments = relative.split("/")
  if (segments.some((segment) => segment.length === 0 || segment === "." || segment === "..")) return undefined
  return relative
}

/**
 * 正文链接的 href → 工作区相对路径(§4.11 第 5 步):去掉 `?`、`#` 之后的部分;`file://` 取 URL 的路径;
 * 其他协议不是文件;`decodeURIComponent`,解码失败即解析失败;去掉开头的 `./`;最后交给 reviewPathOf。
 */
export function workspaceLinkPath(href: string, directory: string): string | undefined {
  let path = href.split(/[?#]/, 1)[0] ?? ""
  if (/^file:/i.test(path)) {
    try {
      path = new URL(path).pathname
    } catch {
      return undefined
    }
  } else if (/^[a-z][a-z0-9+.-]*:/i.test(path)) return undefined
  try {
    path = decodeURIComponent(path)
  } catch {
    return undefined
  }
  while (path.startsWith("./")) path = path.slice(2)
  return reviewPathOf(path, directory)
}
