// #2000「调用记录」的读法:只读这个目录里的对话;对话按最后更新时间从新到旧一页页列,消息从新到旧一页页读,够数就停;
// 「显示更多」接着读不从头来;中止就停。只认调用上的身份快照。
import { describe, expect, test } from "bun:test"
import type { EngineApi } from "../../shared/engine-types"
import { callDuration, callKey, connectorCallOf, connectorCallReader, connectorCallStats, recentWeek } from "./connector-calls"

const display = (origin: string, name: string, source = "mcp") => ({ codepuppyDisplay: { identity: { source, origin, name }, technicalId: `${origin}_${name}`, authority: { kind: "not-asserted" } } })
const call = (id: string, origin: string, at: number, metadata: unknown = display(origin, "q")) => ({ type: "tool", id, name: `${origin}_q`, state: { status: "completed", input: {}, content: [{ type: "text", text: "ok" }], metadata }, time: { created: at, completed: at + 1 } })

type FakeSession = { updated: number; directory?: string; messages: { created: number; calls: unknown[] }[] }
const single = (updated: number, calls: unknown[], directory?: string): FakeSession => ({ updated, ...(directory ? { directory } : {}), messages: [{ created: Math.min(updated, ...calls.map((item) => (item as { time: { created: number } }).time.created)), calls }] })

/** 引擎的分页形状:对话按 updated 从新到旧、可按目录过滤;消息从新到旧;游标是下一页的起点。 */
function fakeApi(sessions: Record<string, FakeSession>, hooks: { onMessages?: (sessionID: string) => void } = {}) {
  const listed: { directory?: string }[] = []
  const read: string[] = []
  const api = {
    session: {
      list: async (input: { directory?: string; limit?: number; cursor?: string }) => {
        const at = input.cursor ? (JSON.parse(input.cursor) as { offset: number; directory?: string }) : { offset: 0, directory: input.directory }
        listed.push(at.directory ? { directory: at.directory } : {})
        const all = Object.entries(sessions).filter(([, item]) => !at.directory || item.directory === at.directory).sort((a, b) => b[1].updated - a[1].updated)
        const limit = input.limit ?? 50
        const data = all.slice(at.offset, at.offset + limit).map(([id, item]) => ({ id, time: { created: 0, updated: item.updated }, location: { directory: item.directory ?? "/" } }))
        return { data, cursor: at.offset + limit < all.length ? { next: JSON.stringify({ offset: at.offset + limit, directory: at.directory }) } : {} }
      },
    },
    message: {
      list: async (input: { sessionID: string; limit?: number; cursor?: string }) => {
        read.push(input.sessionID)
        hooks.onMessages?.(input.sessionID)
        const offset = input.cursor ? Number(input.cursor) : 0
        const limit = input.limit ?? 50
        const all = [...sessions[input.sessionID]!.messages].sort((a, b) => b.created - a.created)
        const data = all.slice(offset, offset + limit).map((message, index) => ({ id: `msg_${input.sessionID}_${offset + index}`, type: "assistant", time: { created: message.created }, content: message.calls }))
        return { data, cursor: offset + limit < all.length ? { next: String(offset + limit) } : {} }
      },
    },
  } as unknown as EngineApi
  return { api, listed, read }
}

