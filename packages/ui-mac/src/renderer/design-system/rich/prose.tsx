// Prose(0.3.7 样张 #file-preview-md):文档的阅读排版 —— 标题层级、行距、GFM 表格、提示块、代码块、图片与图注。
// 只排版、不解析:内容由调用方用元素与 CodeBlock / Callout 组好放进来。
import type { JSX } from "solid-js"

export function Prose(props: { label?: string; children: JSX.Element }) {
  return (
    <article class="ui-prose" aria-label={props.label}>
      {props.children}
    </article>
  )
}
