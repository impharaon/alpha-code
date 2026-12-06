// REQ-160 AC3(`#1318` / `#1325`)—— 空回合判据;DESIGN-v033-core-reliability §4.8(R18)扩面:
// 回合正常结束、非压缩摘要、无错误、无可见正文、无工具调用 ⇒ 沿用已批的空回合行。不再要求 finish=unknown 与 tokens.output=0。
// 每一条都有一个**只差它一条**的反例。
import { describe, expect, test } from "bun:test"
import type { AssistantMessage, Part } from "../../../shared/engine-types"
import { isEmptyTurn } from "./timeline-model"

const assistant = (id: string, over: Record<string, unknown> = {}) =>
  ({ id, role: "assistant", time: { created: 1, completed: 2 }, finish: "stop", tokens: { input: 9, output: 4, reasoning: 0 }, ...over }) as unknown as AssistantMessage
const parts = (map: Record<string, unknown[]>) => (id: string) => (map[id] ?? []) as Part[]
const text = (value: string) => ({ type: "text", text: value })

describe("#1318 / §4.8 空回合判据:结束、无错、无正文、无工具", () => {
  test("正样本:finish=stop、输出 token 非 0,但没有一个字也没有工具 ⇒ 空回合(扩面)", () => {
    expect(isEmptyTurn([assistant("a")], parts({}))).toBe(true)
    // 只有思考不算回复。
    expect(isEmptyTurn([assistant("a")], parts({ a: [{ type: "reasoning", text: "想了想" }] }))).toBe(true)
    // 多步回合:每一步都空。
    expect(isEmptyTurn([assistant("a"), assistant("b")], parts({ a: [text("  ")] }))).toBe(true)
  })

  test("反例:有可见正文 ⇒ 不算", () => {
    expect(isEmptyTurn([assistant("a"), assistant("b")], parts({ a: [text("好的")] }))).toBe(false)
  })

  test("反例:有工具调用 ⇒ 不算", () => {
    expect(isEmptyTurn([assistant("a")], parts({ a: [{ type: "tool", tool: "read", state: { status: "completed" } }] }))).toBe(false)
  })

  test("反例:回合未完成(最后一个助手消息没有 completed)⇒ 不算", () => {
    expect(isEmptyTurn([assistant("a", { time: { created: 1 } })], parts({}))).toBe(false)
  })

  test("反例:压缩摘要 ⇒ 不算", () => {
    expect(isEmptyTurn([assistant("a", { summary: true })], parts({}))).toBe(false)
  })

  test("反例:任一助手消息有错误(含用户中止)⇒ 不算,那是错误行 / 中断行的辖区", () => {
    expect(isEmptyTurn([assistant("a", { error: { name: "MessageAbortedError" } })], parts({}))).toBe(false)
    expect(isEmptyTurn([assistant("a", { error: { name: "APIError" } }), assistant("b")], parts({}))).toBe(false)
  })

  test("没有助手消息 ⇒ 不算", () => {
    expect(isEmptyTurn([], parts({}))).toBe(false)
  })
})
