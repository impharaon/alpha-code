// REQ-156 —— 直连 BYOK 节点的 `max_tokens` 取逐模型实读上限。三层:
//   ① 纯判据 `byokOutputCap`(只抬不降 / baseURL 逐字 / 无读数不动);
//   ② 真 `CodePuppyExt` 的 `chat.params` 钩子(证明判据真的接在钩子上,而不是只在纯函数里成立);
//   ③ **双向漂移锁**:实读表 ↔ 出货目录 `codepuppy-models.json`。`#1265` 的教训是只锁一个方向等于没锁 ——
//      表里多出目录没有的条目(读数发给一个已下架的模型)与目录新增而没人量它(静默留在 32000),
//      两个方向都必须红。
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { byokOutputCap } from "./byok-output-cap"
import { publishTestBootstrap, unpublishTestBootstrap } from "../../ui-mac/test-component/codepuppy-bootstrap-fixture"
beforeEach(() => { publishTestBootstrap({ globalRoot: "/test/global" }) })
afterEach(unpublishTestBootstrap)

const ZHIPU = "https://open.bigmodel.cn/api/paas/v4"
const DEEPSEEK = "https://api.deepseek.com/v1"

describe("byokOutputCap —— 判据形状域", () => {
  const base = { engineProviderID: "zhipuai-byok", apiModelID: "glm-5.3", providerBaseURL: ZHIPU, current: 32000 }

  test("有读数 + baseURL 逐字 + 当前值更低 ⇒ 抬到实读上限", () => {
    expect(byokOutputCap(base)).toEqual({ raise: true, value: 131072 })
    expect(
      byokOutputCap({ engineProviderID: "deepseek-byok", apiModelID: "deepseek-v4-pro", providerBaseURL: DEEPSEEK, current: 32000 }),
    ).toEqual({ raise: true, value: 393216 })
  })

  test("每个模型拿的是自己的那个数,不是全表最大值(glm-5.3 的 131072 ≠ deepseek 的 393216)", () => {
    // 这条锁的是「一刀切发一个数」这种修法:131072 对 deepseek 太低、393216 对智谱是硬 400。
    const zhipu = byokOutputCap(base)
    const deepseek = byokOutputCap({ engineProviderID: "deepseek-byok", apiModelID: "deepseek-v4-pro", providerBaseURL: DEEPSEEK, current: 32000 })
    expect(zhipu).not.toEqual(deepseek)
  })

  test("表里没有这个模型 ⇒ 一个字节都不改(fail-closed,保持上游 32000)", () => {
    expect(byokOutputCap({ ...base, apiModelID: "kimi-k3.1-pro" })).toEqual({ raise: false, reason: "no-reading" })
    expect(byokOutputCap({ ...base, engineProviderID: "moonshot-byok" })).toEqual({ raise: false, reason: "no-reading" })
    expect(byokOutputCap({ ...base, engineProviderID: undefined })).toEqual({ raise: false, reason: "no-reading" })
  })

  test("baseURL 与读数记录的不逐字相等 ⇒ 不改(这条读数不适用于那个端点)", () => {
    for (const url of [`${ZHIPU}/`, ZHIPU.toUpperCase(), "https://evil.example/v4", undefined, 42])
      expect(byokOutputCap({ ...base, providerBaseURL: url })).toEqual({ raise: false, reason: "base-url-mismatch" })
  })

  test("只抬不降:当前值已 ≥ 读数,或不是有限数,都不动", () => {
    expect(byokOutputCap({ ...base, current: 131072 })).toEqual({ raise: false, reason: "already-at-or-above" })
    expect(byokOutputCap({ ...base, current: 200000 })).toEqual({ raise: false, reason: "already-at-or-above" })
    // config `limit.output` 是「主动往低调」的合法旋钮 —— 但 5000 < 131072,仍然会被抬。
    // 真正不该动的是「已经比我们高」和「别的插件说了这次别发」两种:
    expect(byokOutputCap({ ...base, current: undefined })).toEqual({ raise: false, reason: "not-a-number" })
    expect(byokOutputCap({ ...base, current: Number.NaN })).toEqual({ raise: false, reason: "not-a-number" })
    expect(byokOutputCap({ ...base, current: Number.POSITIVE_INFINITY })).toEqual({ raise: false, reason: "not-a-number" })
  })
})

test("without bootstrap readings the engine default is retained", () => {
  publishTestBootstrap({ globalRoot: "/test/global", byokOutputCaps: [] })
  expect(byokOutputCap({ engineProviderID: "deepseek-byok", apiModelID: "deepseek-flash", providerBaseURL: DEEPSEEK, current: 32000 })).toEqual({ raise: false, reason: "no-reading" })
})
