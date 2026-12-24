import { useCommand } from "../../stores/commands"
import { useServer } from "../../stores/engine-server"
import { useServerSync } from "../../stores/engine-sync"
import { useLocation } from "@solidjs/router"
import { createContext, createEffect, createMemo, createSignal, onCleanup, untrack, type ParentProps, useContext } from "solid-js"
import { parseRoute } from "../../../shared/route-manifest"
import { t } from "../../i18n"
import type { CodePuppyProjectsApi } from "../../sidebar/use-projects"
import { abortUserTurn } from "./user-stopped-turns"
import { pushToast } from "../Toast"
import { createPreviewStore, pendingPreview, takePreview, type PreviewSource } from "../../features/preview"
import { effectiveKeybind, settingsStore } from "../../features/settings"
import { setRightPanelOpen } from "./right-panel-state"
import { TimelineRichProvider } from "../session-timeline/timeline-markdown"
import { reviewChangeCount } from "../session-rail/review/review-core"
import { turnDiffsOf } from "../session-rail/review/review-turn-diffs"
import { SessionRailReviewPanel, type ReviewFocusRequest } from "../session-rail/review/review-panel"
import { sessionReviewComments, type ReviewLineComment } from "../../stores/session-review-comments"
import { useCodePuppyTerminalEngineChannel } from "../session-rail/terminal/terminal-engine-adapter"
import { ExtensionProblemNotices, RuntimeQuarantineBanner } from "../../extensions/runtime-plugins"
import { CodePuppySessionTimeline } from "../session-timeline/session-timeline"
import type { TimelineTurnWait } from "../session-timeline/timeline-model"
import { publishActiveSessionIdentity } from "../active-session-directory"
import { sessionSwitchShown } from "../../session-switch-timing"
import { sandboxApplied } from "../sandbox-state"
import { SurfaceBoundary } from "../surface-boundary"
import { useWorkspaceWritable } from "../workspace-writable"
import { SessionComposerDock } from "./session-composer-dock"
import type { SessionComposerEditRequest } from "./session-composer-mount"
import {
  canEditUserMessageForSession,
  createSessionEditUserMessageHandler,
  discardStaleEditRequest,
} from "./session-edit-user-message"
import { sessionSlashOriginsFor } from "./session-slash-origin"
import {
  createComposerFocusChannel,
  createComposerModelPickerChannel,
  identityKey,
  sameSessionIdentity,
  sessionLiveSnapshotOf,
} from "./session-workspace-core"
import type { StagedAttachmentMeta } from "../../../../../ext/host/shared/attachment-path"
import { stagedComposerAttachment } from "../composer-attachments-core"
import { type CodePuppySessionLiveContext, SessionWorkspaceShell } from "./session-workspace-shell"
import "./session-workspace.css"

const SessionLiveContext = createContext<CodePuppySessionLiveContext>()

export function useCodePuppySessionLiveContext(): CodePuppySessionLiveContext {
  const context = useContext(SessionLiveContext)
  if (!context) throw new Error("CodePuppySessionLiveContext is unavailable")
  return context
}

function SessionLiveProvider(props: ParentProps<{ value: CodePuppySessionLiveContext }>) {
  return <SessionLiveContext.Provider value={props.value}>{props.children}</SessionLiveContext.Provider>
}

