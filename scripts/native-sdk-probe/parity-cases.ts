// Both implementations of the text requests of the engine, side by side in one Node process: the official one and the one an engine
// has that was built with the Rust AI SDK. `parity.ts` builds this file as such an engine is built, runs it and compares.
import { readdirSync, readFileSync } from "node:fs"
import { connect, createServer, type AddressInfo } from "node:net"
import { join } from "node:path"
import { Effect, Fiber, Layer, Stream } from "effect"
import "../../packages/ai/src/ai.js"
import { textOperations as official } from "../../packages/ai/src/route/client.js"
import { RequestExecutor } from "../../packages/ai/src/route/executor.js"
import { model as anthropic } from "../../packages/ai/src/providers/anthropic.js"
import { model as gemini } from "../../packages/ai/src/providers/google.js"
import { model as minimax } from "../../packages/ai/src/providers/minimax/chat.js"
import { model as moonshot } from "../../packages/ai/src/providers/moonshot/chat.js"
import { model as compatible } from "../../packages/ai/src/providers/openai-compatible.js"
import { Media } from "../../packages/ai/src/media.js"
import { internal, isCustom } from "../../packages/ai/src/api-internal.js"
import { AIError, Message, ToolNamespace, ToolResultPart, Usage, type LanguageModel, type LLMRequest, type StreamEvent } from "../../packages/ai/src/schema/index.js"
import { request, type LLMRequestInput } from "../../packages/ai/src/text.js"
import { ID, Info } from "../../packages/core/src/model.js"
import { ModelResolver } from "../../packages/core/src/model-resolver.js"
import { Provider } from "../../packages/core/src/provider.js"
import * as resolution from "../../packages/core/src/aisdk-native.js"
import { BYOK_ADAPTERS } from "../../packages/ui-mac/src/main/byok-adapters"
import { native } from "../../packages/codepuppy-engine-native/engine/native"
import { textOperations as rust } from "../../packages/codepuppy-engine-native/engine/text-operations"

/** `packages/ai/test/fixtures/recordings`: requests and answers of the real providers, recorded by the tests of the SDK. */
const RECORDINGS = process.argv[2]!

interface Answer {
  status?: number
  headers?: Record<string, string>
  body: string
  /** How many bytes come at a time. */
  piece?: number
  /** Breaks the connection after the body. */
  broken?: boolean
  /** Sends one byte that is no UTF-8 in place of U+E000. */
  bad?: boolean
}
interface Case { name: string; request: LLMRequest; answer: Answer }

const SSE = { "content-type": "text/event-stream" }
const sse = (...events: ReadonlyArray<unknown>) => events.map((event) => `data: ${typeof event === "string" ? event : JSON.stringify(event)}\n\n`).join("")
const recorded = (name: string, at = 0): { request: any; body: string } => {
  const { request, response } = JSON.parse(readFileSync(join(RECORDINGS, name + ".json"), "utf8")).interactions[at]
  return { request: JSON.parse(request.body), body: response.body }
}

const KEY = "k-synthetic"
const models: Record<string, (settings?: any) => LanguageModel> = {
  platform: (settings = {}) => compatible("qwen3-max", { apiKey: KEY, baseURL: "http://gateway.invalid/v1", provider: "codepuppy", ...settings }),
  zai: () => compatible("glm-5.3", { apiKey: KEY, baseURL: "https://open.bigmodel.cn/api/paas/v4", provider: "zhipuai" }),
  deepseek: () => compatible("deepseek-v4", { apiKey: KEY, baseURL: "https://api.deepseek.com/v1", provider: "deepseek" }),
  minimax: (settings = {}) => minimax("MiniMax-M3", { apiKey: KEY, ...settings }),
  moonshot: (settings = {}) => moonshot("kimi-k3", { apiKey: KEY, ...settings }),
  anthropic: (settings = {}) => anthropic("claude-sonnet-5", { apiKey: KEY, ...settings }),
}

const claudeModel = (id: string) => anthropic(id, { apiKey: KEY })
const COMPATIBLE = "aisdk:@ai-sdk/openai-compatible", CLAUDE_COMPATIBLE = "aisdk:@ai-sdk/anthropic"
/** A model as the engine makes it for a node the product hands it (`engineModelConfig` in `codepuppy-models.ts`). */
const engineModel = (id: string, specifier: string, modelID: string): Promise<LanguageModel> => {
  const info = structuredClone(Info.default(Provider.ID.make(id), ID.make(modelID))) as any
  Object.assign(info, { package: specifier, settings: { baseURL: "http://node.invalid/v1", apiKey: KEY } })
  resolution.AISDKNative.rewrite(info, { builtins: Provider.builtinPackages, specifier, providerID: id, modelID })
  return Effect.runPromise(ModelResolver.fromCatalogModel(info))
}
/** One model for each API the engine picks by the id of a custom node. The last cases below go through all the ids. */
for (const [name, id, specifier, modelID] of [
  ["alibaba chat", "alibaba", COMPATIBLE, "qwen3.8-max"], ["alibaba messages", "alibaba", CLAUDE_COMPATIBLE, "qwen3.8-max"],
  ["zai chat", "zai", COMPATIBLE, "glm-5.3"], ["zai messages", "zai-coding-plan", CLAUDE_COMPATIBLE, "glm-5.3"],
  ["meta messages", "meta", CLAUDE_COMPATIBLE, "muse-spark-1"], ["minimax messages", "minimax-cn", CLAUDE_COMPATIBLE, "MiniMax-M3"],
  ["moonshot messages", "moonshotai", CLAUDE_COMPATIBLE, "kimi-k3"], ["responses", "cloudflare-ai-gateway", COMPATIBLE, "openai/gpt-5.5"],
] as const) {
  const model = await engineModel(id, specifier, modelID)
  models[name] = () => model
}

const bash = { name: "bash", description: "Run a shell command", inputSchema: { type: "object", properties: { command: { type: "string", description: "What to run" }, timeout: { type: ["integer", "null"], minimum: 0 } }, required: ["command"], additionalProperties: false } }
const read = { name: "read", description: "Read a file", inputSchema: { type: "object", properties: { path: { type: "string" }, range: { anyOf: [{ type: "object", properties: { from: { type: "integer" } } }, { type: "null" }] } }, required: ["path"] } }
const CHOICE = { name: "choice", description: "One of two", inputSchema: { anyOf: [{ type: "object", properties: { action: { type: "string", enum: ["a"] } }, required: ["action"] }, { type: "object", properties: { action: { enum: ["b", null] } } }] } }
const PIXEL = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="

