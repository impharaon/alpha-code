import { SessionNetworkEgressCards } from "../network-egress-card"
// SessionComposerDock — REQ-125 C7:seam 会话页的 composer 停靠区。
//
// 职责:
// - CodePuppyComposer 以 mode="session" **直挂**(props 传入;零 Portal/零选择器/零收养);
// - composer 上方停靠区:提问卡(question typed 通道)、任务清单卡(todo typed 通道)等
//   任务类停靠;**引擎工具权限审批呈现统一走独立 Permission surface**(PermissionDialog,owner 裁决
//   2026-07-25)—— dock 不渲引擎工具权限卡,只以 PermissionV2 typed feed(fail-closed)驱动
//   composer 的审批挂起提示;
// - live status / 斜杠命令捕获经 ComposerSessionDockApi 注入 composer(上下文圆环由 composer 自己挂 ContextMeter);
// - 一切异步结果绑定 serverKey+directory+sessionID(C1 live context 原语,I8)。

import type { FormRequest, McpElicitationReply, McpElicitationRequest, PermissionRequest, QuestionRequest, Todo } from "../../../shared/engine-types"
import { useNavigate } from "@solidjs/router"
import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js"
import { useServerSync } from "../../stores/engine-sync"
import { createPendingRequests, type PendingRequestRef } from "../../stores/pending-requests"
import { shellMode } from "../../shell/mode"
import { cancelForm, replyForm } from "../../services/engine-approvals"
import { sessionDraftStash } from "../../stores/session-drafts"
import { withdrawSend, yieldSendsToQueue } from "../pending-sends"
import { replyElicitation as sendElicitationReply } from "../../services/engine-mcp-signin"
import { hrefFor } from "../../../shared/route-manifest"
import { t } from "../../i18n"
import type { CodePuppyProjectsApi } from "../../sidebar/use-projects"
import type { ComposerSessionDockApi, ComposerSlashCapture } from "../codepuppy-composer"
import type { TimelineTurnWait } from "../session-timeline/timeline-model"
import { SessionComposerMount, type SessionComposerEditRequest } from "./session-composer-mount"
import {
  childParentHref,
  childSessionFacts,
  headPendingQuestion,
  revertDockFacts,
  sdkResultFailed,
  todoDockVisible,
  todoDone,
  turnWaitOf,
} from "./session-dock-core"
import { SessionDock, createInboxQueue, inboxApiOf, inboxEventOf, type InboxQueue, type QueuedItem, type SubagentCard } from "../../features/session-dock"
import { SessionQuestionCard } from "./session-question-card"
import type { ComposerDraftSnapshot } from "../new-session-draft-stash"
import { composerAttachmentsOf, mergeAttachments, type ComposerAttachment } from "../composer-attachments-core"
import { recordSessionSlashOrigin } from "./session-slash-origin"
import { identityKey } from "./session-workspace-core"
import type { CodePuppySessionLiveContext } from "./session-workspace-shell"

