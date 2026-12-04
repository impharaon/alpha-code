// REQ-125 C7:composer dock 的纯逻辑核(typed 数据 → UI 判定,零 DOM)。

import type { Message, QuestionInfo, QuestionRequest, Session, Todo } from "../../../engine-adapter/contract/v1"
import type { ModelInfo as ModelV2Info } from "../../../shared/engine-types"
import type { ElicitationField, ElicitationValue, McpElicitationRequest } from "../../../engine-adapter/contract/elicitation"
import type { TimelineTurnWait } from "../session-timeline/timeline-model"

/**
 * 上下文用量百分比:最后一条带 token 的 assistant 消息的 token 总量 / 该消息模型的
 * context 上限(与上游 session-context-metrics 同一口径,alpha 自持实现)。
 * 任一事实缺失(无消息 / 模型不在目录 / 无上限)→ null,ring 不渲染 —— 不装有数据。
 */
export function contextUsagePercent(
  messages: readonly Message[] | undefined,
  models: readonly ModelV2Info[] | undefined,
): number | null {
  if (!messages?.length || !models?.length) return null
  for (let index = messages.length - 1; index >= 0; index--) {
    const message = messages[index]!
    if (message.role !== "assistant") continue
    const total =
      message.tokens.input +
      message.tokens.output +
      message.tokens.reasoning +
      message.tokens.cache.read +
      message.tokens.cache.write
    if (total <= 0) continue
    const limit = models.find(
      (model) => model.providerID === message.providerID && model.id === message.modelID,
    )?.limit.context
    if (!limit || limit <= 0) return null
    return Math.max(0, Math.min(100, Math.round((total / limit) * 100)))
  }
  return null
}

/**
 * SDK 结果按失败处理的统一判据:Promise rejection 之外,throwOnError:false 档位的
 * `{ error }` 信封同样是失败(Codex 审计 minor:4xx 不得被当作成功)。
 */
export function sdkResultFailed(result: unknown): boolean {
  if (result === undefined || result === null) return true
  if (typeof result !== "object") return false
  return "error" in result && (result as { error?: unknown }).error !== undefined
}

export function todoDone(todo: Todo): boolean {
  return todo.status === "completed" || todo.status === "cancelled"
}

/**
 * 任务清单 dock 可见性:仅在会话进行中且尚有未完成项时停靠(空清单 / 全部完成 / 空闲
 * 会话的陈旧清单一律不停靠)。
 */
export function todoDockVisible(input: { todos: readonly Todo[]; running: boolean }): boolean {
  if (!input.running || input.todos.length === 0) return false
  return input.todos.some((todo) => !todoDone(todo))
}

/**
 * `#1399` 回合脚行的等你面:两种触发共用一面,同时挂起时按审批说 —— 审批弹窗是强模态、盖在提问卡之上,
 * 用户此刻能动手的只有它;提问卡要等弹窗关掉才够得着。都没有 = undefined(运行面)。
 */
export function turnWaitOf(input: {
  approvalPending: boolean
  approvalSource?: TimelineTurnWait["source"]
  questionPending: boolean
}): TimelineTurnWait | undefined {
  if (input.approvalPending) return { kind: "approval", source: input.approvalSource }
  if (input.questionPending) return { kind: "question" }
  return undefined
}

/** 头部挂起提问:只认携带至少一条完整问题的请求。 */
export function headPendingQuestion(requests: readonly QuestionRequest[] | undefined): QuestionRequest | undefined {
  return requests?.find((request) => Array.isArray(request.questions) && request.questions.length > 0)
}

// ── I-01:MCP 服务端要用户输入(交互照上游 packages/app 的 SessionElicitationDock)────────────────────────────────────

/** 当前会话要回答的那一条:先认本会话的,再认这个目录里不归会话的("global",连接或列工具时问的)。 */
export function headPendingElicitation(requests: readonly McpElicitationRequest[], sessionID: string) {
  return requests.find((request) => request.sessionID === sessionID) ?? requests.find((request) => request.sessionID === "global")
}

/** 草稿:文本与数字存原文(半截的「-」不丢),开关存布尔,多选存值列表;网址字段没有草稿。 */
export type ElicitationDraft = Readonly<Record<string, string | boolean | readonly string[]>>

export function elicitationDraft(fields: readonly ElicitationField[]): ElicitationDraft {
  return Object.fromEntries(
    fields.flatMap((field): Array<[string, string | boolean | readonly string[]]> => {
      if (field.type === "string") return [[field.key, field.default ?? ""]]
      if (field.type === "number" || field.type === "integer") return [[field.key, field.default === undefined ? "" : String(field.default)]]
      if (field.type === "boolean") return [[field.key, field.default ?? false]]
      if (field.type === "multiselect") return [[field.key, [...(field.default ?? [])]]]
      return []
    }),
  )
}

