import { Tool } from "../../schema/src/tool"
import { CONTEXT_INJECTIONS, networkEgressNote } from "./context-injection"

const DENIED_NOTE = networkEgressNote("denied", "user-denied")
const WAITING_NOTE = networkEgressNote("waiting")
import { activitySession } from "../host/shared/network-egress-wire"
import { afterEach, expect, setSystemTime, test } from "bun:test"
import { createHubBridge, type HubPort } from "./hub-bridge"
import { createNetworkEgressActivity } from "../host/main/network-egress-activity"
import type { NetworkOutbound } from "../host/shared/network-egress-wire"
import { Cause, Effect } from "effect"
import { Plugin as Plugins } from "../../core/src/plugin.ts"
import { Tool as Tools } from "../../core/src/tool.ts"
import { activate, it, packageIt } from "./plugin-host.harness"
import { SdkPlugins } from "../../core/src/plugin/sdk"
import { PluginPromise } from "../../core/src/plugin/promise.ts"
import { Location } from "../../core/src/location.ts"
import { Session } from "../../core/src/session.ts"
import { TestLLM } from "../../ai/src/testing"
import { separatelyBundledNetworkEgress } from "./engine-runtime.harness"
import * as sourceEgress from "./network-egress"
import { running } from "./policy/running"
import { engineProcess } from "./policy/running.harness"

afterEach(() => void setSystemTime())

function connected() {
  const activity = createNetworkEgressActivity()
  const listeners: Array<(event: { data: unknown }) => void> = []
  const messages: NetworkOutbound[] = []
  const post = (message: NetworkOutbound) => { messages.push(message); listeners.forEach((listener) => listener({ data: message })) }
  const port: HubPort = { on: (_event, listener) => { listeners.push(listener) }, postMessage: (message) => { activity.receive(message, post) } }
  const bridge = createHubBridge(port, { timeoutMs: 50, log: () => {} })
  activity.attach(1, post, { session: async () => ({}), shell: async () => true })
  return { activity, bridge, messages }
}

test("真实执行外层先收到 enter 应答，finally 清取消与错误，共 callID 不互删", async () => {
  const c = connected()
  await c.bridge.network.settled()
  expect(c.activity.snapshot().complete).toBe(true)
  const context = { sessionID: "ses_a", messageID: "msg_a", id: "shared" }
  await expect(c.bridge.network.run("/project", "code", context, async () => {
    expect(c.activity.snapshot().activities).toHaveLength(1)
    await c.bridge.network.run("/project", "shell", context, async () => {
      expect(c.activity.snapshot().activities).toHaveLength(2)
      return {}
    })
    expect(c.activity.snapshot().activities).toHaveLength(1)
    throw new Error("cancelled")
  })).rejects.toThrow("cancelled")
  expect(c.activity.snapshot().activities).toEqual([])
})

test("后台 shell 在 tool leave 前登记，工具结束后仍在活动集合", async () => {
  const c = connected()
  await c.bridge.network.settled()
  await c.bridge.network.run("/project", "shell", { sessionID: "ses_a", messageID: "msg_a", id: "call" }, async () => ({ metadata: { status: "running", shellID: "sh_background" } }))
  expect(c.activity.snapshot().activities).toEqual([{ kind: "shell", session: { generation: 1, sessionID: "ses_a", directory: "/project" }, shellID: "sh_background" }])
})

test("notice 跨 leave 屏障进入失败结果，保留 metadata；终态只消费一次", async () => {
  const c = connected()
  await c.bridge.network.settled()
  const failure = new Tool.Error({ message: "fetch failed", error: new Error("ENOTFOUND"), metadata: { original: 7 } })
  let caught: unknown
  try {
    await c.bridge.network.run("/project", "webfetch", { sessionID: "ses_a", messageID: "msg_a", id: "call" }, async () => {
      const activities = c.activity.snapshot().activities
      c.activity.publish({ type: "codepuppy.network.notice", requestID: "r1", destination: { host: "outside.test", port: 443 }, state: "denied", detail: "user-denied", sessions: [activitySession(activities[0]!)], activities, attribution: "unknown" })
      throw failure
    })
  } catch (error) { caught = error }
  expect(c.activity.snapshot().activities).toEqual([])
  const event = { status: "error" as const, error: caught as Tool.Error }
  expect(c.bridge.network.attachResult(event)).toBe(true)
  expect(event.error.message).toBe(`fetch failed\n\n${DENIED_NOTE}`)
  expect(event.error.error).toBeInstanceOf(Error)
  expect({ message: (event.error.error as Error).message, cause: (event.error.error as Error).cause }).toEqual({ message: `ENOTFOUND\n\n${DENIED_NOTE}`, cause: failure.error })
  expect(event.error.metadata).toEqual({ original: 7 })
  const next = { sessionID: "ses_a", system: [] }
  c.bridge.network.context("/project", next)
  expect(next.system).toEqual([])
  expect(c.bridge.network.attachResult(event)).toBe(false)
})

