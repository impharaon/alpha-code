// SessionComposerMount — REQ-125 C558:seam 会话页 composer 的挂载包装。
//
// #2000 F6:输入框按**服务器(引擎)身份**挂一次 —— 同一服务器上换会话不重挂(原先按会话身份 keyed,每换一次就拆掉整个
// 输入框重建,模型目录、登录态、Key 状态与账户全部重读)。各会话的草稿(文字、提及、附件、还在读的附件)在这里换入换出:
// 离开的那份按它自己的会话身份存进窗口级暂存,到达的那份从暂存取回(I8)。档位、只读档、模型与运行态本来就随会话身份
// 响应式换,不归这里。换服务器照旧重挂;身份 undefined 时不挂 composer(轻占位,身份到达即挂)。
// child-session 门翻转仍会卸载 composer,卸载时按「此刻装着的那份草稿」的身份暂存,门翻回时取回。
//
// 换草稿放在 computed 里:它先于输入框自己的 effect 跑完 —— 例如「已存到本机的文档按目录复核」那条 effect 看到的已是
// 到达会话的附件与目录,不会把离开的那份按新目录判成失败卡。

import { createComputed, createMemo, on, Show } from "solid-js"
import type { CodePuppyProjectsApi } from "../../sidebar/use-projects"
import { CodePuppyComposer, type ComposerDraftSwap, type ComposerSessionDockApi } from "../codepuppy-composer"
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
  // current() 会随会话 activity/title 刷新并重建 identity 对象;键没变就什么都不换。
  // 交给输入框的三段也各自按值收成 memo:输入框按目录 / 会话重读模型、重读上下文水位,回合每换一个阶段、标题每改一次
  // 都不是换会话 —— 直接透传 identity() 会让它每次都重读,模型芯片闪成「正在读取模型…」、冒出转圈行(owner 0.3.5)。
  const serverKey = createMemo(() => props.identity()?.serverKey)
  const directory = createMemo(() => props.identity()?.directory)
  const sessionID = createMemo(() => props.identity()?.sessionID)
  const key = createMemo(() => identityKey(props.identity()))
  return (
    <Show when={serverKey()} keyed fallback={<div class="a-swk-composer-pending" aria-hidden="true" />}>
      {(server) => {
        let swap: ComposerDraftSwap | undefined
        /** 输入框里此刻装着的那份草稿属于哪个会话;换出与卸载都按它暂存。 */
        let draftKey: string | undefined
        let appliedRevision: number | undefined
        const composer = (
          <CodePuppyComposer
            mode="session"
            projects={props.projects}
            directory={directory}
            sessionID={sessionID}
            // #891:composer 的档位/只读档作用域按 canonical 身份键持有,身份的第三段在这里交给它。
            serverKey={serverKey}
            sessionDock={props.dock}
            registerDraftSwap={(port) => (swap = port)}
            onDraftSnapshot={(draft) => props.drafts.capture(draftKey, draft)}
          />
        )
        createComputed(
          on([key, () => props.editRequest?.()], ([next, edit]) => {
            // 换服务器由外层 keyed 重挂接手(本实例随之卸载、按 draftKey 暂存)。
            if (!swap || !next || props.identity()?.serverKey !== server) return
            if (next !== draftKey) {
              const outgoing = swap(props.drafts.restore(next))
              if (draftKey && outgoing) props.drafts.capture(draftKey, outgoing)
              draftKey = next
            }
            if (edit?.identityKey !== next || edit.revision === appliedRevision) return
            appliedRevision = edit.revision
            if (edit.keepDraft) {
              // U04:请求接在用户还没发的草稿后面,附件合在一起。
              const current = swap(undefined)
              swap({
                text: current?.text ? `${current.text}\n${edit.text}` : edit.text,
                mentions: current?.mentions ?? [],
                attachments: [...(current?.attachments ?? []), ...(edit.attachments ?? [])],
                pendingReads: current?.pendingReads ?? [],
              })
              return
            }
            // #862:编辑重发换上原消息;被换下的未发草稿仍按身份暂存。
            const replaced = swap({ text: edit.text, mentions: [], attachments: [...(edit.attachments ?? [])], pendingReads: [] })
            if (replaced) props.drafts.capture(next, replaced)
          }),
        )
        return composer
      }}
    </Show>
  )
}
