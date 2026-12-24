// An engine whose Rust AI SDK breaks one axis of ADR-037#switch at a time, so that each check of `switch-axes.ts` is seen to fail. It
// is built from the real adapter with one more branch per axis, taken when T12_REVERSED names it. No other build holds any of this.
import { readFileSync } from "node:fs"
import { rustAiSdk } from "../../packages/codepuppy-engine-native/engine/vite"
import type { SWITCH_AXES } from "../native-architecture/g9"

/** What is wrong in the adapter, and the text that makes it so. */
export const REVERSALS: Record<(typeof SWITCH_AXES)[number], { what: string; from: string; to: string }> = {
  credentials: {
    what: "The key comes from the environment of the engine and not from its credentials.",
    from: "const headers = yield* Auth.toEffect(resolve(api.auth, request.model.auth, request.apiKey))({",
    to: `const headers = yield* Auth.toEffect(REVERSED("credentials") ? Auth.bearer(process.env.OPENAI_API_KEY!) : resolve(api.auth, request.model.auth, request.apiKey))({`,
  },
  toolRuntime: {
    what: "The arguments of a tool are lost on the way to the engine.",
    from: "(event.usage === undefined ? event",
    to: `REVERSED("toolRuntime") && event.type === "tool-call" ? { ...event, input: {} } as never : (event.usage === undefined ? event`,
  },
  pluginHooks: {
    what: "The request is sent without the hooks that came with it.",
    from: "Send.run(executor.execute, post, request.http, options?.http)",
    to: `Send.run(executor.execute, post, request.http, REVERSED("pluginHooks") ? undefined : options?.http)`,
  },
  events: {
    what: "The usage of a step is not handed on.",
    from: "const eventOf = (event: Record<string, unknown>) =>",
    to: `const eventOf = ({ usage, ...rest }: Record<string, unknown>) => real(REVERSED("events") || usage === undefined ? rest : { ...rest, usage })\nconst real = (event: Record<string, unknown>) =>`,
  },
  persistence: {
    what: "What a provider wants back with its thinking is dropped.",
    from: "return Effect.succeed([eventOf(event), ...rest.map(eventOf)] as const)",
    to: `if (REVERSED("persistence")) for (const said of step.events) if (String(said.type).startsWith("reasoning")) delete (said as { native?: unknown }).native\n        return Effect.succeed([eventOf(event), ...rest.map(eventOf)] as const)`,
  },
  approvals: {
    what: "The SDK says that it ran the tool itself.",
    from: "const [event, ...rest] = step.events",
    to: `const [event, ...rest] = step.events.map((said) => (REVERSED("approvals") && said.type === "tool-call" ? { ...said, providerExecuted: true } : said))`,
  },
}

export default function reversed() {
  return [
    rustAiSdk(),
    {
      name: "reversed", enforce: "pre" as const,
      load(id: string) {
        if (!id.endsWith("codepuppy-engine-native/engine/text-operations.ts")) return
        let code = readFileSync(id, "utf8")
        for (const [axis, { from, to }] of Object.entries(REVERSALS)) {
          if (code.split(from).length !== 2) throw new Error(`the adapter has not exactly one ${JSON.stringify(from)}, so ${axis} cannot be reversed`)
          code = code.replace(from, () => to)
        }
        return code + `\nfunction REVERSED(axis: string) { return process.env.T12_REVERSED === axis }\n`
      },
    },
  ]
}
