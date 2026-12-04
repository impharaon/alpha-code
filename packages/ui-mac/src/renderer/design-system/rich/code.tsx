// CodeBlock / DiffViewer / CopyButton。着色只分五类,文本逐段放进 span(不经 innerHTML)。
import { createMemo, createSignal, For, onCleanup, Show, type JSX } from "solid-js"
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
