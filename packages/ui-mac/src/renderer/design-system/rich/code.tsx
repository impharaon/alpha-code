// CodeBlock / CodeView / DiffViewer / CopyButton。着色只分五类,文本逐段放进 span(不经 innerHTML)。
import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show, type JSX } from "solid-js"
import { IconButton } from "../primitives/button"
import { parseUnifiedDiff, tokenize, type Token } from "./code-tokens"

/** 复制到剪贴板;成功后图标短暂变为对勾。失败时调用 onError(由调用方给出可见提示)。 */
export function CopyButton(props: { text: () => string; label?: string; onError?: (message: string) => void }) {
  const [copied, setCopied] = createSignal(false)
  let timer: ReturnType<typeof setTimeout> | undefined
  onCleanup(() => timer && clearTimeout(timer))
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(props.text())
      setCopied(true)
      if (timer) clearTimeout(timer)
      timer = setTimeout(() => setCopied(false), 1500)
    } catch (cause) {
      props.onError?.(cause instanceof Error ? cause.message : "复制失败")
    }
  }
  return <IconButton icon={copied() ? "check" : "copy"} label={copied() ? "已复制" : (props.label ?? "复制")} size="sm" onClick={() => void copy()} />
}

function Tokens(props: { tokens: ReadonlyArray<Token> }) {
  return <For each={props.tokens}>{(token) => (token.cls ? <span class={token.cls}>{token.text}</span> : token.text)}</For>
}

export function CodeBlock(props: { code: string; language?: string; title?: string; lineNumbers?: boolean; actions?: JSX.Element; onCopyError?: (message: string) => void }) {
  const lines = createMemo(() => tokenize(props.code, props.language))
  return (
    <div class="ui-code">
      <div class="ui-code-h">
        <span>{props.title ?? props.language ?? "代码"}</span>
        <span class="acts">
          {props.actions}
          <CopyButton text={() => props.code} label="复制代码" onError={props.onCopyError} />
        </span>
      </div>
      <pre tabIndex={0} aria-label={props.title ?? "代码"}>
        <code>
          <For each={lines()}>
            {(tokens, i) => (
              <span class="ln">
                <Show when={props.lineNumbers}>
                  <span class="no" aria-hidden="true">
                    {i() + 1}
                  </span>
                </Show>
                <span>
                  <Tokens tokens={tokens} />
                </span>
              </span>
            )}
          </For>
        </code>
      </pre>
    </div>
  )
}

/** 文件视图的行高与上下留白(px):按行开窗靠固定行高算位置,CSS 的 .ui-code.view 用同一组数。 */
const VIEW_LINE = 20
const VIEW_PAD_TOP = 12
const VIEW_PAD_BOTTOM = 24
/** 视口上下各多画的行数;量到视口之前先画这么多行。 */
const VIEW_OVERSCAN = 40
const VIEW_FIRST_PAINT = 200
const VIEW_TAB = 4

/** 一行的显示宽度(按等宽字符计):制表符算 VIEW_TAB,全角 / 中日韩字符算两个。 */
function columnsOf(line: string) {
  let columns = 0
  for (const ch of line) {
    if (ch === "\t") columns += VIEW_TAB - (columns % VIEW_TAB)
    else columns += /[\u1100-\u115f\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe30-\ufe4f\uff00-\uff60\uffe0-\uffe6]/.test(ch) ? 2 : 1
  }
  return columns
}

/**
 * CodeView(CodeBlock 的文件视图变体,0.3.7 #file-preview-code):铺满所在区域,行号列等宽、不可选、横滚时停在左侧;
 * 语法着色(`language` 为 null 时是纯文本);横纵双向滚动,长行不折;右上角浮着复制整份原文的按钮。
 * 只画视口附近的行 —— 几万行的文件也只挂几十行的节点;横向宽度按最长的一行先撑开,纵向滚动时不跟着变。
 */