/** 这一格能不能交:必填有值、文本合 format/pattern 与长度、数字和多选在范围。引擎仍会再判一次(core/src/form.ts)。 */
export function elicitationFieldValid(field: ElicitationField, value: string | boolean | readonly string[] | undefined): boolean {
  if (field.type === "external" || field.type === "boolean") return true
  if (field.type === "multiselect") {
    const picked = Array.isArray(value) ? value : []
    if (picked.length === 0) return !field.required
    return picked.length >= (field.minItems ?? 0) && picked.length <= (field.maxItems ?? Infinity)
  }
  const text = typeof value === "string" ? value.trim() : ""
  if (!text) return !field.required
  if (field.type === "string") {
    if (text.length < (field.minLength ?? 0) || text.length > (field.maxLength ?? Infinity)) return false
    if (field.options?.length && !field.options.some((option) => option.value === text)) return false
    if (field.format === "email" && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(text)) return false
    if (field.format === "uri" && !URL.canParse(text)) return false
    if (field.format === "date") {
      if (!/^\d{4}-\d{2}-\d{2}$/.test(text)) return false
      const date = new Date(`${text}T00:00:00.000Z`)
      if (Number.isNaN(date.getTime()) || date.toISOString().slice(0, 10) !== text) return false
    }
    if (field.format === "date-time" && Number.isNaN(new Date(text).getTime())) return false
    if (field.pattern === undefined) return true
    // 与引擎同一判法(JSON Schema 的 pattern 不自动加首尾锚);写错的正则引擎也拒,这里一样交不了。
    try {
      return new RegExp(field.pattern).test(text)
    } catch {
      return false
    }
  }
  const number = Number(text)
  if (!Number.isFinite(number) || (field.type === "integer" && !Number.isInteger(number))) return false
  return number >= (field.minimum ?? -Infinity) && number <= (field.maximum ?? Infinity)
}

export function elicitationComplete(fields: readonly ElicitationField[], draft: ElicitationDraft) {
  return fields.every((field) => elicitationFieldValid(field, draft[field.key]))
}

/** 交给引擎的答案:网址字段 = 已完成;没填的可选格不带。 */
export function elicitationAnswer(fields: readonly ElicitationField[], draft: ElicitationDraft): Record<string, ElicitationValue> {
  return Object.fromEntries(
    fields.flatMap((field): Array<[string, ElicitationValue]> => {
      if (field.type === "external") return [[field.key, true]]
      const value = draft[field.key]
      if (field.type === "boolean") return [[field.key, value === true]]
      if (field.type === "multiselect") return Array.isArray(value) && value.length ? [[field.key, [...value]]] : []
      const text = typeof value === "string" ? value.trim() : ""
      if (!text) return []
      return [[field.key, field.type === "string" ? text : Number(text)]]
    }),
  )
}

/**
 * 回答是否可提交:按题序逐题校验 —— 每题至少一个选择;非 custom 题的选择必须来自选项
 * label;非 multiple 题至多一个选择。
 */
export function questionAnswersComplete(questions: readonly QuestionInfo[], answers: readonly (readonly string[])[]) {
  if (questions.length === 0 || answers.length !== questions.length) return false
  return questions.every((question, index) => {
    const picked = answers[index] ?? []
    if (picked.length === 0) return false
    if (!question.multiple && picked.length > 1) return false
    if (question.custom) return picked.every((value) => value.trim().length > 0)
    const labels = new Set(question.options.map((option) => option.label))
    return picked.every((value) => labels.has(value))
  })
}

/**
 * 检查点回退条(REQ-125 #558):会话暂存的 `revert` 状态 → 紧凑投影。
 * fail-closed(整条):`revert` 缺席 / 畸形(无字符串 `messageID`)= undefined,不渲染。
 * fail-closed(计数):`discardCount` 只在**有完整证据**时给出——消息通道是数组且已加载到
 * 锚点(checkpoint 消息在数组中,证明其后的尾部消息也已加载)时,才计锚点及其之后的
 * **用户回合**数(与上游 rolled() 同口径)。消息缺失/非数组/锚点不在已加载消息(分页未
 * 覆盖 checkpoint)一律省略 `discardCount`——回退事实仍呈现,但绝不给可能错的数字。
 * 消息数组由调用方按 `sessionID` 供给(I8)。
 */
