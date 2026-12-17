import { createSignal } from "solid-js"
import type { Message, ModelSelection as ModelRef, Part, UserMessage } from "../../shared/engine-types"
import { v1PromptModelFields } from "./composer-state"
import { t } from "../i18n"
import { pushToast } from "./Toast"

// 发送即上屏(0 ms):按下发送那一刻就把用户气泡与新回合投影进时间线,不等请求与引擎回流。
// 只存在于渲染进程:这些记录从不进引擎的历史或请求体。
//
// 认领 = 引擎回流的那条用户消息连同它的 part 都到了:
//   ① 同一个客户端铸的 messageID(引擎沿用它);
//   ② 对不上 id 时,`after` 之后、可见内容(非合成正文 + 图片文件名)相同的那条;
//   ③ 斜杠命令(`command`):正文由引擎展开,内容对不上 —— `after` 之后第一条用户自己写的、不属于别的待认领项的消息。
// 认领之后、引擎还没开始跑(状态仍 idle 且这一回合还没有助手消息)的那一小段,回合仍按「已开始」投影(`optimistic`),
// 「思考中」不会闪掉再回来。
type Pending = { message: UserMessage; parts: Part[]; after?: string; command: boolean }
export type PendingSendPreview = { message: UserMessage; parts: Part[] }
type SendOptions = { messageID?: string; agent?: string; model?: ModelRef }
const [pending, setPending] = createSignal<Record<string, Pending[]>>({})
const observed = new Map<string, Set<string>>()
const awaitingStart = new Map<string, Set<string>>()
// 首页 / 新对话首发:还没有会话时先上屏的那条(previewSend)记下按下发送的时刻;建好会话后同一 messageID 的
// stageSend 沿用它 —— 跳进会话页时气泡不换、「思考中」的计时不归零。
const startedAt = new Map<string, number>()
let sequence = 0

function optimisticSend(sessionID: string, parts: unknown[], options: SendOptions): PendingSendPreview {
  const input = parts as Part[] // 调用方交的是发出去的 prompt parts,引擎还没分配 id。
  const id = options.messageID ?? `pending-send-${++sequence}`
  const model = v1PromptModelFields(options.model) as { model?: UserMessage["model"] }
  const created = startedAt.get(id) ?? Date.now()
  startedAt.delete(id)
  return {
    message: {
      id,
      sessionID,
      role: "user",
      time: { created },
      agent: options.agent ?? "",
      model: model.model ?? { providerID: "", modelID: "" },
    },
    parts: input.map((part, index) => ({ ...part, id: `${id}-${index}`, sessionID, messageID: id })),
  }
}

/** 首页 / 新对话首发:会话还没建,只给宿主页一份临时投影(不进任何会话的待认领表)。 */
export function previewSend(parts: unknown[], options: SendOptions & { messageID: string }): PendingSendPreview {
  startedAt.delete(options.messageID) // 失败后原样重发:从这一次按下重新计时。
  const preview = optimisticSend("", parts, options)
  startedAt.set(options.messageID, preview.message.time.created)
  return preview
}

export function stageSend(sessionID: string, parts: unknown[], options: SendOptions & { command?: boolean } = {}) {
  const item: Pending = {
    after: [...(observed.get(sessionID) ?? [])].sort().at(-1),
    command: options.command ?? false,
    ...optimisticSend(sessionID, parts, options),
  }
  const id = item.message.id
  // 同一 messageID 原样重发(未确认受理后的重试)只留一条。
  setPending((all) => ({ ...all, [sessionID]: [...(all[sessionID] ?? []).filter((entry) => entry.message.id !== id), item] }))
  return () => void setPending((all) => ({ ...all, [sessionID]: (all[sessionID] ?? []).filter((entry) => entry !== item) }))
}

// DESIGN-desktop-execution-feedback §4.3:引擎已入队、还没送达的那条由停靠区(排队栏)显示;同 id 的乐观气泡把显示让给它,
// 送达后回到时间线(随后被持久消息认领),撤回则一并撤下 —— 同一条输入任何时候只在一处出现。
const [yielded, setYielded] = createSignal<Record<string, ReadonlySet<string>>>({})

