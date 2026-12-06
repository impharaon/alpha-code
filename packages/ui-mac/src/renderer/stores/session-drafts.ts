// 会话页输入框草稿的窗口级暂存(ADR-056 决定 4:未发送的草稿属会话级状态,不随某个组件实例存亡)。
//
// 对话工作区会整棵重挂(换工作区、工作区键短暂未知),停靠区随之重建;暂存若放在停靠区组件里,会跟着一起丢(#1957)。
// 按会话身份三元组(服务器、目录、会话)存整份草稿,取回即消费;容量与文字长度帽见 createComposerDraftStash。
import { createComposerDraftStash } from "../codepuppy-ui/session-workspace/session-dock-core"

export const sessionDraftStash = createComposerDraftStash()
