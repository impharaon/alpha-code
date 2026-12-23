// What the engine keeps of a turn, made by the engine's own modules: `createLLMEventPublisher` turns stream events into
// session events, `SessionMessageUpdater` folds those into messages, `SessionMessage.Info` encodes a message for the
// database, and `toLLMMessages` builds the next request from what is read back. Only the storage is the probe's: a row
// is the encoded message as JSON text, of which the engine keeps the id and the type in columns of their own.
import type { LLMEvent, Message } from "../../packages/ai/src/effect"
import type { SessionEvent } from "../../packages/core/src/session/event"
import { SessionMessage } from "../../packages/core/src/session/message"
import { SessionMessageUpdater } from "../../packages/core/src/session/message-updater"
import { createLLMEventPublisher } from "../../packages/core/src/session/runner/publish-llm-event"
import { toLLMMessages } from "../../packages/core/src/session/runner/to-llm-message"
import { SessionUsage } from "../../packages/core/src/session/usage"
import { Effect, Schema } from "./effect"
import type { ModelRef } from "./rust-bridge"

export type ToolCall = Extract<LLMEvent, { type: "tool-call" }>
/** How a tool call ended: with the text of its result, or with the error the engine records for it. */
export type Settled = { output: string } | { error: { type: string; message: string } }

const encode = Schema.encodeSync(SessionMessage.Info)
const decode = Schema.decodeUnknownSync(SessionMessage.Info)
/** Fixed, so that two runs store the same. */
const NOW = 1_800_000_000_000

export class EngineSession {
  /** One JSON text for each message. */
  readonly rows: string[] = []
  #events = 0

  constructor(private readonly model: ModelRef) {}

  #store(message: SessionMessage.Info) {
    const row = JSON.stringify(encode(message))
    const at = this.rows.findIndex(existing => JSON.parse(existing).id === message.id)
    if (at < 0) this.rows.push(row)
    else this.rows[at] = row
  }

  get #messages() {
    return this.rows.map(row => decode(JSON.parse(row)))
  }

  get #ref() {
    return { id: this.model.id, providerID: this.model.providerID } as Parameters<typeof toLLMMessages>[1]
  }

  /** The history as the engine would put it into its next model request. */
  history(): Message[] {
    return toLLMMessages(this.#messages, this.#ref, this.model.providerID)
  }

  prompt(text: string) {
    this.#store(decode({ id: "msg_t12_user_" + this.rows.length, type: "user", text, time: { created: NOW } }))
  }

  /** Records one step: the events of the model, then each local tool call settled in turn. */
  async step(events: readonly LLMEvent[], settle: (call: ToolCall) => Promise<Settled>) {
    const id = SessionMessage.ID.make("msg_t12_assistant_" + this.rows.length)
    const find = (messageID: string) => this.#messages.find((item): item is SessionMessage.Assistant => item.type === "assistant" && item.id === messageID)
    const unused = () => Effect.die(new Error("a step does not need this"))
    const adapter: SessionMessageUpdater.Adapter = {
      getAgent: unused, getModel: unused, getLocation: unused, getShell: unused, getCompaction: unused, updateShell: unused, updateCompaction: unused, replaceAssistantParts: unused,
      getCurrentAssistant: () => Effect.sync(() => this.#messages.findLast((item): item is SessionMessage.Assistant => item.type === "assistant" && !item.time.completed)),
      getAssistant: messageID => Effect.sync(() => find(messageID)),
      updateAssistant: message => Effect.sync(() => this.#store(message)),
      appendMessage: message => Effect.sync(() => this.#store(message)),
      appendAssistantPart: (messageID, part) => Effect.sync(() => {
        const message = find(messageID)!
        this.#store({ ...message, content: [...message.content, part] })
      }),
      // The match of `messageWrites` in projector.ts.
      updateAssistantPart: (messageID, match, recipe) => Effect.sync(() => {
        const message = find(messageID)!
        const part = message.content.findLast(item => item.type === match.type && (match.callID === undefined || (item.type === "tool" && item.id === match.callID)) &&
          (!match.incompleteReasoning || (item.type === "reasoning" && !item.time?.completed)))
        if (!part) return
        // `find` has just read the message back, so nobody else holds this part.
        recipe(part as Parameters<typeof recipe>[0])
        this.#store(message)
      }),
    }
    const publish = (definition: { type: string; durability?: string }, data: unknown) => {
      const event = { id: "evt_t12_" + this.#events++, type: definition.type, created: NOW, data }
      return (definition.durability === "durable" ? SessionMessageUpdater.update(adapter, event as unknown as SessionEvent.DurableEvent) : Effect.void).pipe(Effect.as(event))
    }
    const publisher = createLLMEventPublisher({ publish } as unknown as Parameters<typeof createLLMEventPublisher>[0], {
      sessionID: "ses_t12" as never, agent: "build" as never, model: this.#ref as never,
      providerMetadataKey: this.model.providerID, started: NOW, assistantMessageID: id,
    })
    const outcomes: Settled[] = []
    for (const event of events) await Effect.runPromise(publisher.publish(event))
    for (const event of events) {
      if (event.type !== "tool-call" || event.providerExecuted) continue
      const outcome = await settle(event)
      outcomes.push(outcome)
      if ("error" in outcome) await Effect.runPromise(publisher.failTool(event.id, outcome.error))
      else await Effect.runPromise(publisher.toolExecution(event.id, event.name, { content: [{ type: "text", text: outcome.output }] } as never))
    }
    await Effect.runPromise(publisher.flush())
    const { finish } = publisher.record()
    if (finish) await Effect.runPromise(publish({ type: "session.step.ended", durability: "durable" }, {
      sessionID: "ses_t12", assistantMessageID: id, finish: finish.finish, rawFinish: finish.rawFinish, native: finish.native, ...SessionUsage.record(finish.usage, []),
    }))
    return { message: JSON.parse(this.rows.at(-1)!), outcomes }
  }
}
