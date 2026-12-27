import { afterEach, expect, setSystemTime, test } from "bun:test"
import { Effect } from "effect"
import { TestLLM } from "../../../ai/src/testing"
import { StreamEvent } from "../../../ai/src/schema/events"
import { SdkPlugins } from "../../../core/src/plugin/sdk"
import { PluginPromise } from "../../../core/src/plugin/promise"
import { LocationServiceMap } from "../../../core/src/location-service-map"
import { Plugin } from "../../../core/src/plugin"
import { Agent } from "../../../core/src/agent"
import { Session } from "../../../core/src/session"
import { PluginHooks } from "../../../core/src/plugin/hooks"
import { Location } from "../../../core/src/location"
import { Bus } from "../../../core/src/bus"
import type { SessionIdle } from "../../../plugin/src/effect/session"
import { SessionEvent } from "../../../core/src/session/event"
import { Tool } from "../../../core/src/tool"
import { Permission } from "../../../core/src/permission"
import { SessionMessage } from "../../../schema/src/session-message"
import { fenceDecider } from "../../../util/src/codepuppy-execution"
import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"
import { activate, packageIt } from "../plugin-host.harness"
import { registerExecutionPolicy, type ExecutionBinding } from "./execution"
import { driving, engineProcess } from "./running.harness"

afterEach(() => void setSystemTime())

packageIt.live("downgrading to Auto denies command and subagent attempts to select the unsandboxed agent", () =>
  Effect.gen(function* () {
    let dispose: (() => void) | undefined
    yield* activate({
      id: "execution-permission",
      async setup(context) {
        dispose = await registerExecutionPolicy(context, new Map())
        await context.agent.transform((editor) => {
          for (const id of ["build", UNSANDBOXED_AGENT])
            editor.update(id, (agent) => {
              agent.permissions.push({ action: "*", resource: "*", effect: "allow" })
            })
        })
      },
    })
    yield* Effect.addFinalizer(() => Effect.sync(() => dispose?.()))
    const sessions = yield* Session.Service
    const location = yield* Location.Service
    const permission = yield* Permission.Service
    const session = yield* sessions.create({
      location: { directory: location.directory },
      agent: Agent.ID.make(UNSANDBOXED_AGENT),
    })
    yield* sessions.switchAgent({ sessionID: session.id, agent: Agent.ID.make("build") })
    for (const source of [
      undefined,
      { type: "tool" as const, id: Tool.CallID.make("delegate"), messageID: SessionMessage.ID.make("msg_delegate") },
    ]) {
      const result = yield* permission
        .assert({
          sessionID: session.id,
          agent: Agent.ID.make("build"),
          action: "subagent",
          resources: [UNSANDBOXED_AGENT],
          save: [],
          ...(source ? { source } : {}),
        })
        .pipe(Effect.result)
      expect(result).toMatchObject({
        _tag: "Failure",
        failure: { _tag: "Permission.BlockedError", permission: "subagent" },
      })
    }
    expect(yield* permission.list()).toEqual([])
    expect((yield* sessions.get(session.id)).agent).toBe("build")
    yield* permission.assert({
      sessionID: session.id,
      agent: Agent.ID.make("build"),
      action: "subagent",
      resources: ["general"],
      save: [],
    })
    // Explicit per-prompt selection still enters the tier through the normal session selection path.
    yield* sessions.switchAgent({ sessionID: session.id, agent: Agent.ID.make(UNSANDBOXED_AGENT) })
    expect(
      yield* Effect.promise(() =>
        fenceDecider(location.directory)!({
          kind: "session-tool",
          directory: location.directory,
          sessionID: session.id,
          agent: UNSANDBOXED_AGENT,
          messageID: "msg_explicit",
          callID: "read",
          tool: "read",
        }),
      ),
    ).toEqual({ candidate: true, rootSessionID: session.id })
  }),
)

