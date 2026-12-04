// `#1910` 2b:审批与提问直接对原生 `@opencode/client/promise`。收据合同(ADR-033:快照指纹、每次回复一张列明了结哪些请求
// 的收据、幂等重放、陈旧 409)沿用 engine-adapter/contract/receipts.ts 与 opencode2/approvals.ts(`#1668` I7a、L4 实测的
// 推导规格):回复前重读比指纹,了结集合取自回复前后订上的 `permission.replied`,到点未确认的不进集合。
// 「本次会话内允许」(`always`)原样交给引擎 —— 会话内放行由接管的权限内核做(I-05 契约 A),这里不判定。
import type { FormInfo, PermissionRequest as EnginePermissionRequest } from "@opencode/client/promise"
import type { ApprovalCommand, EngineApi, ApprovalReceipt, ApprovalRequest, PermissionDecision, PermissionRequest, QuestionRequest } from "../../shared/engine-types"

/** 回复后等连带了结信号的上限;正常路径在最后一条到达时就结束。 */
export const SETTLE_MS = 2_000

/**
 * 2.x 审批请求 → 自有形状(I7a):action → permission、resources → patterns、save → always;工具来源 → tool。
 * 能力轴(没有 metadata.policy)的 subagent → task、shell → bash(审批卡据此画委派卡与命令卡)。
 */
export function toPermissionRequest(request: EnginePermissionRequest): PermissionRequest {
  const capability = request.metadata?.policy === undefined
  return {
    id: request.id,
    sessionID: request.sessionID,
    permission: capability && request.action === "subagent" ? "task" : capability && request.action === "shell" ? "bash" : request.action,
    patterns: request.resources,
    always: request.save ?? [],
    metadata: request.metadata ?? {},
    tool: request.source?.type === "tool" ? { messageID: request.source.messageID, callID: request.source.id } : undefined,
  }
}

/** 2.x 的提问是一张 `metadata.kind === "question"` 的表单;别的表单不是提问。 */
export function toQuestion(form: FormInfo): QuestionRequest | undefined {
  const metadata = form.metadata as { kind?: string; tool?: { messageID?: string; id?: string } } | undefined
  if (metadata?.kind !== "question") return undefined
  const fields = form.fields as unknown as Array<{ title?: string; description?: string; type: string; options?: Array<{ label: string; description?: string }>; custom?: boolean }>
  return {
    id: form.id,
    sessionID: form.sessionID,
    questions: fields.map((field) => ({
      question: field.description ?? "",
      header: field.title ?? "",
      options: (field.options ?? []).map((option) => ({ label: option.label, description: option.description ?? "" })),
      multiple: field.type === "multiselect",
      custom: field.custom,
    })),
    tool: metadata.tool?.messageID && metadata.tool.id ? { messageID: metadata.tool.messageID, callID: metadata.tool.id } : undefined,
  }
}

/** 回答(每题一个字符串数组)→ 表单答案 `q<序号>`;多选给数组,单选给第一个。 */
export function toFormAnswer(question: QuestionRequest | undefined, answers: ReadonlyArray<ReadonlyArray<string>>) {
  return Object.fromEntries(answers.map((answer, index) => [`q${index}`, question?.questions[index]?.multiple === true ? [...answer] : (answer[0] ?? "")]))
}

/** `form.replied` 的答案 → 每题一个数组(按 q 序号)。 */
export function answersOf(answer: Record<string, string | string[]>) {
  return Object.keys(answer)
    .filter((key) => /^q\d+$/.test(key))
    .sort((a, b) => Number(a.slice(1)) - Number(b.slice(1)))
    .map((key) => (Array.isArray(answer[key]) ? (answer[key] as string[]) : [String(answer[key])]))
}

