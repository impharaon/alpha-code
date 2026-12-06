// DESIGN-v033-shell-layout-a11y §4.12(#1959):窗口级输入框通道的纯逻辑。请求带目标,只有目标相同的输入框执行;
// 没登记就挂起、等它登记;同一时刻只保留最后一个请求。「离开对话模式即丢弃」要真 Solid 的反应式,
// 接线用例在 test-component/app-shell.cases.ts。
import { describe, expect, test } from "bun:test"
import { createComposerChannel, registerComposer, requestComposer, type ComposerHandle, type ComposerTarget } from "./composer-channel"

const session = (sessionID: string): ComposerTarget => ({ kind: "session", sessionID })
const home: ComposerTarget = { kind: "home" }
/** 一直在对话模式(请求都可交付)。 */
const inChat = () => true

/** 一个登记进通道的输入框;`label` 区分同一目标的两次挂载。 */
function composer(target: ComposerTarget, calls: string[], label = target.kind === "home" ? "home" : target.sessionID): ComposerHandle {
  return { target, focus: () => void calls.push(`focus:${label}`), openModelPicker: () => void calls.push(`model:${label}`) }
}

describe("composer channel (#1959)", () => {
  test("a request runs at once on the registered composer of its target, never on another one", () => {
    const calls: string[] = []
    const channel = createComposerChannel(inChat)
    channel.register(composer(session("old"), calls))
    channel.register(composer(session("new"), calls))
    channel.register(composer(home, calls))
    channel.request("focus", session("new"))
    channel.request("openModelPicker", home)
    expect(calls).toEqual(["focus:new", "model:home"])
  })

  test("a request for a composer that is not registered yet waits for it; other registrations do not take it; it runs once", () => {
    const calls: string[] = []
    const channel = createComposerChannel(inChat)
    channel.register(composer(session("old"), calls))
    channel.request("focus", session("new"))
    channel.register(composer(session("other"), calls))
    expect(calls).toEqual([])
    channel.register(composer(session("new"), calls))
    expect(calls).toEqual(["focus:new"])
    channel.register(composer(session("new"), calls, "new-again"))
    expect(calls).toEqual(["focus:new"])
  })

  test("only the last request is kept, including one that already ran", () => {
    const calls: string[] = []
    const channel = createComposerChannel(inChat)
    channel.request("focus", session("s1"))
    channel.request("openModelPicker", home)
    channel.register(composer(session("s1"), calls))
    expect(calls).toEqual([])
    channel.register(composer(home, calls))
    expect(calls).toEqual(["model:home"])

    channel.request("focus", session("s2"))
    channel.request("focus", home)
    channel.register(composer(session("s2"), calls))
    expect(calls).toEqual(["model:home", "focus:home"])
  })

  test("unregistering removes only that registration", () => {
    const calls: string[] = []
    const channel = createComposerChannel(inChat)
    const offFirst = channel.register(composer(session("x"), calls, "first"))
    // 按身份重挂时新实例先登记、旧实例后清理。
    const offSecond = channel.register(composer(session("x"), calls, "second"))
    offFirst()
    channel.request("focus", session("x"))
    expect(calls).toEqual(["focus:second"])
    offSecond()
    channel.request("focus", session("x"))
    expect(calls).toEqual(["focus:second"])
  })

  test("a dropped request does not run when its composer registers later", () => {
    const calls: string[] = []
    const channel = createComposerChannel(inChat)
    channel.request("focus", session("s"))
    channel.dropPending()
    channel.register(composer(session("s"), calls))
    expect(calls).toEqual([])
  })

  test("a request made outside chat mode is dropped: not run on a registered composer, not queued for a later one (R1)", () => {
    const calls: string[] = []
    let chat = false
    const channel = createComposerChannel(() => chat)
    channel.register(composer(session("s"), calls))
    channel.request("focus", session("s"))
    channel.register(composer(session("s"), calls, "s-again"))
    chat = true
    channel.register(composer(session("s"), calls, "s-third"))
    expect(calls).toEqual([])
    channel.request("focus", session("s"))
    expect(calls).toEqual(["focus:s-third"])
  })

  test("a queued request is not delivered while outside chat mode, and is gone afterwards (R1)", () => {
    const calls: string[] = []
    let chat = true
    const channel = createComposerChannel(() => chat)
    channel.request("focus", session("s"))
    chat = false
    channel.register(composer(session("s"), calls))
    chat = true
    channel.register(composer(session("s"), calls, "s-again"))
    expect(calls).toEqual([])
  })

  test("the window-level functions share one channel", () => {
    const calls: string[] = []
    const off = registerComposer(composer(session("window"), calls))
    requestComposer("focus", session("window"))
    off()
    expect(calls).toEqual(["focus:window"])
  })
})