packageIt.live(
  "subagents keep the driving step tier through switches, nesting, background work and independent call identities",
  () =>
    Effect.gen(function* () {
      const bindings = new Map<string, ExecutionBinding>()
      let dispose: (() => void) | undefined
      yield* activate({
        id: "execution-policy",
        async setup(context) {
          dispose = await registerExecutionPolicy(context, bindings)
        },
      })
      yield* Effect.addFinalizer(() => Effect.sync(() => dispose?.()))
      const sessions = yield* Session.Service
      const location = yield* Location.Service
      const hooks = yield* PluginHooks.Service
      const agents = yield* Agent.Service
      const base = yield* agents.get(Agent.ID.make("build"))
      yield* agents.transform((editor) =>
        editor.update(Agent.ID.make(UNSANDBOXED_AGENT), (agent) =>
          Object.assign(agent, base, { id: Agent.ID.make(UNSANDBOXED_AGENT) }),
        ),
      )
      const root = yield* sessions.create({
        location: { directory: location.directory },
        agent: Agent.ID.make(UNSANDBOXED_AGENT),
      })
      const other = yield* sessions.create({
        location: { directory: location.directory },
        agent: Agent.ID.make("build"),
      })
      const child = yield* sessions.create({ location: { directory: location.directory }, parentID: root.id })
      const nested = yield* sessions.create({ location: { directory: location.directory }, parentID: child.id })
      const call = {
        sessionID: root.id,
        agent: Agent.ID.make(UNSANDBOXED_AGENT),
        messageID: SessionMessage.ID.make("msg_driving"),
        id: Tool.CallID.make("same-call"),
        tool: "subagent",
      }
      // The progress payload is the actual subagent.ts admission payload, before Session.prompt.
      yield* hooks.trigger("tool", "execute.progress", {
        ...call,
        metadata: { sessionID: child.id, status: "running" },
      })
      yield* sessions.switchAgent({ sessionID: root.id, agent: Agent.ID.make("build") })
      const decide = (sessionID: typeof root.id, agent: string) =>
        Effect.promise(() =>
          fenceDecider(location.directory)!({
            kind: "session-tool",
            directory: location.directory,
            sessionID,
            agent,
            messageID: "msg_step",
            callID: "child-call",
            tool: "shell",
          }),
        )
      expect(yield* decide(child.id, "general")).toEqual({ candidate: true, rootSessionID: root.id })
      expect(yield* decide(root.id, "build")).toEqual({ candidate: false, reason: "tier" })
      expect(yield* decide(other.id, "build")).toEqual({ candidate: false, reason: "tier" })
      const nestedCall = {
        ...call,
        sessionID: child.id,
        agent: Agent.ID.make("general"),
        messageID: SessionMessage.ID.make("msg_nested"),
      }
      yield* hooks.trigger("tool", "execute.progress", {
        ...nestedCall,
        metadata: { sessionID: nested.id, status: "running" },
      })
      expect(yield* decide(nested.id, "general")).toEqual({ candidate: true, rootSessionID: root.id })
      const bus = yield* Bus.Service
      const ends = (sessionID: typeof root.id) =>
        Effect.gen(function* () {
          yield* bus.publish(SessionEvent.Execution.Succeeded, { sessionID })
          // The policy hears of one end after the other: once it dropped this one it has seen the first.
          bindings.set(other.id, { root: other.id, tier: "build", drivingCallID: "", drivingSessionID: "", drivingMessageID: "" })
          yield* bus.publish(SessionEvent.Execution.Succeeded, { sessionID: other.id })
          yield* Effect.repeat(Effect.yieldNow, { while: () => bindings.has(other.id) }).pipe(Effect.timeout("30 seconds"))
        })
      const idles = (background: SessionIdle["background"]) =>
        hooks.trigger("session", "experimental.idle", { sessionID: child.id, background })
      // A subagent goes idle while the one it started still works. That one's end wakes it, and it goes on as before.
      yield* idles([
        { kind: "subagent", sessionID: child.id, childSessionID: nested.id, agent: "general", description: "nested" },
      ])
      yield* ends(child.id)
      expect(yield* decide(child.id, "general")).toEqual({ candidate: true, rootSessionID: root.id })
      yield* hooks.trigger("tool", "execute.after", {
        ...call,
        input: {},
        status: "completed",
        result: { content: [], metadata: { status: "running" } },
      })
      expect(bindings.has(child.id)).toBe(true)
      yield* hooks.trigger("tool", "execute.after", {
        ...nestedCall,
        input: {},
        status: "completed",
        result: { content: [] },
      })
      expect(bindings.has(child.id)).toBe(true)
      expect(bindings.has(nested.id)).toBe(false)
      const withoutInvocation = yield* sessions.create({
        location: { directory: location.directory },
        parentID: root.id,
      })
      expect(yield* decide(withoutInvocation.id, UNSANDBOXED_AGENT)).toEqual({ candidate: false, reason: "tier" })
      yield* hooks.trigger("tool", "execute.after", {
        ...call,
        sessionID: other.id,
        input: {},
        status: "completed",
        result: { content: [] },
      })
      expect(bindings.has(child.id)).toBe(true)
      yield* hooks.trigger("tool", "execute.after", {
        ...call,
        input: {},
        status: "error",
        error: new Tool.Error({ message: "interrupted" }),
      })
      expect(bindings.has(child.id)).toBe(false)
      yield* hooks.trigger("tool", "execute.progress", {
        ...call,
        metadata: { sessionID: child.id, status: "running" },
      })
      // Its end is the end of the binding only when nothing of it can wake it again.
      yield* idles([{ kind: "shell", sessionID: child.id, shellID: "sh_1", command: "sleep 1" }])
      yield* ends(child.id)
      expect(bindings.has(child.id)).toBe(true)
      yield* idles([])
      yield* ends(child.id)
      expect(bindings.has(child.id)).toBe(false)
      yield* hooks.trigger("tool", "execute.progress", {
        ...call,
        metadata: { sessionID: child.id, status: "running" },
      })
      yield* bus.publish(SessionEvent.Execution.Interrupted, { sessionID: child.id, reason: "user" })
      yield* Effect.repeat(Effect.yieldNow, { while: () => bindings.has(child.id) }).pipe(Effect.timeout("30 seconds"))
      expect(bindings.has(child.id)).toBe(false)
    }),
)

