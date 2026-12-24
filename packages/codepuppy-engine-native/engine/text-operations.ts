// How an engine built for the Rust AI SDK asks a model. `packages/ai/src/ai.ts` takes `textOperations` from here instead of from
// `./route/client.js` (see `./vite.ts`), so each text request of the engine comes through this file and nothing else changes.
//
// The Rust AI SDK builds the request and turns the frames of the answer into events. What the engine does around them stays the
// official code: its options are merged and its tools prepared, its credential signs, its executor sends once through the hooks, the
// proxy and the time limits it was given, its framing and its schemas say what a frame is and where an answer ends, and its errors,
// prices and retries are its own.
import { Cause, Effect, Pull, Schema, Stream } from "effect"
import { Headers } from "effect/http"
import type { Api } from "../../ai/src/api.js"
import { internal, isCustom } from "../../ai/src/api-internal.js"
import { applyAsyncTools } from "../../ai/src/async-tools.js"
import { requestTTL } from "../../ai/src/cache-policy.js"
import { costFacts, estimateCost } from "../../ai/src/cost.js"
import { AlibabaChat } from "../../ai/src/protocols/alibaba-chat.js"
import { AlibabaMessages } from "../../ai/src/protocols/alibaba-messages.js"
import { AnthropicMessages } from "../../ai/src/protocols/anthropic-messages.js"
import { MetaMessages } from "../../ai/src/protocols/meta-messages.js"
import { OpenAIChat } from "../../ai/src/protocols/openai-chat.js"
import { OpenAIResponses } from "../../ai/src/protocols/openai-responses.js"
import * as ProviderShared from "../../ai/src/protocols/shared.js"
import { ToolSchemaProjection } from "../../ai/src/protocols/utils/tool-schema.js"
import { ZAIChat } from "../../ai/src/protocols/zai-chat.js"
import { ZAIMessages } from "../../ai/src/protocols/zai-messages.js"
import { Auth } from "../../ai/src/route/auth.js"
import { endpoint, generateWith, label, unsupportedCompaction, type StreamOptions, type TextOperations } from "../../ai/src/route/client.js"
import { resolve } from "../../ai/src/route/credential.js"
import { Endpoint } from "../../ai/src/route/endpoint.js"
import { RequestExecutor } from "../../ai/src/route/executor.js"
import { Framing } from "../../ai/src/route/framing.js"
import { Protocol } from "../../ai/src/route/protocol.js"
import { Send } from "../../ai/src/route/send.js"
import {
  AIError, AIErrorReason, HttpRateLimitDetails, Message, StreamEvent, ToolEntry, Usage, mergeGeneration, mergeJsonRecords,
  mergeNativeOptions, mergeTransport, withContext,
  type HttpContext, type LanguageModel, type LLMRequest,
} from "../../ai/src/schema/index.js"
import { mapToolUpdates, planToolUpdates } from "../../ai/src/tool-updates.js"
import { sanitizeSurrogates } from "../../ai/src/utils/sanitize.js"
import { askOf } from "./ask"
import { native, type Call, type Step } from "./native"

export const textOperations = (executor: RequestExecutor.Interface): TextOperations => {
  const stream: TextOperations["stream"] = (request, options) => Stream.unwrap(ask(executor, request, options))
  return {
    stream,
    generate: generateWith(stream),
    // None of the APIs below compacts, and the official implementation refuses them with the same error.
    compact: (request: LLMRequest, options?: { readonly mechanism?: string }) => unsupportedCompaction(request.model, options?.mechanism) as Effect.Effect<never, AIError>,
  }
}

/** The APIs the module speaks, and the official framing of their answers. */
const FRAMINGS = new Map<unknown, Framing.Definition<string>>([
  ...[OpenAIChat.protocol, AlibabaChat.protocol, ZAIChat.protocol, "minimax-chat", "moonshot-chat"].map((chat) => [chat, OpenAIChat.framing] as const),
  ...[AnthropicMessages.protocol, AlibabaMessages.protocol, MetaMessages.protocol, ZAIMessages.protocol].map((messages) => [messages, AnthropicMessages.framing] as const),
  [OpenAIResponses.protocol, Framing.sse],
])
/** Where the module sends them. The same protocol somewhere else is another API. */
const PATHS: ReadonlyArray<unknown> = [OpenAIChat.PATH, AnthropicMessages.PATH, AnthropicMessages.api.path, OpenAIResponses.PATH]

const framingOf = (api: Api.Http) =>
  PATHS.includes(api.path) ? (FRAMINGS.get(api.protocol) ?? FRAMINGS.get(api.protocol.id)) : undefined

