// 记忆与上下文的人话格式。纯函数。
export function formatTokens(tokens: number) {
  if (tokens >= 10_000) {
    const wan = tokens / 10_000
    return `${wan >= 100 ? Math.round(wan) : wan.toFixed(1)} 万`
  }
  return tokens.toLocaleString("zh-CN")
}

export function formatSize(bytes: number) {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${bytes} B`
}
