import { codepuppyBootstrap } from "../../util/src/codepuppy-bootstrap"

// Cap readings arrive only through the same-build bootstrap, paired with App-owned adapter URLs.
export type ByokOutputCapInput = {
  /** `input.model.providerID`。 */
  engineProviderID: unknown
  /** `input.model.api.id` —— 线上模型名。 */
  apiModelID: unknown
  /** `input.provider.options.baseURL`。 */
  providerBaseURL: unknown
  /** `output.maxOutputTokens` 当前值(transform 算出来的那个)。 */
  current: unknown
}

export type ByokOutputCapDecision =
  | { raise: true; value: number }
  | { raise: false; reason: "no-reading" | "base-url-mismatch" | "not-a-number" | "already-at-or-above" }

/**
 * 该请求要不要把 `maxOutputTokens` 抬到实读上限。
 *
 * **只抬不降**:`current` 已经 ≥ 读数时不动(例如全局 env cap 比读数还高),`current` 不是数
 * (别的插件已置空 = 「这次别发 max_tokens」)时同样不动。
 *
 * ⚠️ **它不保护「用户显式调低」**:显式写 `limit.output: 5000` 照样会被抬到读数。这不是疏忽 ——
 * 钩子拿到的只是 transform 算完的那个数字,**显式的 5000 与缺省的 32000 在这里长得一模一样**,
 * 分辨不出来。要保住用户的低值,判据得能看见 config 原文,那是另一件事。
 */
export function byokOutputCap(input: ByokOutputCapInput): ByokOutputCapDecision {
  const reading = codepuppyBootstrap().byokOutputCaps?.find(
    (r) => r.engineProviderID === input.engineProviderID && r.apiModelID === input.apiModelID,
  )
  if (!reading) return { raise: false, reason: "no-reading" }
  if (typeof input.providerBaseURL !== "string" || input.providerBaseURL !== reading.baseURL)
    return { raise: false, reason: "base-url-mismatch" }
  if (typeof input.current !== "number" || !Number.isFinite(input.current))
    return { raise: false, reason: "not-a-number" }
  if (input.current >= reading.value) return { raise: false, reason: "already-at-or-above" }
  return { raise: true, value: reading.value }
}
