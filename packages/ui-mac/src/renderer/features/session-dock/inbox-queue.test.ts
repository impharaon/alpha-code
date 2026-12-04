// 排队的后续输入(AC-14):收件箱 list ∪ 实时事件;插入 = steer、移除 = 取消、编辑 = 取消后交回原文。
import { describe, expect, test } from "bun:test"
import { applyInboxEvent, createInboxQueue, type InboxApi, type InboxEvent, type QueuedItem } from "./inbox-queue"

const enqueued = (inboxID: string, text: string, sessionID = "s1"): InboxEvent => ({
  type: "session.inbox.enqueued",
  data: { sessionID, inboxID, item: { type: "user", payload: { text }, delivery: "queue" } },
  created: 1,
})

describe("applyInboxEvent", () => {
  test("用户消息入队、改档、送达与取消移出;别的会话与非用户项不进列表", () => {
    let items: readonly QueuedItem[] = []
    items = applyInboxEvent(items, "s1", enqueued("q1", "再查一下华南"))
    items = applyInboxEvent(items, "s1", enqueued("q2", "导出表格"))
    items = applyInboxEvent(items, "s1", enqueued("q3", "别的会话", "s2"))
    items = applyInboxEvent(items, "s1", { type: "session.inbox.enqueued", data: { sessionID: "s1", inboxID: "c1", item: { type: "compaction", payload: {}, delivery: "queue" } } })
    expect(items.map((item) => item.text)).toEqual(["再查一下华南", "导出表格"])
    items = applyInboxEvent(items, "s1", { type: "session.inbox.delivery.changed", data: { sessionID: "s1", inboxID: "q2", delivery: "steer" } })
    expect(items[1]!.delivery).toBe("steer")
    items = applyInboxEvent(items, "s1", { type: "session.inbox.delivered", data: { sessionID: "s1", inboxID: "q1" } })
    items = applyInboxEvent(items, "s1", { type: "session.inbox.cancelled", data: { sessionID: "s1", inboxID: "q2" } })
    expect(items).toEqual([])
  })

  test("重复的入队事件不重复加", () => {
    const once = applyInboxEvent([], "s1", enqueued("q1", "a"))
    expect(applyInboxEvent(once, "s1", enqueued("q1", "a"))).toBe(once)
  })
})

function fakeApi(listed: Array<{ id: string; text: string }>) {
  const calls: string[] = []
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  const api: InboxApi = {
    list: async () => (await gate, listed.map((item) => ({ id: item.id, type: "user", payload: { text: item.text }, delivery: "queue" as const, time: { created: 1 } }))),
    cancel: async (_s, id) => void calls.push(`cancel:${id}`),
    setDelivery: async (_s, id, delivery) => void calls.push(`${delivery}:${id}`),
  }
  return { api, calls, release }
}

describe("createInboxQueue", () => {
  test("list 在途时到的事件在快照落下后重放,不被旧快照盖掉", async () => {
    const { api, release } = fakeApi([{ id: "q1", text: "旧的" }])
    const changes: number[] = []
    const queue = createInboxQueue({ api, sessionID: "s1", onChange: (items) => changes.push(items.length) })
    const loading = queue.refresh()
    queue.apply({ type: "session.inbox.delivered", data: { sessionID: "s1", inboxID: "q1" } })
    queue.apply(enqueued("q2", "新的"))
    release()
    await loading
    expect(queue.items().map((item) => item.id)).toEqual(["q2"])
  })

  test("插入 = steer、移除 = 取消、清空 = 逐条取消;编辑取消后交回原文", async () => {
    const { api, calls, release } = fakeApi([
      { id: "q1", text: "一" },
      { id: "q2", text: "二" },
    ])
    const queue = createInboxQueue({ api, sessionID: "s1", onChange: () => {} })
    release()
    await queue.refresh()
    await queue.insertNow("q1")
    await queue.remove("q2")
    expect(await queue.takeBack("q1")).toBe("一")
    expect(queue.items().map((item) => item.id)).toEqual(["q2"])
    await queue.clear()
    expect(calls).toEqual(["steer:q1", "cancel:q2", "cancel:q1", "cancel:q2"])
  })

  test("取消失败(已经送达)时编辑不交回原文,免得同一句发两次", async () => {
    const { api, release } = fakeApi([{ id: "q1", text: "一" }])
    api.cancel = async () => {
      throw new Error("not found")
    }
    const queue = createInboxQueue({ api, sessionID: "s1", onChange: () => {} })
    release()
    await queue.refresh()
    await expect(queue.takeBack("q1")).rejects.toThrow("not found")
    expect(queue.items().length).toBe(1)
  })
})