test("共享 callID 的调用按 invocation 关联；waiting 成功结果与后台 context，allowed 清除", async () => {
  const c = connected()
  await c.bridge.network.settled()
  const context = { sessionID: "ses_a", messageID: "msg_a", id: "shared" }
  const result = await c.bridge.network.run("/project", "code", context, async () => {
    const inner = await c.bridge.network.run("/project", "shell", context, async () => {
      const activities = c.activity.snapshot().activities.filter((item) => item.kind === "tool" && item.tool === "shell")
      c.activity.publish({ type: "codepuppy.network.notice", requestID: "r2", destination: { host: "outside.test", port: 443 }, state: "waiting", sessions: [activitySession(activities[0]!)], activities, attribution: "unknown" })
      return { content: [{ type: "text", text: "running" }], output: "original", metadata: { status: "running", shellID: "sh_2" } }
    })
    // Core copies these three fields before execute.after; the association survives it.
    const after = { status: "completed" as const, result: { ...(inner as Record<string, unknown>) } }
    expect(c.bridge.network.attachResult(after)).toBe(true)
    expect(after.result).toEqual({ content: [{ type: "text", text: "running" }, { type: "text", text: WAITING_NOTE }], output: "original", metadata: { status: "running", shellID: "sh_2" } })
    return { content: "outer" }
  })
  const after = { status: "completed" as const, result: result as Record<string, unknown> }
  expect(c.bridge.network.attachResult(after)).toBe(false)
  expect(after.result).toEqual({ content: "outer" })
  const other = { sessionID: "ses_other", system: [] }
  c.bridge.network.context("/project", other)
  expect(other.system).toEqual([])
  const wake = { sessionID: "ses_a", system: [] }
  c.bridge.network.context("/project", wake)
  expect(wake.system).toEqual([{ type: "text", text: WAITING_NOTE }])
  c.activity.publish({ type: "codepuppy.network.notice", requestID: "r2", destination: { host: "outside.test", port: 443 }, state: "allowed", sessions: [], activities: [], attribution: "unknown" })
  const allowed = { sessionID: "ses_a", system: [] }
  c.bridge.network.context("/project", allowed)
  expect(allowed.system).toEqual([])
})

test("普通失败不注入，允许后未交付结果与换代丢弃旧 notice", async () => {
  const c = connected()
  await c.bridge.network.settled()
  await expect(c.bridge.network.run("/project", "webfetch", { sessionID: "ses_a", messageID: "msg_a", id: "ordinary" }, async () => { throw new Error("ENOTFOUND") })).rejects.toThrow("ENOTFOUND")
  const next = { sessionID: "ses_a", system: [] }
  c.bridge.network.context("/project", next)
  expect(next.system).toEqual([])
  const result = await c.bridge.network.run("/project", "shell", { sessionID: "ses_a", messageID: "msg_a", id: "pending" }, async () => {
    const activities = c.activity.snapshot().activities
    c.activity.publish({ type: "codepuppy.network.notice", requestID: "r3", destination: { host: "outside.test", port: 443 }, state: "timed-out", sessions: [activitySession(activities[0]!)], activities, attribution: "unknown" })
    return { content: "original" }
  })
  c.activity.publish({ type: "codepuppy.network.notice", requestID: "r3", destination: { host: "outside.test", port: 443 }, state: "allowed", sessions: [], activities: [], attribution: "unknown" })
  const after = { status: "completed" as const, result: result as Record<string, unknown> }
  expect(c.bridge.network.attachResult(after)).toBe(false)
  expect(after.result).toEqual({ content: "original" })
  c.bridge.network.receive({ type: "codepuppy.network.notice", requestID: "r4", destination: { host: "outside.test", port: 443 }, state: "unavailable", sessions: [{ generation: 1, sessionID: "ses_a", directory: "/project" }], activities: [], attribution: "unknown" })
  c.bridge.network.receive({ type: "codepuppy.network.attached", generation: 2 })
  c.bridge.network.context("/project", next)
  expect(next.system).toEqual([])
})