export function SessionComposerDock(props: {
  live: CodePuppySessionLiveContext
  projects: CodePuppyProjectsApi
  editRequest?: () => SessionComposerEditRequest | undefined
  /**
   * `#1399`:把「回合在等你」(审批挂起 / 模型提问)发布给时间线的回合脚行。dock 是这两个投影的唯一真相源
   * (审批 feed 只在这里建),所以由 dock 发布、workspace 持信号、时间线消费;缺席 = 不发布(harness)。
   */
  publishTurnWait?: (wait: TimelineTurnWait | undefined) => void
  /** `#1318` AC3:workspace 焦点通道的登记口,原样交给 composer;缺席 = 不登记(harness)。 */
  registerComposerFocus?: (focus: () => void) => () => void
  /** `#1588` AC3:workspace「打开模型选择器」通道的登记口,原样交给 composer;缺席 = 不登记。 */
  registerComposerModelPicker?: (open: () => void) => () => void
  /** 排队消息「退回编辑」在输入框没登记草稿口时的退路:撤回这一条,原文放回输入框;缺席 = 只走草稿口。 */
  requestEdit?: (text: string, attachments?: readonly ComposerAttachment[]) => void
  /** `#1958`:输入框评论标签的跳回(选中审查页签、到那一行),原样交给 composer;缺席 = 标签不可点。 */
  selectReviewComment?: ComposerSessionDockApi["selectReviewComment"]
}) {
  const sync = useServerSync()
  const navigate = useNavigate()
  const identity = () => props.live.current()?.identity
  const running = () => props.live.current()?.activity === "running"
  // per-identity 草稿暂存(I8):切会话时草稿换出(#2000 F6,输入框不重挂)、composer 卸载(child-session 门翻转、
  // 整个工作区重挂)时按身份捕获,回到同一身份时取回。暂存在窗口级 store 里,不随本组件重挂丢失(#1957)。
  const draftStash = sessionDraftStash
  /** 当前身份所在目录的同步 store(审批、提问、MCP 输入、待办、消息都在这里,按会话 id 取)。 */
  const state = () => {
    const bound = identity()
    return bound ? sync.directory(bound.directory).state : undefined
  }

  /* ── §4.1:本会话及其子助手(整棵子树)上的待答请求。投影不持有请求,请求仍在目录 store;
        停靠区绑定会话时登记子树,引导(含重连后的重新引导)会把子树一起读回。 */
  const pending = createPendingRequests(sync)
  createEffect(
    on(
      () => {
        const bound = identity()
        return bound ? `${bound.directory}\u0000${bound.sessionID}` : undefined
      },
      () => {
        const bound = identity()
        if (bound) onCleanup(sync.trackTree(bound.directory, bound.sessionID))
      },
    ),
  )
  const treeRefs = createMemo((): readonly PendingRequestRef[] => {
    const bound = identity()
    return bound ? pending.forTree(bound.sessionID) : []
  })
  function pick<T extends { id: string }>(kind: PendingRequestRef["kind"], bucket: (sessionID: string) => readonly T[] | undefined): T[] {
    return treeRefs()
      .filter((ref) => ref.kind === kind)
      .flatMap((ref) => bucket(ref.sessionID)?.find((request) => request.id === ref.requestID) ?? [])
  }
  /** 子会话发起的请求在卡头标出来源(子会话 + 标题);本会话与 "global" 不标。 */
  const sourceOf = (sessionID: string) => {
    const bound = identity()
    if (!bound || sessionID === bound.sessionID || sessionID === "global") return undefined
    const title = state()?.session.find((session) => session.id === sessionID)?.title
    return title ? `${t("codepuppy.session.childTitle")} · ${title}` : t("codepuppy.session.childTitle")
  }

  /* ── 审批挂起提示:审批呈现与决定提交都不在 dock(owner 裁决 2026-07-25,统一走审批面);
        这里只读同一份同步 store 里本会话(含子助手)待审的请求,给输入框的挂起提示供事实。fail-closed:目录还没引导好 = 无挂起。 */
  const pendingApprovals = createMemo((): PermissionRequest[] => {
    const current = state()
    return current?.status === "ready" ? pick("permission", (sessionID) => current.permission[sessionID]) : []
  })
  const approvalPending = createMemo(() => pendingApprovals().length > 0)

  /* ── todo / question:读当前身份对应的会话 ─────────────────────── */
  const todos = createMemo(() => {
    const bound = identity()
    return bound ? (state()?.todo[bound.sessionID] ?? []) : []
  })
  const question = createMemo(() => {
    const current = state()
    return current ? headPendingQuestion(pick<QuestionRequest>("question", (sessionID) => current.question[sessionID])) : undefined
  })
  /* ── I-01:MCP 服务端要用户输入。本会话(含子助手)的先答,再答不归会话的(sessionID = "global");身份切换即换一份(I8)。 */
  const elicitations = createMemo((): readonly McpElicitationRequest[] => {
    const current = state()
    if (!current) return []
    const all = pick<McpElicitationRequest>("elicitation", (sessionID) => current.elicitation[sessionID])
    return [...all.filter((request) => request.sessionID !== "global"), ...all.filter((request) => request.sessionID === "global")]
  })
  const elicitation = createMemo(() => {
    const bound = identity()
    // 子树里的先答(按出现先后),再答 "global";与 headPendingElicitation 同一取舍,只是「本会话」扩成整棵子树。
    return bound && !question() ? elicitations()[0] : undefined
  })
  /* ── §4.1 通用表单(两个转换器都不认的引擎表单):与连接器提问同一档,一次答一条。 */
  const form = createMemo((): FormRequest | undefined => {
    const current = state()
    if (!current || question() || elicitation()) return undefined
    const all = pick<FormRequest>("form", (sessionID) => current.form[sessionID])
    return all.find((request) => request.sessionID !== "global") ?? all[0]
  })
  /** 提交前校验:请求必须来自本会话、它的子助手或 "global"(§4.1);身份已切换的提交直接拒绝。 */
  const boundFor = (request: { sessionID: string }) => {
    const bound = identity()
    if (!bound || !props.live.accepts(bound)) throw new Error("form reply failed: not connected")
    if (request.sessionID !== "global" && !pending.within(bound.sessionID, request.sessionID)) throw new Error("form reply failed: request is outside this session")
    return bound
  }
  const answerForm = async (request: FormRequest, answer: Record<string, string | number | boolean | string[]>) => {
    const bound = boundFor(request)
    await replyForm(sync.client.api, request, answer, bound.directory)
  }
  const dismissForm = async (request: FormRequest) => {
    const bound = boundFor(request)
    await cancelForm(sync.client.api, request, bound.directory).catch((error) => console.warn("[session] form cancel failed", request.id, error))
  }
  const replyElicitation = (request: McpElicitationRequest) => async (reply: McpElicitationReply) => {
    const bound = identity()
    if (!bound || !props.live.accepts(bound)) throw new Error("elicitation reply failed: not connected")
    if (request.sessionID !== "global" && !pending.within(bound.sessionID, request.sessionID)) throw new Error("elicitation reply failed: request is outside this session")
    await sendElicitationReply(sync.client.api, request, reply, bound.directory)
  }

  /* ── AC-14 子助手:本会话派出去、还在跑的子会话(parentID = 本会话,引擎会话状态 busy / retry);点开去那段对话。 */
  const subagents = createMemo((): SubagentCard[] => {
    const bound = identity()
    const current = state()
    if (!bound || !current) return []
    const running = (id: string) => ["busy", "retry"].includes(current.session_status[id]?.type ?? "idle")
    return current.session
      .filter((session) => session.parentID === bound.sessionID && running(session.id))
      .map((session) => ({
        id: session.id,
        title: session.title,
        agent: t("codepuppy.session.childTitle"),
        status: "running" as const,
        onOpen: () => navigate(hrefFor.session(bound.serverKey, session.id)),
      }))
  })

  /* ── AC-14 排队的后续输入:引擎收件箱(session.inbox)是权威;收件箱事件直接作用到排队栏(#1994 design §4.6),
     本会话的状态/消息变化时再重读一次对账(在途只读一份)。 */
  const [queued, setQueued] = createSignal<readonly QueuedItem[]>([])
  const [queuedPending, setQueuedPending] = createSignal<ReadonlySet<string>>(new Set())
  /** U07:排队行动作没做成的原因(行 id → 一句话;`""` = 清空),就地显示在那一行;行离开排队即作废。 */
  const [queuedErrors, setQueuedErrors] = createSignal<ReadonlyMap<string, string>>(new Map())
  const [inbox, setInbox] = createSignal<InboxQueue>()
  /** 当前会话收件箱的重读(在途只读一份);换会话随之换掉。 */
  let refreshQueued: (() => Promise<void>) | undefined
  createEffect(
    on(
      () => identity()?.sessionID,
      (sessionID) => {
        setQueued([])
        setQueuedPending(new Set<string>())
        setQueuedErrors(new Map())
        setInbox(undefined)
        if (!sessionID) return
        const queue = createInboxQueue({ api: inboxApiOf(sync.client.api), sessionID, onChange: setQueued, onWithdrawn: (id) => withdrawSend(sessionID, id) })
        onCleanup(() => yieldSendsToQueue(sessionID, []))
        onCleanup(queue.onPending(setQueuedPending))
        let reading = false
        let again = false
        const refresh = async () => {
          if (reading) return void (again = true)
          reading = true
          try {
            do {
              again = false
              await queue.refresh()
            } while (again)
          } catch (error) {
            console.warn("[session] inbox read failed", sessionID, error)
          } finally {
            reading = false
          }
        }
        setInbox(queue)
        refreshQueued = refresh
        void refresh()
        onCleanup(
          sync.on((_directory, event) => {
            const inboxEvent = inboxEventOf(event)
            if (inboxEvent?.type === "session.inbox.cancelled" && inboxEvent.data.sessionID === sessionID) withdrawSend(sessionID, inboxEvent.data.inboxID)
            if (inboxEvent) return queue.apply(inboxEvent)
            if (event.type !== "session.status" && event.type !== "message.updated" && event.type !== "message.removed") return
            const properties = event.properties as { sessionID?: string; info?: { sessionID?: string } }
            if ((properties.sessionID ?? properties.info?.sessionID) === sessionID) void refresh()
          }),
        )
      },
    ),
  )
  // DESIGN-desktop-execution-feedback §4.3:排队栏显示着的那几条,时间线上同 id 的乐观气泡让位(同一条只在一处出现)。
  createEffect(() => {
    const sessionID = identity()?.sessionID
    if (sessionID) yieldSendsToQueue(sessionID, queued().map((item) => item.id))
  })
  /** 输入框登记的草稿口与聚焦口(#1994 design §4.6「退回编辑」):取消成功之后才读草稿,合并后写回并聚焦。 */
  let composerDraft: { read: () => string; write: (text: string, attachments?: readonly ComposerAttachment[]) => void } | undefined
  let composerFocus: (() => void) | undefined
  /** 排队栏的动作(立即发送 / 退回编辑 / 移除 / 清空):做完立刻重读收件箱,排队栏不等下一条引擎事件才更新。 */
  const queuedAction = (run: (queue: InboxQueue) => Promise<unknown>, failure: { id: string; message: string }) => {
    const queue = inbox()
    const refresh = refreshQueued
    const noteError = (message: string | undefined) =>
      setQueuedErrors((errors) => {
        const next = new Map(errors)
        if (message) next.set(failure.id, message)
        else next.delete(failure.id)
        return next
      })
    if (!queue) return
    // U07:过去失败只进控制台,用户点了没反应;现在就地说没做成(下次再点先清掉上次的说明)。
    noteError(undefined)
    void run(queue)
      .catch((error) => {
        console.warn("[session] inbox action failed", error)
        if (inbox() === queue) noteError(failure.message)
      })
      .then(() => (inbox() === queue ? refresh?.() : undefined))
  }
  /** 行离开排队(送达 / 撤回)时,它那条说明随之作废。 */
  const visibleQueuedErrors = createMemo(() => {
    const ids = new Set(queued().map((item) => item.id))
    return new Map([...queuedErrors()].filter(([id]) => id === "" || ids.has(id)))
  })

  /**
   * 退回编辑(#1994):结果只回到发起它的那个会话。撤回在途时用户换到别的会话 —— 原会话的草稿已换出、进了窗口级暂存
   * (`sessionDraftStash`,键 = 会话身份三元组),原文就接在那份暂存草稿后面,回到原会话时随草稿出现;不写进眼前这个会话的输入框,
   * 也不抢它的焦点。
   */
  const takeBack = (id: string) =>
    queuedAction(
      async (queue) => {
        const origin = identity()
        const originKey = origin ? identityKey(origin) : undefined
        if (!originKey) return
        const current = () => {
          const bound = identity()
          return bound !== undefined && identityKey(bound) === originKey
        }
        if (!composerDraft && !props.requestEdit) return
        let stashed: ComposerDraftSnapshot | undefined
        const back = await queue.takeBack(id, () => {
          if (current() && composerDraft) return composerDraft.read()
          stashed = draftStash.restore(originKey)
          return stashed?.text ?? ""
        })
        if (back === undefined) return
        // 这一条带着的附件随原文回到草稿(文档的暂存路径相对的是原会话的目录)。
        const attachments = composerAttachmentsOf(back.attachments, origin!.directory, `queued:${id}`)
        if (current()) {
          if (composerDraft) {
            composerDraft.write(back.text, attachments)
            composerFocus?.()
            return
          }
          if (!stashed) return props.requestEdit?.(back.text, attachments)
        }
        draftStash.capture(originKey, { mentions: [], pendingReads: [], ...stashed, attachments: mergeAttachments(stashed?.attachments ?? [], attachments).next, text: back.text })
      },
      { id, message: "没能退回编辑" },
    )

  // `#1399`:两个投影都已按当前身份收窄(feed 随身份重建、question 按 sessionID 读),发布值天然 I8;
  // 卸载时收回 —— 不让上一个 dock 的「在等你」挂在下一个时间线上。
  createEffect(() =>
    props.publishTurnWait?.(turnWaitOf({
      approvalPending: approvalPending(),
      approvalSource: pendingApprovals()[0]?.tool && { type: "tool" as const, ...pendingApprovals()[0]!.tool! },
      questionPending: question() !== undefined || elicitation() !== undefined || form() !== undefined,
    })),
  )
  onCleanup(() => props.publishTurnWait?.(undefined))

  /* ── revert / child-session:info(± message)typed 通道,读当前身份对应会话(I8)──── */
  const revert = createMemo(() => {
    const bound = identity()
    if (!bound) return undefined
    const current = state()
    return revertDockFacts(current?.session.find((item) => item.id === bound.sessionID)?.revert, current?.message[bound.sessionID])
  })
  const childSession = createMemo(() => {
    const bound = identity()
    if (!bound) return undefined
    const sessions = state()?.session ?? []
    const session = sessions.find((item) => item.id === bound.sessionID)
    const parentID = session?.parentID
    return childSessionFacts(session, parentID ? sessions.find((item) => item.id === parentID) : undefined)
  })

  const dockApi: ComposerSessionDockApi = {
    messages: () => {
      const bound = identity()
      return bound ? state()?.message[bound.sessionID] : undefined
    },
    messagesReady: () => {
      const bound = identity()
      return !!bound && state()?.message[bound.sessionID] !== undefined
    },
    running,
    approvalPending,
    registerFocus: (focus) => {
      composerFocus = focus
      const unregister = props.registerComposerFocus?.(focus)
      return () => {
        if (composerFocus === focus) composerFocus = undefined
        unregister?.()
      }
    },
    registerDraft: (port) => {
      composerDraft = port
      return () => void (composerDraft === port && (composerDraft = undefined))
    },
    registerModelPicker: (open) => props.registerComposerModelPicker?.(open) ?? (() => {}),
    selectReviewComment: props.selectReviewComment,
    onSlashCommand: (capture: ComposerSlashCapture) => {
      const bound = identity()
      if (!bound || bound.sessionID !== capture.sessionID || bound.directory !== capture.directory) return
      recordSessionSlashOrigin({
        identity: bound,
        command: capture.command,
        arguments: capture.arguments,
        ...(capture.assistantMessageID ? { assistantMessageID: capture.assistantMessageID } : {}),
        ...(capture.source ? { source: capture.source } : {}),
        at: Date.now(),
      })
    },
  }

  return (
    <div class="a-swk-dock" data-codepuppy-session-dock>
      {/* 待处理卡片自成一块、封顶可滚(U09):卡片再多也只在这一块里滚,输入框和它的按钮始终在视口里。 */}
      <div class="a-swk-dock-pending" data-codepuppy-session-pending>
        <SessionNetworkEgressCards
          identity={identity}
          visible={() => shellMode() === "chat"}
          descendants={(sessionID) => pending.descendants(sessionID)}
        />
        <Show when={question()} keyed>
          {(request) => (
            <SessionQuestionCard
              request={request}
              identity={identity}
              accepts={props.live.accepts}
              client={() => sync.client}
              within={pending.within}
              source={sourceOf(request.sessionID)}
            />
          )}
        </Show>
        <SessionDock
          subagents={subagents()}
          elicitations={elicitation() ? [elicitation()!] : []}
          onElicitationReply={(request, reply) => replyElicitation(request)(reply)}
          forms={form() ? [form()!] : []}
          onFormReply={answerForm}
          onFormCancel={dismissForm}
          sourceOf={sourceOf}
          queued={queued()}
          queuedPending={queuedPending()}
          queuedErrors={visibleQueuedErrors()}
          onQueuedAction={(id, action) =>
            action === "take-back"
              ? takeBack(id)
              : action === "send-now"
                ? queuedAction((queue) => queue.sendNow(id), { id, message: "没能立即发送" })
                : queuedAction((queue) => queue.remove(id), { id, message: "没能移除" })
          }
          onQueuedClear={() => queuedAction((queue) => queue.clear(), { id: "", message: "有消息没能移除" })}
        />
        <Show when={todoDockVisible({ todos: todos(), running: running() })}>
          <SessionTodoCard todos={todos()} />
        </Show>
        <Show when={revert()} keyed>
          {(facts) => <SessionRevertCard facts={facts} />}
        </Show>
      </div>
      {/* 子会话与可发送 composer 互斥(对齐上游子会话语义):子会话(有 parentID)只呈现
          子会话条(运行指示 + 返回父会话入口)为主体,**不挂** composer——子会话零可发送路径,
          新输入只能回到父会话。非子会话才经 SessionComposerMount 挂 composer(同一服务器挂一次,草稿按会话换入换出)。 */}
      <Show
        when={childSession()}
        keyed
        fallback={
          <SessionComposerMount
            identity={identity}
            projects={props.projects}
            dock={dockApi}
            drafts={draftStash}
            editRequest={props.editRequest}
          />
        }
      >
        {(facts) => (
          <SessionChildCard
            facts={facts}
            running={running}
            onJump={() => {
              const bound = identity()
              const href = bound
                ? childParentHref({
                    bound,
                    accepts: props.live.accepts,
                    parentID: facts.parentID,
                    hrefFor: hrefFor.session,
                  })
                : undefined
              if (href) navigate(href)
            }}
          />
        )}
      </Show>
      {/* [ac#1225] AC1:AI 生成内容的显式标识(《人工智能生成合成内容标识办法》)。
          位置 = composer 正下方,且是 dock 的最后一个子节点 —— 上面那个 <Show> 两个分支
          (可发送 composer / 子会话条)哪一个渲染,这行都在它下面,所以标识与"这一页在给你
          AI 生成的东西"这件事绑定,而不是与某一个分支绑定。
          分量按仓内既有的次要提示(.a-mpa-note:--a-text-2xs + --a-text-tertiary),不新造语汇。
          删掉这行 ⇒ test-component/new-session-workspace.cases.ts 的
          「#1225 AI 生成标识」一节当场红(真 DOM,已实测)。 */}
      <p class="a-swk-ai-disclaimer" data-codepuppy-ai-disclaimer>
        {t("codepuppy.session.aiDisclaimer")}
      </p>
    </div>
  )
}

