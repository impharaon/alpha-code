// 排队的后续输入(AC-14、#1994 AC-05):收件箱 list ∪ 实时事件;立即发送 = steer + 打断续跑、移除 = 取消、退回编辑 = 取消后与最新草稿合并。
import { describe, expect, test } from "bun:test"
import { mediaAttachmentPart, stagedAttachmentPart } from "../../../../../ext/src/staged-attachment-part"
import { applyInboxEvent, createInboxQueue, queuedLabel, type InboxApi, type InboxEvent, type QueuedItem } from "./inbox-queue"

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

function fakeApi(listed: Array<{ id: string; text: string; delivery?: "steer" | "queue" }>) {
  const calls: string[] = []
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  const server = { listed, sent: new Set<string>() }
  const api: InboxApi = {
    list: async () => (await gate, server.listed.map((item) => ({ id: item.id, type: "user", payload: { text: item.text }, delivery: item.delivery ?? ("queue" as const), time: { created: 1 } }))),
    cancel: async (_s, id) => void calls.push(`cancel:${id}`),
    setDelivery: async (_s, id, delivery) => void calls.push(`${delivery}:${id}`),
    interrupt: async (sessionID) => void calls.push(`interrupt:${sessionID}`),
    delivered: async (_s, id) => server.sent.has(id),
  }
  return { api, calls, release, server }
}