// ── 指纹 ─────────────────────────────────────────────────────────────────────────────────────────
/** Canonical JSON:键按 localeCompare 排序、丢 undefined、数组保序。 */
export function canonicalJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`
  if (value && typeof value === "object") {
    const entries = Object.entries(value).filter(([, item]) => item !== undefined).sort(([a], [b]) => a.localeCompare(b))
    return `{${entries.map(([key, item]) => `${JSON.stringify(key)}:${canonicalJson(item)}`).join(",")}}`
  }
  const encoded = JSON.stringify(value)
  if (encoded === undefined) throw new Error("permission request contains a non-JSON value")
  return encoded
}

/** 所显示请求的指纹:`{sessionID, permission, patterns, always, metadata, tool}` 的 sha256(小写十六进制)。 */
export async function requestFingerprint(request: PermissionRequest) {
  const { sessionID, permission, patterns, always, metadata, tool } = request
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(canonicalJson({ sessionID, permission, patterns, always, metadata, tool })))
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("")
}

/** 还原发起审批的助手:精确消息 → 会话内最后一条带 agent 的助手消息;都取不到交回 undefined(审批卡据此 fail-closed)。 */
export function resolveApprovalAgent(messages: ReadonlyArray<{ id: string; role: string; agent?: string }> | undefined, messageID?: string) {
  if (!messages?.length) return undefined
  const named = (value: { role: string; agent?: string }) => value.role === "assistant" && !!value.agent?.trim()
  const exact = messageID ? messages.find((message) => message.id === messageID) : undefined
  if (exact && named(exact)) return exact.agent
  return messages.findLast(named)?.agent
}

/** 审批面消费的形状;`save` 只投影能力轴请求(身份轴的持久授权走设置里的工具策略)。 */
export function toApprovalRequest(request: PermissionRequest, fingerprint: string, agentID: string | undefined): ApprovalRequest {
  return {
    id: request.id,
    sessionID: request.sessionID,
    fingerprint,
    subject: { kind: "agent", id: agentID ?? "" },
    action: request.permission,
    resources: [...request.patterns],
    scope: { kind: "session", sessionID: request.sessionID },
    expiresAt: null,
    ...(request.metadata?.policy === undefined ? { save: [...request.always] } : {}),
    metadata: request.metadata,
    ...(request.tool ? { source: { type: "tool" as const, ...request.tool } } : {}),
  }
}

// ── 引擎端口:重读 + 回复并收齐了结集合 ───────────────────────────────────────────────────────────
const isNotFound = (error: unknown) => typeof error === "object" && error !== null && (error as { _tag?: unknown })._tag === "PermissionNotFoundError"

type Replied = { requestID: string; sessionID: string; reply: string; afterSend: boolean }

/** 订上(`server.connected` 到了)才返回;关掉即退订。 */
async function openRepliedWindow(api: EngineApi) {
  const controller = new AbortController()
  const iterator = api.event.subscribe({ types: ["permission.replied"], signal: controller.signal })[Symbol.asyncIterator]()
  const first = await iterator.next().catch((error) => {
    controller.abort()
    throw error
  })
  if (first.done || first.value.type !== "server.connected") {
    controller.abort()
    throw new Error("engine event stream did not confirm the subscription")
  }
  const seen: Replied[] = []
  let sent = false
  let wake: (() => void) | undefined
  void (async () => {
    try {
      for (;;) {
        const next = await iterator.next()
        if (next.done) return
        if (next.value.type !== "permission.replied") continue
        const data = next.value.data as { requestID: string; sessionID: string; reply: string }
        seen.push({ ...data, afterSend: sent })
        wake?.()
      }
    } catch {
      // 关窗或断流:已收到的照用,等待由 settle 的上限兜底。
    }
  })()
  return {
    markSent: () => void (sent = true),
    async settle(input: { target: string; sessionID: string; decision: string; expected: readonly string[] }) {
      const done = () => {
        const settled = new Set(seen.map((item) => item.requestID))
        return seen.some((item) => item.afterSend && item.requestID === input.target) && input.expected.every((id) => settled.has(id))
      }
      const deadline = Date.now() + SETTLE_MS
      while (!done() && Date.now() < deadline)
        await new Promise<void>((resolve) => {
          const timer = setTimeout(resolve, deadline - Date.now())
          wake = () => (clearTimeout(timer), resolve())
        })
      wake = undefined
      const cascade = seen.filter((item) => item.afterSend && item.reply === input.decision && item.sessionID === input.sessionID && item.requestID !== input.target)
      return [input.target, ...new Set(cascade.map((item) => item.requestID))]
    },
    close: () => controller.abort(),
  }
}

export type ApprovalEngine = {
  current(input: { requestID: string; sessionID: string }): Promise<PermissionRequest | undefined>
  decide(input: { requestID: string; sessionID: string; decision: PermissionDecision; message?: string }): Promise<string[]>
}

export function createApprovalEngine(api: EngineApi): ApprovalEngine {
  return {
    async current({ sessionID, requestID }) {
      const request = await api.permission.get({ sessionID, requestID }).catch((error) => {
        if (isNotFound(error)) return undefined
        throw error
      })
      return request && toPermissionRequest(request)
    },
    async decide({ sessionID, requestID, decision, message }) {
      const window = await openRepliedWindow(api)
      try {
        const before = decision === "once" ? [] : (await api.permission.list({ sessionID })).map((item) => item.id).filter((id) => id !== requestID)
        window.markSent()
        const sent = await api.permission.reply({ sessionID, requestID, decision, ...(message ? { message } : {}) }).then(
          () => true,
          (error) => {
            if (isNotFound(error)) return false
            throw error
          },
        )
        if (!sent) return []
        const after = before.length
          ? await api.permission.list({ sessionID }).then(
              (items) => new Set(items.map((item) => item.id)),
              (error) => (console.error("[engine] could not re-read pending permissions after a reply", sessionID, error), new Set<string>()),
            )
          : new Set<string>()
        return await window.settle({ target: requestID, sessionID, decision, expected: before.filter((id) => !after.has(id)) })
      } finally {
        window.close()
      }
    },
  }
}

// ── 收据账本(一个引擎源一本,窗口寿命)─────────────────────────────────────────────────────────
export type DecisionOutcome = { type: "receipt"; receipt: ApprovalReceipt } | { type: "conflict" } | { type: "expired" }
export type DecisionInput = Partial<Pick<ApprovalCommand, "requestFingerprint" | "message">> &
  Pick<ApprovalCommand, "decisionID" | "decision"> & {
    requestID: string
    /** 不带会话时取交出时记下的。 */
    sessionID?: string
    /** 目录写入审批卡的放行动作:校验通过、交给引擎之前执行(reject 不执行)。 */
    beforeReply?: () => Promise<void>
  }

export type ReceiptLedger = ReturnType<typeof createReceiptLedger>

export function createReceiptLedger(engine: ApprovalEngine) {
  const shown = new Map<string, { sessionID: string; fingerprint: Promise<string> }>()
  const receipts = new Map<string, ApprovalReceipt>()
  const decisionIDs = new Map<string, string>()
  const inflight = new Map<string, Promise<DecisionOutcome>>()
  const same = (receipt: ApprovalReceipt, input: DecisionInput) =>
    receipt.decisionID === input.decisionID &&
    receipt.decision === input.decision &&
    (receipt.message ?? undefined) === (input.message ?? undefined) &&
    (input.requestFingerprint === undefined || input.requestFingerprint === receipt.requestFingerprint)

  async function decideNow(input: DecisionInput): Promise<DecisionOutcome> {
    const { requestID } = input
    const previous = receipts.get(requestID)
    if (previous) return same(previous, input) ? { type: "receipt", receipt: previous } : { type: "conflict" }
    if (decisionIDs.has(input.decisionID)) return { type: "conflict" }
    const snapshot = shown.get(requestID)
    const sessionID = input.sessionID ?? snapshot?.sessionID
    if (snapshot && sessionID !== snapshot.sessionID) return { type: "expired" }
    const expected = input.requestFingerprint ?? (await snapshot?.fingerprint)
    if (!sessionID || !expected) return { type: "conflict" }
    const current = await engine.current({ sessionID, requestID })
    if (!current) return { type: "expired" }
    if ((await requestFingerprint(current)) !== expected) return { type: "conflict" }
    if (input.decision === "always" && !current.always.length) return { type: "conflict" }
    if (input.decision !== "reject") await input.beforeReply?.()
    const resolvedRequestIDs = await engine.decide({ sessionID, requestID, decision: input.decision, ...(input.message ? { message: input.message } : {}) })
    if (resolvedRequestIDs[0] !== requestID) return { type: "expired" }
    const receipt: ApprovalReceipt = {
      requestID,
      sessionID,
      requestFingerprint: expected,
      decisionID: input.decisionID,
      decision: input.decision,
      ...(input.message ? { message: input.message } : {}),
      committedAt: Date.now(),
      resolvedRequestIDs,
    }
    receipts.set(requestID, receipt)
    decisionIDs.set(input.decisionID, requestID)
    for (const id of resolvedRequestIDs) shown.delete(id)
    return { type: "receipt", receipt }
  }

  return {
    /** 交给界面的每一条请求都经这里:记下会话与快照指纹,交回它的指纹。 */
    show(request: PermissionRequest) {
      const fingerprint = requestFingerprint(request)
      fingerprint.catch(() => {})
      shown.set(request.id, { sessionID: request.sessionID, fingerprint })
      return fingerprint
    },
    /** 同一请求的决定排队处理。 */
    decide(input: DecisionInput) {
      const before = inflight.get(input.requestID)
      const next = (before ? before.catch(() => undefined) : Promise.resolve()).then(() => decideNow(input))
      inflight.set(input.requestID, next)
      void next.finally(() => inflight.get(input.requestID) === next && inflight.delete(input.requestID)).catch(() => {})
      return next
    },
  }
}

// ── 提问的回复 ────────────────────────────────────────────────────────────────────────────────
export async function replyQuestion(api: EngineApi, question: QuestionRequest, answers: ReadonlyArray<ReadonlyArray<string>>) {
  await api.session.form.reply({ sessionID: question.sessionID, formID: question.id, answer: toFormAnswer(question, answers) })
}
export async function rejectQuestion(api: EngineApi, question: Pick<QuestionRequest, "id" | "sessionID">) {
  await api.session.form.cancel({ sessionID: question.sessionID, formID: question.id })
}
