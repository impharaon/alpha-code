// PermissionWatcher — 独立 Permission surface(REQ-090)。
//
// 审批呈现的**唯一路径**(owner 裁决 2026-07-25):seam 会话页 dock 不再挂审批卡,
// 也不存在呈现权让位/接管机制 —— 出现审批请求时恰好呈现一个 PermissionDialog。
// Codex 审计 Blocker-2 的 fail-closed 标准不变:list 失败或拉取在途 = 不呈现、不放行
// (不保留旧请求呈现,SSE 增量在 not-ready 期只并入本地列表,不单独成为可信来源);
// 回复绑 request ID,stale/在途期回复在客户端即被拒绝。
//
import { createEffect, createSignal, on, onCleanup, Show, type Accessor } from "solid-js"
import { unwrap } from "solid-js/store"
import { createPermissionDecisionCommand, PermissionDialog } from "./PermissionDialog"
import { autoApprovable } from "./permission-auto-approve"
import { createPermissionV2Feed } from "./session-workspace/session-permission-feed"
import type { ApprovalReceipt, ApprovalRequest, PermissionRequest } from "../../shared/engine-types"
import { useServerSync } from "../stores/engine-sync"
import { toApprovalRequest } from "../services/engine-approvals"
import { resolveRequestAgent } from "../stores/pending-requests"
import { t } from "../i18n"
import { approvalScopeOfProject } from "../../../../ext/host/shared/tool-policy-wire"

/**
 * 审批面的数据源 = 服务器同步 store 里当前工作区目录的待审请求;交出前经收据账本记下快照指纹(sha256),
 * 决定交给同一本账(`ledger.decide`),它在回复前按指纹复核、陈旧即 conflict。
 */
export function PermissionWatcher(props: {
  directory: Accessor<string | undefined>
  directoryContext?: { server: string; origin: string }
  /** 设置「自动批准权限」(#668);缺省 = 关。 */
  autoApprove?: Accessor<boolean>
}) {
  const sync = useServerSync()
  const approval = async (request: PermissionRequest): Promise<ApprovalRequest> => {
    const directory = props.directory()
    // §4.1:「谁在请求」依次取已载入消息 → 本目录 store 的会话记录 → 一次 session.get;子助手的请求不再因消息没载入被判未核实。
    const shown = await sync.ledger.show(request)
    return toApprovalRequest(request, shown, directory ? await resolveRequestAgent(sync, directory, request) : undefined)
  }
  const feed = createPermissionV2Feed({
    list: async () => {
      const directory = props.directory()
      if (!directory) return []
      const target = sync.directory(directory)
      await target.ready()
      if (target.state.status !== "ready") throw new Error("permission requests are not loaded")
      return Promise.all(Object.values(target.state.permission).flat().map(approval))
    },
    reply: async (requestID, command, beforeReply) => {
      const outcome = await sync.ledger.decide({ requestID, ...command, beforeReply })
      if (outcome.type === "receipt") return outcome.receipt
      throw Object.assign(new Error(outcome.type), { kind: "conflict" })
    },
  })
  onCleanup(
    sync.on((directory, event) => {
      if (event.type === "server.connected") return feed.load()
      if (directory !== props.directory()) return
      if (event.type === "permission.asked") void approval(event.properties).then((request) => feed.apply({ type: "asked", request }))
      if (event.type === "permission.replied")
        feed.apply({ type: "replied", receipt: { requestID: event.properties.requestID, resolvedRequestIDs: [event.properties.requestID] } as ApprovalReceipt })
    }),
  )
  // 工作区目录换了就整份重读(那个目录自己的待审请求)。
  createEffect(on(props.directory, () => feed.load()))
  // §4.1:子会话发起的请求在卡头标出来源(子会话 + 标题);本目录 store 里这条会话记录有 parentID 才算子会话。
  const sessionOf = (request: ApprovalRequest) => {
    const directory = props.directory()
    return directory ? sync.directory(directory).state.session.find((item) => item.id === request.sessionID) : undefined
  }
  // #1994:请求没带 ext 写的作用域(读工作区外的文件)时,「始终允许」按这条会话所在的项目记。
  const fallbackScopeOf = (request: ApprovalRequest) => {
    const projectID = sessionOf(request)?.projectID
    return projectID ? approvalScopeOfProject(projectID) : undefined
  }
  const sourceOf = (request: ApprovalRequest) => {
    const session = sessionOf(request)
    if (!session?.parentID) return undefined
    return session.title ? `${t("codepuppy.session.childTitle")} · ${session.title}` : t("codepuppy.session.childTitle")
  }
  onCleanup(() => feed.dispose())

  // #668:开关打开时,可自动放行的请求(permission-auto-approve.ts)直接回「允许一次」,不呈现;回复失败的那条回到卡上。
  const attempted = new Set<string>()
  const [autoFailed, setAutoFailed] = createSignal<ReadonlySet<string>>(new Set())
  const automatic = (request: ApprovalRequest) => props.autoApprove?.() === true && autoApprovable(request) && !autoFailed().has(request.id)
  createEffect(() => {
    if (!feed.state.ready) return
    for (const request of feed.state.requests) {
      if (!automatic(request) || attempted.has(request.id)) continue
      attempted.add(request.id)
      const raw = unwrap(request)
      feed.reply(raw.id, createPermissionDecisionCommand(raw, "once")).catch((error) => {
        console.error("[permission] auto-approve failed", raw.id, error)
        setAutoFailed((failed) => new Set([...failed, raw.id]))
      })
    }
  })

  return (
    <Show when={feed.state.ready && feed.state.requests.find((request) => !automatic(request))} keyed>
      {(request) => {
        // 呈现前还原 raw 对象。这是**纵深防御,不是承重判据**(REQ-090 #561 更正):承重的是
        // exactFactRecord 自己的判据域(自有可枚举字符串键)。unwrap 只把顶层换回 raw —— solid
        // 的 wrap() 把 $PROXY 盖在**原始对象自身**且 configurable:false,任何一处消费者只要先
        // 经代理读过 .subject/.scope,污染就永久刻在共享对象上,unwrap 当场失效且不报错。
        // 保留它的另一个理由:避免对话框对 store 建立反应性订阅。
        const raw = unwrap(request)
        return (
          <PermissionDialog
            request={raw}
            source={sourceOf(raw)}
            fallbackScope={fallbackScopeOf(raw)}
            directoryContext={props.directoryContext}
            onConflict={() => void feed.load()}
            onSubmit={(command, beforeReply) => feed.reply(raw.id, command, beforeReply)}
            onResolved={(receipt) => feed.apply({ type: "replied", receipt })}
            saveToolPolicy={(input) => window.api.toolPolicy.setRecord(input)}
          />
        )
      }}
    </Show>
  )
}
