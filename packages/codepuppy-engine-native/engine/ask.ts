// A step of the engine in the words of the Rust AI SDK: the JSON that ../src/ask.rs reads. The two SDKs have the same model of a
// request, so only what they write differently is translated here.
import type { Api } from "../../ai/src/api.js"
import { AnthropicMessages } from "../../ai/src/protocols/anthropic-messages.js"
import { effortUpdate } from "../../ai/src/effort-updates.js"
import { toolResultText } from "../../ai/src/protocols/shared.js"
import { OpenResponsesOptions } from "../../ai/src/protocols/utils/open-responses-options.js"
import type {
  CachePolicy, Capabilities, ContentPart, LLMRequest, Message, NativeOptions, ToolResultPart,
} from "../../ai/src/schema/index.js"

export const askOf = (callId: string, request: LLMRequest, api: Api.Http) => ({
  callId,
  model: {
    id: request.model.id,
    provider: request.model.provider,
    protocol: api.protocol.id,
    api: api.name,
    // Only Anthropic's own transport adds the headers of its beta features.
    plain: api.transport !== AnthropicMessages.api.transport,
    baseUrl: api.baseURL,
    metadataKey: api.metadataKey ?? request.model.provider,
    query: api.query,
    capabilities: capabilities(request.model.capabilities),
    // The schemas of the tools are already what this model takes.
    compatibility: { ...request.model.compatibility, sanitizer: "none" },
  },
  request: {
    system: request.system,
    messages: request.messages.map(message),
    tools: request.tools,
    toolChoice: request.toolChoice,
    maxTokens: request.maxTokens,
    temperature: request.temperature,
    topP: request.topP,
    topK: request.topK,
    frequencyPenalty: request.frequencyPenalty,
    presencePenalty: request.presencePenalty,
    seed: request.seed,
    stop: request.stop,
    cache: cache(request.cache),
    affinity: request.affinity,
    options: options(api, request),
    headers: request.http?.headers,
    query: request.http?.query,
  },
})

/** The module takes the options its protocol types. The caller puts those that the official protocol does not type into the body. */
const options = (api: Api.Http, request: LLMRequest) => {
  if (api.name === "messages") return wireNames(request.native)
  // The official Responses API drops an option it cannot read. The module would refuse the step.
  return api.name === "responses" ? OpenResponsesOptions.resolve(request) : (request.native ?? {})
}

/** Anthropic's options have a second spelling. The one of the wire wins, as in the official protocol. */
const wireNames = ({ serviceTier, inferenceGeo, cacheControl, outputConfig, thinking, ...options }: NativeOptions = {}): NativeOptions => ({
  ...options,
  service_tier: options.service_tier ?? serviceTier,
  inference_geo: options.inference_geo ?? inferenceGeo,
  cache_control: options.cache_control ?? cacheControl,
  output_config: options.output_config ?? outputConfig,
  thinking: isRecord(thinking) && "budgetTokens" in thinking ? { ...thinking, budget_tokens: thinking.budgetTokens } : thinking,
})

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value)

const capabilities = ({ cache, ...rest }: Capabilities = {}) => ({
  ...rest,
  reasoningBlockBinding: rest.reasoning?.blockBinding,
  ...(cache === undefined || cache === false ? {} : {
    affinity: cache.affinity,
    explicitCache: cache.explicit === true ? "all" : cache.explicit && {
      configured: { maxBreakpoints: cache.explicit.maxBreakpoints, targets: cache.explicit.targets },
    },
  }),
})

const cache = (policy: CachePolicy | undefined) => {
  if (typeof policy !== "object") return policy
  const messages = policy.messages
  return { custom: { ...policy, messages: messages === false ? "disabled" : messages } }
}

const message = (message: Message) => {
  if (message.role === "user" || message.role === "assistant") return { ...message, content: message.content.map(part) }
  if (message.role === "tool") return { ...message, content: message.content.map(toolResult) }
  return { ...message, content: message.content.filter((part) => part.type === "text"), effort: effortUpdate(message) }
}

const part = (part: ContentPart) => {
  if (part.type === "tool-result") return toolResult(part)
  if (part.type !== "media") return part
  const { mediaType, source, expiresAt, info, native } = part.media
  const { type: kind, ...held } = source
  return {
    ...part,
    media: { mediaType, expiresAt, info, native, source: kind === "bytes" ? { kind: "base64", data: part.media.inline()?.base64 } : { kind, ...held } },
  }
}

const toolResult = (part: ToolResultPart) => {
  const { result } = part
  if (result.type === "text" || result.type === "error") return { ...part, result: { type: result.type, value: toolResultText(part) } }
  if (result.type !== "content") return part
  return {
    ...part,
    result: {
      type: "content",
      value: result.value.map((item) => (item.type === "file" ? { type: "file", uri: item.uri, mime: item.mime, filename: item.name } : item)),
    },
  }
}
