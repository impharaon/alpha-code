// 输出预算的纯判据(`#1896`,AC-01,设计 §5 第 5 项)。真宿主里的接线在 plugin-host.test.ts 的 P5 / O1,真引擎请求在
// ui-mac image-input-capability.engine.cases.ts 的 O4。
import { describe, expect, test } from "bun:test"
import { outputLimit } from "@opencode/core/session/model-request"
import { ENGINE_ESTIMATE_ERROR, ENGINE_OUTPUT_TOKEN_MAX, ENGINE_WINDOW_HEADROOM, estimateRequestTokens, fitOutputBudget, windowRoom } from "./output-budget"

const FLASH = { context: 1_048_576, output: 384_000 }

describe("fitOutputBudget —— 只在引擎没有按剩余窗口收窄时向上贴近目录上限", () => {
  test("引擎不看窗口时的值(v = r)且上限高于 256000 ⇒ 抬到 min(上限, ⌊窗口 × 0.99⌋ − ⌈估算 × 1.15⌉)", () => {
    expect(fitOutputBudget({ limit: FLASH, current: 256_000, estimatedInputTokens: 100 })).toBe(384_000)
    // 输入占掉大半窗口:抬到剩余窗口为止,不越过它。1,038,090 − 690,000 = 348,090
    expect(fitOutputBudget({ limit: FLASH, current: 256_000, estimatedInputTokens: 600_000 })).toBe(348_090)
  })

  test("百万窗口、943,718 上限:短提示拿满上限;约 18 万字中文的长对话收在窗口之内", () => {
    const KIMI = { context: 1_048_576, output: 943_718 }
    const short = estimateRequestTokens({ system: [{ text: "You are Code Puppy." }], messages: [{ role: "user", content: "ping" }] })
    expect(fitOutputBudget({ limit: KIMI, current: 256_000, estimatedInputTokens: short })).toBe(943_718)
    const chinese = "这是一段很长的中文对话内容。".repeat(13_000) // 182,000 字
    const est = estimateRequestTokens({ system: [], messages: [{ role: "user", content: chinese }] })
    // 按字符 / 4 只有约 45,500;按 UTF-8 字节 / 4 约 136,500,接近真实分词
    expect(est).toBeGreaterThan(chinese.length * 0.7)
    const next = fitOutputBudget({ limit: KIMI, current: 256_000, estimatedInputTokens: est })!
    expect(next).toBeLessThan(943_718)
    // 中文实际分词约 0.72 token / 字(审计实测约 18 万字 ≈ 13 万 token);按 0.8 的上界算,输入加输出仍不越过窗口
    expect(Math.ceil(chinese.length * 0.8) + next).toBeLessThanOrEqual(KIMI.context)
    // 反例:按字符 / 4 估算时(旧实现)同一段对话会拿满 943,718,输入加输出越过窗口
    expect(fitOutputBudget({ limit: KIMI, current: 256_000, estimatedInputTokens: Math.ceil(chinese.length / 4) })).toBe(943_718)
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

describe("windowRoom —— min(上限, max(1, ⌊窗口 × 0.99⌋ − ⌈估算 × 1.15⌉))", () => {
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
describe("ENGINE_* 常数与引擎同值(漂移闸)", () => {
  test("对每个有目录上限的模型,r = min(上限, ENGINE_OUTPUT_TOKEN_MAX) 恰好是引擎不看窗口时给的值", () => {
    for (const output of [1, 30_000, 128_000, 255_999, 256_000, 256_001, 384_000, 943_718, 10_000_000])
      expect(Math.min(output, ENGINE_OUTPUT_TOKEN_MAX), String(output)).toBe(outputLimit({ context: 0, output } as never))
  })
  test("windowRoom 与引擎主请求的 outputLimit(余量 WINDOW_HEADROOM、估算误差 ESTIMATE_ERROR)逐值相同", () => {
    expect(ENGINE_WINDOW_HEADROOM).toBe(0.01)
    expect(ENGINE_ESTIMATE_ERROR).toBe(0.15)
    for (const [context, output, estimated] of [[300_000, 256_000, 40_000], [1_048_576, 128_000, 900_000], [200_000, 64_000, 160_000], [1_000_000, 256_000, 650_000]])
      expect(windowRoom({ context, output }, estimated), `${context}/${output}/${estimated}`).toBe(
        outputLimit({ context, output } as never, { measured: 0, estimated }, ENGINE_WINDOW_HEADROOM),
      )
  })
})

describe("estimateRequestTokens —— 按 UTF-8 字节 / 4 计 system、messages 与工具定义", () => {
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