async function loaded(listed: Parameters<typeof fakeApi>[0]) {
  const fake = fakeApi(listed)
  const queue = createInboxQueue({ api: fake.api, sessionID: "s1", onChange: () => {} })
  fake.release()
  await queue.refresh()
  return { ...fake, queue }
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

  // design §4.6「立即发送(含幂等重试)」四个分支。
  test("立即发送:排队项先改 steer 再打断续跑,行立即显示正在插入,送达事件才移行", async () => {
    const { calls, queue } = await loaded([{ id: "q1", text: "一" }])
    await queue.sendNow("q1")
    expect(calls).toEqual(["steer:q1", "interrupt:s1"])
    expect(queue.items()).toEqual([{ id: "q1", text: "一", attachments: [], delivery: "steer", created: 1 }])
    queue.apply({ type: "session.inbox.delivered", data: { sessionID: "s1", inboxID: "q1" } })
    expect(queue.items()).toEqual([])
  })

  test("立即发送:已是 steer(上次改档成功但打断丢了)⇒ 跳过改档,直接打断", async () => {
    const { calls, queue } = await loaded([{ id: "q1", text: "一", delivery: "steer" }])
    await queue.sendNow("q1")
    expect(calls).toEqual(["interrupt:s1"])
  })

  test("立即发送:改档冲突而服务端那一条已是 steer ⇒ 对账后继续打断", async () => {
    const { api, calls, queue, server } = await loaded([{ id: "q1", text: "一" }])
    api.setDelivery = async () => {
      server.listed = [{ id: "q1", text: "一", delivery: "steer" }]
      throw Object.assign(new Error("conflict"), { status: 409 })
    }
    await queue.sendNow("q1")
    expect(calls).toEqual(["interrupt:s1"])
    expect(queue.items()[0]!.delivery).toBe("steer")
  })

  test("立即发送:改档冲突而那一条已送达或已撤回 ⇒ 刷新列表,不打断", async () => {
    const { api, calls, queue, server } = await loaded([
      { id: "q1", text: "一" },
      { id: "q2", text: "二" },
    ])
    api.setDelivery = async () => {
      server.listed = [{ id: "q2", text: "二" }]
      throw Object.assign(new Error("conflict"), { status: 409 })
    }
    await queue.sendNow("q1")
    expect(calls).toEqual([])
    expect(queue.items().map((item) => item.id)).toEqual(["q2"])
  })

  // U07:打断失败时过去那一行一直挂着「正在插入」而什么都没发生。
  test("立即发送:打断失败 ⇒ 这一条放回排队(不再显示正在插入),原错误交回调用方", async () => {
    const { api, calls, queue, server } = await loaded([{ id: "q1", text: "一" }])
    api.setDelivery = async (_s, id, delivery) => {
      calls.push(`${delivery}:${id}`)
      server.listed = [{ id, text: "一", delivery }]
    }
    api.interrupt = async () => {
      throw new Error("interrupt failed")
    }
    await expect(queue.sendNow("q1")).rejects.toThrow("interrupt failed")
    expect(calls).toEqual(["steer:q1", "queue:q1"])
    expect(queue.items()).toEqual([{ id: "q1", text: "一", attachments: [], delivery: "queue", created: 1 }])
  })

  test("退回编辑:取消完成之后才读草稿,等待期间新输入的字不丢,原文接在草稿后", async () => {
    const { api, queue } = await loaded([{ id: "q1", text: "原文" }])
    let finish!: () => void
    api.cancel = () => new Promise<void>((resolve) => (finish = resolve))
    let draft = "已有"
    const reads: string[] = []
    const merged = queue.takeBack("q1", () => (reads.push(draft), draft))
    draft = "已有,等待时又打的字"
    expect(reads).toEqual([])
    finish()
    expect(await merged).toEqual({ text: "已有,等待时又打的字\n原文", attachments: [] })
    expect(queue.items()).toEqual([])
  })

  test("退回编辑:草稿为空时只交回原文", async () => {
    const { queue } = await loaded([{ id: "q1", text: "原文" }])
    expect(await queue.takeBack("q1", () => "")).toEqual({ text: "原文", attachments: [] })
  })

  // DESIGN-desktop-execution-feedback §4.3(3D-2):引擎确认撤回即移行,不等下一次读收件箱或撤回事件。
  test("移除 = 取消、清空 = 逐条取消;引擎确认撤回即移行,不再读一次收件箱", async () => {
    const { api, calls, queue } = await loaded([
      { id: "q1", text: "一" },
      { id: "q2", text: "二" },
    ])
    let lists = 0
    const list = api.list
    api.list = (sessionID) => (lists++, list(sessionID))
    await queue.remove("q2")
    expect(queue.items().map((item) => item.id)).toEqual(["q1"])
    expect(lists).toBe(0)
    await queue.clear()
    expect(calls).toEqual(["cancel:q2", "cancel:q1"])
  })

  test("移除失败:不乐观删行,刷新列表并报错", async () => {
    const { api, queue, server } = await loaded([{ id: "q1", text: "一" }])
    let lists = 0
    const list = api.list
    api.list = (sessionID) => (lists++, list(sessionID))
    api.cancel = async () => {
      throw new Error("busy")
    }
    server.listed = [{ id: "q1", text: "一(服务端最新)" }]
    await expect(queue.remove("q1")).rejects.toThrow("busy")
    expect(lists).toBe(1)
    expect(queue.items().map((item) => item.text)).toEqual(["一(服务端最新)"])
  })

  test("清空部分失败:失败的那条留着,其余照常取消", async () => {
    const { api, calls, queue } = await loaded([
      { id: "q1", text: "一" },
      { id: "q2", text: "二" },
    ])
    api.cancel = async (_s, id) => {
      if (id === "q1") throw new Error("delivered")
      calls.push(`cancel:${id}`)
    }
    await expect(queue.clear()).rejects.toThrow("delivered")
    expect(calls).toEqual(["cancel:q2"])
    expect(queue.items().map((item) => item.id)).toEqual(["q1", "q2"])
  })

  test("同一行在途时重复点击不再发请求,别的行照常", async () => {
    const { api, calls, queue } = await loaded([
      { id: "q1", text: "一" },
      { id: "q2", text: "二" },
    ])
    let finish!: () => void
    api.cancel = (_s, id) => (calls.push(`cancel:${id}`), id === "q1" ? new Promise<void>((resolve) => (finish = resolve)) : Promise.resolve())
    const pending: string[][] = []
    queue.onPending((ids) => pending.push([...ids]))
    const first = queue.remove("q1")
    await queue.remove("q1")
    await queue.remove("q2")
    expect(calls).toEqual(["cancel:q1", "cancel:q2"])
    expect(queue.pending().has("q1")).toBe(true)
    finish()
    await first
    expect(queue.pending().size).toBe(0)
    expect(pending.at(-1)).toEqual([])
  })

  test("取消失败(已经送达)时退回编辑不交回原文,免得同一句发两次", async () => {
    const { api, queue } = await loaded([{ id: "q1", text: "一" }])
    api.cancel = async () => {
      throw new Error("not found")
    }
    const reads: string[] = []
    await expect(queue.takeBack("q1", () => (reads.push("read"), ""))).rejects.toThrow("not found")
    expect(reads).toEqual([])
    expect(queue.items().length).toBe(1)
  })

  // 引擎对「已经送达再取消」也回 204(handlers/session.ts 吞掉冲突):204 不等于撤回成功。
  test("取消回 204 但送达事件已到:退回编辑不交回原文,也不读草稿", async () => {
    const { api, queue } = await loaded([{ id: "q1", text: "一" }])
    let finish!: () => void
    api.cancel = () => new Promise<void>((resolve) => (finish = resolve))
    const reads: string[] = []
    const back = queue.takeBack("q1", () => (reads.push("read"), "草稿"))
    queue.apply({ type: "session.inbox.delivered", data: { sessionID: "s1", inboxID: "q1" } })
    finish()
    expect(await back).toBeUndefined()
    expect(reads).toEqual([])
    expect(queue.items()).toEqual([])
  })

  test("取消回 204、送达事件还没到,但会话里已有这条消息:同样不交回", async () => {
    const { queue, server } = await loaded([{ id: "q1", text: "一" }])
    server.sent.add("q1")
    const reads: string[] = []
    expect(await queue.takeBack("q1", () => (reads.push("read"), "草稿"))).toBeUndefined()
    expect(reads).toEqual([])
  })

  test("确认是否送达这一步失败时照样交回原文(不悄悄丢掉用户的字)", async () => {
    const { api, queue } = await loaded([{ id: "q1", text: "一" }])
    api.delivered = async () => {
      throw new Error("offline")
    }
    expect(await queue.takeBack("q1", () => "草稿")).toEqual({ text: "草稿\n一", attachments: [] })
  })

  // `#2026` 只有附件、没有文字的发送:引擎收件箱里正文是空串,附件在 payload.files(发送时的 data: URI 被引擎拆成 mime + data)。
  test("只有附件的排队消息:行上写附件的文件名;退回编辑时附件随草稿交回", async () => {
    const asPayloadFile = (part: { uri: string; name: string }) => {
      const [, mime, data] = part.uri.match(/^data:([^;,]*);base64,(.*)$/)!
      return { name: part.name, mime: mime!, data: data!, source: { type: "inline" } }
    }
    const media = { kind: "video" as const, path: "/Users/me/Movies/会议录像.mp4", name: "会议录像.mp4", bytes: 1024, durationMs: 60_000 }
    const staged = { v: 1 as const, name: "季度报告.pdf", mime: "application/pdf", size: 2048, path: "attachments/季度报告.pdf", reader: "pdf" as const }
    const files = [asPayloadFile(mediaAttachmentPart(media)), asPayloadFile(stagedAttachmentPart(staged))]
    const api: InboxApi = {
      list: async () => [{ id: "q1", type: "user", payload: { text: "", files }, delivery: "queue", time: { created: 1 } }],
      cancel: async () => {},
      setDelivery: async () => {},
      interrupt: async () => {},
      delivered: async () => false,
    }
    const queue = createInboxQueue({ api, sessionID: "s1", onChange: () => {} })
    await queue.refresh()
    const [item] = queue.items()
    expect(queuedLabel(item!)).toBe("会议录像.mp4、季度报告.pdf")
    expect(await queue.takeBack("q1", () => "我的草稿")).toEqual({
      text: "我的草稿",
      attachments: [
        { kind: "media", media },
        { kind: "document", meta: staged },
      ],
    })
    // 实时入队事件同样读出附件。
    const live = applyInboxEvent([], "s1", { type: "session.inbox.enqueued", data: { sessionID: "s1", inboxID: "q2", item: { type: "user", payload: { text: "", files }, delivery: "queue" } }, created: 2 })
    expect(queuedLabel(live[0]!)).toBe("会议录像.mp4、季度报告.pdf")
  })
})
