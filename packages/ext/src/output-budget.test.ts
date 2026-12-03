// `#1896`(AC-01,设计 §5 第 5 项)—— 输出预算的纯判据。真宿主里的接线在 plugin-host.test.ts 的 P5 / O1,真引擎请求在
// ui-mac image-input-capability.engine.cases.ts 的 O4。
import { describe, expect, test } from "bun:test"
import { outputLimit } from "@opencode/core/session/model-request"
import { ENGINE_OUTPUT_TOKEN_MAX, estimateRequestTokens, fitOutputBudget, windowRoom } from "./output-budget"

const FLASH = { context: 1_048_576, output: 384_000 }

describe("fitOutputBudget —— 只在引擎没有按剩余窗口收窄时向上贴近目录上限", () => {
  test("引擎不看窗口时的值(v = r)且上限高于 256000 ⇒ 抬到 min(上限, 窗口 − 估算)", () => {
    expect(fitOutputBudget({ limit: FLASH, current: 256_000, estimatedInputTokens: 100 })).toBe(384_000)
    // 输入占掉大半窗口:抬到剩余窗口为止,不越过它
    expect(fitOutputBudget({ limit: FLASH, current: 256_000, estimatedInputTokens: 700_000 })).toBe(348_576)
  })

  test("引擎已按剩余窗口收窄(v < r)⇒ 原样(从不调高收窄过的值)", () => {
    expect(fitOutputBudget({ limit: FLASH, current: 100_000, estimatedInputTokens: 100 })).toBeUndefined()
    expect(fitOutputBudget({ limit: FLASH, current: 255_999, estimatedInputTokens: 100 })).toBeUndefined()
  })

  test("上限不高于 256000 ⇒ 引擎给的就是上限,不动", () => {
    expect(fitOutputBudget({ limit: { context: 40_000, output: 30_000 }, current: 30_000, estimatedInputTokens: 100 })).toBeUndefined()
    expect(fitOutputBudget({ limit: { context: 1_000_000, output: 128_000 }, current: 128_000, estimatedInputTokens: 100 })).toBeUndefined()
  })

  test("从不调低:窗口已被估算占满时引擎的值原样", () => {
    expect(fitOutputBudget({ limit: FLASH, current: 256_000, estimatedInputTokens: 2_000_000 })).toBeUndefined()
  })

  test("没有目录上限(自定义节点 limit.output 0)、查不到模型 ⇒ 不动", () => {
    expect(fitOutputBudget({ limit: { context: 128_000, output: 0 }, current: 32_000, estimatedInputTokens: 0 })).toBeUndefined()
    expect(fitOutputBudget({ limit: undefined, current: 32_000, estimatedInputTokens: 0 })).toBeUndefined()
  })

  test("引擎没给值(起标题、generate)或别的插件置成非数 ⇒ 不动、不补", () => {
    for (const current of [undefined, null, "256000", Number.NaN, Number.POSITIVE_INFINITY])
      expect(fitOutputBudget({ limit: FLASH, current, estimatedInputTokens: 0 }), String(current)).toBeUndefined()
  })
})

describe("windowRoom —— min(上限, max(1, 窗口 − 估算))", () => {
  test("窗口 ≤ 估算 ⇒ 1;窗口未知(0)⇒ 上限", () => {
    expect(windowRoom(FLASH, 1_048_576)).toBe(1)
    expect(windowRoom(FLASH, 5_000_000)).toBe(1)
    expect(windowRoom({ context: 0, output: 384_000 }, 10)).toBe(384_000)
    expect(windowRoom(FLASH, 0)).toBe(384_000)
  })
})

// ext 是预打包的(ADR-006,依赖全部内联)。把引擎的 outputLimit 直接 import 进生产代码会把整个会话运行时打进 ext(实测 bundle
// 3.5 MB → 10.6 MB,插件进程里多一份 Effect 服务),所以 ext 只镜像它用到的那一个常数 —— 而这条用例让引擎仍是唯一权威:
// 引擎改了上限,这里先红。
describe("ENGINE_OUTPUT_TOKEN_MAX 与引擎同值(漂移闸)", () => {
  test("对每个有目录上限的模型,r = min(上限, ENGINE_OUTPUT_TOKEN_MAX) 恰好是引擎不看窗口时给的值", () => {
    for (const output of [1, 30_000, 128_000, 255_999, 256_000, 256_001, 384_000, 943_718, 10_000_000])
      expect(Math.min(output, ENGINE_OUTPUT_TOKEN_MAX), String(output)).toBe(outputLimit({ context: 0, output } as never))
  })
})

describe("estimateRequestTokens —— 用引擎同一个 Token.estimate 计 system、messages 与工具定义", () => {
  test("三部分都计入,且不低于逐段文字之和(消息与工具按 JSON 计,宁高勿低)", () => {
    const system = [{ type: "text", text: "x".repeat(4_000) }]
    const messages = [{ role: "user", content: [{ type: "text", text: "y".repeat(8_000) }] }]
    const tools = { shell: { description: "z".repeat(400), input: { type: "object", properties: {} } } }
    const all = estimateRequestTokens({ system, messages, tools })
    expect(estimateRequestTokens({ system, messages: [] })).toBe(1_000)
    expect(estimateRequestTokens({ system: [], messages })).toBeGreaterThanOrEqual(2_000)
    expect(all).toBeGreaterThanOrEqual(1_000 + 2_000 + 100)
    expect(estimateRequestTokens({ system: [], messages: [] })).toBe(0)
  })
})
