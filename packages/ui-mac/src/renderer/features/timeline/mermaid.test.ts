// 流程图报错的用户文案:排版器的英文报错换成指得出位置的中文;认不出的取第一行要点并截短。
import { describe, expect, test } from "bun:test"
import { mermaidErrorText } from "./mermaid"

describe("mermaidErrorText", () => {
  test("语法错指出行号;没写图类型时说明第一行要写什么", () => {
    expect(mermaidErrorText(new Error("Parse error on line 3:\n...A[开始] -->\n--------^\nExpecting 'AMP', got 'EOF'"))).toBe("流程图语法有误:第 3 行附近")
    expect(mermaidErrorText(new Error("No diagram type detected matching given configuration for text: 这不是流程图"))).toBe(
      "流程图语法有误:第一行要写图的类型,例如 flowchart TD",
    )
  })

  test("其他报错取第一行要点、去掉结尾冒号并截短;拿不到内容时只说语法有误", () => {
    expect(mermaidErrorText(new Error("\n  Lexical error on line 1:\nmore"))).toBe("流程图语法有误:Lexical error on line 1")
    expect(mermaidErrorText(new Error("x".repeat(400))).length).toBeLessThan(180)
    expect(mermaidErrorText(undefined)).toBe("流程图语法有误")
  })
})