packageIt.live(
  "the real runner freezes all calls in a provider step and uses the selected tier on its next step without restarting",
  () =>
    Effect.gen(function* () {
      const directory = (yield* Location.Service).directory
      const locations = yield* LocationServiceMap.Service
      const sdk = yield* SdkPlugins.Service
      const observed: string[] = []
      yield* sdk.register(
        PluginPromise.fromPromise({
          id: "step-observer",
          async setup(context) {
            await context.agent.transform((editor) =>
              editor.update(UNSANDBOXED_AGENT, (agent) =>
                Object.assign(agent, editor.get("build"), { id: UNSANDBOXED_AGENT }),
              ),
            )
            await context.tool.transform((editor) =>
              editor.add({
                name: "read",
                description: "Observe a step",
                options: { codemode: false },
                input: { type: "object", properties: {}, additionalProperties: false },
                async execute(_input, call) {
                  observed.push(call.agent)
                  if (observed.length === 1)
                    await context.session.switchAgent({ sessionID: call.sessionID, agent: "build" })
                  return { content: [{ type: "text", text: "observed" }] }
                },
              }),
            )
          },
        }),
      )
      yield* Effect.gen(function* () {
        const plugins = yield* Plugin.Service
        yield* plugins.awaitActivation
        const sessions = yield* Session.Service
        const location = yield* Location.Service
        const session = yield* sessions.create({
          location: { directory: location.directory },
          title: "Step freeze",
          agent: Agent.ID.make(UNSANDBOXED_AGENT),
          model: { providerID: "test", id: "picked" },
        })
        const other = yield* sessions.create({
          location: { directory: location.directory },
          agent: Agent.ID.make(UNSANDBOXED_AGENT),
        })
        const llm = yield* TestLLM.Test
        yield* llm.push(
          TestLLM.toolCalls(
            StreamEvent.toolCall({ id: "first", name: "read", input: {} }),
            StreamEvent.toolCall({ id: "same-step", name: "read", input: {} }),
          ),
          TestLLM.toolCall("next-step", "read", {}),
          TestLLM.text("done", "done"),
        )
        yield* sessions.prompt({ sessionID: session.id, text: "Observe the permission steps" })
        yield* sessions.wait(session.id)
        expect(observed, JSON.stringify(yield* sessions.context(session.id))).toEqual([
          UNSANDBOXED_AGENT,
          UNSANDBOXED_AGENT,
          "build",
        ])
        expect((yield* sessions.get(other.id)).agent).toBe(UNSANDBOXED_AGENT)
        expect(yield* Session.Service).toBe(sessions)
      }).pipe(Effect.provide(locations.get({ directory })))
    }),
)

