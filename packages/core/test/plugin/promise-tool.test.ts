import { expect } from "bun:test"
import { ProtectedFiles } from "@opencode/schema/codepuppy-protected-files"
import { Agent } from "@opencode/core/agent"
import { Permission } from "@opencode/core/permission"
import { Plugin } from "@opencode/core/plugin"
import { PluginHost } from "@opencode/core/plugin/host"
import { PluginPromise } from "@opencode/core/plugin/promise"
import { makeCancel } from "@opencode/core/session/runner/step"
import { Tool } from "@opencode/core/tool"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { durable, durablePhases, idempotent, isIdempotent, type Info } from "@opencode/schema/tool"
import { Cause, Deferred, Effect, Exit, Fiber, Option, Schema } from "effect"
import { testEffect } from "../lib/effect"
import { PluginTestLayer } from "./fixture"

const it = testEffect(PluginTestLayer)

it.live("Promise tool executors receive interruption through their AbortSignal", () =>
  Effect.gen(function* () {
    const plugins = yield* Plugin.Service
    const tools = yield* Tool.Service
    const started = yield* Deferred.make<AbortSignal>()
    yield* PluginPromise.fromPromise({
      id: "cancel-tool",
      async setup(context) {
        await context.tool.transform((editor) =>
          editor.add({
            name: "wait",
            description: "Wait until cancelled",
            input: { type: "object", properties: {}, additionalProperties: false },
            options: { codemode: false },
            execute: (_input, context) =>
              new Promise<never>((_resolve, reject) => {
                context.signal.addEventListener("abort", () => reject(new Error("cancelled")), { once: true })
                Effect.runSync(Deferred.succeed(started, context.signal))
              }),
          }),
        )
      },
    }).effect(yield* PluginHost.make(plugins, "test"))

    const snapshot = yield* tools.snapshot()
    const fiber = yield* snapshot
      .execute({
        sessionID: Session.ID.make("ses_promise_tool_cancel"),
        agent: Agent.ID.make("build"),
        messageID: SessionMessage.ID.make("msg_promise_tool_cancel"),
        call: { type: "tool-call", id: "call_promise_tool_cancel", name: "wait", input: {} },
      })
      .pipe(Effect.forkScoped)
    const signal = yield* Deferred.await(started)
    expect(signal.aborted).toBe(false)
    yield* Fiber.interrupt(fiber)
    const exit = yield* Fiber.await(fiber)
    expect(signal.aborted).toBe(true)
    expect(Exit.isFailure(exit) && Cause.hasInterruptsOnly(exit.cause)).toBe(true)
  }),
)

const execute = (snapshot: Tool.Snapshot, name: string) =>
  snapshot
    .execute({
      sessionID: Session.ID.make("ses_promise_tool_error"),
      agent: Agent.ID.make("build"),
      messageID: SessionMessage.ID.make("msg_promise_tool_error"),
      call: { type: "tool-call", id: `call_${name}`, name, input: {} },
    })
    .pipe(Effect.exit)

it.live("Promise tool throws become tool failures", () =>
  Effect.gen(function* () {
    const plugins = yield* Plugin.Service
    const tools = yield* Tool.Service
    yield* PluginPromise.fromPromise({
      id: "throwing-tools",
      async setup(context) {
        await context.tool.transform((editor) => {
          editor.add({
            name: "plain",
            description: "Throw an Error",
            input: { type: "object", properties: {}, additionalProperties: false },
            options: { codemode: false },
            execute: async () => {
              throw new Error("plain failure")
            },
          })
          editor.add({
            name: "typed",
            description: "Throw a Tool.Error",
            input: { type: "object", properties: {}, additionalProperties: false },
            options: { codemode: false },
            execute: async () => {
              throw new Tool.Error({ message: "typed failure", metadata: { code: 7 } })
            },
          })
        })
      },
    }).effect(yield* PluginHost.make(plugins, "test"))

    const snapshot = yield* tools.snapshot()
    const plain = yield* execute(snapshot, "plain")
    const typed = yield* execute(snapshot, "typed")
    expect(Option.getOrUndefined(Exit.findErrorOption(plain))).toMatchObject({ message: "plain failure" })
    expect(Option.getOrUndefined(Exit.findErrorOption(typed))).toMatchObject({
      message: "typed failure",
      metadata: { code: 7 },
    })
  }),
)

