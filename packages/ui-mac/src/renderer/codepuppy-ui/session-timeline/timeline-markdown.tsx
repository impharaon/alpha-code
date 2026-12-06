// REQ-125 C5 — 助手 Markdown 的唯一渲染通道。
//
// 引擎 = features/timeline 的 RichMarkdown(ADR-058 决定 4:正文切块、每块 sanitize 后只补丁变了的块;mermaid / chart /
// datatable / callout / math 成为独立的岛,可展开到唯一预览页签;[mm:ss] 成为跳到当前预览中音视频的跳转点)。
// I6:链接协议白名单与 target=_blank + noopener 由该管线落实;外开由主进程 setWindowOpenHandler(windows.ts)裁决。
// I7:进引擎前经 boundedText 截断,且截断结果走等值稳定 memo —— 截断串不变则引擎零重跑;
// 超限即冻结 streaming(截断视为完成态,后续 delta 不再进引擎,光标随之熄灭)。
import { createContext, createMemo, Show, useContext } from "solid-js"
import { RichMarkdown, type RichBlockOwner, type RichBlockSnapshotSource } from "../../features/timeline"
import { t } from "../../i18n"
import { boundedText, MARKDOWN_MAX_CHARS } from "./timeline-model"
import { useTimelineIntents } from "./cards/timeline-intents"

/** 会话页给时间线正文的预览接线:岛展开到唯一预览、时间戳跳转当前音视频。缺席(首页、测试)= 不出这两个入口。 */
export type TimelineRichLinks = {
  owner: (messageID: string) => RichBlockOwner | undefined
  onExpand: (snapshot: RichBlockSnapshotSource) => void
  onSeekMedia?: (seconds: number) => void
  scroller?: () => HTMLElement | undefined
}
const TimelineRichContext = createContext<TimelineRichLinks>()
export const TimelineRichProvider = TimelineRichContext.Provider

export function TimelineMarkdown(props: { text: string; cacheKey: string; streaming: boolean; messageID?: string }) {
  const links = useContext(TimelineRichContext)
  const intents = useTimelineIntents()
  // #1921:正文里的文件链接在右栏唯一预览里打开(与本地交付卡同一个意图);没有打开入口时链接只提示、不导航。
  const fileLinks = () => {
    const open = intents.openWorkspaceFile
    const directory = intents.cloudDirectory
    return open && directory ? { directory, onOpenWorkspaceFile: (relPath: string) => open({ path: relPath }) } : undefined
  }
  // 等值稳定:text/truncated 均未变(字符串值比较)时不通知下游 —— 超限后任意多 delta
  // 产生的截断前缀恒等,引擎零重处理。
  const bounded = createMemo(() => boundedText(props.text, MARKDOWN_MAX_CHARS), undefined, {
    equals: (a, b) => a.truncated === b.truncated && a.text === b.text,
  })
  // 截断即完成态:冻结 streaming,引擎按完整块收尾,不再跟随后续 delta。
  const streaming = () => props.streaming && !bounded().truncated
  return (
    <>
      <RichMarkdown
        class="a-tl-md-engine"
        text={bounded().text}
        streaming={streaming()}
        owner={() => (props.messageID ? links?.owner(props.messageID) : undefined)}
        onExpand={links && props.messageID ? links.onExpand : undefined}
        onSeekMedia={links?.onSeekMedia}
        links={fileLinks()}
        scroller={links?.scroller}
      />
      <Show when={streaming()}>
        <span class="a-tl-cursor" aria-hidden="true" />
      </Show>
      <Show when={bounded().truncated}>
        <div class="a-tl-truncated" role="note">
          {t("codepuppy.timeline.truncated")}
        </div>
      </Show>
    </>
  )
}