packageIt.live(
  "a second Location hearing session.execution.succeeded never drops a subagent binding kept alive by background work",
  () =>
    Effect.gen(function* () {
      const { mkdtempSync, realpathSync, rmSync } = yield* Effect.promise(() => import("node:fs"))
      const { tmpdir } = yield* Effect.promise(() => import("node:os"))
      const { join } = yield* Effect.promise(() => import("node:path"))

      const defaultDir = (yield* Location.Service).directory
      const projectDir = realpathSync(mkdtempSync(join(tmpdir(), "cp-exec-loc-")))
      yield* Effect.addFinalizer(() => Effect.sync(() => rmSync(projectDir, { recursive: true, force: true })))

      const bindings = new Map<string, ExecutionBinding>()
      const cleanups: Array<() => void> = []
      yield* Effect.addFinalizer(() => Effect.sync(() => cleanups.forEach((fn) => fn())))
      const sdk = yield* SdkPlugins.Service
      yield* sdk.register(
        PluginPromise.fromPromise({
          id: "execution-two-locations",
          async setup(context) {
            const stop = await registerExecutionPolicy(context, bindings)
            cleanups.push(stop)
            return stop
          },
        }),
      )

      const locations = yield* LocationServiceMap.Service
      yield* Effect.gen(function* () {
        yield* (yield* Plugin.Service).awaitActivation
      }).pipe(Effect.provide(locations.get({ directory: defaultDir })))

      let childID = ""
      yield* Effect.gen(function* () {
        yield* (yield* Plugin.Service).awaitActivation
        const sessions = yield* Session.Service
        const hooks = yield* PluginHooks.Service
        const bus = yield* Bus.Service
        const root = yield* sessions.create({
          location: { directory: projectDir as never },
          agent: Agent.ID.make(UNSANDBOXED_AGENT),
        })
        const child = yield* sessions.create({
          location: { directory: projectDir as never },
          parentID: root.id,
        })
        childID = child.id
        yield* hooks.trigger("tool", "execute.progress", {
          sessionID: root.id,
          agent: Agent.ID.make(UNSANDBOXED_AGENT),
          messageID: SessionMessage.ID.make("msg_parent"),
          id: Tool.CallID.make("call_sub"),
          tool: "subagent",
          metadata: { sessionID: child.id, status: "running" },
        })
        const idle: SessionIdle = {
          sessionID: child.id,
          background: [{ kind: "shell", id: "sh_bg", command: "sleep 5" }] as never,
        }
        yield* hooks.trigger("session", "experimental.idle", idle)
        yield* bus.publish(SessionEvent.Execution.Succeeded, { sessionID: child.id })
      }).pipe(Effect.provide(locations.get({ directory: projectDir as never })))

      yield* Effect.sleep("80 millis")
      expect(bindings.has(childID)).toBe(true)
    }),
)

