// 模型矩阵的人话格式:token 数(万)、价格倍率。纯函数。
import type { PlatformModel, ProviderKeyState } from "../../services/models"

export function windowText(tokens: number) {
  if (tokens >= 10_000) {
    const wan = tokens / 10_000
    return `${Number.isInteger(wan) ? wan : wan.toFixed(1)} 万`
  }
  return tokens.toLocaleString("zh-CN")
}

/** 平台给出的输入/输出倍率;两者相同只写一个。没有可信倍率时不编造。 */
export function multiplierText(model: Pick<PlatformModel, "pricing">) {
  const pricing = model.pricing
  if (!pricing) return "—"
  return pricing.input === pricing.output ? `×${pricing.input.toFixed(1)}` : `×${pricing.input.toFixed(1)} / ×${pricing.output.toFixed(1)}`
}

export function keyStateText(state: ProviderKeyState | undefined) {
  if (!state || state.source === "none") return { tone: "neutral" as const, text: "未配置密钥" }
  if (state.source === "needs-reentry") return { tone: "warning" as const, text: "密钥需要重新输入" }
  if (!state.configured) return { tone: "warning" as const, text: "密钥不可用" }
  const where = state.source === "env" ? "来自环境变量" : state.source === "config" ? "来自配置文件" : state.hint ? `••••${state.hint}` : "已保存"
  return { tone: "success" as const, text: `可用 · ${where}` }
}
