// How an engine built for the Rust AI SDK asks a model. `packages/ai/src/ai.ts` takes `textOperations` from here instead of from
// `./route/client.js` (see `./vite.ts`), so each text request of the engine comes through this file and nothing else changes.
//
// The Rust AI SDK builds the request and decodes the answer. What the engine does around them stays the official code: its options
// are merged, its credential signs, its executor sends once through the hooks, the proxy and the time limits it was given, and its
// errors, prices and retries are its own.
import { Cause, Effect, Pull, Stream } from "effect"
import { Headers } from "effect/http"
import type { Api } from "../../ai/src/api.js"
import { internal, isCustom } from "../../ai/src/api-internal.js"
import { requestTTL } from "../../ai/src/cache-policy.js"
import { costFacts, estimateCost } from "../../ai/src/cost.js"
import { AnthropicMessages } from "../../ai/src/protocols/anthropic-messages.js"
import { OpenAIChat } from "../../ai/src/protocols/openai-chat.js"
import * as ProviderShared from "../../ai/src/protocols/shared.js"
import { ToolSchemaProjection } from "../../ai/src/protocols/utils/tool-schema.js"
import { Auth } from "../../ai/src/route/auth.js"
import { generateWith, label, unsupportedCompaction, type StreamOptions, type TextOperations } from "../../ai/src/route/client.js"
import { resolve } from "../../ai/src/route/credential.js"
import { RequestExecutor } from "../../ai/src/route/executor.js"
import { Protocol } from "../../ai/src/route/protocol.js"
import { Send } from "../../ai/src/route/send.js"
import {
  AIError, AIErrorReason, HttpRateLimitDetails, Usage, mergeGeneration, mergeJsonRecords, mergeNativeOptions, mergeTransport, withContext,
  type HttpContext, type LanguageModel, type LLMRequest, type StreamEvent,
} from "../../ai/src/schema/index.js"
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

/** The official APIs the module speaks, each as the providers of the engine configure it. */
const spoken = (api: Api.Http) =>
  api.transport === AnthropicMessages.api.transport
    ? api.protocol === AnthropicMessages.protocol
    : api.transport === OpenAIChat.api.transport && (api.protocol === OpenAIChat.protocol || ["minimax-chat", "moonshot-chat"].includes(api.protocol.id))

const apiOf = (model: LanguageModel): Effect.Effect<Api.Http, AIError> => {
  const api = internal(model.api)
  if (isCustom(api) || !spoken(api))
    return ProviderShared.unsupportedOperation({
      operation: "stream",
      provider: model.provider,
      route: api.name,
      message: `The Rust AI SDK of this engine does not speak the API of ${label(model)}`,
    })
  return api.baseURL === undefined ? ProviderShared.invalidRequest(`${label(model)} needs a baseURL`) : Effect.succeed(api)
}

/** The request with the options of its model, as the official implementation merges them. */
const resolved = (request: LLMRequest): LLMRequest => {
  const { model } = request
  const http = mergeTransport(model.options, request).http
  const merged = {
    ...request,
    ...mergeGeneration(model.options, request),
    native: mergeNativeOptions(model.options?.native, request.native),
    // Only a request has a `fetch` of its own.
    http: request.http?.fetch === undefined ? http : { ...http, fetch: request.http.fetch },
  }
  const clean: LLMRequest = { ...sanitizeSurrogates({ ...merged, model: undefined }), model }
  // The Rust SDK gives a tool's schema its object root only for the models whose schemas it rewrites, so the official code does both.
  return { ...clean, tools: ToolSchemaProjection.tools(clean.tools, model) }
}

const ask = (executor: RequestExecutor.Interface, asked: LLMRequest, options: StreamOptions | undefined) =>
  Effect.gen(function* () {
    const api = yield* apiOf(asked.model)
    const request = resolved(asked)
    const callId = crypto.randomUUID()
    // Closed with the stream, however it ends: the module frees the step, and the executor the connection.
    const call = yield* Effect.acquireRelease(
      Effect.sync(() => native.open(JSON.stringify(askOf(callId, request, api)))),
      (call) => Effect.sync(() => native.close(call)),
    )
    const first = next(call)
    if (first.type !== "send") return yield* Effect.fail(first.type === "failed" ? failure(first.error, api) : outOfOrder(first))
    const body = bodyOf(api, request, first.body)
    const response = yield* send(executor, api, request, { ...first, body: body.sent }, options)
    native.respond(call, response.status, JSON.stringify(response.headers))
    const bytes = yield* Stream.toPull(RequestExecutor.responseStream(response))
    const events = Stream.fromPull(Effect.succeed(parts(call, callId, api, bytes)))
    return priced(events, request, body.json).pipe(Stream.mapError(withAnswer(RequestExecutor.responseHttp(response))))
  })

/** Signs what the module wants sent and sends it once: hooks, proxy, client certificate and time limits are the executor's. */
const send = (executor: RequestExecutor.Interface, api: Api.Http, request: LLMRequest, step: Extract<Step, { type: "send" }>, options: StreamOptions | undefined) =>
  Effect.gen(function* () {
    const { url, body } = step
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

/** Reads the answer only as far as the caller takes events. */
const parts = (call: Call, callId: string, api: Api.Http, bytes: Pull.Pull<ReadonlyArray<Uint8Array>, AIError>) => {
  let taken = 0
  const pull: Pull.Pull<readonly [StreamEvent, ...StreamEvent[]], AIError> = Effect.suspend(() => {
    const step = next(call)
    switch (step.type) {
      case "part": {
        const [event, ...rest] = step.events
        if (step.callId !== callId || step.seq !== taken || event === undefined) return Effect.fail(outOfOrder(step))
        taken++
        return Effect.succeed([eventOf(event), ...rest.map(eventOf)] as const)
      }
      case "read":
        return bytes.pipe(
          Effect.map((chunks) => chunks.forEach((chunk) => native.push(call, chunk))),
          Pull.catchDone(() => Effect.sync(() => native.finish(call))),
          Effect.flatMap(() => pull),
        )
      case "end":
        return Cause.done()
      case "failed":
        return Effect.fail(failure(step.error, api))
      case "send":
        return Effect.fail(outOfOrder(step))
    }
  })
  return pull
}

const next = (call: Call) => JSON.parse(native.next(call)) as Step

/** The module and the engine have the same events. Only the usage is a class here. */
const eventOf = (event: Record<string, unknown>) =>
  (event.usage === undefined ? event : { ...event, usage: new Usage(event.usage as ConstructorParameters<typeof Usage>[0]) }) as unknown as StreamEvent

const failure = ({ cause, rateLimit, ...fields }: Record<string, unknown>, api: Api.Http) =>
  new AIError({
    reason: AIErrorReason.make({
      ...fields,
      // The engine names the API of the model here, and the module the protocol it speaks.
      ...(fields.route === undefined ? {} : { route: api.name }),
      ...(rateLimit === undefined ? {} : { rateLimit: new HttpRateLimitDetails(rateLimit as HttpRateLimitDetails) }),
      ...(cause === undefined ? {} : { cause: new Error(String(cause)) }),
    } as unknown as AIErrorReason),
  })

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