// The shipped ext bundle carries its own Tool.Error class (scripts/build.ts, ADR-006): the engine's Promise adapter hands
// execute.after a Tool.Error of its own, never the object the ext threw. 2026-11-28 probe through the real host and adapter:
// with the bundled tracker attachResult returned false and the failure kept only "fetch failed".
for (const layout of ["source", "separately bundled"] as const)
  it.live(`${layout} ext: a failed call keeps the network notice through the engine's adapter`, () => Effect.gen(function* () {
    const module = layout === "source" ? sourceEgress : yield* Effect.promise(separatelyBundledNetworkEgress)
    let entered: unknown
    const egress = module.createNetworkEgress({
      send: async (build) => {
        const message = build(1) as { type: string; op?: string; activity?: unknown }
        if (message.type === "codepuppy.network.activity" && message.op === "enter") entered = message.activity
        return { ok: true } as never
      },
      log: () => {},
    })
    egress.receive({ type: "codepuppy.network.attached", generation: 1 } as never)
    const after: Array<{ attached: boolean; message: string; metadata: unknown }> = []
    yield* activate({
      id: `network-egress-${layout}`,
      async setup(context) {
        await context.tool.hook("execute.after", async (event) => {
          if (event.tool !== "egress_fetch" || event.status !== "error") return
          const attached = egress.attachResult(event as never)
          after.push({ attached, message: event.error.message, metadata: event.error.metadata })
        })
        await context.tool.transform((editor) => editor.add({
          name: "egress_fetch", description: "fetch", input: { type: "object", properties: {} }, options: { codemode: false },
          execute: (_input, call) => egress.run("/project", "egress_fetch", { sessionID: call.sessionID, messageID: call.messageID, id: call.id }, async () => {
            await Promise.resolve()
            egress.receive({ type: "codepuppy.network.notice", requestID: "r1", destination: { host: "outside.test", port: 443 }, state: "denied", detail: "user-denied", sessions: [{ generation: 1, directory: "/project", sessionID: call.sessionID }], activities: [entered], attribution: "unknown" } as never)
            throw new Error("fetch failed")
          }) as never,
        }))
      },
    })
    yield* (yield* Plugins.Service).awaitActivation
    const snapshot = yield* (yield* Tools.Service).snapshot()
    const exit = yield* snapshot.execute({ sessionID: "ses_egress", agent: "build" as never, messageID: "msg_egress" as never, call: { type: "tool-call", id: "call_egress", name: "egress_fetch", input: {} } } as never).pipe(Effect.exit)
    expect(after).toEqual([{ attached: true, message: `fetch failed\n\n${DENIED_NOTE}`, metadata: undefined }])
    // The call fails with the engine's own Tool.Error, carrying the notice and no marker left in its metadata.
    const failure = exit._tag === "Failure" ? Cause.squash(exit.cause) : undefined
    expect({ engineClass: failure instanceof Tool.Error, message: (failure as Tool.Error | undefined)?.message, metadata: (failure as Tool.Error | undefined)?.metadata }).toEqual({ engineClass: true, message: `fetch failed\n\n${DENIED_NOTE}`, metadata: undefined })
  }))