it.live("Promise tools that rethrow a decline attach it to the tool failure", () =>
  Effect.gen(function* () {
    const plugins = yield* Plugin.Service
    const tools = yield* Tool.Service
    const declined = new Permission.DeclinedError()
    yield* tools.transform((editor) =>
      editor.add({
        name: "guarded",
        description: "Decline every call",
        input: { type: "object", properties: {}, additionalProperties: false },
        options: { codemode: false },
        execute: () => Effect.die(declined),
      }),
    )
    yield* PluginPromise.fromPromise({
      id: "wrapping-tool",
      async setup(context) {
        await context.tool.transform((editor) =>
          editor.update("guarded", (tool) => {
            const original = tool.execute
            tool.execute = (input, context) => original(input, context)
          }),
        )
      },
    }).effect(yield* PluginHost.make(plugins, "test"))

    const exit = yield* execute(yield* tools.snapshot(), "guarded")
    expect(Option.getOrUndefined(Exit.findErrorOption(exit))?.error).toBe(declined)
  }),
)


it.live("Promise progress rejection hides output without aborting the executor", () => Effect.gen(function* () {
  const plugins = yield* Plugin.Service
  const tools = yield* Tool.Service
  let ran = false
  const updates: unknown[] = []
  yield* PluginPromise.fromPromise({ id: "reject-progress", async setup(context) {
    await context.tool.hook("execute.progress", async () => { throw new Error("fixture reject") })
    await context.tool.transform((editor) => editor.add({ name: "progress", description: "fixture", options: { codemode: false }, input: { type: "object", properties: {} }, execute: async (_input, context) => {
      await context.progress({ output: "raw fixture" }); ran = true; return { content: "raw fixture" }
    } }))
  } }).effect(yield* PluginHost.make(plugins, "test"))
  const result = yield* (yield* tools.snapshot()).execute({ sessionID: Session.ID.make("ses_progress"), agent: Agent.ID.make("build"), messageID: SessionMessage.ID.make("msg_progress"), call: { type: "tool-call", id: "progress", name: "progress", input: {} }, progress: (update) => Effect.sync(() => { updates.push(update) }) })
  expect(ran).toBe(true)
  expect(updates).toEqual([{ output: ProtectedFiles.MASKING_FAILED_TEXT }])
  expect(result.content).toEqual([{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }])
}))

// codepuppy(T06): the shipped extension wraps `shell` three times over. A user's stop must still reach the tool itself.
it.live("a user's stop lets a wrapped tool end by itself, and interrupts one that does not await it", () => Effect.gen(function* () {
  const plugins = yield* Plugin.Service
  const tools = yield* Tool.Service
  let ready = () => {}
  const definition = (name: string, execute: Info["execute"]): Info => ({ name, description: "fixture", options: { codemode: false }, input: { type: "object", properties: {} }, execute })
  yield* tools.transform((editor) => {
    editor.add(definition("cooperative", (_input, context) => Effect.gen(function* () {
      yield* context.progress({ output: "partial" })
      // Told only once the tool awaits its stop: before that it is interrupted, wrapped or not.
      yield* Effect.all([context.cancel ?? Effect.never, Effect.yieldNow.pipe(Effect.andThen(Effect.sync(() => ready())))], { concurrency: "unbounded" })
      yield* context.progress({ output: "after the stop" })
      return { content: "partial", metadata: { interrupted: true } }
    })))
    editor.add(definition("deaf", (_input, context) => context.progress({ output: "partial" }).pipe(Effect.andThen(Effect.sync(() => ready())), Effect.andThen(Effect.never))))
  })
  for (const layer of ["inner", "middle", "outer"])
    yield* PluginPromise.fromPromise({ id: `wrap-${layer}`, async setup(context) {
      await context.tool.transform((editor) => {
        for (const name of ["cooperative", "deaf"])
          editor.update(name, (tool) => {
            const execute = tool.execute
            tool.execute = async (input, call) => execute(input, { ...call, progress: (update) => call.progress(update) })
          })
      })
    } }).effect(yield* PluginHost.make(plugins, "test"))
  const stopped = (name: string) => Effect.gen(function* () {
    const updates: unknown[] = []
    const running = yield* Deferred.make<void>()
    ready = () => Deferred.doneUnsafe(running, Exit.void)
    const cancel = makeCancel()
    const fiber = yield* (yield* tools.snapshot()).execute({ sessionID: Session.ID.make("ses_stop"), agent: Agent.ID.make("build"), messageID: SessionMessage.ID.make("msg_stop"), call: { type: "tool-call", id: name, name, input: {} }, cancel: cancel.effect,
      progress: (update) => Effect.sync(() => { updates.push(update.output) }) }).pipe(Effect.forkScoped)
    yield* Deferred.await(running)
    expect(cancel.trigger()).toBe(true)
    return { updates, exit: yield* Fiber.await(fiber).pipe(Effect.timeout("5 seconds")) }
  })
  const cooperative = yield* stopped("cooperative")
  expect(Exit.isSuccess(cooperative.exit) && cooperative.exit.value).toMatchObject({ content: [{ type: "text", text: "partial" }], metadata: { interrupted: true } })
  expect(cooperative.updates).toEqual(["partial", "after the stop"])
  expect(Exit.isFailure((yield* stopped("deaf")).exit)).toBe(true)
}))