const apiOf = (model: LanguageModel): Effect.Effect<{ readonly api: Api.Http; readonly framing: Framing.Definition<string> }, AIError> => {
  const api = internal(model.api)
  const framing = isCustom(api) ? undefined : framingOf(api)
  if (isCustom(api) || framing === undefined)
    return ProviderShared.unsupportedOperation({
      operation: "stream",
      provider: model.provider,
      route: api.name,
      message: `The Rust AI SDK of this engine does not speak the API of ${label(model)}`,
    })
  return api.baseURL === undefined ? ProviderShared.invalidRequest(`${label(model)} needs a baseURL`) : Effect.succeed({ api, framing })
}

/** The request as the official `prepareRequest` makes it. The marks of the prompt cache and the changes of effort are the module's. */
const prepared = (asked: LLMRequest, api: Api.Http): LLMRequest => {
  const request = applyAsyncTools(asked)
  const { model } = request
  const merged = {
    ...request,
    ...mergeGeneration(model.options, request),
    native: mergeNativeOptions(model.options?.native, request.native),
  }
  const clean: LLMRequest = { ...sanitizeSurrogates({ ...merged, http: undefined, model: undefined }), model }
  const project = (tools: LLMRequest["tools"]) => ToolSchemaProjection.tools(lastOfEachName(tools), model)
  const planned = planToolUpdates({ ...clean, messages: clean.messages.map(Message.make), tools: clean.tools.map(ToolEntry.make) })
  const ready = mapToolUpdates({ ...planned, tools: project(planned.tools) }, project)
  const http = mergeTransport(model.options, request).http
  return {
    ...ready,
    http: {
      ...http,
      headers: { ...api.headers?.({ request: ready }), ...http?.headers },
      // Only a request has a `fetch` of its own.
      ...(request.http?.fetch === undefined ? {} : { fetch: request.http.fetch }),
    },
  }
}

/** Side by side, the later one of two tools of a name counts. A tool and a group of tools may have the same name. */
const lastOfEachName = (tools: LLMRequest["tools"]): LLMRequest["tools"] =>
  [...new Map(tools.map((tool) => [`${tool.type}:${tool.name}`, tool])).values()].map((tool) =>
    tool.type === "tool" ? tool : { ...tool, tools: lastOfEachName(tool.tools) },
  )

const ask = (executor: RequestExecutor.Interface, asked: LLMRequest, options: StreamOptions | undefined) =>
  Effect.gen(function* () {
    const { api, framing } = yield* apiOf(asked.model)
    const request = prepared(asked, api)
    const callId = crypto.randomUUID()
    // Closed with the stream, however it ends: the module frees the step, and the executor the connection.
    const call = yield* Effect.acquireRelease(
      Effect.sync(() => native.open(JSON.stringify(askOf(callId, request, api)))),
      (call) => Effect.sync(() => native.close(call)),
    )
    const first = next(call, callId)
    if (first.type !== "send") return yield* Effect.fail(first.type === "failed" ? failure(first.error) : outOfOrder(first))
    const body = bodyOf(api, request, first.body)
    const response = yield* send(executor, api, request, { ...first, body: body.sent }, options)
    native.respond(call, response.status, JSON.stringify(response.headers))
    const frames = yield* Stream.toPull(framesOf(api, framing, request, RequestExecutor.responseStream(response)))
    const events = Stream.fromPull(Effect.succeed(parts(call, callId, api, request, frames)))
    return priced(events, request, body.json).pipe(Stream.mapError(withAnswer(RequestExecutor.responseHttp(response))))
  })

/** Signs what the module wants sent and sends it once: hooks, proxy, client certificate and time limits are the executor's. */
const send = (executor: RequestExecutor.Interface, api: Api.Http, request: LLMRequest, step: Extract<Step, { type: "send" }>, options: StreamOptions | undefined) =>
  Effect.gen(function* () {
    const { body } = step
    // The path goes behind the whole base URL, also behind a query in it. The module would put it in front.
    const url = Endpoint.applyQuery(yield* Endpoint.render(endpoint(api), { request, body }), request.http?.query).toString()
    const headers = yield* Auth.toEffect(resolve(api.auth, request.model.auth, request.apiKey))({
      request, method: "POST", url, body, headers: Headers.fromInput(step.headers),
    })
    const post = yield* ProviderShared.jsonPostEffect({ url, body, headers, encoding: request.http?.encoding })
    return yield* Send.run(executor.execute, post, request.http, options?.http)
  })