// AC-12 through a real session turn: the model reads a failed call as the session error core derives from it, and a
// thrown error with a cause is derived from that cause (core/src/session/to-session-error.ts). 2026-11-28 (#1761 lane):
// the model received `{"type":"unknown","message":"fetch failed"}` without the network-protection sentence.
for (const layout of ["source", "separately bundled"] as const)
  for (const injected of [true, false])
    packageIt.live(`${layout} ext: the model reads the network notice on a failed call whose error has a cause${injected ? "" : " (control: no injection)"}`, () => Effect.gen(function* () {
      const module = layout === "source" ? sourceEgress : yield* Effect.promise(separatelyBundledNetworkEgress)
      let entered: unknown
      const egress = module.createNetworkEgress({
        send: async (build) => {
          const message = build(1) as { type: string; op?: string; activity?: unknown }
          if (message.type === "codepuppy.network.activity" && message.op === "enter") entered = message.activity
          return { ok: true } as never
        },
        log: () => {},
      })
      egress.receive({ type: "codepuppy.network.attached", generation: 1 } as never)
      const sdk = yield* SdkPlugins.Service
      yield* sdk.register(PluginPromise.fromPromise({
        id: `network-egress-turn-${layout}-${injected}`,
        async setup(context) {
          await context.tool.hook("execute.after", async (event) => {
            if (injected && event.tool === "egress_fetch" && event.status === "error") egress.attachResult(event as never)
          })
          await context.tool.transform((editor) => editor.add({
            name: "egress_fetch", description: "fetch", input: { type: "object", properties: {} }, options: { codemode: false },
            execute: (_input, call) => egress.run("/project", "egress_fetch", { sessionID: call.sessionID, messageID: call.messageID, id: call.id }, async () => {
              await Promise.resolve()
              egress.receive({ type: "codepuppy.network.notice", requestID: "r1", destination: { host: "outside.test", port: 443 }, state: "denied", detail: "user-denied", sessions: [{ generation: 1, directory: "/project", sessionID: call.sessionID }], activities: [entered], attribution: "unknown" } as never)
              throw new TypeError("fetch failed", { cause: new globalThis.Error("connect ECONNREFUSED") })
            }) as never,
          }))
        },
      }))
      yield* (yield* Plugins.Service).awaitActivation
      yield* (yield* Tools.Service).reload()
      const location = yield* Location.Service
      const sessions = yield* Session.Service
      const session = yield* sessions.create({ location: { directory: location.directory }, title: "Egress", agent: "build", model: { providerID: "test", id: "picked" } } as never)
      const llm = yield* TestLLM.Test
      yield* llm.push(TestLLM.toolCall("call_egress_turn", "egress_fetch", {}), TestLLM.text("Done", "egress-done"))
      yield* sessions.prompt({ sessionID: session.id, text: "fetch it" })
      yield* sessions.wait(session.id)
      const followUp = JSON.stringify((yield* llm.requests())[1]?.messages)
      expect(followUp).toContain("fetch failed")
      expect(followUp.includes(JSON.stringify(DENIED_NOTE).slice(1, -1))).toBe(injected)
    }))

// `#1757`:给模型的说明按这次通知的态与原因各一句,六句都在注入清单里登记(两个 sink 各一条),不拼字符串。
test("#1757 六种情形各一句、彼此不同，且每句都已登记在系统与工具失败两处", () => {
  const situations = [
    networkEgressNote("waiting"),
    networkEgressNote("denied", "user-denied"),
    networkEgressNote("denied", "non-public"),
    networkEgressNote("denied", "this-computer"),
    networkEgressNote("timed-out"),
    networkEgressNote("unavailable"),
  ]
  expect(new Set(situations).size).toBe(6)
  const registered = (sink: string) => new Set(CONTEXT_INJECTIONS.filter((fragment) => fragment.sink === sink && fragment.kind === "text").map((fragment) => (fragment as { text: string }).text))
  for (const sentence of situations) {
    expect(registered("system").has(sentence)).toBe(true)
    expect(registered("tool-failure").has(sentence)).toBe(true)
  }
  expect(networkEgressNote("denied", "user-denied")).toContain("拒绝")
  expect(networkEgressNote("denied", "non-public")).toContain("公网")
  // 在哪里放行:档位的名字就是界面上的那个(`permission.tier.ask`)。
  expect(networkEgressNote("denied", "non-public")).toContain("「请求审批」")
  expect(networkEgressNote("denied", "this-computer")).toContain("自己的电脑")
})

