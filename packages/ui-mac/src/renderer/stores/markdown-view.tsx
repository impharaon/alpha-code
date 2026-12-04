// Slice 2c(#1910,ADR-056 决定 2「streaming markdown」):流式 Markdown 的 Solid 组件。
//
// 替换冻结包 `@opencode-ai/session-ui/markdown` 的 `<Markdown>`:文本每变一次,切块后只补丁变了的块
// (`services/markdown-stream.ts`);岛的挂载与释放经 `onIslandDiscard` 交给 Wave 3B 的 RichBlockRegistry。
// 组件卸载时释放容器里剩下的全部岛。
import { createEffect, onCleanup, onMount } from "solid-js"
import { patchMarkdown, splitMarkdownBlocks, type MarkdownPatchHooks } from "../services/markdown-stream"

export function StreamingMarkdown(props: { text: string; streaming?: boolean; class?: string } & MarkdownPatchHooks) {
  let container: HTMLDivElement | undefined
  const hooks: MarkdownPatchHooks = { onIslandDiscard: (element) => props.onIslandDiscard?.(element) }
  onMount(() => {
    createEffect(() => {
      if (container) patchMarkdown(container, splitMarkdownBlocks(props.text, props.streaming ?? false), hooks)
    })
  })
  onCleanup(() => {
    if (container) patchMarkdown(container, [], hooks)
  })
  return <div ref={container} class={["md-root", props.class].filter(Boolean).join(" ")} data-streaming={props.streaming ? "" : undefined} />
}
