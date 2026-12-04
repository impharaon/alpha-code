// 回答生成中继续发的消息(spec 体验约定 9、AC-14):引擎的会话收件箱就是唯一权威,这里只投影它。
//
// 列表 = 收件箱 `list` ∪ 实时事件(enqueued 加入、delivered / cancelled 移出、delivery.changed 改档);
// 「立即插入」= 把这一条改成 steer(在下一个步骤边界送达),「移除」= 取消这一条,「编辑」= 取消后把原文交回输入框。
// 只投影用户自己发的排队消息;引擎内部的合成/压缩/搬迁项不在这里出现。
import type { EngineApi } from "../../../shared/engine-types"

export type InboxDelivery = "steer" | "queue"
export type QueuedItem = { id: string; text: string; delivery: InboxDelivery; created: number }

/** 收件箱事件的最小形状(引擎原生事件的子集)。 */
export type InboxEvent =
  | { type: "session.inbox.enqueued"; data: { sessionID: string; inboxID: string; item: { type: string; payload?: unknown; delivery: InboxDelivery } }; created?: number }
  | { type: "session.inbox.delivered"; data: { sessionID: string; inboxID: string } }
  | { type: "session.inbox.cancelled"; data: { sessionID: string; inboxID: string } }
  | { type: "session.inbox.delivery.changed"; data: { sessionID: string; inboxID: string; delivery: InboxDelivery } }

export type InboxApi = {
  list(sessionID: string): Promise<ReadonlyArray<{ id: string; type: string; payload?: unknown; delivery: InboxDelivery; time: { created: number } }>>
  cancel(sessionID: string, inboxID: string): Promise<void>
  setDelivery(sessionID: string, inboxID: string, delivery: InboxDelivery): Promise<void>
}

export function inboxApiOf(api: EngineApi): InboxApi {
  return {
    list: (sessionID) => api.session.inbox.list({ sessionID }),
    cancel: async (sessionID, inboxID) => void (await api.session.inbox.cancel({ sessionID, inboxID })),
    setDelivery: async (sessionID, inboxID, delivery) => void (await api.session.inbox.update({ sessionID, inboxID, delivery })),
  }
}

function textOf(type: string, payload: unknown): string | undefined {
  if (type !== "user" || typeof payload !== "object" || payload === null) return undefined
  const text = (payload as { text?: unknown }).text
  return typeof text === "string" ? text : undefined
}

/** 一条事件作用到排队列表上;不属于本会话的事件原样返回。 */
export function applyInboxEvent(items: readonly QueuedItem[], sessionID: string, event: InboxEvent): readonly QueuedItem[] {
  if (event.data.sessionID !== sessionID) return items
  switch (event.type) {
    case "session.inbox.enqueued": {
      const text = textOf(event.data.item.type, event.data.item.payload)
      if (text === undefined || items.some((item) => item.id === event.data.inboxID)) return items
      return [...items, { id: event.data.inboxID, text, delivery: event.data.item.delivery, created: event.created ?? Date.now() }]
    }
    case "session.inbox.delivered":
    case "session.inbox.cancelled":
      return items.filter((item) => item.id !== event.data.inboxID)
    case "session.inbox.delivery.changed":
      return items.map((item) => (item.id === event.data.inboxID ? { ...item, delivery: event.data.delivery } : item))
  }
}

export function createInboxQueue(input: { api: InboxApi; sessionID: string; onChange: (items: readonly QueuedItem[]) => void }) {
  let items: readonly QueuedItem[] = []
  /** list 在途时到达的事件先记下,list 落下后按到达顺序重放,避免旧快照盖掉新事件。 */
  let buffered: InboxEvent[] | undefined
  const set = (next: readonly QueuedItem[]) => {
    if (next === items) return
    items = next
    input.onChange(items)
  }
  return {
    items: () => items,
    async refresh() {
      buffered = []
      try {
        const listed = await input.api.list(input.sessionID)
        let next: readonly QueuedItem[] = listed.flatMap((item) => {
          const text = textOf(item.type, item.payload)
          return text === undefined ? [] : [{ id: item.id, text, delivery: item.delivery, created: item.time.created }]
        })
        for (const event of buffered) next = applyInboxEvent(next, input.sessionID, event)
        set(next)
      } finally {
        buffered = undefined
      }
    },
    apply(event: InboxEvent) {
      if (buffered) buffered.push(event)
      else set(applyInboxEvent(items, input.sessionID, event))
    },
    insertNow: (id: string) => input.api.setDelivery(input.sessionID, id, "steer"),
    remove: (id: string) => input.api.cancel(input.sessionID, id),
    /** 取消这一条并交回原文;取消失败(已经送达)时不交回,免得同一句发两次。 */
    async takeBack(id: string): Promise<string | undefined> {
      const item = items.find((entry) => entry.id === id)
      if (!item) return undefined
      await input.api.cancel(input.sessionID, id)
      set(items.filter((entry) => entry.id !== id))
      return item.text
    },
    async clear() {
      await Promise.all(items.map((item) => input.api.cancel(input.sessionID, item.id)))
    },
  }
}

export type InboxQueue = ReturnType<typeof createInboxQueue>
