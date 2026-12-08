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

/** 已接上的服务商一行的小字:密钥只露最后 4 位;来自环境变量 / 配置文件的照实说。 */
export function keySourceText(state: ProviderKeyState | undefined) {
  if (!state || state.source === "none") return ""
  if (state.source === "needs-reentry" || !state.configured) return "保存的密钥已不能使用"
  if (state.source === "env") return "来自环境变量"
  if (state.source === "config") return "来自配置文件"
  return state.hint ? `••••••••${state.hint}` : "已保存"
}