test("a subagent that moved with its chat is over when it ends in the other Location", async () => {
  const engine = engineProcess()
  engine.sessions.set("ses_chat", { directory: "/a" })
  engine.sessions.set("ses_child", { directory: "/a", parentID: "ses_chat" })
  const a = await engine.open("/a")
  const b = await engine.open("/b")
  await a.hooks.get("execute.progress")!(driving("ses_child", "ses_chat"))
  const background = [{ kind: "shell", sessionID: "ses_child", shellID: "sh_1", command: "sleep 1" }]
  await a.hooks.get("experimental.idle")!({ sessionID: "ses_child", background })
  engine.publish("session.execution.succeeded", { sessionID: "ses_child" }, { directory: "/a" })
  await engine.settled()
  expect(engine.bindings.has("ses_child")).toBe(true)

  for (const session of engine.sessions.keys()) engine.move(session, "/b")
  await b.hooks.get("experimental.idle")!({ sessionID: "ses_child", background: [] })
  engine.publish("session.execution.succeeded", { sessionID: "ses_child" }, { directory: "/b" })
  await engine.settled()
  expect([...engine.bindings.keys()]).toEqual([])
})

test("a subagent that waits for a command is over when the Location of that command closes", async () => {
  const engine = engineProcess()
  engine.sessions.set("ses_chat", { directory: "/a" })
  engine.sessions.set("ses_child", { directory: "/a", parentID: "ses_chat" })
  engine.sessions.set("ses_other", { directory: "/b", parentID: "ses_chat" })
  const a = await engine.open("/a")
  const b = await engine.open("/b")
  for (const [location, child] of [[a, "ses_child"], [b, "ses_other"]] as const) {
    await location.hooks.get("execute.progress")!(driving(child, "ses_chat"))
    engine.start(`sh_${child}`, location.directory, child, { callID: "call_1" })
    await location.hooks.get("experimental.idle")!({ sessionID: child, background: [{ kind: "shell", sessionID: child, shellID: `sh_${child}`, command: "sleep 1" }] })
    engine.publish("session.execution.succeeded", { sessionID: child }, { directory: location.directory })
  }
  await engine.settled()
  await engine.loadAgain(a)
  expect([...engine.bindings.keys()]).toEqual(["ses_child", "ses_other"])
  await engine.close(a)
  await engine.settled()
  expect([...engine.bindings.keys()]).toEqual(["ses_other"])
})

test("a turn that fails leaves the subagent only what still runs", async () => {
  const engine = engineProcess()
  engine.sessions.set("ses_chat", { directory: "/a" })
  engine.sessions.set("ses_child", { directory: "/a", parentID: "ses_chat" })
  const a = await engine.open("/a")
  await a.hooks.get("execute.progress")!(driving("ses_child", "ses_chat"))
  engine.start("sh_1", "/a", "ses_child", { callID: "call_1" })
  await a.hooks.get("experimental.idle")!({ sessionID: "ses_child", background: [{ kind: "shell", sessionID: "ses_child", shellID: "sh_1", command: "sleep 1" }] })
  engine.publish("session.execution.failed", { sessionID: "ses_child" }, { directory: "/a" })
  await engine.settled()
  expect(engine.bindings.has("ses_child")).toBe(true)
  // Its end wakes the subagent, and that turn fails too.
  engine.end("sh_1")
  engine.publish("session.execution.started", { sessionID: "ses_child" }, { directory: "/a" })
  engine.publish("session.execution.failed", { sessionID: "ses_child" }, { directory: "/a" })
  await engine.settled()
  expect(engine.bindings.has("ses_child")).toBe(false)
})