test("#1757 被拒的结果按最后一次通知的原因取句：用户拒绝与非公网分得开", async () => {
  const c = connected()
  await c.bridge.network.settled()
  const failure = () => new Tool.Error({ message: "fetch failed" })
  const deniedWith = async (requestID: string, detail: "user-denied" | "non-public" | "this-computer") => {
    let caught: unknown
    try {
      await c.bridge.network.run("/project", "webfetch", { sessionID: "ses_a", messageID: "msg_a", id: requestID }, async () => {
        const activities = c.activity.snapshot().activities
        c.activity.publish({ type: "codepuppy.network.notice", requestID, destination: { host: "outside.test", port: 443 }, state: "waiting", sessions: [activitySession(activities[0]!)], activities, attribution: "unknown" })
        c.activity.publish({ type: "codepuppy.network.notice", requestID, destination: { host: "outside.test", port: 443 }, state: "denied", detail, sessions: [activitySession(activities[0]!)], activities, attribution: "unknown" })
        throw failure()
      })
    } catch (error) { caught = error }
    const event = { status: "error" as const, error: caught as Tool.Error }
    c.bridge.network.attachResult(event)
    return event.error.message
  }
  expect(await deniedWith("r_user", "user-denied")).toBe(`fetch failed\n\n${networkEgressNote("denied", "user-denied")}`)
  expect(await deniedWith("r_private", "non-public")).toBe(`fetch failed\n\n${networkEgressNote("denied", "non-public")}`)
  expect(await deniedWith("r_here", "this-computer")).toBe(`fetch failed\n\n${networkEgressNote("denied", "this-computer")}`)
})

packageIt.live("two Locations watching shells: only the Location owning the session reports shell start and end", () => Effect.gen(function* () {
  const { mkdtempSync, realpathSync, rmSync } = yield* Effect.promise(() => import("node:fs"))
  const { tmpdir } = yield* Effect.promise(() => import("node:os"))
  const { join } = yield* Effect.promise(() => import("node:path"))
  const { LocationServiceMap } = yield* Effect.promise(() => import("../../core/src/location-service-map.ts"))
  const { Shell } = yield* Effect.promise(() => import("../../core/src/shell.ts"))

  const defaultDir = (yield* Location.Service).directory
  const projectDir = realpathSync(mkdtempSync(join(tmpdir(), "cp-egress-loc-")))
  yield* Effect.addFinalizer(() => Effect.sync(() => rmSync(projectDir, { recursive: true, force: true })))

  const sent: Array<{ op: string; directory: string; shellID: string }> = []
  const egress = sourceEgress.createNetworkEgress({
    send: async (build) => {
      const msg = build(1)
      if (msg.type === "codepuppy.network.activity" && msg.activity.kind === "shell")
        sent.push({ op: msg.op, directory: msg.activity.session.directory, shellID: msg.activity.shellID })
      return { type: "codepuppy.network.activity.reply", id: 1, seq: msg.seq, ok: true }
    },
    log: () => {},
  })
  egress.receive({ type: "codepuppy.network.attached", generation: 1 })

  const sdk = yield* SdkPlugins.Service
  const cleanups: Array<() => void> = []
  yield* Effect.addFinalizer(() => Effect.sync(() => cleanups.forEach((fn) => fn())))
  yield* sdk.register(PluginPromise.fromPromise({
    id: "network-egress-two-locations",
    setup(context) {
      const stop = egress.watch(context)
      cleanups.push(stop)
      return stop
    },
  }))

  const locations = yield* LocationServiceMap.Service
  // Boot the default Location first, then the project Location.
  yield* Effect.gen(function* () {
    yield* (yield* Plugins.Service).awaitActivation
  }).pipe(Effect.provide(locations.get({ directory: defaultDir })))

  let createdShellID = ""
  yield* Effect.gen(function* () {
    yield* (yield* Plugins.Service).awaitActivation
    const sessions = yield* Session.Service
    const session = yield* sessions.create({
      location: { directory: projectDir as never },
      title: "Two locations",
      agent: "build" as never,
    } as never)
    const shell = yield* Shell.Service
    const info = yield* shell.create({
      command: "sleep 0.05",
      cwd: projectDir,
      shell: "/bin/sh",
      metadata: { sessionID: session.id },
    })
    createdShellID = info.id
    yield* shell.wait(info.id)
  }).pipe(Effect.provide(locations.get({ directory: projectDir as never })))

  // Allow both Location event loops to drain shell.created and shell.exited.
  yield* Effect.sleep("80 millis")
  yield* Effect.promise(() => egress.settled())

  expect(sent).toEqual([
    { op: "enter", directory: projectDir, shellID: createdShellID },
    { op: "leave", directory: projectDir, shellID: createdShellID },
  ])
}))