export function revertDockFacts(
  revert: Session["revert"] | undefined,
  messages: readonly Message[] | undefined,
): { messageID: string; discardCount?: number } | undefined {
  if (!revert || typeof revert.messageID !== "string" || revert.messageID.length === 0) return undefined
  const anchor = revert.messageID
  // 计数须有完整证据:非数组,或锚点不在已加载消息中 → 只给回退事实,不给计数。
  if (!Array.isArray(messages) || !messages.some((message) => message.id === anchor)) {
    return { messageID: anchor }
  }
  const discardCount = messages.reduce(
    (count, message) => (message.role === "user" && message.id >= anchor ? count + 1 : count),
    0,
  )
  return { messageID: anchor, discardCount }
}

/**
 * 子会话条(REQ-125 #558):当前会话的父级 linkage → 跳转投影。
 * fail-closed:无字符串 `parentID`(即非子会话)= undefined,不渲染。父会话标题未加载时
 * 回落 `parentID`,跳转仍可用。
 */
export function childSessionFacts(
  session: Session | undefined,
  parent: Session | undefined,
): { parentID: string; parentTitle: string } | undefined {
  const parentID = session?.parentID
  if (typeof parentID !== "string" || parentID.length === 0) return undefined
  const title = parent?.title?.trim()
  return { parentID, parentTitle: title && title.length > 0 ? title : parentID }
}

/**
 * 子会话跳转目标(I8):仅当发起身份仍是当前会话(`accepts`)时给出父会话 href,并绑
 * 该身份的 `serverKey`;身份已切换或无 `parentID` = undefined,拒绝 stale 跳转。
 */
export function childParentHref<Identity extends { serverKey: string }>(input: {
  bound: Identity
  accepts: (identity: Identity) => boolean
  parentID: string | undefined
  hrefFor: (serverKey: string, sessionID: string) => string
}): string | undefined {
  if (!input.parentID || input.parentID.length === 0) return undefined
  if (!input.accepts(input.bound)) return undefined
  return input.hrefFor(input.bound.serverKey, input.parentID)
}

/**
 * per-identity composer 草稿暂存(REQ-125 #558,I8;有界 I7)。
 *
 * child-session 门翻转会**卸载** composer(保持子会话零可发送路径);若 `info` 迟到——先挂
 * composer、`parentID` 到达后门翻转——正在输入的草稿会随卸载丢失。此暂存按会话身份三元组 key
 * 在卸载时捕获草稿、门翻回同一身份时注入初值,使卸载不再等于不可恢复的丢失。key 由调用方以
 * **挂载时定格**的身份三元组算出(I8),空串清除。
 *
 * 有界(I7,防资源耗尽):`capacity` 条上限(LRU,超出淘汰最旧)、单条 `maxTextLength` 字符帽
 * (超出截断)、`restore` **取后即删**(消费:门翻回还原后即从暂存移除,不留陈旧;身份长期
 * 不回则由 LRU 淘汰)。`forget` 供显式清理单键(身份离开 / live 换代)。
 */
export function createComposerDraftStash(options?: { capacity?: number; maxTextLength?: number }) {
  const capacity = Math.max(1, options?.capacity ?? 8)
  const maxTextLength = Math.max(0, options?.maxTextLength ?? 20_000)
  const drafts = new Map<string, string>()
  return {
    /** 卸载时按定格身份键捕获草稿;无 key 不写,空串清除;超帽截断;超容量淘汰最旧(LRU)。 */
    capture(key: string | undefined, draft: string) {
      if (!key) return
      drafts.delete(key) // 重插到队尾(Map 保持插入序 → 队首=最旧,用作 LRU)
      const bounded = draft.length > maxTextLength ? draft.slice(0, maxTextLength) : draft
      if (bounded.length === 0) return // 空串 = 清除该身份暂存
      drafts.set(key, bounded)
      while (drafts.size > capacity) {
        const oldest = drafts.keys().next().value
        if (oldest === undefined) break
        drafts.delete(oldest)
      }
    },
    /** 门翻回时按身份取回暂存草稿并消费(取后即删);无则 undefined,composer 起始为空。 */
    restore(key: string | undefined): string | undefined {
      if (!key) return undefined
      const draft = drafts.get(key)
      if (draft !== undefined) drafts.delete(key)
      return draft
    },
    /** 显式清理单键(身份离开 / live 换代时丢弃对应暂存)。 */
    forget(key: string | undefined) {
      if (key) drafts.delete(key)
    },
  }
}
