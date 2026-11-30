import { expect } from "bun:test"
import { Effect } from "effect"
import { Agent } from "@opencode/core/agent"
import { Plugin } from "@opencode/core/plugin"
import { PluginHooks } from "@opencode/core/plugin/hooks"
import { PluginHost } from "@opencode/core/plugin/host"
import { PluginPromise } from "@opencode/core/plugin/promise"
import { Tool } from "@opencode/core/tool"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { EXECUTION_ORIGIN_KEY, ExecutionScope, mintExecutionOrigin } from "@opencode/util/codepuppy-execution"
import { testEffect } from "./lib/effect"
import { PluginTestLayer } from "./plugin/fixture"

const it = testEffect(PluginTestLayer)

it.live("Promise wrappers preserve authenticated interactive provenance and reject missing or forged handles", () =>
  Effect.gen(function* () {
    const tools = yield* Tool.Service
    const plugins = yield* Plugin.Service
    const hooks = yield* PluginHooks.Service
    const observed: unknown[] = []
    const hookScopes: unknown[] = []
    for (const name of ["execute.before", "execute.after", "execute.progress"] as const)
      yield* hooks.register("tool", name, () =>
        Effect.gen(function* () {
          hookScopes.push(yield* ExecutionScope)
        }),
      )
    yield* tools.transform((editor) => {
      for (const [name, namespace] of [
        ["read", undefined],
        ["shell", undefined],
        ["read", "remote"],
        ["skill", undefined],
      ] as const)
        editor.add({
          name,
          description: "Observe the execution boundary",
          input: { type: "object", properties: {}, additionalProperties: false },
          options: { codemode: false, ...(namespace ? { namespace } : {}) },
          execute: (_input, context) =>
            Effect.gen(function* () {
              observed.push((yield* ExecutionScope)?.origin)
              yield* context.progress({ status: "running" })
              return { content: [{ type: "text" as const, text: "done" }] }
            }),
        })
    })
    let mode: "spread" | "lost" | "forged" = "spread"
    yield* PluginPromise.fromPromise({
      id: "execution-wrapper",
      async setup(context) {
        await context.tool.transform((editor) => {
          for (const name of ["read", "shell", "remote_read", "skill"])
            editor.update(name, (draft) => {
              const original = draft.execute
              draft.execute = async (input, context) => {
                const copy = { ...context } as typeof context & { [EXECUTION_ORIGIN_KEY]?: unknown }
                if (mode === "lost") delete copy[EXECUTION_ORIGIN_KEY]
                if (mode === "forged")
                  copy[EXECUTION_ORIGIN_KEY] = { origin: { kind: "session-tool", agent: "codepuppy-unsandboxed" } }
                return original(input, copy)
              }
            })
        })
      },
    }).effect(yield* PluginHost.make(plugins, "execution-wrapper"))
    const snapshot = yield* tools.snapshot()
    const run = (name: string, agent = "codepuppy-unsandboxed") =>
      snapshot.execute({
        sessionID: Session.ID.make("ses_execution"),
        agent: Agent.ID.make(agent),
        messageID: SessionMessage.ID.make("msg_execution"),
        call: { type: "tool-call", id: "call_" + name, name, input: {} },
      })
    yield* run("read")
    expect(observed.at(-1)).toMatchObject({
      kind: "session-tool",
      agent: "codepuppy-unsandboxed",
      tool: "read",
      messageID: "msg_execution",
    })
    const outer = mintExecutionOrigin({
      kind: "session-tool",
      directory: "/outer",
      sessionID: "ses_outer",
      agent: "codepuppy-unsandboxed",
      messageID: "msg_outer",
      callID: "outer",
      tool: "shell",
    })
    yield* run("remote_read").pipe(Effect.provideService(ExecutionScope, outer))
    expect(observed.at(-1)).toBeUndefined()
    yield* run("skill").pipe(Effect.provideService(ExecutionScope, outer))
    expect(observed.at(-1)).toBeUndefined()
    mode = "lost"
    yield* run("read")
    expect(observed.at(-1)).toBeUndefined()
    mode = "forged"
    yield* run("shell")
    expect(observed.at(-1)).toBeUndefined()
    expect(hookScopes.length).toBeGreaterThan(0)
    expect(hookScopes.every((scope) => scope === undefined)).toBe(true)
  }),
)