describe("connector call log", () => {
  test("newest first across conversations; stops once no unread conversation can hold a newer call; 显示更多 continues without rereading", async () => {
    const { api, read } = fakeApi({
      c: single(10, [call("c1", "github", 5)]),
      a: single(100, [call("a1", "github", 90), call("a2", "github", 80)]),
      b: single(85, [call("b1", "github", 84), call("b2", "context7", 83)]),
    })
    const reader = connectorCallReader(api, { origins: new Set(["github"]) })
    const first = await reader.read({ newest: 2 })
    expect(first.calls.map((item) => item.id).slice(0, 2)).toEqual(["a1", "b1"])
    expect(read).toEqual(["a", "b"])
    expect(first.complete).toBe(false)
    const all = await reader.read({ newest: 10 })
    expect(all.calls.map((item) => item.id)).toEqual(["a1", "b1", "a2", "c1"])
    expect(all.complete).toBe(true)
    expect(read).toEqual(["a", "b", "c"])
  })

  // 审计 R2 #2:两个项目各装了一个同名连接器、指向不同的服务 —— A 的详情只读 A 目录里的对话。
  test("only conversations in the connector's directory are read: a same-named connector in another project is not this one", async () => {
    const { api, listed, read } = fakeApi({
      a1: single(100, [call("in-a", "github", 90)], "/work/a"),
      b1: single(120, [call("in-b", "github", 110)], "/work/b"),
    })
    const scoped = await connectorCallReader(api, { directory: "/work/a", origins: new Set(["github"]) }).read({ newest: 50 })
    expect(scoped.calls.map((item) => item.id)).toEqual(["in-a"])
    expect(listed).toEqual([{ directory: "/work/a" }])
    expect(read).toEqual(["a1"])
  })

  // 审计 R2 #3:够 50 次就停 —— 不把大对话的每条消息、范围里的每段对话都读一遍。
  test("the read stops once it has enough: one page of a long conversation, and only as many conversations as it takes", async () => {
    const long = { updated: 10_000, messages: Array.from({ length: 450 }, (_, index) => ({ created: index * 10, calls: [call(`l${index}`, "github", index * 10 + 1)] })) }
    const deep = fakeApi({ long })
    const fromLong = await connectorCallReader(deep.api, { origins: new Set(["github"]) }).read({ newest: 50 })
    expect(fromLong.calls.length).toBeGreaterThanOrEqual(50)
    expect(fromLong.calls[0]!.id).toBe("l449")
    expect(deep.read).toEqual(["long"])
    const many = fakeApi(Object.fromEntries(Array.from({ length: 300 }, (_, index) => [`s${index}`, single(1_000 + index, [call(`c${index}`, "github", 999 + index)])])))
    const fromMany = await connectorCallReader(many.api, { origins: new Set(["github"]) }).read({ newest: 50 })
    expect(fromMany.calls.slice(0, 50).map((item) => item.id)).toEqual(Array.from({ length: 50 }, (_, index) => `c${299 - index}`))
    expect(many.read.length).toBeLessThanOrEqual(51)
    expect(many.listed).toHaveLength(1)
  })

  test("an aborted read stops at once; the next read picks up where it stopped", async () => {
    const stop = new AbortController()
    const { api, read } = fakeApi(
      { a: single(100, [call("a1", "github", 90)]), b: single(80, [call("b1", "github", 70)]), c: single(60, [call("c1", "github", 50)]) },
      { onMessages: (id) => id === "a" && stop.abort() },
    )
    const reader = connectorCallReader(api, { origins: new Set(["github"]) })
    await expect(reader.read({ newest: 50 }, stop.signal)).rejects.toThrow()
    expect(read).toEqual(["a"])
    const rest = await reader.read({ newest: 50 })
    expect(rest.calls.map((item) => item.id)).toEqual(["a1", "b1", "c1"])
    expect(read).toEqual(["a", "b", "c"])
  })

  // #2000 详情页的「本周调用 / 平均用时 / 最近使用」:同一份调用记录,读到本周开始为止 —— 更早的对话不读。
  test("a since-bound read keeps every call from that time on and reads no conversation that ended before it", async () => {
    const { api, read } = fakeApi({
      c: single(10, [call("c1", "github", 5)]),
      a: single(100, [call("a1", "github", 90), call("a2", "github", 80)]),
      b: single(85, [call("b1", "github", 84)]),
    })
    const week = await connectorCallReader(api, { origins: new Set(["github"]) }).read({ since: 82 })
    expect(week.calls.filter((item) => item.at >= 82).map((item) => item.id)).toEqual(["a1", "b1"])
    expect(read).toEqual(["a", "b"])
  })

  test("weekly figures: calls per day, per tool and in total over the last seven days, average time of the finished ones, last use", () => {
    const at = (id: string, tool: string, when: number, result: "success" | "error" | "running", ms?: number) => ({ id, origin: "github", tool, at: when, result, ms })
    const days = [100, 200, 300, 400, 500, 600, 700]
    const stats = connectorCallStats([at("1", "get_me", 750, "running"), at("2", "create_issue", 700, "error", 2_500), at("3", "list_repos", 250, "success", 900), at("4", "list_repos", 50, "success", 65_000)], days)
    expect(stats.week).toBe(3)
    expect(stats.daily).toEqual([0, 1, 0, 0, 0, 0, 2])
    expect(Object.fromEntries(stats.byTool)).toEqual({ [callKey("github", "get_me")]: 1, [callKey("github", "create_issue")]: 1, [callKey("github", "list_repos")]: 1 })
    expect(stats.averageMs).toBe(1_700)
    expect(stats.latest).toBe(750)
    const none = connectorCallStats([at("4", "list_repos", 50, "success", 65_000)], days)
    expect([none.week, none.daily, none.averageMs, none.latest]).toEqual([0, [0, 0, 0, 0, 0, 0, 0], undefined, 50])
    expect(connectorCallStats([], days)).toEqual({ week: 0, daily: [0, 0, 0, 0, 0, 0, 0], byTool: new Map(), averageMs: undefined, latest: undefined })
  })

  test("the week is today and the six days before it, each from local midnight", () => {
    const days = recentWeek(new Date(2026, 11, 9, 15, 30).getTime())
    expect(days).toEqual([3, 4, 5, 6, 7, 8, 9].map((day) => new Date(2026, 11, day).getTime()))
    expect(recentWeek(new Date(2026, 11, 3, 0, 0).getTime())[0]).toBe(new Date(2026, 10, 27).getTime())
  })

  test("only the identity on the call counts: other connectors, built-in tools and calls without one are not this connector's", () => {
    const origins = new Set(["github"])
    expect(connectorCallOf(call("x", "github", 1), origins)?.tool).toBe("q")
    expect(connectorCallOf(call("x", "context7", 1), origins)).toBeUndefined()
    expect(connectorCallOf(call("x", "github", 1, display("github", "q", "builtin")), origins)).toBeUndefined()
    expect(connectorCallOf(call("x", "github", 1, {}), origins)).toBeUndefined()
    expect(connectorCallOf({ type: "text", text: "github_q" }, origins)).toBeUndefined()
  })

  test("duration reads as seconds to a tenth under a minute, then minutes and seconds; a running call has none", () => {
    expect([callDuration(900), callDuration(2_500), callDuration(65_000), callDuration(undefined)]).toEqual(["0.9 秒", "2.5 秒", "1 分 5 秒", ""])
  })
})
