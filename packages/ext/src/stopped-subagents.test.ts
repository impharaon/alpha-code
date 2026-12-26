import { expect, test } from "bun:test"
import { awaitStop, onlyStoppedSubagents } from "./stopped-subagents"

// 通知的样子取自引擎(packages/core/src/session/subagent-completion.ts),由 conversation_subagents 用真引擎核对。
const notice = (state: string, id = "ses_a") => ({
  role: "user",
  content: [{ type: "text", text: `<background-result kind="subagent" sessionID="${id}" state="${state}" description="查数字">\nSubagent cancelled\n</background-result>` }],
})
const asked = { role: "user", content: [{ type: "text", text: "查一下" }] }
const answered = { role: "assistant", content: [{ type: "text", text: "派出去了" }] }

test("只由子代理被停的通知叫醒的一轮才要等", () => {
  const wakes = (...since: { role: string; content: unknown }[]) => onlyStoppedSubagents([asked, answered, ...since])
  expect(wakes(notice("cancelled"))).toBe(true)
  expect(wakes(notice("cancelled"), notice("cancelled", "ses_b"))).toBe(true)
  // 有结果可接着做、用户说了话、工具还在交结果:都照常。
  expect(wakes(notice("completed"))).toBe(false)
  expect(wakes(notice("cancelled"), notice("completed", "ses_b"))).toBe(false)
  expect(wakes(notice("cancelled"), asked)).toBe(false)
  expect(wakes({ role: "tool", content: [] }, notice("cancelled"))).toBe(false)
  expect(wakes()).toBe(false)
  expect(onlyStoppedSubagents([])).toBe(false)
})

test("停止到了这一轮就结束,没有人停就继续", async () => {
  const event = { messages: [asked, answered, notice("cancelled")] }
  const stop = new AbortController()
  const held = awaitStop(event, stop.signal)
  stop.abort()
  await expect(held).rejects.toThrow()
  await awaitStop(event, new AbortController().signal, 1)
})
