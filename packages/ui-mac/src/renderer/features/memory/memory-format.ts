// 记忆与上下文的人话格式。纯函数。
export function formatTokens(tokens: number) {
  if (tokens >= 10_000) {
    const wan = tokens / 10_000
    return `${wan >= 100 ? Math.round(wan) : wan.toFixed(1)} 万`
  }
  return tokens.toLocaleString("zh-CN")
}