packageIt.live("the engine's own order: a Location that closes takes its commands with it, and one whose extension is loaded again keeps them", () => Effect.gen(function* () {
  const { mkdtempSync, realpathSync, rmSync } = yield* Effect.promise(() => import("node:fs"))
  const { tmpdir } = yield* Effect.promise(() => import("node:os"))
  const { join } = yield* Effect.promise(() => import("node:path"))
  const { LocationServiceMap } = yield* Effect.promise(() => import("../../core/src/location-service-map.ts"))
  const { Shell } = yield* Effect.promise(() => import("../../core/src/shell.ts"))
  const project = { directory: realpathSync(mkdtempSync(join(tmpdir(), "cp-egress-close-"))) as never }
  yield* Effect.addFinalizer(() => Effect.sync(() => rmSync(project.directory, { recursive: true, force: true })))

  const sent: string[] = []
  const egress = sourceEgress.createNetworkEgress({
    send: async (build) => {
      const message = build(1)
      if (message.type === "codepuppy.network.activity" && message.activity.kind === "shell") sent.push(`${message.op} ${message.activity.shellID}`)
      return { type: "codepuppy.network.activity.reply", id: 1, seq: message.seq, ok: true }
    },
    log: () => {},
  })
  egress.receive({ type: "codepuppy.network.attached", generation: 1 })
  const sdk = yield* SdkPlugins.Service
  const loaded: string[] = []
  const load = sdk.register(PluginPromise.fromPromise({
    id: "network-egress-closing",
    setup(context) {
      loaded.push(context.location.directory)
      return egress.watch(context)
    },
  }))
  const until = (holds: () => boolean) => Effect.repeat(Effect.sleep("5 millis"), { while: () => !holds() }).pipe(Effect.timeout("20 seconds"))

  yield* load
  const locations = yield* LocationServiceMap.Service
  const start = (location: { directory: never }) => Effect.gen(function* () {
    yield* (yield* Plugins.Service).awaitActivation
    const session = yield* (yield* Session.Service).create({ location, agent: "build" } as never)
    return (yield* (yield* Shell.Service).create({ command: "sleep 60", cwd: location.directory, shell: "/bin/sh", metadata: { sessionID: session.id } })).id
  }).pipe(Effect.provide(locations.get(location)))
  const [kept, closed] = [yield* start({ directory: (yield* Location.Service).directory as never }), yield* start(project)]
  yield* until(() => sent.length === 2)
  expect(sent).toEqual([`enter ${kept}`, `enter ${closed}`])

  const before = loaded.length
  yield* load
  yield* until(() => loaded.length === before + 2)
  yield* Effect.promise(() => egress.settled())
  expect(sent.slice(2)).toEqual([])

  yield* locations.invalidate(project)
  yield* until(() => sent.length > 2)
  expect(sent.slice(2)).toEqual([`leave ${closed}`])
}))

/** A chat that is asked, in `/a`, and one in Auto beside it, in `/c`, with a call at work: it is asked only for what runs of the first. */
async function beside() {
  const engine = engineProcess()
  await engine.chat("ses_ask", "/a", "ask")
  await engine.chat("ses_auto", "/c", "allow")
  const a = await engine.open("/a")
  const c = await engine.open("/c")
  const auto = engine.call(c, "ses_auto", "call_1")
  /** Whether the next connection asks, once the host has the next whole report. */
  const asks = async () => {
    await engine.settled()
    await engine.call("/c", "ses_auto", "call_2").done()
    await engine.settled()
    return !(await engine.passes())
  }
  expect(await asks()).toBe(false)
  return { engine, a, c, auto, asks }
}

test("a command of which nobody says where it runs asks until its end, wherever its chat goes and whichever Location it is in then closes", async () => {
  const { engine, a, asks } = await beside()
  const b = await engine.open("/b")
  engine.start("sh_own", a, "ses_ask", { saidBy: "nobody" })
  // Its chat is in /b before anybody hears of the move.
  engine.sessions.get("ses_ask")!.directory = "/b"
  expect(await asks()).toBe(true)
  engine.move("ses_ask", "/b")
  await engine.close(b)
  expect([engine.shells.has("sh_own"), await asks()]).toEqual([true, true])
  engine.end("sh_own")
  expect(await asks()).toBe(false)
})

test("a command of which nobody says where it runs is over when every Location is closed that was open when it began", async () => {
  const { engine, a, c, auto, asks } = await beside()
  engine.start("sh_own", a, "ses_ask", { saidBy: "nobody" })
  await engine.settled()
  await engine.close(a)
  expect(await asks()).toBe(true)
  engine.evict(c)
  engine.call(await engine.open("/c"), "ses_auto", "call_1")
  expect(await asks()).toBe(true)
  await auto.done()
  await engine.close(c)
  expect(await asks()).toBe(false)
})