/** The options no protocol types go under the body and `http.body` over it, as the official implementation has it. */
const bodyOf = (api: Api.Http, request: LLMRequest, written: string) => {
  let parsed: unknown
  const json = () => (parsed ??= Protocol.withNative(api.protocol, request, JSON.parse(written)))
  const untyped = Object.entries(request.native ?? {}).some(([key, value]) => value !== undefined && !api.protocol.nativeKeys.includes(key))
  const over = request.http?.body
  if (!untyped && over === undefined) return { json, sent: written }
  return { json, sent: ProviderShared.encodeJson(mergeJsonRecords(json() as Record<string, unknown>, over) ?? {}) }
}

interface Frame {
  readonly frame: string
  readonly event: unknown
}

/** A frame of the provider, and what the module got for it. */
interface Given {
  readonly frame: string
  readonly text: string
}

/** The frames of the answer up to its last one. As in the official `streamPrepared`, a frame that is none of this API ends it. */
const framesOf = (api: Api.Http, framing: Framing.Definition<string>, request: LLMRequest, bytes: Stream.Stream<Uint8Array, AIError>) => {
  const { event, terminal } = api.protocol.stream
  const decode = Schema.decodeUnknownEffect(event)
  return framing.frame(bytes).pipe(
    Stream.mapEffect((frame) =>
      Effect.matchEffect(decode(frame), {
        onFailure: (cause) => Effect.fail(ProviderShared.eventError(api.name, `Invalid ${label(request.model)} stream event`, frame, cause)),
        onSuccess: (event): Effect.Effect<Frame> => Effect.succeed({ frame, event }),
      }),
    ),
    terminal === undefined ? (frames) => frames : Stream.takeUntil(({ event }) => terminal(event)),
  )
}

/**
 * Reads the answer only as far as the caller takes events. The module gets each frame as the official schema read it, so both SDKs
 * see the same fields.
 */
const parts = (call: Call, callId: string, api: Api.Http, request: LLMRequest, frames: Pull.Pull<ReadonlyArray<Frame>, AIError>) => {
  const read: Frame[] = []
  let taken = 0
  let given: Given | undefined
  let whole = false
  const nextFrame = Effect.suspend(() => (read.length > 0 ? Effect.void : Effect.map(frames, (more) => void read.push(...more)))).pipe(
    Effect.map(() => read.shift()!),
  )
  const pull: Pull.Pull<readonly [StreamEvent, ...StreamEvent[]], AIError> = Effect.suspend(() => {
    const step = next(call, callId)
    switch (step.type) {
      case "part": {
        const [event, ...rest] = step.events
        if (step.callId !== callId || step.seq !== taken || event === undefined) return Effect.fail(outOfOrder(step))
        taken++
        return Effect.succeed([eventOf(event), ...rest.map(eventOf)] as const)
      }
      case "read":
        return nextFrame.pipe(
          Effect.map(({ frame, event }) => {
            const text = textOf(withoutBlanks(api, event))
            // `[DONE]` says nothing itself. What is wrong then is wrong with the whole answer.
            given = typeof event === "string" ? undefined : { frame, text }
            native.push(call, encoder.encode(`data: ${text}\n\n`))
            // The official Messages API says how the answer ended with this frame and reads on. The module waits for the end of the answer.
            whole = api.name === "messages" && (event as { type?: unknown }).type === "message_stop"
            if (whole) native.finish(call)
            return rawOf(request, frame)
          }),
          Pull.catchDone(() => Effect.sync(() => { given = undefined; native.finish(call); return undefined })),
          Effect.flatMap((raw) => (raw === undefined ? pull : Effect.succeed([raw] as const))),
        )
      case "end":
        return whole ? afterTheEnd : Cause.done()
      case "failed":
        return Effect.fail(failure(step.error, given))
      case "send":
        return Effect.fail(outOfOrder(step))
    }
  })
  /** The official implementation reads what still comes, and an event in it is an error. */
  const afterTheEnd: typeof pull = Effect.suspend(() =>
    nextFrame.pipe(
      Effect.flatMap(({ frame, event }) => {
        const { initial, step } = api.protocol.stream
        return step(initial(request), event).pipe(
          Effect.mapError(aboutFrame({ frame, text: textOf(event) })),
          Effect.flatMap(([, [said]]) =>
            said === undefined ? Effect.succeed(rawOf(request, frame)) : Effect.fail(ProviderShared.eventError(label(request.model), `Provider emitted ${said.type} after the terminal event`)),
          ),
        )
      }),
      Effect.flatMap((raw) => (raw === undefined ? afterTheEnd : Effect.succeed([raw] as const))),
    ),
  )
  return pull
}

