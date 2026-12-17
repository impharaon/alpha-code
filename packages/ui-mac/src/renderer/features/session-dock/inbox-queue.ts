// 回答生成中继续发的消息(spec 体验约定 9、AC-14):引擎的会话收件箱就是唯一权威,这里只投影它。
//
// 列表 = 收件箱 `list` ∪ 实时事件(enqueued 加入、delivered / cancelled 移出、delivery.changed 改档)。
// 「立即发送」= 这一条改成 steer 再打断当前回合续跑(#1994 design §4.6,含幂等重试);「移除」= 取消这一条;
// 「退回编辑」= 取消成功后把原文接到输入框此刻的草稿后面。行只随引擎事件移出,不乐观删行。
// 只投影用户自己发的排队消息;引擎内部的合成/压缩/搬迁项不在这里出现。
import type { EngineApi, EngineEvent } from "../../../shared/engine-types"
import { messageAttachmentOf, promptFileUrl, type MessageAttachment } from "../../services/engine-shapes"

export type InboxDelivery = "steer" | "queue"
/** `attachments`:这条带着的附件(引擎收件箱 payload.files 读回);只有附件、没有文字的发送也是一条排队消息。 */
export type QueuedItem = { id: string; text: string; attachments: readonly MessageAttachment[]; delivery: InboxDelivery; created: number }

/** 收件箱事件的最小形状(引擎原生事件的子集)。 */
export type InboxEvent =
  | { type: "session.inbox.enqueued"; data: { sessionID: string; inboxID: string; item: { type: string; payload?: unknown; delivery: InboxDelivery } }; created?: number }
  | { type: "session.inbox.delivered"; data: { sessionID: string; inboxID: string } }
  | { type: "session.inbox.cancelled"; data: { sessionID: string; inboxID: string } }
  | { type: "session.inbox.delivery.changed"; data: { sessionID: string; inboxID: string; delivery: InboxDelivery } }

/** sync.on 转发来的引擎事件 → 收件箱事件;别的事件给 undefined。 */
export function inboxEventOf(event: EngineEvent): InboxEvent | undefined {
  switch (event.type) {
    case "session.inbox.enqueued": {
      const { created, ...data } = event.properties
      return { type: event.type, data, created }
    }
    case "session.inbox.delivered":
    case "session.inbox.cancelled":
    case "session.inbox.delivery.changed":
      return { type: event.type, data: event.properties } as InboxEvent
    default:
      return undefined
  }
}

export type InboxApi = {
  list(sessionID: string): Promise<ReadonlyArray<{ id: string; type: string; payload?: unknown; delivery: InboxDelivery; time: { created: number } }>>
  cancel(sessionID: string, inboxID: string): Promise<void>
  setDelivery(sessionID: string, inboxID: string, delivery: InboxDelivery): Promise<void>
  /** 打断当前回合并续跑,让 steer 的那一条在安全边界送达。 */
  interrupt(sessionID: string): Promise<void>
  /**
   * 这一条是否已经送达(送达后它是会话里同 id 的一条消息)。引擎对「已送达再取消」也回 204(服务端吞掉冲突),
   * 「退回编辑」靠它分辨真撤回与已经发出。
   */
  delivered(sessionID: string, inboxID: string): Promise<boolean>
}

export function inboxApiOf(api: EngineApi): InboxApi {
  return {
    list: (sessionID) => api.session.inbox.list({ sessionID }),
    cancel: async (sessionID, inboxID) => void (await api.session.inbox.cancel({ sessionID, inboxID })),
    setDelivery: async (sessionID, inboxID, delivery) => void (await api.session.inbox.update({ sessionID, inboxID, delivery })),
    interrupt: async (sessionID) => void (await api.session.interrupt({ sessionID, resume: true })),
    delivered: (sessionID, inboxID) =>
      api.session.message.get({ sessionID, messageID: inboxID }).then(
        () => true,
        (error: unknown) => {
          if (typeof error === "object" && error !== null && "_tag" in error && error._tag === "MessageNotFoundError") return false
          throw error
        },
      ),
  }
}

