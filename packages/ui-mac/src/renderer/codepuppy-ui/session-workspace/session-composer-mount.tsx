// SessionComposerMount — REQ-125 C558:seam 会话页 composer 的挂载包装。
//
// child-session 门翻转会**卸载** composer(保持子会话零可发送路径),per-identity 草稿暂存据此在
// 卸载捕获、门翻回注入。关键:**composer 实例按身份 keyed**——外层 `<Show keyed>` 以 identityKey
// 为 key。身份切换 = 旧实例卸载(cleanup 用它自身 keyed 定格的 mountedKey 捕获,归属天然正确)+
// 新实例挂载(restore 新身份草稿)。键与实例生命周期一致,消除「键定格 A、目录响应式切 B」的分裂
// (切 B 后继续编辑再卸载,草稿正确落 B 键)。身份 undefined 时不挂 composer(轻占位,身份到达即
// 挂;路由解析瞬时,不构成可感知延迟,亦避免空键丢弃)。

import { createMemo, Show } from "solid-js"
import type { CodePuppyProjectsApi } from "../../sidebar/use-projects"
import { CodePuppyComposer, type ComposerSessionDockApi } from "../codepuppy-composer"
import type { ComposerAttachment } from "../composer-attachments-core"
import type { createComposerDraftStash } from "./session-dock-core"
import { type CodePuppySessionIdentity, identityKey } from "./session-workspace-core"

export interface SessionComposerEditRequest {
  identityKey: string
  revision: number
  text: string
  /** REQ-236 `#1553`:附件卡「重新读取」带回的同一个暂存附件(不重新暂存,metadata 原样)。 */
  attachments?: readonly ComposerAttachment[]
  /** U04:接在用户还没发的草稿后面(附件「重新读取」),不替换它。 */
  keepDraft?: boolean
}

export function SessionComposerMount(props: {
  identity: () => CodePuppySessionIdentity | undefined
  projects: CodePuppyProjectsApi
  dock: ComposerSessionDockApi
  drafts: ReturnType<typeof createComposerDraftStash>
  editRequest?: () => SessionComposerEditRequest | undefined
}) {
  const mount = createMemo(
    () => {
      const key = identityKey(props.identity())
      if (!key) return undefined
      const edit = props.editRequest?.()
      if (edit?.identityKey === key && edit.keepDraft) return { key, revision: edit.revision, append: edit }
      if (edit?.identityKey === key)
        return {
          key,
          revision: edit.revision,
          initialText: edit.text,
          initialMentions: undefined,
          initialAttachments: edit.attachments,
          initialPendingReads: undefined,
        }
      const draft = props.drafts.restore(key)
      return {
        key,
        revision: 0,
        initialText: draft?.text,
        initialMentions: draft?.mentions,
        initialAttachments: draft?.attachments,
        initialPendingReads: draft?.pendingReads,
      }
    },
    undefined,
    {
      // current() 会随会话 activity/title 刷新并重建 identity 对象；同一 I8 key + edit
      // revision 必须保留原 composer 实例，否则一次状态事件就会误卸载并覆盖正在输入的草稿。
      equals: (previous, next) => previous?.key === next?.key && previous?.revision === next?.revision,
    },
  )
  return (
    <Show when={mount()} keyed fallback={<div class="a-swk-composer-pending" aria-hidden="true" />}>
      {(next) => {
        // U04:追加请求在旧实例卸载、把草稿交进暂存之后才取草稿(keyed 先清旧子树再建新的),
        // 草稿在前、请求接在后面,附件合在一起。
        const stashed = next.append ? props.drafts.restore(next.key) : undefined
        const mounted = next.append
          ? {
              key: next.key,
              initialText: stashed?.text ? `${stashed.text}\n${next.append.text}` : next.append.text,
              initialMentions: stashed?.mentions,
              initialAttachments: [...(stashed?.attachments ?? []), ...(next.append.attachments ?? [])],
              initialPendingReads: stashed?.pendingReads,
            }
          : next
        return (
          <CodePuppyComposer
            mode="session"
            projects={props.projects}
            directory={() => props.identity()?.directory}
            sessionID={() => props.identity()?.sessionID}
            // #891:composer 的档位/只读档作用域按 canonical 身份键持有,身份的第三段在这里交给它
            // —— 本组件已经拿着权威 identity(上面 keyed 用的就是它的 identityKey)。
            serverKey={() => props.identity()?.serverKey}
            sessionDock={props.dock}
            initialText={mounted.initialText}
            initialMentions={mounted.initialMentions}
            initialAttachments={mounted.initialAttachments}
            initialPendingReads={mounted.initialPendingReads}
            onDraftSnapshot={(draft) => props.drafts.capture(mounted.key, draft)}
          />
        )
      }}
    </Show>
  )
}