/** 停靠区此刻显示着的排队项(按会话整份替换;空 = 不让位)。 */
export function yieldSendsToQueue(sessionID: string, ids: Iterable<string>) {
  const next = new Set(ids)
  const current = yielded()[sessionID]
  if ((current?.size ?? 0) === next.size && [...next].every((id) => current?.has(id))) return
  setYielded((all) => ({ ...all, [sessionID]: next }))
}

/** 排着的那条被撤回(移除 / 退回编辑 / 清空 / 引擎撤回事件):它的乐观气泡一并撤下,不留在时间线上等认领。 */
export function withdrawSend(sessionID: string, id: string) {
  if (!pending()[sessionID]?.some((entry) => entry.message.id === id)) return
  setPending((all) => ({ ...all, [sessionID]: (all[sessionID] ?? []).filter((entry) => entry.message.id !== id) }))
}

export function failSends(sessionID?: string) {
  const all = pending()
  const ids = sessionID ? [sessionID] : Object.keys(all)
  for (const id of ids) awaitingStart.delete(id)
  if (!ids.some((id) => all[id]?.length)) return
  setPending(Object.fromEntries(Object.entries(all).filter(([id]) => !ids.includes(id))))
  pushToast({ kind: "error", title: t("codepuppy.composer.sendFailed") })
}

export function projectPendingSends(sessionID: string, messages: Message[], partsOf: (id: string) => Part[], status = "idle") {
  const queue = pending()[sessionID] ?? []
  const waiting = [...queue]
  const seen = observed.get(sessionID) ?? new Set<string>()
  const started = awaitingStart.get(sessionID) ?? new Set<string>()
  const newer = (message: Message, item: Pending) => !item.after || message.id > item.after
  for (const message of messages) {
    if (message.role !== "user") {
      started.delete(message.parentID)
      continue
    }
    seen.add(message.id)
    // 只有 message.updated、part 还没到:还不算认领。更早的历史分页也不是新发送的回执(`after`)。
    const parts = partsOf(message.id)
    if (!parts.length) continue
    let index = waiting.findIndex((entry) => entry.message.id === message.id)
    if (index < 0)
      index = waiting.findIndex((entry) => !entry.command && newer(message, entry) && sendContent(parts) === sendContent(entry.parts))
    if (index < 0 && parts.some((part) => part.type === "text" && !part.synthetic))
      index = waiting.findIndex((entry) => entry.command && newer(message, entry))
    if (index < 0) continue
    waiting.splice(index, 1)
    started.add(message.id)
  }
  observed.set(sessionID, seen)
  // 引擎开始跑了(状态离开 idle),这一回合的「已开始」改由它的状态说。
  if (status !== "idle") started.clear()
  awaitingStart.set(sessionID, started)
  if (waiting.length !== queue.length) setPending((all) => ({ ...all, [sessionID]: waiting }))
  // 停靠区正显示着的那几条不在时间线上再出现一次(仍待认领,送达后回到这里)。
  const queuedHere = yielded()[sessionID]
  const shown = queuedHere?.size ? waiting.filter((item) => !queuedHere.has(item.message.id)) : waiting
  const ids = new Set(shown.map((item) => item.message.id))
  return {
    // message.updated 先于 parts:那一帧的空消息藏起来,待认领的气泡照常显示。
    messages: [
      ...messages.filter(
        (message) =>
          message.role !== "user" ||
          (!ids.has(message.id) && (partsOf(message.id).length || !waiting.some((item) => newer(message, item)))),
      ),
      ...shown.map((item) => item.message),
    ],
    partsOf: (id: string) => shown.find((item) => item.message.id === id)?.parts ?? partsOf(id),
    optimistic: new Set([...ids, ...started]) as ReadonlySet<string>,
  }
}

function sendContent(parts: Part[]) {
  return JSON.stringify([
    parts.flatMap((part) => (part.type === "text" && !part.synthetic ? [part.text] : [])),
    parts.flatMap((part) => (part.type === "file" && part.mime.startsWith("image/") ? [part.filename] : [])),
  ])
}
