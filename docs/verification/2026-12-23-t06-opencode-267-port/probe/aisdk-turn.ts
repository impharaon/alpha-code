// One model turn through 2.6.7's AI SDK adapter (packages/core/src/aisdk.ts) with an in-memory model, no network.
// run.ts bundles this for Node and runs it on each runtime.
import type { LanguageModelV3, LanguageModelV3StreamPart } from "@ai-sdk/provider"
import { AISDK } from "@opencode/core/aisdk"
import { Model } from "@opencode/core/model"
import { Provider } from "@opencode/core/provider"
import { AI, ai } from "@opencode/ai/effect"
import { Effect, Layer, Stream } from "effect"
import { FetchHttpClient, HttpClient } from "effect/http"

const events: LanguageModelV3StreamPart[] = [
  { type: "text-start", id: "t" },
  { type: "text-delta", id: "t", delta: "hello" },
  { type: "text-end", id: "t" },
  {
    type: "finish",
    finishReason: { unified: "stop", raw: "stop" },
    usage: { inputTokens: { total: 1, noCache: 1, cacheRead: 0, cacheWrite: 0 }, outputTokens: { total: 1, text: 1, reasoning: 0 } },
  },
]
const language: LanguageModelV3 = {
  specificationVersion: "v3",
  provider: "test",
  modelId: "test",
  supportedUrls: {},
  doGenerate: () => Promise.reject(new Error("unused")),
  doStream: () => Promise.resolve({ stream: new ReadableStream({ start: (c) => (events.forEach((e) => c.enqueue(e)), c.close()) }) }),
}
const client = AI.layer.pipe(Layer.provide(Layer.succeed(HttpClient.HttpClient, HttpClient.make(() => Effect.die("no HTTP")))))

const turn = Effect.gen(function* () {
  const aisdk = yield* AISDK.Service
  yield* aisdk.hook.sdk((event) => {
    event.sdk = { languageModel: () => language }
  })
  const model = yield* aisdk.model({
    ...Model.Info.make({
      ...Model.Info.default(Provider.ID.make("probe"), Model.ID.make("m")),
      package: Provider.aisdk("@ai-sdk/openai-compatible"),
      limit: { context: 100, output: 20 },
    }),
    settings: {},
  })
  return yield* ai.stream(ai.request({ model, prompt: "hi" })).pipe(Stream.runCollect)
}).pipe(Effect.provide(client), Effect.provide(AISDK.locationLayer.pipe(Layer.provide(FetchHttpClient.layer))), Effect.scoped)

const result = await Effect.runPromise(
  turn.pipe(
    Effect.map((all) => ({ ok: true, events: [...all].map((event) => event.type) })),
    Effect.catchCause((cause) => Effect.succeed({ ok: false, error: String(cause).split("\n").slice(0, 3).join(" ") })),
  ),
)
console.log(JSON.stringify({ node: process.versions.node, electron: process.versions.electron, promiseTry: typeof (Promise as { try?: unknown }).try, ...result }))