const TEXT = recorded("deepinfra-chat/deepinfra-llama-3-3-70b-text").body
const CLAUDE = recorded("examples/tools/bash-agent").body
const RESPONSE = recorded("cloudflare-ai-gateway/cloudflare-ai-gateway-openai-gpt-5-nano-text").body
const cases: Case[] = []
const ANSWERS: Record<string, string> = { messages: CLAUDE, responses: RESPONSE, "chat-completions": TEXT }
/** `request()` refuses two tools of one name side by side. The client takes the later one, from a caller that makes its request itself. */
const LATER = { name: "bash-again", description: "The later one", inputSchema: { type: "object" } }
const twice = (tools: readonly any[]): any[] => tools.map((tool) => ({ ...tool, ...(tool.name === LATER.name ? { name: "bash" } : {}), ...(tool.tools ? { tools: twice(tool.tools) } : {}) }))
const asked = (input: LLMRequestInput): LLMRequest => {
  const made = request(input)
  return JSON.stringify(made.tools).includes(LATER.name) ? { ...made, tools: twice(made.tools) } : made
}
const add = (name: string, input: LLMRequestInput, answer: Partial<Answer> = {}) =>
  cases.push({ name, request: asked(input), answer: { body: ANSWERS[input.model.api.name]!, ...answer } })

// 1. Each recorded answer of each wire format, whole and in pieces that split its frames and its characters.
const WIRES: Record<string, RegExp> = { messages: /\/messages(\?|$)/, responses: /\/responses(\?|$)/, "chat-completions": /\/chat\/completions(\?|$)/ }
for (const [folder, name] of [
  ["deepinfra-chat", "platform"], ["alibaba-chat", "platform"], ["zai-chat", "zai"], ["openai-compatible-chat", "platform"], ["groq-chat", "platform"],
  ["cerebras-chat", "platform"], ["mistral-chat-glm", "platform"], ["digitalocean-chat", "platform"], ["meta-chat", "platform"], ["cloudflare-ai-gateway", "platform"],
  ["minimax-chat", "minimax"], ["moonshot-chat", "moonshot"], ["alibaba-chat", "alibaba chat"], ["zai-chat", "zai chat"],
  ["anthropic-messages", "anthropic"], ["anthropic-messages-cache", "anthropic"], ["anthropic-compatible-messages", "anthropic"], ["bedrock-mantle-messages", "anthropic"],
  ["cloudflare-ai-gateway", "anthropic"], ["examples/tools", "anthropic"], ["alibaba-messages", "alibaba messages"], ["alibaba-messages", "zai messages"],
  ["meta-messages", "meta messages"], ["minimax-messages", "minimax messages"], ["moonshot-messages", "moonshot messages"],
  ["openai-responses", "responses"], ["openai-responses-cache", "responses"], ["cloudflare-ai-gateway", "responses"], ["openrouter-responses", "responses"], ["digitalocean-responses", "responses"],
] as const) {
  const model = models[name]!()
  let used = 0
  for (const file of readdirSync(join(RECORDINGS, folder)).sort()) {
    JSON.parse(readFileSync(join(RECORDINGS, folder, file), "utf8")).interactions.forEach((exchange: any, at: number) => {
      if (!WIRES[model.api.name]!.test(exchange.request.url ?? "") || typeof exchange.response.body !== "string") return
      used++
      for (const piece of [undefined, 11]) add(`answer ${name}: ${folder}/${file.replace(/\.json$/, "")}#${at}${piece ? ` in pieces of ${piece}` : ""}`, { model, prompt: "hi", tools: [bash] }, { status: exchange.response.status, headers: exchange.response.headers, body: exchange.response.body, piece })
    })
  }
  if (used === 0) throw new Error(`${folder} has no recorded answer of ${name}`)
}

// 2. What a request can hold.
const image = Media.base64(PIXEL, "image/png")
// What each API keeps with a thought, under the name of the provider that said it.
const METADATA = Object.fromEntries(["codepuppy", "zhipuai", "deepseek", "minimax", "moonshot", "anthropic", "alibaba", "zai", "meta", "minimax-cn", "openai", "cloudflare-ai-gateway"]
  .map((key) => [key, { reasoningField: "reasoning_content", signature: "c2lnbmF0dXJl", itemId: "rs_1", encryptedContent: "ZW5jcnlwdGVk" }]))