type PayloadFile = { mime: string; data: string; source: { type: string; uri?: string }; name?: string; mention?: unknown }
const payloadFile = (value: unknown): value is PayloadFile => {
  const file = value as Partial<PayloadFile> | null
  return !!file && typeof file === "object" && typeof file.mime === "string" && typeof file.data === "string" && !!file.source && typeof file.source.type === "string"
}

/** 用户自己发的那一条:正文与附件;别的条目给 undefined。 */
function contentOf(type: string, payload: unknown): Pick<QueuedItem, "text" | "attachments"> | undefined {
  if (type !== "user" || typeof payload !== "object" || payload === null) return undefined
  const { text, files } = payload as { text?: unknown; files?: unknown }
  if (typeof text !== "string") return undefined
  // 带 `mention` 的是正文里 @ 引用的文件,不是附件。
  const attachments = (Array.isArray(files) ? files : []).filter((file) => payloadFile(file) && !file.mention).map((file) => messageAttachmentOf({ ...(file.name ? { filename: file.name } : {}), mime: file.mime, url: promptFileUrl(file) }))
  return { text, attachments }
}

const attachmentName = (attachment: MessageAttachment) =>
  attachment.kind === "document" ? attachment.meta.name : attachment.kind === "media" ? attachment.media.name : (attachment.name ?? "附件")

/** 排队栏上这一行写什么:正文;只有附件时写附件的文件名。 */
export function queuedLabel(item: Pick<QueuedItem, "text" | "attachments">): string {
  return item.text || item.attachments.map(attachmentName).join("、")
}

/** 一条事件作用到排队列表上;不属于本会话的事件原样返回。 */
export function applyInboxEvent(items: readonly QueuedItem[], sessionID: string, event: InboxEvent): readonly QueuedItem[] {
  if (event.data.sessionID !== sessionID) return items
  switch (event.type) {
    case "session.inbox.enqueued": {
      const content = contentOf(event.data.item.type, event.data.item.payload)
      if (content === undefined || items.some((item) => item.id === event.data.inboxID)) return items
      return [...items, { id: event.data.inboxID, ...content, delivery: event.data.item.delivery, created: event.created ?? Date.now() }]
    }
    case "session.inbox.delivered":
    case "session.inbox.cancelled":
      return items.filter((item) => item.id !== event.data.inboxID)
    case "session.inbox.delivery.changed":
      return items.map((item) => (item.id === event.data.inboxID ? { ...item, delivery: event.data.delivery } : item))
  }
}