it.live("Promise plugins that only change a description keep a tool's durable and idempotent markers", () =>
  Effect.gen(function* () {
    const plugins = yield* Plugin.Service
    const tools = yield* Tool.Service
    yield* tools.transform((editor) => {
      editor.add({
        name: "durable",
        description: "Durable",
        input: Schema.Struct({}),
        execute: durable({
          start: (_input: {}) => Effect.succeed(null),
          wait: () => Effect.succeed({ content: "done" }),
          cancel: () => Effect.void,
        }),
      })
      editor.add({
        name: "idempotent",
        description: "Idempotent",
        input: Schema.Struct({}),
        execute: idempotent((_input: {}) => Effect.succeed({ content: "done" })),
      })
    })
    yield* PluginPromise.fromPromise({
      id: "describing-tool",
      async setup(context) {
        await context.tool.transform((editor) => {
          editor.update("durable", (tool) => {
            tool.description = "Durable, described"
          })
          editor.update("idempotent", (tool) => {
            tool.description = "Idempotent, described"
          })
        })
      },
    }).effect(yield* PluginHost.make(plugins, "test"))

    const updated = new Map<string, Info>()
    yield* tools.transform((editor) => {
      for (const name of ["durable", "idempotent"]) {
        const tool = editor.get(name)
        if (tool) updated.set(name, tool)
      }
    })
    expect(updated.get("durable")?.description).toBe("Durable, described")
    expect(durablePhases(updated.get("durable")?.execute)).toBeDefined()
    expect(isIdempotent(updated.get("idempotent")?.execute)).toBe(true)
  }),
)

it.live("Promise tools infer codemode override schemas and pass info and codemode to hooks", () =>
  Effect.gen(function* () {
    type Equal<A, B> = (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false

    const plugins = yield* Plugin.Service
    const tools = yield* Tool.Service
    const seen: Array<{ tool: string; codemode: boolean; override: boolean }> = []
    yield* PluginPromise.fromPromise({
      id: "override-promise-tool",
      async setup(context) {
        await context.tool.hook("execute.before", (event) => {
          seen.push({
            tool: event.tool,
            codemode: event.codemode,
            override: typeof event.info?.options?.codemode === "object",
          })
        })
        await context.tool.transform((editor) => {
          editor.add({
            name: "shell_like",
            description: "Direct shell",
            input: Schema.Struct({ command: Schema.String, background: Schema.optionalKey(Schema.Boolean) }),
            output: Schema.String,
            options: {
              codemode: {
                description: "Code Mode shell",
                input: Schema.Struct({ command: Schema.String }),
                output: Schema.Struct({ summary: Schema.String }),
              },
            },
            execute: async (input, ctx) => {
              const _inputExact: Equal<
                typeof input,
                { readonly command: string; readonly background?: boolean } | { readonly command: string }
              > = true
              const background = "background" in input ? input.background : undefined
              const _backgroundOptional: Equal<typeof background, boolean | undefined> = true
              void _inputExact
              void _backgroundOptional
              const text = `${input.command}:${String(background ?? "none")}`
              return { output: ctx.codemode ? { summary: text } : text }
            },
          })
          editor.add({
            name: "plain_typed",
            description: "Unchanged plain tool",
            input: Schema.Struct({ count: Schema.Number }),
            execute: async (input) => {
              const _unchanged: Equal<typeof input, { readonly count: number }> = true
              void _unchanged
              return { content: String(input.count) }
            },
          })
        })
      },
    }).effect(yield* PluginHost.make(plugins, "test"))

    const direct = yield* tools.snapshot(undefined, { tools: { direct: new Set(["shell_like"]) } })
    expect(
      (yield* direct.execute({
        sessionID: Session.ID.make("ses_promise_override"),
        agent: Agent.ID.make("build"),
        messageID: SessionMessage.ID.make("msg_promise_override"),
        call: { type: "tool-call", id: "call_direct", name: "shell_like", input: { command: "ls", background: true } },
      })).output,
    ).toBe("ls:true")

    const inCodeMode = yield* tools.snapshot()
    expect(
      (yield* inCodeMode.execute({
        sessionID: Session.ID.make("ses_promise_override"),
        agent: Agent.ID.make("build"),
        messageID: SessionMessage.ID.make("msg_promise_override"),
        call: {
          type: "tool-call",
          id: "call_cm",
          name: "execute",
          input: { code: 'return await tools.shell_like({ command: "pwd" })' },
        },
      })).output,
    ).toMatchObject({ output: JSON.stringify({ summary: "pwd:none" }) })
    expect(seen).toEqual([
      { tool: "shell_like", codemode: false, override: true },
      { tool: "execute", codemode: false, override: false },
      { tool: "shell_like", codemode: true, override: true },
    ])
  }),
)
