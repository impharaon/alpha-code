// CodePuppyNewSession — the codepuppy-owned draft page ("/new-session?draftId=…" route leaf)。
// REQ-086:经 ADR-027 typed `newSession` surface 挂载;第一阶段完整保留 upstream 的
// DraftServerLayout / DirectoryDataProvider / DraftProviders 包装(server retarget 不重挂
// composer、directory retarget 精确 remount 均由 wrapper 语义保证),本组件只拥有叶 UI。
// draft 生命周期经 seam 的窄契约走:draftId + promoteDraft(不 deep import 私有 context);
// 目录以 draftId 从 upstream Tabs authority 读取;composer 与 Home/Session 同源(REQ-055)。
//
// REQ-126 CODE-D:本页此前**只读**目录拼标题、零选择能力(基线 §1.4),现补回与首页同源的
// 工作区 chip。两处必守的事实:
// - 选中即 `tabs.updateDraft(draftId, { directory })` —— 立即对当前 draft 生效;
// - 该写入会让上游按 `server\0directory` keyed 的 draft 叶**整叶重挂**,所以 composer 的草稿
//   经 newSessionDraftStash(叶之外)往返,切目录不吞已输入内容(基线不变量 6)。

import { createEffect, createMemo, createSignal, Show, untrack } from "solid-js"
import { useSearchParams } from "@solidjs/router"
import { useTabs } from "../stores/tabs"
import { useWindowWorkspace } from "../stores/window-workspace"
import { type CodePuppyProjectsApi } from "../sidebar/use-projects"
import { CodePuppyComposer, ComposerTrayShell } from "./codepuppy-composer"
import { HomeSendPreview } from "./home-send-preview"
import type { PendingSendPreview } from "./pending-sends"
import { createDefaultWorkspaceDir } from "./default-workspace"
import { newSessionDraftStash } from "./new-session-draft-stash"
import { CodePuppyWorkspaceChip, visibleWorkspaces } from "./workspace-chip"
import { useWorkspaceWritable } from "./workspace-writable"
import { Banner } from "./Banner"
import { HomeRightPanel } from "./home-right-panel"
import { ConfigBrokenBanner } from "./config-broken-banner"
import { pushToast } from "./Toast"
import { t } from "../i18n"
import { markStartupTimeline } from "../startup-timeline"
import "./home.css"