export function createInboxQueue(input: {
  api: InboxApi
  sessionID: string
  onChange: (items: readonly QueuedItem[]) => void
  /** 引擎确认撤回了这一条(取消回 204):它在别处的临时显示(时间线的乐观气泡)随之撤下。 */
  onWithdrawn?: (id: string) => void
}) {
  let items: readonly QueuedItem[] = []
  /** list 在途时到达的事件先记下,list 落下后按到达顺序重放,避免旧快照盖掉新事件。 */
  let buffered: InboxEvent[] | undefined
  /** 正在处理的行:只挡这一行的重复点击,别的行与草稿不受影响。 */
  const pending = new Set<string>()
  /** 收到过 delivered 事件的条目:「退回编辑」不把它们交回输入框。 */
  const delivered = new Set<string>()
  const pendingListeners = new Set<(ids: ReadonlySet<string>) => void>()
  const set = (next: readonly QueuedItem[]) => {
    if (next === items) return
    items = next
    input.onChange(items)
  }
  async function refresh() {
    buffered = []
    try {
      const listed = await input.api.list(input.sessionID)
      let next: readonly QueuedItem[] = listed.flatMap((item) => {
        const content = contentOf(item.type, item.payload)
        return content === undefined ? [] : [{ id: item.id, ...content, delivery: item.delivery, created: item.time.created }]
      })
      for (const event of buffered) next = applyInboxEvent(next, input.sessionID, event)
      set(next)
    } finally {
      buffered = undefined
    }
  }
  /** 失败不改本地列表:按引擎此刻的收件箱刷新后把原错误交回调用方。 */
  async function failed(error: unknown): Promise<never> {
    await refresh().catch(() => {})
    throw error
  }
  async function track<T>(id: string, run: () => Promise<T>): Promise<T | undefined> {
    if (pending.has(id)) return undefined
    const notify = () => pendingListeners.forEach((listener) => listener(new Set(pending)))
    pending.add(id)
    notify()
    try {
      return await run()
    } finally {
      pending.delete(id)
      notify()
    }
  }
  const steer = (id: string) => set(items.map((item) => (item.id === id ? { ...item, delivery: "steer" as const } : item)))

  return {
    items: () => items,
    pending: (): ReadonlySet<string> => pending,
    onPending(listener: (ids: ReadonlySet<string>) => void) {
      pendingListeners.add(listener)
      return () => void pendingListeners.delete(listener)
    },
    refresh,
    apply(event: InboxEvent) {
      if (event.type === "session.inbox.delivered" && event.data.sessionID === input.sessionID) delivered.add(event.data.inboxID)
      if (buffered) buffered.push(event)
      else set(applyInboxEvent(items, input.sessionID, event))
    },
    /**
     * 立即发送(design §4.6):已是 steer(上次改档成功、打断丢了)⇒ 直接打断;否则先改档。
     * 改档失败时对账:引擎那一条已是 steer ⇒ 继续打断;已送达或已撤回 ⇒ 列表已刷新,不打断;仍在排队 ⇒ 报错。
     */
    sendNow: (id: string) =>
      track(id, async () => {
        const current = items.find((item) => item.id === id)
        if (!current) return
        if (current.delivery !== "steer") {
          const changed = await input.api.setDelivery(input.sessionID, id, "steer").then(
            () => true,
            async (error) => {
              await refresh()
              const now = items.find((item) => item.id === id)
              if (!now) return false
              if (now.delivery !== "steer") throw error
              return true
            },
          )
          if (!changed) return
          steer(id)
        }
        // U07:打断失败 ⇒ 这一条放回排队(不再挂着「正在插入」),按引擎此刻的收件箱刷新后把原错误交回。
        await input.api.interrupt(input.sessionID).catch(async (error: unknown) => {
          await input.api.setDelivery(input.sessionID, id, "queue").catch(() => {})
          return failed(error)
        })
      }),
    /**
     * 移除:引擎确认撤回(回 204)即移行 —— 这一条已不在排队(撤回了,或早已送达),不等下一次读收件箱或撤回事件
     * (DESIGN-desktop-execution-feedback §4.3,3D-2「移除后立刻更新」)。失败不乐观删行,刷新后交回原错误。
     */
    remove: (id: string) =>
      track(id, async () => {
        await input.api.cancel(input.sessionID, id).catch(failed)
        input.onWithdrawn?.(id)
        set(items.filter((entry) => entry.id !== id))
      }),
    /**
     * 退回编辑:取消成功之后才读草稿(等待期间新打的字不丢),原文接在草稿后面,附件随它一起交回;取消失败时不交回,免得同一句发两次。
     * 引擎对已经送达的那一条取消也回 204:取消之后再确认它没送达(收到过 delivered 事件,或会话里已有这条消息,就不交回)。
     * 确认这一步本身失败时照样交回 —— 原文只在这里,宁可让用户看见再决定,也不悄悄丢掉。
     */
    takeBack: (id: string, readDraft: () => string) =>
      track(id, async () => {
        const item = items.find((entry) => entry.id === id)
        if (!item) return undefined
        await input.api.cancel(input.sessionID, id).catch(failed)
        input.onWithdrawn?.(id)
        set(items.filter((entry) => entry.id !== id))
        const sent = delivered.has(id) || (await input.api.delivered(input.sessionID, id).catch(() => false))
        if (sent || delivered.has(id)) return undefined
        const draft = readDraft()
        return { text: draft && item.text ? `${draft}\n${item.text}` : draft || item.text, attachments: item.attachments }
      }),
    /** 逐条取消;部分失败时失败的留着,刷新后报第一条原因。 */
    async clear() {
      const results = await Promise.allSettled(items.map((item) => input.api.cancel(input.sessionID, item.id).then(() => input.onWithdrawn?.(item.id))))
      const rejected = results.find((result): result is PromiseRejectedResult => result.status === "rejected")
      if (rejected) await failed(rejected.reason)
    },
  }
}

export type InboxQueue = ReturnType<typeof createInboxQueue>
