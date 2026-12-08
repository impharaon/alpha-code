// #2000「调用记录」的读法:按对话最后更新时间从新到旧读,攒够且下一段对话不可能有更新的调用时停;只认调用上的身份快照。
import { describe, expect, test } from "bun:test"
import type { EngineApi } from "../../shared/engine-types"
import { callDuration, connectorCallOf, readConnectorCalls } from "./connector-calls"

const display = (origin: string, name: string, source = "mcp") => ({ codepuppyDisplay: { identity: { source, origin, name }, technicalId: `${origin}_${name}`, authority: { kind: "not-asserted" } } })
const call = (id: string, origin: string, at: number, metadata: unknown = display(origin, "q")) => ({ type: "tool", id, name: `${origin}_q`, state: { status: "completed", input: {}, content: [{ type: "text", text: "ok" }], metadata }, time: { created: at, completed: at + 1 } })

function fakeApi(sessions: Record<string, { updated: number; calls: unknown[] }>) {
  const read: string[] = []
  const api = {
    session: { list: async () => ({ data: Object.entries(sessions).map(([id, item]) => ({ id, time: { created: 0, updated: item.updated } })), cursor: {} }) },
    message: {
      list: async (input: { sessionID: string }) => {
        read.push(input.sessionID)
        return { data: [{ id: `msg_${input.sessionID}`, type: "assistant", content: sessions[input.sessionID]!.calls }], cursor: {} }
      },
    },
  } as unknown as EngineApi
  return { api, read }
}

describe("connector call log", () => {
  test("newest first across conversations; stops once no older conversation can hold a newer call", async () => {
    const { api, read } = fakeApi({
      c: { updated: 10, calls: [call("c1", "github", 5)] },
      a: { updated: 100, calls: [call("a1", "github", 90), call("a2", "github", 80)] },
      b: { updated: 85, calls: [call("b1", "github", 84), call("b2", "context7", 83)] },
    })
    const { calls, more } = await readConnectorCalls(api, new Set(["github"]), 2)
    expect(calls.map((item) => item.id)).toEqual(["a1", "b1"])
    expect(read).toEqual(["a", "b"])
    expect(more).toBe(true)
    const all = await readConnectorCalls(api, new Set(["github"]), 10)
    expect(all.calls.map((item) => item.id)).toEqual(["a1", "b1", "a2", "c1"])
    expect(all.more).toBe(false)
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