/* ── 检查点回退条(session.revert typed 事实;纯呈现 —— 发送/清空由 composer 流程处理)──
   计数只在 revertDockFacts 拿到完整证据时给出;缺证据(消息未加载/分页未覆盖锚点)= 省略
   计数区,只呈现回退事实,绝不显示可能错的数字。 */
function SessionRevertCard(props: { facts: { messageID: string; discardCount?: number } }) {
  return (
    <section
      class="a-swk-card a-swk-revert"
      data-codepuppy-session-revert={props.facts.messageID}
      role="status"
      aria-live="polite"
      aria-label={t("codepuppy.session.revertTitle")}
    >
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M9 14L4 9l5-5" />
        <path d="M4 9h11a5 5 0 0 1 5 5v1" />
      </svg>
      <div class="a-swk-revert-text">
        <span class="a-swk-revert-title">{t("codepuppy.session.revertTitle")}</span>
        {/* keyed:计数省略(undefined)或为 0 时不渲染;>0 时 count 收窄为 number。 */}
        <Show when={props.facts.discardCount} keyed>
          {(count) => <span class="a-swk-revert-detail">{t("codepuppy.session.revertDetail", { count })}</span>}
        </Show>
      </div>
    </section>
  )
}

/* ── 子会话条(session.parentID typed 事实;运行指示 + 跳转父会话,I8 绑 accepts+serverKey)── */
function SessionChildCard(props: {
  facts: { parentID: string; parentTitle: string }
  running: () => boolean
  onJump: () => void
}) {
  return (
    <section
      class="a-swk-card a-swk-child"
      data-codepuppy-session-child={props.facts.parentID}
      role="group"
      aria-label={t("codepuppy.session.childTitle")}
    >
      <span
        class="a-swk-child-dot"
        classList={{ "a-swk-child-dot--running": props.running() }}
        data-codepuppy-session-child-activity={props.running() ? "running" : "idle"}
        aria-hidden="true"
      />
      <div class="a-swk-child-text">
        <span class="a-swk-child-title">{t("codepuppy.session.childTitle")}</span>
        <span class="a-swk-child-parent">{props.facts.parentTitle}</span>
      </div>
      <button type="button" class="a-swk-btn a-swk-child-jump" onClick={() => props.onJump()}>
        {t("codepuppy.session.childBackToParent")}
      </button>
    </section>
  )
}

/* ── 任务清单卡(todo typed 通道;已批稿 todos 构件语言)─────────────────────────── */
function SessionTodoCard(props: { todos: readonly Todo[] }) {
  const done = createMemo(() => props.todos.filter(todoDone).length)
  return (
    <section class="a-swk-card a-swk-todos" data-codepuppy-session-todos role="group" aria-label={t("codepuppy.session.todoTitle")}>
      <header class="a-swk-todo-head">
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M9 11l3 3L22 4M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11" />
        </svg>
        <span>{t("codepuppy.session.todoTitle")}</span>
        <span class="a-swk-todo-progress">{t("codepuppy.session.todoProgress", { done: done(), total: props.todos.length })}</span>
      </header>
      <ul class="a-swk-todo-list">
        <For each={props.todos}>
          {(todo) => (
            <li class="a-swk-todo" data-status={todo.status}>
              <span class="a-swk-todo-box" aria-hidden="true">
                <Show when={todo.status === "completed"}>
                  <svg viewBox="0 0 24 24">
                    <path d="M20 6L9 17l-5-5" />
                  </svg>
                </Show>
              </span>
              <span class="a-swk-todo-text">{todo.content}</span>
            </li>
          )}
        </For>
      </ul>
    </section>
  )
}