const conversation = [
  Message.system("Be brief."),
  Message.user("List the files."),
  Message.assistant([{ type: "reasoning", text: "I should look.", native: METADATA }, { type: "text", text: "Looking." }, { type: "tool-call", id: "call_1", name: "bash", input: { command: "ls" } }, { type: "tool-call", id: "call_2", name: "read", input: { path: "a" } }]),
  Message.tool([ToolResultPart.make({ id: "call_1", name: "bash", result: "a\nb", resultType: "text" })]),
  Message.tool([ToolResultPart.make({ id: "call_2", name: "read", result: { code: "ENOENT", path: "a" }, resultType: "error" })]),
  Message.assistant("Two files."),
  Message.user([{ type: "text", text: "And this?" }, { type: "media", media: image, filename: "a.png" }]),
]
for (const [route, model] of Object.entries(models)) {
  add(`request ${route}: a prompt`, { model: model(), prompt: "hi", maxTokens: 512 })
  add(`request ${route}: system, tools and a conversation with thinking, tools, an error and an image`, { model: model(), system: "You are a puppy.", messages: conversation, tools: [bash, read], maxTokens: 2048, temperature: 0.2, topP: 0.9, stop: ["END"] })
  add(`request ${route}: a tool must be called`, { model: model(), prompt: "hi", tools: [bash, read], toolChoice: "required" })
  add(`request ${route}: one tool must be called`, { model: model(), prompt: "hi", tools: [bash, read], toolChoice: { type: "tool", name: "read" } })
  add(`request ${route}: tools whose arguments are a choice, nothing, or a list of names`, { model: model(), prompt: "hi", tools: [
    CHOICE,
    { name: "nothing", description: "No arguments", inputSchema: {} },
    { name: "empty", description: "An empty struct", inputSchema: { anyOf: [{ type: "object" }, { type: "array" }] } },
    { name: "tuple", description: "A pair", inputSchema: { properties: { pair: { type: "array", prefixItems: [{ type: "string" }, { type: "number" }], items: false } } } },
  ] })
  add(`request ${route}: no tool may be called`, { model: model(), prompt: "hi", tools: [bash], toolChoice: "none" })
  add(`request ${route}: a tool that is not there is forced`, { model: model(), prompt: "hi", tools: [bash], toolChoice: { type: "tool", name: "gone" } })
  add(`request ${route}: headers, query, untyped options and a body of its own`, {
    model: model(), prompt: "hi", tools: [bash],
    native: { parallelToolCalls: false, vendor_flag: { a: 1 }, model: "not this one" },
    http: { headers: { "X-Title": "Puppy", "content-type": "application/json" }, query: { trace: "1 2" }, body: { vendor_flag: { b: 2 }, extra: [1, 2.5, null] } },
  })
  add(`request ${route}: half a character`, { model: model(), system: "a\ud800b", messages: [Message.user("x\udc00"), Message.assistant([{ type: "tool-call", id: "c", name: "bash", input: { command: "\ud83d" } }]), Message.tool([ToolResultPart.make({ id: "c", name: "bash", result: "\ud83d", resultType: "text" })])], tools: [bash] })
  add(`request ${route}: a tool call without its result`, { model: model(), messages: [Message.user("a"), Message.assistant([{ type: "tool-call", id: "c", name: "bash", input: { command: "ls" } }]), Message.user("b")], tools: [bash] })
  add(`request ${route}: a tool gives text and an image`, { model: model(), messages: [Message.user("a"), Message.assistant([{ type: "tool-call", id: "c", name: "read", input: { path: "a.png" } }]), Message.tool([ToolResultPart.make({ id: "c", name: "read", result: [{ type: "text", text: "here" }, { type: "file", uri: `data:image/png;base64,${PIXEL}`, mime: "image/png", name: "a.png" }], resultType: "content" })])], tools: [read] })
  add(`request ${route}: a tool gives data`, { model: model(), messages: [Message.user("a"), Message.assistant([{ type: "tool-call", id: "c", name: "read", input: { path: "a" } }]), Message.tool([ToolResultPart.make({ id: "c", name: "read", result: { n: 1, f: 0.5, nested: { empty: [] } }, resultType: "json" })])], tools: [read] })
  add(`request ${route}: a note between two turns`, { model: model(), messages: [Message.user("a"), Message.assistant("b"), Message.system("The date is now 2026-12-24."), Message.user("c")] })
  add(`request ${route}: a picture by its address`, { model: model(), messages: [Message.user([{ type: "text", text: "see" }, { type: "media", media: Media.url("https://files.invalid/a.png", { mediaType: "image/png" }) }])] })
  add(`request ${route}: a picture in memory`, { model: model(), messages: [Message.user([{ type: "media", media: Media.bytes(Buffer.from(PIXEL, "base64"), "image/png") }])] })
  add(`request ${route}: a file of this machine`, { model: model(), messages: [Message.user([{ type: "media", media: Media.url("file:///etc/hosts", { mediaType: "image/png" }) }])] })
  add(`request ${route}: a cache policy and an affinity`, { model: model(), system: "s", messages: conversation, tools: [bash, read], cache: { tools: false, messages: { tail: 2 }, ttl: "1h" }, affinity: "ses_1" })
  add(`request ${route}: no cache`, { model: model(), system: "s", messages: conversation, tools: [bash], cache: "none", affinity: "ses_1" })
  add(`request ${route}: two tools of one name`, { model: model(), prompt: "hi", tools: [bash, read, LATER] })
  add(`request ${route}: tools that come and go in the conversation`, { model: model(), tools: [bash], messages: [
    Message.user("a"), Message.assistant("b"), Message.tools({ add: [read, CHOICE, { ...read, description: "The later one" }], remove: [] }), Message.user("c"), Message.assistant("d"), Message.tools({ add: [], remove: ["bash"] }), Message.user("e"),
  ] })
  add(`request ${route}: a group of tools`, { model: model(), prompt: "hi", tools: [ToolNamespace.make({ name: "crm", description: "Customers", tools: [bash, CHOICE, LATER] }), read] })
  add(`request ${route}: every frame as it came`, { model: model(), prompt: "hi", includeRaw: true })
}
for (const effort of ["none", "low", "high", "max"]) {
  add(`request platform: reasoning effort ${effort}`, { model: models.platform(), prompt: "hi", native: { reasoningEffort: effort, textVerbosity: "low" } })
  add(`request moonshot: reasoning effort ${effort}`, { model: models.moonshot(), prompt: "hi", native: { reasoningEffort: effort } })
  add(`request anthropic: effort ${effort}`, { model: models.anthropic(), prompt: "hi", native: { effort } })
}
add("request platform: a malformed option beside a good one", { model: models.platform(), prompt: "hi", tools: [bash], native: { reasoningEffort: "low", parallelToolCalls: "yes", metadata: 3 } })
const FORMAT = { type: "json_object" }
for (const [route, ...options] of [
  ["alibaba chat", { enableThinking: true, thinkingBudget: 100, preserveThinking: true, clearThinking: false, reasoningEffort: "high", toolStream: true, repetitionPenalty: 1.1, responseFormat: FORMAT, enableSearch: true, searchOptions: { forced_search: true } }, { thinking: { type: "disabled" }, parallelToolCalls: true }, { thinkingBudget: 5000 }],
  ["zai chat", { thinking: { type: "enabled", clear_thinking: false }, toolStream: false, doSample: true, requestID: "r", userID: "u", reasoningEffort: "low", responseFormat: FORMAT }, { thinking: { type: "disabled" }, parallelToolCalls: false }],
  ["alibaba messages", { effort: "high", thinking: { type: "enabled", budgetTokens: 2000 } }, { thinking: { type: "enabled", budget_tokens: 9000 } }, { thinking: { type: "enabled" }, outputConfig: { effort: "low" } }, { thinking: { type: "disabled" } }],
  ["zai messages", { effort: "high", thinking: { type: "enabled" } }, { thinking: { type: "adaptive" }, metadata: { user_id: "u" } }, { thinking: { type: "disabled" } }],
  ["meta messages", { effort: "high", thinking: { type: "adaptive" } }, { thinking: { type: "enabled", budgetTokens: 1024 } }],
  ["minimax messages", { thinking: { type: "adaptive" } }, { thinking: { type: "disabled" }, serviceTier: "auto" }],
  ["moonshot messages", { effort: "max", thinking: { type: "adaptive" } }, { outputConfig: { format: { type: "json_schema", schema: { type: "object" } } } }],
  ["responses", { reasoningEffort: "high", reasoningSummary: "auto", textVerbosity: "low", include: ["reasoning.encrypted_content"], store: false, serviceTier: "flex", parallelToolCalls: false, maxToolCalls: 3, metadata: { a: "b" }, truncation: "auto", safetyIdentifier: "s", topLogprobs: 2 }, { reasoningEffort: "none", store: true }, { allowedTools: { mode: "auto", toolNames: ["bash"] } }],
] as const) {
  options.forEach((native, at) => add(`request ${route}: options of its own, ${at + 1}`, { model: models[route]!(), messages: conversation, tools: [bash], maxTokens: 4096, native: native as any }))
  Object.keys(options[0]).forEach((key) => add(`request ${route}: a malformed ${key}`, { model: models[route]!(), prompt: "hi", tools: [bash], native: { ...options[0], [key]: 3 } as any }))
}
add("request minimax: thinking switched off", { model: models.minimax(), prompt: "hi", native: { thinking: { type: "disabled" }, reasoningSplit: false } })
add("request moonshot: thinking kept", { model: models.moonshot(), prompt: "hi", native: { thinking: { type: "enabled", keep: "all" } } })
add("request anthropic: thinking with a budget, other spelling", { model: claudeModel("claude-sonnet-4-5"), prompt: "hi", maxTokens: 4096, native: { thinking: { type: "enabled", budgetTokens: 1024 }, serviceTier: "auto", metadata: { user_id: "u" } } })
add("request anthropic: thinking with a budget, wire spelling", { model: claudeModel("claude-opus-4-1"), prompt: "hi", maxTokens: 4096, native: { thinking: { type: "enabled", budget_tokens: 1024, display: "summarized" }, inference_geo: "us", speed: "fast" } })
add("request anthropic: thinking adapts", { model: claudeModel("claude-opus-5-5"), messages: conversation, tools: [bash], native: { thinking: { type: "adaptive" }, outputConfig: { effort: "high" } } })
add("request anthropic: betas of the caller", { model: models.anthropic(), prompt: "hi", http: { headers: { "Anthropic-Beta": "mine-2026-01-01, interleaved-thinking-2025-05-14", "anthropic-version": "2099-01-01" } } })
add("request anthropic: another host", { model: models.anthropic({ baseURL: "https://proxy.invalid/anthropic/v1/", provider: "mine" }), prompt: "hi" })
for (const id of ["claude-3-5-haiku-20241022", "claude-sonnet-4-5", "claude-opus-4-8", "claude-opus-5-0", "claude-opus-5-5", "claude-haiku-4-5"]) add(`request anthropic: ${id}`, { model: claudeModel(id), system: "s", messages: conversation, tools: [bash, read] })
for (const [name, baseURL] of [["with a query", "http://gateway.invalid/openai/v1?tenant=a%20b"], ["with the whole address", "http://gateway.invalid/deployments/m/chat/completions?api-version=1&rest="], ["with slashes behind it", "http://gateway.invalid/v1//"], ["with a mark", "http://gateway.invalid/v1#rest"], ["that is none", "gateway"]] as const)
  add(`request platform: a base URL ${name}`, { model: models.platform({ baseURL }), prompt: "hi", http: { query: { trace: "1" } } })
