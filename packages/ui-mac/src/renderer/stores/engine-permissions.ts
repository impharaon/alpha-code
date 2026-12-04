// `#1910` 2b:一个会话的待审批 / 提问 / MCP 输入 —— 取代冻结 app 的 `createPermissionChannelSource`(#668 的 v1+v2 双通道)。
// 2.x 只有一条审批通道:请求来自同步 store(引导列表 ∪ 实时事件,已按 id 去重并带墓碑,engine-sync.tsx),这里只做三件事:
//   · 交出前经收据账本记下快照指纹(ADR-033),审批面拿到的每条请求都带 `fingerprint`,决定按它判陈旧;
//   · 还原发起审批的助手(工具调用所在的助手消息);取不到给空,审批卡据此 fail-closed,不丢请求;
//   · 订阅:同一请求只宣布一次(asked),只对宣布过的宣布了结(settled)—— 不重复弹、不漏收。
import type { ApprovalCommand, ApprovalRequest, McpElicitationReply, McpElicitationRequest, PermissionRequest, QuestionRequest } from "../../shared/engine-types"
import { rejectQuestion, replyQuestion, resolveApprovalAgent, toApprovalRequest, type DecisionOutcome } from "../services/engine-approvals"
import { replyElicitation } from "../services/engine-mcp-signin"
import type { EngineSync } from "./engine-sync"

export type ApprovalFeedListeners = {
  asked: (request: ApprovalRequest) => void
  settled: (requestID: string) => void
  /** 事件流(重)连上:审批面据此重新 list。 */
  connected: () => void
}

export type ApprovalFeed = ReturnType<typeof createApprovalFeed>

export function createApprovalFeed(input: { sync: EngineSync; directory: string; sessionID: () => string | undefined }) {
  const { sync, directory } = input
  const store = () => sync.directory(directory).state
  const fingerprints = new Map<string, string>()
  /** 已交给审批面的请求(list 或 asked);同一 id 只交一次,了结只对交过的宣布。 */
  const announced = new Set<string>()

  async function approval(request: PermissionRequest): Promise<ApprovalRequest> {
    const fingerprint = fingerprints.get(request.id) ?? (await sync.ledger.show(request))
    fingerprints.set(request.id, fingerprint)
    const agent = resolveApprovalAgent(store().message[request.sessionID], request.tool?.messageID)
    return toApprovalRequest(request, fingerprint, agent)
  }

  return {
    /** 当前会话的待审批(引导完成后);每条都已在账本记下指纹。 */
    async list(): Promise<ApprovalRequest[]> {
      await sync.directory(directory).ready()
      const sessionID = input.sessionID()
      if (!sessionID) return []
      const pending = store().permission[sessionID] ?? []
      for (const request of pending) announced.add(request.id)
      return Promise.all(pending.map(approval))
    },
    questions: (): QuestionRequest[] => {
      const sessionID = input.sessionID()
      return sessionID ? (store().question[sessionID] ?? []) : []
    },
    /** 当前会话的 MCP 输入请求,加上不归会话("global")的那些。 */
    elicitations: (): McpElicitationRequest[] => {
      const sessionID = input.sessionID()
      return [...(sessionID ? (store().elicitation[sessionID] ?? []) : []), ...(store().elicitation.global ?? [])]
    },
    subscribe(listeners: ApprovalFeedListeners) {
      return sync.on((frameDirectory, event) => {
        if (event.type === "server.connected") return listeners.connected()
        if (frameDirectory !== directory) return
        const sessionID = input.sessionID()
        if (event.type === "permission.asked" && event.properties.sessionID === sessionID && !announced.has(event.properties.id)) {
          announced.add(event.properties.id)
          void approval(event.properties).then(listeners.asked, (error) => console.error("[engine] approval fingerprint failed", error))
        }
        if (event.type === "permission.replied" && announced.delete(event.properties.requestID)) {
          fingerprints.delete(event.properties.requestID)
          listeners.settled(event.properties.requestID)
        }
      })
    },
    /** 提交决定:陈旧(指纹变了)→ conflict,引擎已没有这条 → expired,否则出收据。 */
    decide(requestID: string, command: ApprovalCommand, beforeReply?: () => Promise<void>): Promise<DecisionOutcome> {
      return sync.ledger.decide({ requestID, sessionID: input.sessionID(), ...command, beforeReply })
    },
    replyQuestion: (question: QuestionRequest, answers: ReadonlyArray<ReadonlyArray<string>>) => replyQuestion(sync.client.api, question, answers),
    rejectQuestion: (question: QuestionRequest) => rejectQuestion(sync.client.api, question),
    replyElicitation: (request: McpElicitationRequest, reply: McpElicitationReply) =>
      replyElicitation(sync.client.api, request, reply, request.sessionID === "global" ? directory : undefined),
  }
}

