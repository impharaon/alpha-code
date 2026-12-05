// 插件包会话离开守卫(权威登记 `plugin-hook-lifecycle`):离开本机会话先等 main 的 SessionEnd 回执,回执前路由不放行。
//
// 反向验证(实测):守卫不 preventDefault ⇒ 第一条转红;回执前就 retry ⇒ 第一条转红;删会话不等结束 ⇒ 最后一条转红。
import { describe, expect, test } from "bun:test"
import { hrefFor } from "../../shared/route-manifest"
import { createPluginLeaveGuard, leaveBeforeDelete, pluginSessionOf, type PluginSessionLeave } from "./session-lifecycle"

const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

function harness(path: string) {
  let current = path
  const calls: PluginSessionLeave[] = []
  let release!: () => void
  const held = new Promise<void>((resolve) => (release = resolve))
  const guard = createPluginLeaveGuard({ current: () => current, leave: async (input) => (calls.push(input), held) })
  const event = (to: string | number) => {
    const record = { to, defaultPrevented: false, prevented: false, retried: 0, preventDefault: () => (record.prevented = true), retry: () => (record.retried++, guard(record)) }
    return record
  }
  return { guard, event, calls, release, move: (next: string) => (current = next) }
}

describe("plugin session leave", () => {
  test("leaving a real local Session waits for the main SessionEnd acknowledgement before router release", async () => {
    const h = harness(hrefFor.session("sidecar", "ses_one"))
    const leave = h.event(hrefFor.home())
    h.guard(leave)
    await tick()
    expect(leave.prevented).toBe(true)
    expect(leave.retried).toBe(0)
    expect(h.calls).toEqual([{ sessionId: "ses_one", action: "leave", reason: "clear" }])
    h.release()
    await tick()
    // 回执到了才重放;重放那一次守卫放行(不再拦、不再发第二次 SessionEnd)。
    expect(leave.retried).toBe(1)
    expect(h.calls).toHaveLength(1)
  })

  test("going to another session or back resumes; the same session, a remote server and non-session routes are not a leave", async () => {
    const h = harness(hrefFor.session("sidecar", "ses_one"))
    h.guard(h.event(hrefFor.session("sidecar", "ses_two")))
    h.guard(h.event(-1))
    expect(h.calls.map((call) => call.reason)).toEqual(["resume", "resume"])
    const same = h.event(hrefFor.session("sidecar", "ses_one"))
    h.guard(same)
    expect(same.prevented).toBe(false)
    expect(pluginSessionOf(hrefFor.session("wsl:ubuntu", "ses_one"))).toBeUndefined()
    const remote = harness(hrefFor.session("wsl:ubuntu", "ses_one"))
    const away = remote.event(hrefFor.home())
    remote.guard(away)
    expect(away.prevented).toBe(false)
    expect(remote.calls).toEqual([])
  })

  test("a navigation the user made while waiting is not overridden by the replay", async () => {
    const h = harness(hrefFor.session("sidecar", "ses_one"))
    const leave = h.event(hrefFor.home())
    h.guard(leave)
    h.move(hrefFor.session("sidecar", "ses_two"))
    h.release()
    await tick()
    expect(leave.retried).toBe(0)
  })

  test("deleting a local session ends it first; a failed end keeps the session", async () => {
    const order: string[] = []
    let release!: () => void
    const held = new Promise<void>((resolve) => (release = resolve))
    const bridge = { viewed: async () => {}, leave: async (input: PluginSessionLeave) => (order.push(`leave ${input.sessionId} ${input.reason}`), held) }
    const done = leaveBeforeDelete("sidecar", "ses_one", bridge).then(() => order.push("delete"))
    await tick()
    expect(order).toEqual(["leave ses_one clear"])
    release()
    await done
    expect(order).toEqual(["leave ses_one clear", "delete"])
    await leaveBeforeDelete("wsl:ubuntu", "ses_two", bridge)
    expect(order).toHaveLength(2)
    await expect(leaveBeforeDelete("sidecar", "ses_three", { viewed: async () => {}, leave: async () => Promise.reject(new Error("dead")) })).rejects.toThrow("dead")
  })
})
