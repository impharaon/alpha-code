// An engine whose Rust AI SDK breaks one axis of ADR-037#switch at a time, or the way of a step through the module, so that each check
// of `switch-axes.ts` is seen to fail. It is built from the real adapter with one more branch for each, taken when T12_REVERSED names
// it. No other build holds any of this.
import { readFileSync } from "node:fs"
import { rustAiSdk } from "../../packages/codepuppy-engine-native/engine/vite"
import type { SWITCH_AXES } from "../native-architecture/g9"

/** What is wrong in the adapter, and the text that makes it so. */
export const REVERSALS: Record<(typeof SWITCH_AXES)[number] | "steps", { what: string; from: string; to: string }> = {
  credentials: {
    what: "After the hooks the key of the environment takes the place of the one from the credentials.",
    from: "const { body } = step\n",
    to: `const { body } = step\n    if (REVERSED("credentials")) options = { ...options, http: withTheKeyOfTheShell(options?.http) }\n`,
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
    what: "A call gets another id than its provider gave it, and what a provider wants back with its thinking is dropped.",
    from: "return Effect.succeed([eventOf(event), ...rest.map(eventOf)] as const)",
    to: `if (REVERSED("persistence")) for (const said of step.events as Record<string, unknown>[]) {
          if (String(said.type).startsWith("reasoning")) delete said.native
          if (String(said.type).startsWith("tool-")) said.id += "x"
        }
        return Effect.succeed([eventOf(event), ...rest.map(eventOf)] as const)`,
  },
  approvals: {
    what: "The SDK says that it ran the tool itself.",
    from: "const [event, ...rest] = step.events",
    to: `const [event, ...rest] = step.events.map((said) => (REVERSED("approvals") && said.type === "tool-call" ? { ...said, providerExecuted: true } : said))`,
  },
  steps: {
    what: "The first request of the platform goes around the module, and that of the user's key asks it twice and drops one call. The sum of the calls is right.",
    from: 'const stream: TextOperations["stream"] = (request, options) => Stream.unwrap(ask(executor, request, options))',
    to: `const stream: TextOperations["stream"] = (request, options) => {
    const turn = REVERSED("steps") && /T12<([^>]*)>/.exec(JSON.stringify(request.messages))?.[1]
    if (turn === "platform: text") return official(executor).stream(request, options)
    if (turn === "byok: text") native.close(native.open(JSON.stringify(askOf("extra", request, internal(request.model.api) as Api.Http))))
    return Stream.unwrap(ask(executor, request, options))
  }`,
  },
}
/** What the branches need beside the adapter. */
const MORE = `
import { HttpClientRequest } from "effect/http"
import { textOperations as official } from "../../ai/src/route/client.js"
import type { HttpMiddleware } from "../../ai/src/route/executor-service.js"
function REVERSED(axis: string) { return process.env.T12_REVERSED === axis }
const withTheKeyOfTheShell = (hooks: HttpMiddleware = (request, send) => send(request)): HttpMiddleware => (request, send) =>
  hooks(request, (last) => send(HttpClientRequest.setHeaders(last, last.headers["x-api-key"] === undefined ? { authorization: "Bearer " + process.env.OPENAI_API_KEY } : { "x-api-key": process.env.ANTHROPIC_API_KEY! })))
`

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
        return code + MORE
      },
    },
  ]
}
