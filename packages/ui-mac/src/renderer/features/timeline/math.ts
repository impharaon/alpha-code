// 回答里的公式(ADR-058 决定 4):`$...$` 行内、`$$...$$` 独占一段,以及 ```math 围栏。
//
// 格式校验只认 shared 清单的 `parseMath`;排版交给 KaTeX(离线、`trust: false`,不产生链接或脚本)。
// 行内公式在 Markdown 解析之前就要取出来,否则 `a_1 + b_1` 里的下划线会先被当成强调符号吃掉;
// 取出后放一个纯字母数字的占位符,Markdown 渲染并净化之后再把排好的公式换回去。
import katex from "katex"
import { marked } from "marked"
import { parseMath } from "../../../shared/rich-block-manifest"
import { sanitizeMarkdownHtml } from "../../services/markdown-stream"

export type MathRender = { ok: true; html: string } | { ok: false; error: string }

/** 排一个公式;格式或 TeX 错误都返回可读原因,不抛错。 */
export function renderMath(tex: string, display: boolean): MathRender {
  const parsed = parseMath(tex, display)
  if (!parsed.ok) return { ok: false, error: parsed.error }
  try {
    return { ok: true, html: katex.renderToString(tex.trim(), { displayMode: display, throwOnError: true, trust: false, output: "htmlAndMathml" }) }
  } catch (error) {
    return { ok: false, error: `公式无法排版:${error instanceof Error ? error.message.replace(/^KaTeX parse error:\s*/, "") : String(error)}` }
  }
}

export type MathSpan = { tex: string; display: boolean; start: number; end: number }

/**
 * 找出一段 Markdown 里的公式。规则与常见写法一致:`$$...$$` 优先;行内 `$` 后不能紧跟空白,
 * 收尾 `$` 前不能是空白、后不能紧跟数字(于是「$5 到 $10」不是公式);反斜杠转义的 `\$` 跳过;
 * 行内代码与代码围栏里的不算。
 */
export function findMath(text: string): MathSpan[] {
  const spans: MathSpan[] = []
  let i = 0
  while (i < text.length) {
    const ch = text[i]!
    if (ch === "\\") {
      i += 2
      continue
    }
    if (ch === "`") {
      const run = /^`+/.exec(text.slice(i))![0]
      const close = text.indexOf(run, i + run.length)
      i = close < 0 ? i + run.length : close + run.length
      continue
    }
    if (ch !== "$") {
      i++
      continue
    }
    if (text[i + 1] === "$") {
      const close = text.indexOf("$$", i + 2)
      if (close > i + 2) {
        spans.push({ tex: text.slice(i + 2, close), display: true, start: i, end: close + 2 })
        i = close + 2
        continue
      }
      i += 2
      continue
    }
    const close = inlineClose(text, i + 1)
    if (close > 0) {
      spans.push({ tex: text.slice(i + 1, close), display: false, start: i, end: close + 1 })
      i = close + 1
      continue
    }
    i++
  }
  return spans
}

function inlineClose(text: string, from: number) {
  if (from >= text.length || /\s/.test(text[from]!)) return -1
  for (let j = from; j < text.length; j++) {
    const ch = text[j]!
    if (ch === "\n" && text[j + 1] === "\n") return -1
    if (ch === "\\") {
      j++
      continue
    }
    if (ch === "$" && !/\s/.test(text[j - 1]!) && !/[0-9]/.test(text[j + 1] ?? "")) return j
  }
  return -1
}

const PLACEHOLDER = (index: number) => `CPMATHX${index}X`

/** 一段含公式的 Markdown 渲染成净化后的 HTML,公式就地排好;排不了的公式保留原文并带上原因。 */
export function renderProseWithMath(raw: string): { html: string; count: number } {
  const spans = findMath(raw)
  if (spans.length === 0) return { html: sanitizeMarkdownHtml(marked.parse(raw, { async: false, gfm: true })), count: 0 }
  let text = ""
  let last = 0
  spans.forEach((span, index) => {
    text += raw.slice(last, span.start) + PLACEHOLDER(index)
    last = span.end
  })
  text += raw.slice(last)
  let html = sanitizeMarkdownHtml(marked.parse(text, { async: false, gfm: true }))
  spans.forEach((span, index) => {
    const result = renderMath(span.tex, span.display)
    const source = escapeHtml(span.display ? `$$${span.tex}$$` : `$${span.tex}$`)
    const piece = result.ok
      ? `<span class="${span.display ? "ui-math-block" : "ui-math"}" data-math="${span.display ? "display" : "inline"}">${result.html}</span>`
      : `<code class="ui-math-error" data-math-error="${escapeHtml(result.error)}">${source}</code>`
    html = html.replace(PLACEHOLDER(index), () => piece)
  })
  return { html, count: spans.length }
}

function escapeHtml(text: string) {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;")
}