add("request platform: no base URL", { model: { ...models.platform(), api: { ...models.platform().api.with({}) } } as LanguageModel, prompt: "hi" })
const capable = (model: LanguageModel, capabilities: LanguageModel["capabilities"], compatibility: LanguageModel["compatibility"] = {}): LanguageModel => ({ ...model, capabilities: { ...model.capabilities, ...capabilities }, compatibility: { ...model.compatibility, ...compatibility } })
add("request platform: a model that takes no sampling", { model: capable(models.platform(), { temperature: false, topP: false, topK: false }), prompt: "hi", temperature: 1, topP: 0.5, topK: 4 })
add("request platform: strict tools, no usage while streaming, one cache key", { model: capable(models.platform(), { tools: { strict: true }, streamUsage: false, store: true, cache: { affinity: true } }), prompt: "hi", tools: [bash], affinity: "ses_1" })
add("request platform: cache marks in the text", { model: capable(models.platform(), { cache: { explicit: { maxBreakpoints: 3, targets: ["system", "messages"] } } }), system: "s", messages: conversation, tools: [bash], cache: "auto" })
add("request platform: no cache at all", { model: capable(models.platform(), { cache: false }), system: "s", messages: conversation, tools: [bash], affinity: "ses_1" })
add("request platform: a model with its own names", { model: capable(models.platform(), {}, { maxTokensField: "max_completion_tokens", reasoningField: "reasoning", requireReasoning: true, requireAssistantContent: true, requireAssistantAfterTool: true, sanitizer: "gemini" }), messages: conversation, tools: [bash, read], maxTokens: 9 })
add("request platform: the options of the model and those of the request", { model: { ...models.platform(), options: { temperature: 0.1, maxTokens: 7, native: { reasoningEffort: "low", vendor: { a: 1 } }, http: { headers: { "x-a": "model" }, body: { extra: { a: 1 } } } } } as LanguageModel, prompt: "hi", temperature: 0.4, native: { vendor: { b: 2 } }, http: { headers: { "x-b": "request" }, body: { extra: { b: 2 } } } })
const COST = { text: { input: { price: 3, cache: { read: 0.3, write: { "5m": 3.75, "1h": 6 } } }, output: { price: 15 } } }
add("request anthropic: a model with prices", { model: { ...models.anthropic(), cost: COST } as LanguageModel, prompt: "hi" })
add("request platform: a model with prices", { model: { ...models.platform(), cost: COST } as LanguageModel, prompt: "hi" })

