// Today's engine and the Rust SDK name the same things differently. The engine is at `@opencode/ai` 2.2.5, and
// `opencode-ai` follows 2.6.7, the version of the pinned upstream commit. A bridge into today's engine needs this
// translation; one into an engine at the pinned version does not.
import assert from "node:assert/strict"
import { LLMEvent, type Message } from "../../packages/ai/src/effect"
import { toolResultText } from "../../packages/ai/src/protocols/shared"
import { Schema } from "./effect"
import type { RustEvent } from "./rust-bridge"

type Json = Record<string, any>
const decode = Schema.decodeUnknownSync(LLMEvent)

/** `native` of the SDK is `providerMetadata` of the engine. */
const renamed = ({ native, ...rest }: Json) => native === undefined ? rest : { ...rest, providerMetadata: native }

/** The events of one call as `LLMClient.stream` of the engine gives them, decoded by the engine's own schema. */
export function toEngineEvents(events: readonly RustEvent[]): LLMEvent[] {
  const step = events.flatMap((event): Json[] => {
    if (event.type !== "finish") return [renamed(event)]
    // `message` repeats the events before it, and neither `AI.Service` nor `LLMClient` puts it on the stream.
    const { reason, raw, usage, message: _, ...rest } = event as Json
    assert(rest.detail === undefined, "the translation knows no detail of a finish")
    const { cost, ...counts } = usage ? renamed(usage) as Json : {} as Json
    const finish = {
      ...renamed(rest), reason: { normalized: reason, ...(raw === undefined ? {} : { raw }) },
      ...(usage ? { usage: { ...counts, ...(cost?.source === "provider" ? { cost: cost.usd } : {}) } } : {}),
    }
    // A cost on the usage beats the engine's own prices, so an estimate of the SDK stays behind.
    // The engine settles a step on `step-finish`, which the SDK leaves out of a call of one step.
    return [{ ...finish, type: "step-finish", index: 0 }, finish]
  })
  return [{ type: "step-start", index: 0 }, ...step].map(event => decode(event))
}

/** Messages of the engine as the SDK reads them. */
export function toRustMessages(messages: readonly Message[]): Json[] {
  return messages.map(message => {
    const { role, content } = JSON.parse(JSON.stringify(message)) as { role: string; content: Json[] }
    return { role, content: content.map((part, index) => {
      const { providerMetadata, ...rest } = part
      const kept = providerMetadata === undefined ? rest : { ...rest, native: providerMetadata }
      // The engine keeps an error as an object, the SDK takes the text of one. This is the text the engine sends.
      return part.type === "tool-result" && part.result.type === "error"
        ? { ...kept, result: { type: "error", value: toolResultText(message.content[index] as Parameters<typeof toolResultText>[0]) } } : kept
    }) }
  })
}
