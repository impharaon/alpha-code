// `#2018` 首页 / 新对话首发即上屏:按下发送到跳进会话页之间(建会话、投递还在路上),问候语让位给刚发出的那条与「思考中」。
// 用的就是会话页同一套时间线行(同一个视图、同一份投影):跳进会话页后那边以同一 messageID 接手,气泡不换、计时不归零。
import { createMemo } from "solid-js"
import type { PendingSendPreview } from "./pending-sends"
import { SessionTimelineView } from "./session-timeline/session-timeline-view"
import { projectTimelineRows } from "./session-timeline/timeline-model"

const NO_HISTORY = { more: false, loading: false }
const noOlder = async () => {}

export function HomeSendPreview(props: { preview: PendingSendPreview }) {
  const rows = createMemo(() => {
    const { message, parts } = props.preview
    return projectTimelineRows({
      messages: [message],
      partsOf: (id) => (id === message.id ? parts : []),
      status: "idle",
      optimistic: new Set([message.id]),
    })
  })
  return (
    <div class="a-home-sending" data-codepuppy-home-sending>
      <SessionTimelineView
        rows={rows()}
        ready
        epoch={`home ${props.preview.message.id}`}
        emptyTitle=""
        history={NO_HISTORY}
        onLoadOlder={noOlder}
      />
    </div>
  )
}