for (const saidBy of ["Location", "event", "nobody"] as const)
  test(`an old and a new opening of one folder are two: a command of the new one asks after the old one closed (its start is said by ${saidBy})`, async () => {
    const { engine, a, asks } = await beside()
    const step = engine.call(a, "ses_ask", "call_1")
    engine.evict(a)
    const next = await engine.open("/a")
    engine.start("sh_own", next, "ses_ask", { saidBy })
    await engine.settled()
    await step.done()
    await engine.close(a)
    expect([engine.shells.has("sh_own"), await asks()]).toEqual([true, true])
    await engine.close(next)
    // Only who says where it runs can say that it is over with that.
    expect(await asks()).toBe(saidBy !== "Location")
    engine.end("sh_own")
    expect(await asks()).toBe(false)
  })

for (const isHeard of [true, false])
  test(`a result that says "running" late does not begin a command again whose end was ${isHeard ? "heard" : "heard before its start"}, however many others ended since`, async () => {
    const { engine, asks } = await beside()
    const call = engine.call("/a", "ses_ask", "call_1")
    engine.start("sh_quick", "/a", "ses_ask", { callID: "call_1", isHeard, saidBy: "event" })
    engine.end("sh_quick")
    for (let other = 0; other < 1_030; other++) engine.publish("shell.exited", { id: `sh_${other}` })
    expect(await asks()).toBe(true)
    await call.done({ status: "running", shellID: "sh_quick" })
    expect([running().commands(), await asks()]).toEqual([[], false])
  })

test("a Location takes its own commands with it when it closes, and none when its extension alone is loaded again", async () => {
  const { engine, a, asks } = await beside()
  const call = engine.call("/a", "ses_ask", "call_1")
  engine.start("sh_a", "/a", "ses_ask", { callID: "call_1" })
  engine.start("sh_own", "/a", "ses_ask")
  engine.start("sh_c", "/c", "ses_auto", { callID: "call_1" })
  await engine.settled()
  await call.done()
  await engine.loadAgain(a)
  await engine.settled()
  expect(engine.shellsAtHost().toSorted()).toEqual(["/a sh_a", "/a sh_own", "/c sh_c"])

  await engine.close(a)
  expect([await asks(), engine.shellsAtHost()]).toEqual([false, ["/c sh_c"]])
  await engine.open("/a")
  expect([await asks(), engine.shellsAtHost()]).toEqual([false, ["/c sh_c"]])
})

for (const isHeardByBoth of [false, true])
  test(`a Location that is opened again while a step of the old one goes on keeps its commands apart (the engine says that it closes the old one ${isHeardByBoth ? "after" : "before"} that)`, async () => {
    const engine = engineProcess()
    await engine.chat("ses_old", "/a", "allow")
    await engine.chat("ses_new", "/a", "allow")
    const old = await engine.open("/a")
    const step = engine.call(old, "ses_old", "call_1")
    if (!isHeardByBoth) engine.evict(old)
    const next = await engine.open("/a")
    if (isHeardByBoth) engine.evict(old)
    // The same names in another chat: only the call that runs says which of the two has it.
    const other = engine.call(next, "ses_new", "call_1")
    engine.start("sh_old", old, "ses_old", { callID: "call_1", saidBy: "event" })
    engine.start("sh_new", next, "ses_new", { callID: "call_1", saidBy: "event" })
    await engine.settled()
    // The extension is loaded again in both. The step keeps the old one, so what that runs goes on.
    await engine.loadAgain(old)
    await engine.loadAgain(next)
    await engine.settled()
    expect(engine.shellsAtHost()).toEqual(["/a sh_old", "/a sh_new"])
    await step.done({ status: "running", shellID: "sh_old" })
    await engine.close(old)
    await engine.settled()
    expect(engine.shellsAtHost()).toEqual(["/a sh_new"])
    // Also when nothing else is at work in the new one: what was said of the old one is not said of this.
    await other.done({ status: "running", shellID: "sh_new" })
    await engine.loadAgain(next)
    await engine.settled()
    expect(engine.shellsAtHost()).toEqual(["/a sh_new"])
  })