const encoder = new TextEncoder()

/** Some hosts write an empty text for "not yet": the end of a chat, the id of a call. The official steps pass over it, the module does not. */
const withoutBlanks = (api: Api.Http, event: unknown) => {
  if (typeof event !== "object" || event === null) return event
  if (api.name === "chat-completions") {
    const { choices } = event as { choices?: ReadonlyArray<{ finish_reason?: unknown }> | null }
    return choices?.some((choice) => choice.finish_reason === "")
      ? { ...event, choices: choices.map((choice) => (choice.finish_reason === "" ? { ...choice, finish_reason: null } : choice)) }
      : event
  }
  const { item } = event as { item?: { call_id?: unknown } | null }
  return api.name === "responses" && item?.call_id === "" ? { ...event, item: { ...item, call_id: undefined } } : event
}

/** An event of the official schema as the frame it came from. A frame that is no JSON is a mark such as `[DONE]`. */
const textOf = (event: unknown) =>
  typeof event === "string" ? event : ProviderShared.encodeJson(event).replace(/\\(?:u(d[89a-f]..)|.)/g, (escape, half?: string) => (half === undefined ? escape : wholeOf(half)))

/**
 * A provider may cut an emoji in two and send each half in an event of its own. JavaScript has a string with half a character, Rust has
 * not, so a half goes there and back as one of the private characters U+10D800 to U+10DFFF.
 */
const wholeOf = (half: string) => String.fromCodePoint(0x100000 + Number.parseInt(half, 16))
const halfOf = (whole: string) => String.fromCharCode(whole.codePointAt(0)! - 0x100000)
const withHalves = (step: string) => step.replace(/[\u{10D800}-\u{10DFFF}]/gu, halfOf)
/** The module numbers the items a provider gave no id. After a restart it begins again, and a conversation has each id once. */
const withOwnIds = (step: string, callId: string) => step.replace(/"([a-z]+_)0{8}(?=[0-9a-f]{8}[":])/g, `"$1${callId.replaceAll("-", "")}`)

/** The frame itself, for a caller who asked for every one. */
const rawOf = (request: LLMRequest, frame: string) => {
  if (!request.includeRaw) return undefined
  try { return StreamEvent.raw({ data: JSON.parse(frame) }) } catch { return StreamEvent.raw({ data: frame }) }
}

const next = (call: Call, callId: string) => JSON.parse(withOwnIds(withHalves(native.next(call)), callId)) as Step

/** The module and the engine have the same events. Only the usage is a class here. */
const eventOf = (event: Record<string, unknown>) =>
  (event.usage === undefined ? event : { ...event, usage: new Usage(event.usage as ConstructorParameters<typeof Usage>[0]) }) as unknown as StreamEvent

const failure = ({ cause, rateLimit, ...fields }: Record<string, unknown>, given?: Given) =>
  aboutFrame(given)(new AIError({
    reason: AIErrorReason.make({
      ...fields,
      ...(rateLimit === undefined ? {} : { rateLimit: new HttpRateLimitDetails(rateLimit as HttpRateLimitDetails) }),
      ...(cause === undefined ? {} : { cause: new Error(String(cause)) }),
    } as unknown as AIErrorReason),
  }))

/** An error names the frame as the provider wrote it. */
const aboutFrame = (given: Given | undefined) => (error: AIError) =>
  given === undefined || (error.reason.body !== undefined && error.reason.body !== given.text) ? error : new AIError({ reason: withContext(error.reason, { body: given.frame }) })

const outOfOrder = (step: Step) => ProviderShared.eventError("rust-ai-sdk", `The Rust AI SDK answered out of order (${step.type})`)

const withAnswer = (http: HttpContext) => (error: AIError) =>
  error.reason.http === undefined ? new AIError({ reason: withContext(error.reason, { http }) }) : error

/** A charge the provider reports stays; a model with prices gets an estimate, as the official implementation makes it. */
const priced = (events: Stream.Stream<StreamEvent, AIError>, request: LLMRequest, body: () => unknown) => {
  const { cost } = request.model
  if (cost === undefined) return events
  return events.pipe(Stream.map((event): StreamEvent => {
    if ((event.type !== "step-finish" && event.type !== "finish") || event.usage === undefined || event.usage.cost !== undefined) return event
    const usd = estimateCost(cost, event.usage, costFacts(event.usage, body(), undefined, requestTTL(request)))
    return { ...event, usage: new Usage({ ...event.usage, cost: { usd, source: "estimate" } }) }
  }))
}