export function CodeView(props: { code: string; language: string | null; label: string; copyLabel?: string; onCopyError?: (message: string) => void }) {
  const raw = createMemo(() => props.code.replace(/\r\n?/g, "\n").split("\n"))
  const lines = createMemo<ReadonlyArray<ReadonlyArray<Token>>>(() => (props.language === null ? raw().map((text) => (text ? [{ text }] : [])) : tokenize(props.code, props.language)))
  const widest = createMemo(() => raw().reduce((max, line) => Math.max(max, columnsOf(line)), 0))
  // 只有纵向位置或视口高度变了才重算行窗口:横向滚动不动它。
  const [view, setView] = createSignal({ top: 0, height: 0 }, { equals: (a, b) => a.top === b.top && a.height === b.height })
  let scroller!: HTMLDivElement
  const measure = () => setView({ top: scroller.scrollTop, height: scroller.clientHeight })
  onMount(() => {
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(scroller)
    onCleanup(() => observer.disconnect())
  })
  // 同一个视图换了内容(切到另一份文件、源码重读):回到左上角,不停在上一份的滚动位置。
  createEffect(
    on(
      () => props.code,
      () => {
        scroller.scrollTop = 0
        scroller.scrollLeft = 0
        measure()
      },
      { defer: true },
    ),
  )
  const range = createMemo(
    () => {
      const total = lines().length
      const { top, height } = view()
      if (height <= 0) return { start: 0, end: Math.min(total, VIEW_FIRST_PAINT) }
      const start = Math.max(0, Math.floor((top - VIEW_PAD_TOP) / VIEW_LINE) - VIEW_OVERSCAN)
      return { start: Math.min(start, total), end: Math.min(total, Math.ceil((top + height - VIEW_PAD_TOP) / VIEW_LINE) + VIEW_OVERSCAN) }
    },
    undefined,
    { equals: (a, b) => a.start === b.start && a.end === b.end },
  )
  // 行号列按全文最大行号的位数定宽(至少两位):滚过第 100 / 1000 行时代码不横移。
  const gutterWidth = () => `calc(${Math.max(2, String(lines().length).length)}ch + 25px)`
  // 行号(数字)作键:滚动时留在窗口里的行原样保留,只增删进出窗口的那些。
  const shown = createMemo(() => {
    const { start, end } = range()
    return Array.from({ length: end - start }, (_, index) => start + index)
  })
  const offset = () => `${VIEW_PAD_TOP + range().start * VIEW_LINE}px`
  return (
    <div class="ui-code-file">
      <div class="code-scroll" ref={scroller} tabIndex={0} aria-label={props.label} onScroll={measure}>
        <div class="ui-code view" style={{ height: `${lines().length * VIEW_LINE + VIEW_PAD_TOP + VIEW_PAD_BOTTOM}px` }}>
          <div class="gutter" aria-hidden="true" style={{ "padding-top": offset(), "min-width": gutterWidth() }}>
            <For each={shown()}>{(index) => <span>{index + 1}</span>}</For>
          </div>
          <pre class="src" style={{ "padding-top": offset(), "min-width": `calc(${widest()}ch + 70px)` }}>
            <code>
              <For each={shown()}>
                {(index) => (
                  <span class="l">
                    <Tokens tokens={lines()[index] ?? []} />
                  </span>
                )}
              </For>
            </code>
          </pre>
        </div>
      </div>
      <div class="pv-float">
        <CopyButton text={() => props.code} label={props.copyLabel ?? "复制"} onError={props.onCopyError} />
      </div>
    </div>
  )
}

const SIGN = { add: "+", del: "−", ctx: " " } as const
const SIGN_LABEL = { add: "新增", del: "删除", ctx: "" } as const

/** 统一 diff 查看:新增/删除行底色 + 符号 + 读屏文字(颜色不单独承担信号)。 */
export function DiffViewer(props: { diff: string; filename?: string; language?: string; actions?: JSX.Element; onCopyError?: (message: string) => void }) {
  const parsed = createMemo(() => parseUnifiedDiff(props.diff))
  const tokens = createMemo(() => tokenize(parsed().lines.map((line) => line.text).join("\n"), props.language))
  return (
    <div class="ui-code ui-diff">
      <div class="ui-code-h">
        <span class="grow">{props.filename ?? "改动"}</span>
        <span class="ui-diffstat" aria-label={`新增 ${parsed().added} 行,删除 ${parsed().removed} 行`}>
          <span class="a">+{parsed().added}</span>
          <span class="d">−{parsed().removed}</span>
        </span>
        <span class="acts">
          {props.actions}
          <CopyButton text={() => props.diff} label="复制改动" onError={props.onCopyError} />
        </span>
      </div>
      <pre tabIndex={0} aria-label={props.filename ?? "改动"}>
        <code>
          <For each={parsed().lines}>
            {(line, i) => (
              <Show
                when={line.kind !== "hunk"}
                fallback={
                  <span class="ln hunk">
                    {line.text}
                  </span>
                }
              >
                <span class={`ln ${line.kind === "ctx" ? "" : line.kind}`.trim()}>
                  <span class="no" aria-hidden="true">
                    {line.newNo ?? line.oldNo}
                  </span>
                  <span class="sg" aria-hidden="true">
                    {SIGN[line.kind as "add" | "del" | "ctx"]}
                  </span>
                  <Show when={SIGN_LABEL[line.kind as "add" | "del" | "ctx"]}>{(text) => <span class="ui-sr">{text()}:</span>}</Show>
                  <span>
                    <Tokens tokens={tokens()[i()] ?? []} />
                  </span>
                </span>
              </Show>
            )}
          </For>
        </code>
      </pre>
    </div>
  )
}