export function CodePuppySessionWorkspace(props: { projects: CodePuppyProjectsApi }) {
  const location = useLocation()
  const server = useServer()
  const sync = useServerSync()
  const client = () => sync.client
  const sessionState = (sessionID: string) => sync.session.state(sessionID)
  const sessionInfo = (sessionID: string) => sessionState(sessionID)?.session.find((item) => item.id === sessionID)
  // `#1588` AC3:回合错误卡「新对话」走侧栏注册的同一条「新对话」命令(唯一入口,REQ-126)。
  const command = useCommand()
  const current = createMemo(() => {
    const route = parseRoute(location.pathname, location.search)
    const session = route.kind === "session" && route.id ? sessionInfo(route.id) : undefined
    return sessionLiveSnapshotOf({
      route,
      providerServerKey: server.key,
      session,
      status: route.kind === "session" && route.id ? sessionState(route.id)?.session_status[route.id] : undefined,
    })
  })
  const live: CodePuppySessionLiveContext = {
    current,
    accepts: (identity) => sameSessionIdentity(identity, current()?.identity),
  }
  // #2000:「停止回答」快捷键(设置 → 快捷键可改)—— 与输入框的停止按钮同一条路径,只在回答进行中可用。
  const stopAnswer = () => {
    const identity = current()?.identity
    if (!identity) return
    const id = identity.sessionID
    abortUserTurn(sessionState(id)?.message[id], () => client().session.abort(id)).catch(() => pushToast({ kind: "error", title: t("codepuppy.composer.abortFailed") }))
  }
  command.register("codepuppy.session", () => [
    {
      id: "session.stop",
      title: "停止回答",
      keybind: effectiveKeybind("session.stop", settingsStore().value()?.keybinds),
      hidden: current()?.activity !== "running",
      disabled: current()?.activity !== "running",
      onSelect: stopAnswer,
    },
  ])
  const [editRequest, setEditRequest] = createSignal<SessionComposerEditRequest | undefined>(undefined)
  // `#1399`:活跃回合「在等你」(审批 / 提问)—— dock 发布(它是审批 feed 与 question 投影的唯一真相源),
  // 时间线的回合脚行消费。审批卡本身仍只在独立 Permission surface(2026-07-26 裁决),这里传的只是一个词。
  const [turnWait, setTurnWait] = createSignal<TimelineTurnWait | undefined>(undefined)
  // `#1318` AC3:composer 登记「聚焦我的输入框」,时间线空回合行「修改后再试」调用它。
  const composerFocus = createComposerFocusChannel()
  // `#1588` AC3:composer 登记「打开模型选择器」,回合错误卡「换模型」调用它。
  const composerModelPicker = createComposerModelPickerChannel()
  // 编辑预填只属于发起时的 I8 身份；一旦离开该会话就销毁，返回时不得再次覆盖草稿。
  createEffect(() => discardStaleEditRequest(editRequest(), current()?.identity, () => setEditRequest(undefined)))
  const canEditUserMessage = createMemo(() => {
    const identity = current()?.identity
    const info = identity ? sessionInfo(identity.sessionID) : undefined
    return canEditUserMessageForSession(identity, info)
  })
  // 编辑重发与附件「重新读取」共用一个预填通道;修订号由这里统一发,两种请求不会撞号而被当成同一次。
  let composerRequestRevision = 0
  const editUserMessage = createSessionEditUserMessageHandler({
    current,
    accepts: live.accepts,
    canEdit: (identity) => canEditUserMessageForSession(identity, sessionInfo(identity.sessionID)),
    session: () => ({
      abort: (input) => abortUserTurn(sessionState(input.sessionID)?.message[input.sessionID], () => client().session.abort(input.sessionID)),
      revert: (input) => client().session.revert(input.sessionID, input.messageID),
    }),
    apply: (request) => setEditRequest({ ...request, revision: ++composerRequestRevision }),
    reject: (error) => {
      console.warn("[alpha] edit resend revert failed", error)
      pushToast({ kind: "error", title: t("codepuppy.timeline.editResendFailed") })
    },
  })
  // REQ-236 `#1553` AC4:附件卡「重新读取」—— 输入框里以同一个暂存附件(metadata 原样,不重新暂存)预填一句读取请求,
  // 由用户自己发出(看得到这条消息);不在后台悄悄重读。目录取当前会话身份 —— 暂存路径相对的就是它。
  const readAttachment = (staged: StagedAttachmentMeta) => {
    const identity = current()?.identity
    const key = identityKey(identity)
    if (!identity || !key) return
    setEditRequest({
      identityKey: key,
      revision: ++composerRequestRevision,
      text: t("codepuppy.attach.readRequest", { name: staged.name }),
      attachments: [stagedComposerAttachment(staged, identity.directory)],
      // U04:接在还没发的草稿后面,不把它换掉。
      keepDraft: true,
    })
  }
  // `#1958`:输入框评论标签的跳回 —— 展开右栏、选中审查页签,把审查面带到那一行(过期评论只到文件卡)。
  // 请求按会话身份铸造,审查面取走即清(未挂载时等它挂载再取)。先开右栏再选页签:右栏从收起到展开时
  // 会按面板记忆同步一次页签,反过来会被它盖掉。
  const [reviewFocusRequest, setReviewFocusRequest] = createSignal<ReviewFocusRequest | undefined>(undefined)
  const jumpToReviewComment = (comment: ReviewLineComment, outdated: boolean) => {
    const key = identityKey(current()?.identity)
    if (!key) return
    setReviewFocusRequest({
      key,
      target: outdated ? { file: comment.file } : { file: comment.file, side: comment.side, line: comment.line },
    })
    setRightPanelOpen(true)
    preview.selectTab("review")
  }
  // REQ-236 `#1552` AC4:产物面板「本次对话」的后代判定沿 v1 `session.get` 的 parentID 上溯 —— 冷启动 renderer
  // 只有根会话,不能拿已加载的会话列表判。查不到(信封带 error / 抛错)= 失败,由面板按「不属于」处理。
  const sessionParentOf = (sessionID: string) => client().session.get(sessionID).then((session) => session.parentID ?? null)
  // DESIGN-local-session-artifacts §4.3:产物面板的本机产物读引擎持久化的整条会话(v1 `session.messages` 不带 limit,适配器升序拉全);
  // 同步 store(只有分页窗口)只用来触发重读 —— 写成事实的修订串变了,面板就重读全量。
  // ADR-058 决定 1:右栏唯一预览;时间线正文的岛展开、[mm:ss] 跳转与右栏共用这一份。
  const preview = createPreviewStore()
  /** 在唯一预览位打开并展开右栏(右栏默认收起,不展开就看不到)。 */
  const showPreview = (source: PreviewSource) => {
    preview.open(source)
    setRightPanelOpen(true)
  }
  // ⌘K 文件结果与云作业交付项:外壳投递到本目录的来源,补上本页的工作区身份后在预览页签打开(取走即清)。
  createEffect(() => {
    pendingPreview()
    const identity = current()?.identity
    const target = takePreview(identity?.directory, identity && { serverKey: identity.serverKey, sessionID: identity.sessionID })
    if (identity && target) showPreview({ ...target, workspace: { serverKey: identity.serverKey, directory: identity.directory } } as PreviewSource)
  })
  // #554:真引擎 channel(I8 三元身份铸造)。TerminalProvider 随上游 SessionProviders 包住
  // 本叶,适配器可直接消费;引擎或会话身份缺席时为 undefined,面板 fail-closed 空态。
  const terminalChannel = useCodePuppyTerminalEngineChannel(current)
  // REQ-159 `#1322`:「这个目录成为当前工作区」在会话页的唯一咽喉 = live 身份里的 directory(deep link /
  // 侧栏 draft 晋升 / 直接导航都落在这里)。探针由被围栏的引擎执行;只有它明确回报写被拒才为 true。
  const workspaceReadonly = useWorkspaceWritable(() => current()?.identity.serverKey, () => current()?.identity.directory)

  // Review tab badge = changed-file count from the same turn-level projection the review
  // panel consumes (REQ-142: `turnDiffsOf` over the synced message store), through the same
  // fail-closed narrowing (`reviewChangeCount`: non-array payload = 0, never a throw into
  // the SurfaceBoundary). Keyed by sessionID in the upstream store, so a session switch
  // swaps the count with the session (I8); undefined until the messages are known — no badge.
  const reviewCount = createMemo(() => {
    const identity = current()?.identity
    if (!identity) return undefined
    return reviewChangeCount(turnDiffsOf(sessionState(identity.sessionID)?.message[identity.sessionID]))
  })
  // Idempotent badge-level load (same guard as the review panel's): the tab strip needs the
  // count even when the review panel has not been visited yet.
  // 路由只带会话 id:进入会话即问引擎它在哪个目录并读消息(身份因此才解得出来)。
  createEffect(() => {
    const route = parseRoute(location.pathname, location.search)
    if (route.kind !== "session" || !route.id) return
    const id = route.id
    if (untrack(() => sync.session.loaded(id))) return sessionSwitchShown(id, true)
    void sync.session.open(id).then(() => sessionSwitchShown(id, false), (error) => console.error("[session] open failed", id, error))
  })
  // `#1361`:把此刻解出的身份登记到壳层活会话通道。设置页「工具」节挂在 `AppInterface` 的 children 上,
  // 在 `ServerSyncProvider` **之外** —— 它读不到上面这份 session info,只能读被 worktree-filter 过滤过的
  // 侧栏清单,于是归档 / 家目录为根的会话在那一节里解不出项目。登记的就是本页自己在用的那个目录,
  // 两个面因此同源;离开会话页注销 ⇒ 设置页回到 fail-closed 的「先打开一个项目」。
  createEffect(() => publishActiveSessionIdentity(current()?.identity))
  onCleanup(() => publishActiveSessionIdentity(undefined))

  return (
    <SurfaceBoundary surface="session">
      <SessionLiveProvider value={live}>
        <SessionWorkspaceShell
          live={live}
          timeline={(rail) => (<TimelineRichProvider
            value={{
              owner: (messageID) => {
                const identity = current()?.identity
                return identity ? { workspace: { serverKey: identity.serverKey, directory: identity.directory }, sessionID: identity.sessionID, messageID } : undefined
              },
              onExpand: showPreview,
              onSeekMedia: preview.seekMedia,
            }}
          >
            <RuntimeQuarantineBanner directory={current()?.identity.directory} />
            <ExtensionProblemNotices directory={current()?.identity.directory} />
            <CodePuppySessionTimeline
              rail={rail}
              slashOriginsFor={sessionSlashOriginsFor}
              onEditUserMessage={canEditUserMessage() ? editUserMessage : undefined}
              onReadAttachment={canEditUserMessage() ? readAttachment : undefined}
              turnWait={turnWait}
              onFocusPrompt={composerFocus.focus}
              onNewSession={() => command.trigger("session.new")}
              chooseModel={composerModelPicker.current}
            />
          </TimelineRichProvider>)}
          composer={() => (
            <SessionComposerDock
              live={live}
              projects={props.projects}
              editRequest={editRequest}
              publishTurnWait={setTurnWait}
              registerComposerFocus={composerFocus.register}
              registerComposerModelPicker={composerModelPicker.register}
              selectReviewComment={jumpToReviewComment}
              requestEdit={(text, attachments) => {
                const key = identityKey(current()?.identity)
                if (key) setEditRequest({ identityKey: key, revision: ++composerRequestRevision, text, ...(attachments?.length ? { attachments } : {}) })
              }}
            />
          )}
          panels={{
            review: (rail) => (
              <SessionRailReviewPanel
                live={live}
                rail={rail}
                comments={sessionReviewComments}
                focusRequest={reviewFocusRequest}
                onFocusRequestDone={() => setReviewFocusRequest(undefined)}
              />
            ),
            // 文件页签的内容在 SessionRightRail 里(目录树 + 本次产出);这里只登记它可用。
            files: () => null,
          }}
          preview={preview}
          files={{ listDir: (directory, sub) => client().file.list(directory, sub), parentOf: sessionParentOf }}
          railMeta={{ reviewCount }}
          terminalChannel={terminalChannel}
          sandbox={sandboxApplied}
          workspaceReadonly={workspaceReadonly.readonly}
          workspaceReadonlyReason={workspaceReadonly.reason}
          turnWait={turnWait}
        />
      </SessionLiveProvider>
    </SurfaceBoundary>
  )
}


