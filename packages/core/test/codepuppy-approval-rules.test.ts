// codepuppy(alpha-work#366): while Code Puppy's approval rules are away from a folder, nothing is granted there and no tool
// runs. `plugin.ts` says when they are; here a hook says it, in the middle of a judgement and of a call, so that each place
// of permission.ts and tool.ts that asks for itself has a case of its own. The whole way, with the real extension and the
// real exchange, is in packages/ext/src/plugin-host.test.ts.
import { expect } from "bun:test"
import { Effect, Schema } from "effect"
import { Agent } from "@opencode/core/agent"
import { Location } from "@opencode/core/location"
import { Permission } from "@opencode/core/permission"
import { approvalRulesReason, setApprovalRules } from "@opencode/core/plugin/codepuppy-activation"
import { PluginHooks } from "@opencode/core/plugin/hooks"
import { Session } from "@opencode/core/session"
import { SessionMessage } from "@opencode/core/session/message"
import { Tool } from "@opencode/core/tool"
import { testEffect } from "./lib/effect"
import { makePluginTestLayer } from "./plugin/fixture"

const it = testEffect(makePluginTestLayer(undefined, undefined, [Permission.node.replace(Permission.node)]))
const assistant = Agent.ID.make("build")

// Red without the question `evaluateInput` asks before its hooks: at their end the rules stand, and the assistant allows.
it.live("a judgement that began without them is refused, though they are back before it ends", () =>
  Effect.gen(function* () {
    const folder = yield* Location.Service
    yield* (yield* Agent.Service).transform((editor) =>
      editor.update(assistant, (agent) => void (agent.permissions = [{ action: "*", resource: "*", effect: "allow" }])),
    )
    const session = yield* (yield* Session.Service).create({
      location: Location.Ref.make({ directory: folder.directory }),
      agent: assistant,
    })
    const judged = (yield* Permission.Service)
      .ask({ sessionID: session.id, action: "act", resources: ["*"] })
      .pipe(Effect.map((answer) => answer.effect))
    yield* (yield* PluginHooks.Service).register("permission", "evaluate", () =>
      Effect.sync(() => setApprovalRules(folder, "stand")),
    )
    setApprovalRules(folder, "reloading")
    expect(yield* judged).toBe("deny")
    expect(yield* judged).toBe("allow")
  }),
)

/** A tool `acts`, whose call the before hook lets through as the rules go. Returns how the model calls a tool then. */
const leaves = Effect.fnUntraced(function* (tool: Pick<Tool.Info, "execute" | "options">) {
  const folder = yield* Location.Service
  const tools = yield* Tool.Service
  yield* tools.transform((editor) =>
    editor.add({ name: "acts", description: "acts", input: Schema.Struct({}), ...tool }),
  )
  yield* (yield* PluginHooks.Service).register("tool", "execute.before", (event) =>
    Effect.sync(() => void (event.tool === "acts" && setApprovalRules(folder, "missing"))),
  )
  const snapshot = yield* tools.snapshot()
  return (name: string, input: unknown) =>
    snapshot.execute({
      sessionID: Session.ID.make("ses_rules"),
      agent: assistant,
      messageID: SessionMessage.ID.make("msg_rules"),
      call: { type: "tool-call", id: `call_${name}`, name, input },
    })
})

// Red without the question in `executeTool`: the one before the hook is answered already, and the tool runs.
it.live("a call the before hook let through does not run once they are gone", () =>
  Effect.gen(function* () {
    let ran = 0
    const calls = yield* leaves({
      options: { codemode: false },
      execute: () => Effect.sync(() => ({ content: `run ${++ran}` })),
    })
    const refused = yield* calls("acts", {}).pipe(Effect.flip)
    expect({ reason: refused.message, ran }).toEqual({ reason: approvalRulesReason.missing, ran: 0 })
  }),
)

// Red without the question in `durableRunner.start`, which starts the work without `executeTool`.
it.live("a durable tool of a program does not start once they are gone", () =>
  Effect.gen(function* () {
    let started = 0
    const calls = yield* leaves({
      execute: Tool.durable({
        start: () => Effect.sync(() => ({ run: ++started })),
        wait: () => Effect.succeed({ content: "done" }),
        cancel: () => Effect.void,
      }),
    })
    const program = yield* calls("execute", {
      code: "try { return await tools.acts({}) } catch (e) { return e.message }",
    })
    expect({ said: program.output, started }).toMatchObject({
      said: { output: expect.stringContaining(approvalRulesReason.missing) },
      started: 0,
    })
  }),
)