export function CodePuppyNewSession(props: {
  projects: CodePuppyProjectsApi
  /** #891:与首页同一条线 —— 本页发第一条也走 `props.projects.startChat`,会话因此落在**那份
   *  store 连着的 server** 上,composer 拿这个 key 给新会话登记开局档位/只读档。
   *  刻意**不用** `tabs.draft(draftId).server`:登记的钥匙必须与会话页 adopt 时算出的逐字节
   *  相同,身份来源只有这一个。draft 的 server 段也**不保证**天生等于本 prop —— codepuppy-sidebar
   *  的 `startDraft` 自 #925 起钉到 projects key,但生产者不止它一个(见下面收口 effect 的
   *  注释);两者不同时由本组件把 draft 钉回本 prop,upstream `promoteDraft` 按 `draft.server`
   *  建的 session tab 与导航才落在真正持有会话的那台。 */
  serverKey: () => string | undefined
  draftId: string
  promoteDraft: (session: { directory: string; sessionId: string }) => void
}) {
  // #1099(REQ-109):启动窗口的最后一个交接点 —— 启动 draft 的导航真的落到了新对话页。
  // 冷启动的 `renderer.composer.mount` 就挂在这一拍的渲染里,两者之间的差值 = 这个叶自己的
  // 渲染成本。本叶按 `server\0directory` 被上游 keyed,重挂会再记一条(occurrence 自增)——
  // 「导航到了但又整叶重挂了一次」此前在时间线里完全看不出来。
  markStartupTimeline("renderer.new_session.surface.setup")
  const tabs = useTabs()
  const [searchParams, setSearchParams] = useSearchParams<{ prompt?: string }>()
  const { store } = props.projects

  // #925 审计 Major:draft 的生产者不止 codepuppy-sidebar 一个 —— 上游 Titlebar 的「+ 新标签」/
  // mod+t(packages/codepuppy-app/src/components/titlebar.tsx `openNewTab`,五个分支)建的 draft 带的是
  // active(或兜底)server,而本页的会话恒经 `props.projects.startChat` 建在 projects store
  // 连着的 server 上。逐个生产者补不完,在唯一消费者这里收口:两者不同即把 draft 的 server 段
  // 钉回 projects key。上游 `createDraftRoute` 按 `${server}\0${directory}` keyed ⇒ 这次写入会
  // 整叶重挂一次;composer 内容经 newSessionDraftStash 在卸载时捕获、重挂后取回(与切目录同一
  // 条路),不丢。写成 effect 而不是挂载一次:sidecar 迟就绪时 key 从 undefined 变可用,那扇窗
  // 里建的 draft 也要钉住;key 缺席时不猜 —— 那时 store 无 client,`startChat` 本来也发不出去。
  // #2024:首发晋升(index.tsx 先 `tabs.promoteDraft` 再导航)后 draft 已不在页签里 —— 那不是
  // 「server 不同」;再写一份新页签数组会让本 effect 自己反复重跑,晋升抛错、导航永远到不了。
  createEffect(() => {
    const key = props.serverKey()
    const draft = tabs.draft(props.draftId)
    if (!key || !draft || draft.server === key) return
    tabs.updateDraft(props.draftId, { server: key })
  })

  const projects = createMemo(() => visibleWorkspaces(store.projects))
  const directory = createMemo(() => tabs.draft(props.draftId)?.directory)
  // 未显式选择时落默认对话目录 `~/Alpha`(ADR-025 §3,owner 2026-07-28 改判)。这里是**呈现**
  // 口径:chip 按它显示;draft 真正带哪个目录由建 draft 的入口决定(CODE-C)。
  const defaultWs = createDefaultWorkspaceDir()
  const activeWs = createMemo(() => directory() || defaultWs())
  // REQ-159 `#1322`:chip 选目录 / 侧栏 draft 目标解析都落在 draft 的 directory 上 —— 这里就是新对话页的咽喉。
  const wsReadonly = useWorkspaceWritable(props.serverKey, activeWs)
  const [wsOpen, setWsOpen] = createSignal(false)
  const [attachmentReadPending, setAttachmentReadPending] = createSignal(false)
  // `#2018`:首发在路上(按下发送 → 晋升进会话页)时刚发出的那条;没晋升成就撤回。
  const [sending, setSending] = createSignal<PendingSendPreview>()

  // deep link `?prompt=` 只预填一次:挂载时取值即从 URL 清除,reload 不重复消费(REQ-086 AC#4)。
  const initialPrompt = untrack(() => {
    const text = searchParams.prompt
    if (text) setSearchParams({ ...searchParams, prompt: undefined }, { replace: true })
    return text
  })
  // 上游关闭 draft 不通知暂存(tabs.tsx 的 removeTab 只清 tabs/persisted draft,只读不改),
  // 所以每次读写都按「tabs 里还活着的 draft」剪一次 —— 关掉的 draft 不会永久占着内容。
  const liveDraftIds = () => tabs.all().flatMap((tab) => (tab.type === "draft" ? [tab.draftID] : []))

  // 切目录 = 整叶重挂,composer 的文本/mention/附件是组件本地信号 —— 取回叶外暂存(按 draftID
  // keyed,跨目录稳定;取回即消费)。首次挂载无暂存时才用 deep link 的预填。
  const stashed = untrack(() => {
    newSessionDraftStash.prune(liveDraftIds())
    return newSessionDraftStash.restore(props.draftId)
  })

  // 切目录会重挂整叶。附件还在 FileReader 里的那段窗口,内容还不在 composer 的信号里 —— 这时
  // **拦下切换并明说**,读完再放行。宁可让用户等一下,也不能让附件无声消失(基线不变量 6)。
  // (#663 起在途读盘会随暂存移交,切过去其实也能取回;这条拦截仍是 #657 的行为契约:让用户
  // 知道刚粘的东西还没就位,而不是切完盯着一个暂时空着的附件区。)
  const selectWorkspace = (dir: string) => {
    if (attachmentReadPending()) {
      pushToast({ kind: "info", title: t("codepuppy.newSession.attachmentReadPending") })
      return
    }
    tabs.updateDraft(props.draftId, { directory: dir })
  }

  // 项目选择器(REQ-126 CODE-D;选中即写 draft 目录)。界面优化 BR-04:它在输入框下的托盘里 —— 输入框挂起来之前
  // (目录准备中)托盘单独留着,准备期间照旧能选项目。
  const workspaceChip = () => (
    <CodePuppyWorkspaceChip
      server={props.serverKey()}
      projects={projects()}
      defaultWorkspace={defaultWs()}
      value={activeWs()}
      open={wsOpen()}
      onOpenChange={setWsOpen}
      onSelect={selectWorkspace}
      readonly={wsReadonly.readonly()}
      readonlyReason={wsReadonly.reason()}
    />
  )

  return (
    <div class="a-ui a-home a-home--page" data-codepuppy-new-session>
      <div class="a-home-stage">
        <div class="a-home-center">
          <Show when={store.error}>
            <Banner
              kind="error"
              title={t("codepuppy.home.projectsFailed")}
              detail={t("codepuppy.home.engineUnavailable")}
              action={{ label: t("codepuppy.common.retry"), onClick: () => void props.projects.reload() }}
            />
          </Show>
          <ConfigBrokenBanner />
          <Show when={sending()} fallback={<h1 class="a-home-greet">{t("codepuppy.newSession.heading")}</h1>}>
            {(preview) => <HomeSendPreview preview={preview()} />}
          </Show>

          {/* THE shared composer(与首页/会话页同一组件,REQ-055);draft 提交 = 创建会话后
              经 seam promoteDraft 晋升(tab 交换、持久草稿清理、导航均由 upstream wrapper 承担)。 */}
          {/* #1590 AC3:新对话目录还没就绪是正常的准备过程,不是故障 —— 与输入框同尺寸的中性占位,不弹警告条。 */}
          <Show
            when={directory()}
            keyed
            fallback={
              <>
                <div class="a-home-preparing" role="status" data-codepuppy-new-session-preparing>
                  <span class="a-home-preparing-spinner" aria-hidden="true" />
                  {t("codepuppy.newSession.preparing")}
                </div>
                <ComposerTrayShell solo>{workspaceChip()}</ComposerTrayShell>
              </>
            }
          >
            {(dir) => (
              <CodePuppyComposer
                mode="home"
                draftId={props.draftId}
                projects={props.projects}
                directory={directory}
                serverKey={props.serverKey}
                initialText={stashed?.text ?? initialPrompt}
                initialMentions={stashed?.mentions}
                initialAttachments={stashed?.attachments}
                // #663:离开 draft 时还没读完的附件,其在途工单也随暂存往返 —— 新实例接手,读完
                // 并进它自己的列表。只还 attachments 就等于把「正在读的那些」留在已卸载的实例里。
                initialPendingReads={stashed?.pendingReads}
                onDraftSnapshot={(draft) => {
                  newSessionDraftStash.capture(props.draftId, draft)
                  newSessionDraftStash.prune(liveDraftIds())
                }}
                onAttachmentReadPending={setAttachmentReadPending}
                onHomeSending={(preview) => setSending(preview)}
                workspaceChip={workspaceChip()}
                onSubmitted={(id) => {
                  // DESIGN-desktop-execution-feedback §4.3:交接前把草稿的目录记给新会话 —— 会话页一挂上就有目录,
                  // 不会先落成「草稿已无、会话目录未定」把工作区置空、叶子重挂。
                  useWindowWorkspace().rememberSessionDirectory(id, dir)
                  markStartupTimeline("renderer.send.handoff", { from: "draft", sessionID: id, directoryKnown: !!dir })
                  props.promoteDraft({ directory: dir, sessionId: id })
                  // 已经发出去了,没有回访可言:交接之后清掉这条 draft 的暂存。
                  newSessionDraftStash.forget(props.draftId)
                }}
              />
            )}
          </Show>
        </div>
      </div>
      {/* BR-05:新对话页是用户实际落到的「首页」—— 右栏(文件 / 终端)与首页同一组件,开合读同一个信号。 */}
      <HomeRightPanel directory={activeWs} serverKey={props.serverKey} />
    </div>
  )
}