// 3. What can go wrong.
const chat = (delta: unknown, finish: string | null = null) => ({ id: "c", object: "chat.completion.chunk", created: 1, model: "m", choices: [{ index: 0, delta, finish_reason: finish }] })
const claude = (type: string, fields: object = {}) => ({ type, ...fields })
const begun = [claude("message_start", { message: { id: "m", type: "message", role: "assistant", model: "m", content: [], usage: { input_tokens: 1, output_tokens: 1 } } }), claude("content_block_start", { index: 0, content_block: { type: "text", text: "" } }), claude("content_block_delta", { index: 0, delta: { type: "text_delta", text: "Hal" } })]
const responding = [
  { type: "response.created", response: { id: "resp_1", service_tier: null } },
  { type: "response.output_item.added", output_index: 0, item: { type: "message", id: "msg_1", role: "assistant", content: [] } },
  { type: "response.output_text.delta", output_index: 0, item_id: "msg_1", content_index: 0, delta: "Hal" },
]
const HELLO: Record<string, unknown[]> = { messages: begun, responses: responding, "chat-completions": [chat({ role: "assistant", content: "Hal" })] }
/** The rest of the answer that `HELLO` begins, whole. */
const BYE: Record<string, unknown[]> = {
  messages: [claude("content_block_stop", { index: 0 }), claude("message_delta", { delta: { stop_reason: "end_turn", stop_sequence: null }, usage: { output_tokens: 9 } }), claude("message_stop")],
  responses: [{ type: "response.output_item.done", output_index: 0, item: { type: "message", id: "msg_1", role: "assistant", content: [{ type: "output_text", text: "Hal" }] } }, { type: "response.completed", response: { id: "resp_1", output: [], usage: { input_tokens: 3, output_tokens: 2, total_tokens: 5 } } }],
  "chat-completions": [chat({}, "stop"), { ...chat({}), choices: [], usage: { prompt_tokens: 3, completion_tokens: 2, total_tokens: 5 } }, "[DONE]"],
}
for (const [route, model] of Object.entries(models)) {
  const hello = HELLO[model().api.name]!, bye = BYE[model().api.name]!
  const json = { "content-type": "application/json" }
  const ask = { model: model(), prompt: "hi", tools: [bash] }
  add(`error ${route}: 400`, ask, { status: 400, headers: json, body: JSON.stringify({ error: { message: "unknown parameter", type: "invalid_request_error", param: "x", code: "bad" } }) })
  add(`error ${route}: 400, too long`, ask, { status: 400, headers: json, body: JSON.stringify({ type: "error", error: { message: "prompt is too long: 250000 tokens > 200000 maximum", type: "invalid_request_error", code: "context_length_exceeded" } }) })
  add(`error ${route}: 401`, ask, { status: 401, headers: json, body: JSON.stringify({ error: { message: "invalid key", type: "authentication_error" } }) })
  add(`error ${route}: 402`, ask, { status: 402, headers: json, body: JSON.stringify({ error: { message: "insufficient balance" } }) })
  add(`error ${route}: 413`, ask, { status: 413, headers: json, body: "too large" })
  add(`error ${route}: 429 with a delay`, ask, { status: 429, headers: { ...json, "retry-after": "7", "x-ratelimit-remaining-requests": "0" }, body: JSON.stringify({ error: { message: "slow down", type: "rate_limit_error" } }) })
  add(`error ${route}: 503`, ask, { status: 503, headers: json, body: JSON.stringify({ error: { message: "overloaded", type: "overloaded_error" } }) })
  add(`error ${route}: an error in the stream`, ask, { body: sse(...hello, { type: "error", error: { type: "overloaded_error", message: "Overloaded", code: "overloaded" } }) })
  add(`error ${route}: a rate limit in the stream`, ask, { body: sse(...hello, { type: "error", error: { type: "rate_limit_error", message: "Rate limit reached", code: "rate_limit_exceeded" } }) })
  add(`error ${route}: an error with a code only`, ask, { body: sse(...hello, { error: { code: 500, message: "internal" } }) })
  add(`error ${route}: a frame that is no JSON`, ask, { body: sse(...hello, "{not json") })
  add(`error ${route}: a frame of another shape`, ask, { body: sse(...hello, { type: "content_block_delta", index: "x", choices: "none" }) })
  add(`error ${route}: the answer stops early`, ask, { body: sse(...hello) })
  add(`error ${route}: an empty answer`, ask, { body: "" })
  add(`error ${route}: a page instead of an answer`, ask, { headers: { "content-type": "text/html" }, body: "<html>login</html>" })
  add(`error ${route}: the connection breaks`, ask, { body: sse(...hello), broken: true })
  // Where the answer ends. A frame counts once its blank line has come.
  for (const piece of [undefined, 1]) {
    const how = piece ? ", byte by byte" : ""
    const ends = (name: string, body: string, more: Partial<Answer> = {}) => add(`end ${route}: ${name}${how}`, ask, { body, piece, ...more })
    ends("whole", sse(...hello, ...bye))
    bye.forEach((_, at) => {
      ends(`up to frame ${at + 1} of the end, without its blank line`, sse(...hello, ...bye.slice(0, at + 1)).trimEnd())
      ends(`up to half of frame ${at + 1} of the end`, sse(...hello, ...bye.slice(0, at + 1)).slice(0, -8))
      ends(`the connection breaks after frame ${at + 1} of the end`, sse(...hello, ...bye.slice(0, at + 1)), { broken: true })
    })
    ends("text after it", sse(...hello, ...bye, ...hello))
    ends("no JSON after it", sse(...hello, ...bye, "{not json"))
    ends("usage after it, without its blank line", sse(...hello, ...bye.filter((frame) => !JSON.stringify(frame).includes('"usage"')), ...bye.filter((frame) => JSON.stringify(frame).includes('"usage"'))).trimEnd())
    ends("lines that end in CR LF", sse(...hello, ...bye).replaceAll("\n", "\r\n"))
    ends("lines that end in CR", sse(...hello, ...bye).replaceAll("\n", "\r"))
    ends("a mark of the byte order, comments, keepalives, ids and names of events", "\ufeff: hi\n\n" + [...hello, ...bye].map((frame) => `: ping\nid: 1\nretry: 5\ndata:${typeof frame === "string" ? frame : JSON.stringify(frame)}\n\ndata: null\n\ndata: : keepalive\n\ndata:\n\n`).join(""))
    ends("frames over several lines", [...hello, ...bye].map((frame) => `data: ${typeof frame === "string" ? frame : JSON.stringify(frame, null, 1).replaceAll("\n", "\ndata: ")}\n\n`).join(""))
    ends("a letter that is no UTF-8", sse(...hello, ...bye).replace("Hal", "Ha\ue000"), { bad: true })
  }
  add(`answer ${route}: half a character at a time`, ask, { body: sse(...hello, ...bye).replace('"Hal"', '"Ha\\ud83d"') })
  add(`answer ${route}: a backslash before what looks like half a character`, ask, { body: sse(...hello, ...bye).replace('"Hal"', '"Ha\\\\ud83d 😀"') })
  add(`answer ${route}: counts with a point`, ask, { body: sse(...hello, ...bye).replace(/(_tokens":\d+)/g, "$1.0") })
  add(`answer ${route}: a character in two frames`, ask, { body: sse(...hello.slice(0, -1), ...["\\ud83d", "\\ude00"].map((half) => JSON.parse(JSON.stringify(hello.at(-1)).replace('"Hal"', `"${half}"`)))) .replaceAll("\ud83d", "\\ud83d") + sse(...bye) })
}
const tool = (index: number, fields: object, args: string) => ({ tool_calls: [{ index, ...fields, function: { ...("id" in fields ? { name: "bash" } : {}), arguments: args } }] })
for (const [name, args] of [["whole", '{"command":"ls"}'], ["empty", ""], ["broken", '{"command":'], ["no object", '"ls"']] as const) {
  add(`answer platform: the arguments of a tool are ${name}`, { model: models.platform(), prompt: "hi", tools: [bash] }, { body: sse(chat({ role: "assistant", content: "I look." }), chat(tool(0, { id: "call_a", type: "function" }, args.slice(0, 5))), chat(tool(0, {}, args.slice(5))), chat({}, "tool_calls"), "[DONE]") })
  add(`answer anthropic: the arguments of a tool are ${name}`, { model: models.anthropic(), prompt: "hi", tools: [bash] }, { body: sse(...begun, claude("content_block_stop", { index: 0 }), claude("content_block_start", { index: 1, content_block: { type: "tool_use", id: "toolu_a", name: "bash", input: {} } }), claude("content_block_delta", { index: 1, delta: { type: "input_json_delta", partial_json: args } }), claude("content_block_stop", { index: 1 }), claude("message_delta", { delta: { stop_reason: "tool_use", stop_sequence: null }, usage: { output_tokens: 9 } }), claude("message_stop")) })
}
add("answer platform: two tools at once", { model: models.platform(), prompt: "hi", tools: [bash, read] }, { body: sse(chat({ role: "assistant", content: null, ...tool(0, { id: "a", type: "function" }, '{"command":') }), chat(tool(1, { id: "b", type: "function" }, '{"command":"pwd"}')), chat(tool(0, {}, '"ls"}')), chat({}, "tool_calls"), { ...chat({}), choices: [], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15, prompt_tokens_details: { cached_tokens: 4 }, completion_tokens_details: { reasoning_tokens: 2 } } }, "[DONE]") })
for (const reason of ["length", "content_filter", "stop", "function_call", "odd"]) add(`answer platform: it ends with ${reason}`, { model: models.platform(), prompt: "hi" }, { body: sse(chat({ content: "Ha" }), chat({}, reason), "[DONE]") })
for (const reason of ["max_tokens", "refusal", "stop_sequence", "pause_turn", "odd"]) add(`answer anthropic: it ends with ${reason}`, { model: models.anthropic(), prompt: "hi" }, { body: sse(...begun, claude("content_block_stop", { index: 0 }), claude("message_delta", { delta: { stop_reason: reason, stop_sequence: null }, usage: { output_tokens: 9 } }), claude("message_stop")) })

// 4. Each field of each frame with another shape, or without it: what the official implementation refuses, reads or passes over.
const called: Record<string, unknown[]> = {
  "chat-completions": [
    chat({ role: "assistant", reasoning_content: "Hm", reasoning_details: [{ type: "reasoning.text", text: "Hm", index: 0, id: "r", signature: "s", format: "f" }] }), chat({ content: "Hal" }),
    chat({ tool_calls: [{ index: 0, id: "a", type: "function", function: { name: "bash", arguments: '{"command":' } }] }), chat({ tool_calls: [{ index: 0, function: { arguments: '"ls"}' } }] }),
    { ...chat({}, "tool_calls"), usage: { prompt_tokens: 3, completion_tokens: 2, total_tokens: 5, prompt_tokens_details: { cached_tokens: 1 }, completion_tokens_details: { reasoning_tokens: 1 } } }, "[DONE]",
  ],
  messages: [
    claude("message_start", { message: { id: "m", type: "message", role: "assistant", model: "m", content: [], usage: { input_tokens: 3, output_tokens: 1, cache_read_input_tokens: 1, cache_creation_input_tokens: 1 } } }),
    claude("content_block_start", { index: 0, content_block: { type: "thinking", thinking: "", signature: "" } }), claude("content_block_delta", { index: 0, delta: { type: "thinking_delta", thinking: "Hm" } }),
    claude("content_block_delta", { index: 0, delta: { type: "signature_delta", signature: "s" } }), claude("content_block_stop", { index: 0 }),
    claude("content_block_start", { index: 1, content_block: { type: "text", text: "" } }), claude("content_block_delta", { index: 1, delta: { type: "text_delta", text: "Hal" } }), claude("content_block_stop", { index: 1 }),
    claude("content_block_start", { index: 2, content_block: { type: "tool_use", id: "a", name: "bash", input: {} } }), claude("content_block_delta", { index: 2, delta: { type: "input_json_delta", partial_json: '{"command":"ls"}' } }), claude("content_block_stop", { index: 2 }),
    claude("message_delta", { delta: { stop_reason: "tool_use", stop_sequence: null, stop_details: { category: "c", explanation: "e" } }, usage: { output_tokens: 9 } }), claude("message_stop"),
  ],
  responses: [
    responding[0],
    { type: "response.output_item.added", output_index: 0, item: { type: "reasoning", id: "rs_1", summary: [], encrypted_content: "x" } }, { type: "response.reasoning_summary_part.added", output_index: 0, item_id: "rs_1", summary_index: 0, part: { type: "summary_text", text: "" } },
    { type: "response.reasoning_summary_text.delta", output_index: 0, item_id: "rs_1", summary_index: 0, delta: "Hm" }, { type: "response.output_item.done", output_index: 0, item: { type: "reasoning", id: "rs_1", summary: [{ type: "summary_text", text: "Hm" }], encrypted_content: "xy" } },
    { type: "response.output_item.added", output_index: 1, item: { type: "message", id: "msg_1", role: "assistant", content: [] } }, { type: "response.output_text.delta", output_index: 1, item_id: "msg_1", content_index: 0, delta: "Hal" },
    { type: "response.output_item.done", output_index: 1, item: { type: "message", id: "msg_1", role: "assistant", phase: "final", content: [{ type: "output_text", text: "Hal", annotations: [] }] } },
    { type: "response.output_item.added", output_index: 2, item: { type: "function_call", id: "fc_1", call_id: "a", name: "bash", arguments: "" } }, { type: "response.function_call_arguments.delta", output_index: 2, item_id: "fc_1", delta: '{"command":"ls"}' },
    { type: "response.function_call_arguments.done", output_index: 2, item_id: "fc_1", arguments: '{"command":"ls"}' }, { type: "response.output_item.done", output_index: 2, item: { type: "function_call", id: "fc_1", call_id: "a", name: "bash", arguments: '{"command":"ls"}' } },
    { type: "response.completed", response: { id: "resp_1", service_tier: "default", output: [], usage: { input_tokens: 3, output_tokens: 2, total_tokens: 5, input_tokens_details: { cached_tokens: 1 }, output_tokens_details: { reasoning_tokens: 1 } } } },
  ],
}
const paths = (value: unknown, at: readonly (string | number)[] = []): (string | number)[][] =>
  value === null || typeof value !== "object" ? [] : Object.keys(value).flatMap((key) => [[...at, key], ...paths((value as any)[key], [...at, key])])
const SHAPES: [string, unknown][] = [["missing", undefined], ["null", null], ["true", true], ["-1", -1], ["1.5", 1.5], ['"x"', "x"], ['""', ""], ["[]", []], ["{}", {}], ["[1]", [1]]]
const changed = (frame: unknown, path: readonly (string | number)[], value: unknown) => {
  const copy = structuredClone(frame) as any
  const holder = path.slice(0, -1).reduce((at, key) => at[key], copy)
  if (value === undefined) delete holder[path.at(-1)!]
  else holder[path.at(-1)!] = value
  return copy
}
for (const route of ["platform", "anthropic", "responses"]) {
  const model = models[route]!()
  const frames = called[model.api.name]!
  add(`answer ${route}: a thought, a text and a tool`, { model, prompt: "hi", tools: [bash] }, { body: sse(...frames) })
  frames.forEach((frame, index) => paths(frame).forEach((path) => SHAPES.forEach(([shape, value]) =>
    add(`shape ${route}: frame ${index + 1}, ${path.join(".")} is ${shape}`, { model, prompt: "hi", tools: [bash] }, { body: sse(...frames.with(index, changed(frame, path, value))) }))))
  SHAPES.slice(1).forEach(([shape, value]) => add(`shape ${route}: a frame is ${shape}`, { model, prompt: "hi", tools: [bash] }, { body: sse(...frames.slice(0, 3), value, ...frames.slice(3)) }))
}

// 5. Every node the three routes can hand the engine. The engine takes an id it knows for the vendor of that name, and then speaks
// the API of that vendor. The user names a custom node, so it can have each of these ids. `parity.ts` shows the table of the engine.
const HOSTS = (resolution as unknown as { HOSTS: Record<string, unknown> }).HOSTS
const nodes = [
  ["platform", "codepuppy", COMPATIBLE] as const,
  ...BYOK_ADAPTERS.map((adapter) => ["byok", `${adapter.id}-byok`, adapter.nativePackage ?? (adapter.compat === "anthropic" ? CLAUDE_COMPATIBLE : COMPATIBLE)] as const),
  ...["mine", ...Object.keys(HOSTS)].flatMap((id) => [COMPATIBLE, CLAUDE_COMPATIBLE].map((specifier) => ["custom", id, specifier] as const)),
]
/** The protocol each node ends up with, or why the engine makes no model of it. */
const spoken: Record<string, string> = {}
for (const [route, id, specifier] of nodes) for (const modelID of ["m", "openai/m", "anthropic/m", "workers-ai/m"]) {
  const name = `${route} ${id} (${specifier === COMPATIBLE ? "openai" : specifier === CLAUDE_COMPATIBLE ? "anthropic" : specifier.split("providers/")[1]}), ${modelID}`
  const model = await engineModel(id, specifier, modelID).catch((error) => String(error))
  if (typeof model === "string") { spoken[name] = model; continue }
  const api = internal(model.api)
  spoken[name] = isCustom(api) ? api.name : api.protocol.id
  add(`node ${name}`, { model, system: "s", messages: conversation, tools: [bash, read, CHOICE], maxTokens: 64, affinity: "ses_1" }, { body: sse(...called[model.api.name]!) })
}
add("unsupported: an API the module does not speak", { model: gemini("gemini-3-pro", { apiKey: KEY }) as LanguageModel, prompt: "hi" })

interface Said { sends: unknown[]; events: unknown[]; error?: unknown; usages: boolean }

const plain = (value: unknown) => JSON.parse(JSON.stringify(value) ?? "null")

async function run(operations: typeof official, item: Pick<Case, "request" | "answer">): Promise<Said & { heard: StreamEvent[] }> {
  const sends: unknown[] = []
  const heard: StreamEvent[] = []
  const { status = 200, headers = SSE, body, piece, broken, bad } = item.answer
  const fetch = async (url: string | URL | Request, init?: RequestInit) => {
    const sent = init?.body === undefined ? "" : await new Response(init.body).text()
    // The trace of a request is a random number of the engine.
    const sentHeaders = [...new Headers(init?.headers)].filter(([name]) => name !== "b3" && name !== "traceparent").sort()
    sends.push({ url: String(url), method: init?.method, headers: Object.fromEntries(sentHeaders), body: JSON.parse(sent) })
    const bytes = bad ? new Uint8Array(Buffer.from(Buffer.from(body).toString("latin1").replace("\xee\x80\x80", "\xff"), "latin1")) : new TextEncoder().encode(body)
    const pieces = [...new Array(Math.ceil(bytes.length / (piece ?? Math.max(1, bytes.length)))).keys()].map((at) => bytes.slice(at * (piece ?? bytes.length), (at + 1) * (piece ?? bytes.length)))
    return new Response(new ReadableStream({ pull(controller) {
      const next = pieces.shift()
      if (next) controller.enqueue(next)
      else if (broken) controller.error(Object.assign(new TypeError("terminated"), { cause: Object.assign(new Error("read ECONNRESET"), { code: "ECONNRESET" }) }))
      else controller.close()
    } }), { status, headers })
  }
  const request = { ...item.request, http: { ...item.request.http, fetch: fetch as typeof globalThis.fetch } }
  const failed = await Effect.gen(function* () {
    const executor = yield* RequestExecutor.Service
    return yield* operations(executor).stream(request).pipe(Stream.runForEach((event) => Effect.sync(() => heard.push(event))), Effect.as(undefined), Effect.catch((error) => Effect.succeed(error)))
  }).pipe(Effect.provide(RequestExecutor.layer.pipe(Layer.provide(RequestExecutor.fetchHttp))), Effect.runPromise)
  const error = failed && failed instanceof AIError
    ? { ...plain({ ...failed.reason, message: failed.message, cause: undefined }), status: failed.status, isRetryable: failed.isRetryable, retryAfterMs: failed.retryAfterMs, body: failed.reason.body }
    : failed && { foreign: String(failed) }
  return { sends, events: plain(heard), error: plain(error ?? null) ?? undefined, usages: heard.every((event) => !("usage" in event) || event.usage === undefined || event.usage instanceof Usage), heard }
}

const only = process.argv[3]
const results: { name: string; ts: Said; rust: Said }[] = []
for (const item of cases.filter(({ name }) => !only || name.includes(only))) {
  const [a, b] = [await run(official, item), await run(rust, item)]
  const { heard, ...ts } = a
  const { heard: _, ...other } = b
  results.push({ name: item.name, ts, rust: other })
  // The next step replays what this one said: thinking with its signature, the call and its result.
  const calls = heard.filter((event) => event.type === "tool-call")
  if (!item.name.startsWith("answer ") || item.name.includes("pieces") || calls.length === 0 || a.error) continue
  const answer = await Effect.gen(function* () {
    return yield* official(yield* RequestExecutor.Service).generate({ ...item.request, http: { fetch: (async () => new Response(item.answer.body, { headers: SSE })) as never } })
  }).pipe(Effect.provide(RequestExecutor.layer.pipe(Layer.provide(RequestExecutor.fetchHttp))), Effect.runPromise)
  const next = { ...item.request, messages: [...item.request.messages, answer.message, ...calls.filter((call) => !call.providerExecuted).map((call) => Message.tool([ToolResultPart.make({ id: call.id, name: call.name, result: "done", resultType: "text" })]))] }
  const [c, d] = [await run(official, { request: next, answer: item.answer }), await run(rust, { request: next, answer: item.answer })]
  results.push({ name: `next step after ${item.name}`, ts: { ...c, heard: undefined } as never, rust: { ...d, heard: undefined } as never })
}

// Giving up: the connection is released and nothing more is asked.
const released: Record<string, unknown> = {}
for (const [who, operations] of [["ts", official], ["rust", rust]] as const) {
  for (const when of ["before the answer", "in the answer"]) {
    let cancelled = 0, asked = 0
    const model = models.platform()
    const fetch = async (_: unknown, init?: RequestInit) => {
      asked++
      init?.signal?.addEventListener("abort", () => cancelled++)
      if (when === "before the answer") return await new Promise<Response>((_, reject) => init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))))
      return new Response(new ReadableStream({ start: (controller) => controller.enqueue(new TextEncoder().encode(sse(chat({ role: "assistant", content: "Hal" })))), cancel: () => { cancelled++ } }), { headers: SSE })
    }
    let seen = 0
    await Effect.gen(function* () {
      const executor = yield* RequestExecutor.Service
      const fiber = yield* Effect.forkChild(operations(executor).stream({ ...request({ model, prompt: "hi" }), http: { fetch: fetch as never } }).pipe(Stream.runForEach(() => Effect.sync(() => seen++))))
      yield* Effect.sleep("50 millis")
      yield* Fiber.interrupt(fiber)
      yield* Effect.sleep("20 millis")
    }).pipe(Effect.provide(RequestExecutor.layer.pipe(Layer.provide(RequestExecutor.fetchHttp))), Effect.runPromise)
    released[`${who} ${when}`] = { asked, cancelled: cancelled > 0, seen: seen > 0 }
  }
}
// The pointer of another module in place of a call: here one of Node itself, which every socket has.
const refused = await new Promise<Record<string, string>>((done) => {
  const server = createServer().listen(0, "127.0.0.1", () => {
    const socket = connect((server.address() as AddressInfo).port, "127.0.0.1", () => {
      const pointer = (socket as any)._handle._externalStream
      done(Object.fromEntries((["next", "respond", "push", "finish", "close"] as const).map((name) => {
        const rest = { next: [], respond: [200, "{}"], push: [Buffer.from("a")], finish: [], close: [] }[name]
        try { return [name, `taken: ${(native[name] as any)(pointer, ...rest)}`] } catch (error) { return [name, (error as Error).message] }
      })))
      socket.destroy()
      server.close()
    })
  })
})

process.stdout.write(JSON.stringify({ spoken, refused, node: process.versions.node, opened: native.opened(), held: native.held(), results, released }))
