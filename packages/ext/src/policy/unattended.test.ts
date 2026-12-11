import { expect, test } from "bun:test"
import { createUnattendedState } from "./unattended"
import { holdUnattendedDeny } from "./gate"
import { attachUnattendedDenial } from "./display"
import { Tool } from "../../../schema/src/tool"
import { buildUnattendedLive } from "../../../ui-mac/src/main/codepuppy-sidecar-messages"

test("registered build lineage includes child subagents but excludes concurrent interactive sessions", async () => {
  const state = createUnattendedState()
  const snapshot = buildUnattendedLive({ seq: 1, nonce: "nonce", sessions: [{ sessionID: "ses_root", agent: "build", promptID: "msg_owned" }] })
  const session = async (id: string) => id === "ses_child" ? { agent: "explore", parentID: "ses_root" } : id === "ses_grandchild" ? { agent: "general", parentID: "ses_child" } : { agent: "build" }
  expect(state.install(snapshot)).toBe(true)
  expect(state.install({ ...snapshot, sessions: [] })).toBe(false)
  expect(await state.unattendedProfile("ses_root", "build", session)).toBe("standard")
  expect(await state.unattendedProfile("ses_root", "codepuppy-ask", session)).toBe("none")
  expect(await state.unattendedProfile("ses_child", "explore", session)).toBe("standard")
  expect(await state.unattendedProfile("ses_grandchild", "general", session)).toBe("standard")
  expect(await state.unattendedProfile("ses_interactive", "build", session)).toBeUndefined()
  expect(await state.unattendedProfile("missing", "build", async () => { throw Error("session removed") })).toBeUndefined()

})

test("foreign root prompts retire the whole unattended lineage until main registers a new turn", async () => {
  const state = createUnattendedState()
  const entry = { sessionID: "ses_root", agent: "build", promptID: "msg_owned" }
  const session = async (id: string) => ({ agent: "build", ...(id === "ses_child" ? { parentID: "ses_root" } : {}) })
  state.install(buildUnattendedLive({ seq: 1, nonce: "n1", sessions: [entry] }))
  state.preparePrompt({ sessionID: "ses_root", messageID: "msg_owned" })
  expect(await state.unattendedProfile("ses_child", "build", session)).toBe("standard")
  state.preparePrompt({ sessionID: "ses_root", messageID: "msg_foreign" })
  state.install(buildUnattendedLive({ seq: 2, nonce: "n2", sessions: [entry] }))
  expect(await state.unattendedProfile("ses_child", "build", session)).toBeUndefined()
  state.install(buildUnattendedLive({ seq: 3, nonce: "n3", sessions: [{ ...entry, promptID: "msg_next" }] }))
  expect(await state.unattendedProfile("ses_child", "build", session)).toBe("standard")
})

test("T2 不论初值都钉住:后续 ask 成 deny,allow 不生效", () => {
  for (const initial of ["allow", "ask", "deny"]) {
    const event = { effect: initial, message: "existing denial" }
    holdUnattendedDeny(event, "install", () => {})
    expect(event.effect).toBe(initial === "ask" ? "deny" : initial)
    event.effect = "allow"
    expect(event.effect).toBe(initial === "ask" ? "deny" : initial)
    event.effect = "ask"
    expect(event.effect).toBe("deny")
    expect(event.message).toContain("始终允许")
    event.effect = "allow"
    expect(event.effect).toBe("deny")
  }
})

test("Code Mode 外层失败补记拒绝时保留原始错误与 metadata", () => {
  const inner = new Error("inner failure")
  const event = {
    status: "error" as const,
    error: new Tool.Error({ message: "outer failure", error: inner, metadata: { prior: true } }),
  }
  const denial = {
    version: 1 as const,
    reason: "readonly" as const,
    tool: "write",
    message: "这个任务是只读档,不能使用「write」。",
  }
  attachUnattendedDenial(event, denial)
  expect(event.error.message).toBe("outer failure")
  expect(event.error.error).toBe(inner)
  expect(event.error.metadata).toEqual({ prior: true, codepuppyUnattendedDenial: denial })
})
