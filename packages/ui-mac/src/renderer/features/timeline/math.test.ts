// 回答里的公式:找公式的规则与排版结果(ADR-058 决定 4)。纯逻辑,不需要 DOM。
import { describe, expect, test } from "bun:test"
import { findMath, renderMath } from "./math"

describe("findMath", () => {
  test("行内与独占公式都找得到,位置覆盖定界符", () => {
    const text = "毛利率 $m = (R - C) / R$,拆成 $$\\sum_i w_i m_i$$ 两项"
    const spans = findMath(text)
    expect(spans.map((s) => [s.tex, s.display])).toEqual([
      ["m = (R - C) / R", false],
      ["\\sum_i w_i m_i", true],
    ])
    expect(text.slice(spans[0]!.start, spans[0]!.end)).toBe("$m = (R - C) / R$")
  })

  test("金额、转义与代码里的 $ 不是公式", () => {
    expect(findMath("价格从 $5 涨到 $10")).toEqual([])
    expect(findMath("写成 \\$x\\$ 就不算")).toEqual([])
    expect(findMath("命令 `echo $HOME $PATH` 不算")).toEqual([])
    expect(findMath("$ x$ 开头是空白不算")).toEqual([])
  })

  test("行内公式不跨段落", () => {
    expect(findMath("一个 $a\n\nb$ 结尾")).toEqual([])
  })
})

describe("renderMath", () => {
  test("合法公式排成 KaTeX;行内与独占用不同模式", () => {
    const inline = renderMath("a_1 + b^2", false)
    const display = renderMath("\\frac{1}{2}", true)
    expect(inline.ok && inline.html.includes('class="katex"')).toBe(true)
    expect(display.ok && display.html.includes("katex-display")).toBe(true)
  })

  test("花括号不配平由清单拒绝;TeX 写错由排版器拒绝;都给可读原因,不抛错", () => {
    expect(renderMath("\\frac{1}{2", false)).toEqual({ ok: false, error: "公式里的花括号没有配平" })
    const bad = renderMath("\\notacommand{x}", false)
    expect(bad.ok).toBe(false)
    expect(!bad.ok && bad.error.startsWith("公式无法排版")).toBe(true)
  })
})
