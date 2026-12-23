// The six axes of ADR-037#switch, each run through the bridge in `rust-bridge.ts`: hooks, tools, approvals and storage on
// the engine's side in this process, the Rust SDK in another, and an endpoint on 127.0.0.1 that counts. Every scenario
// asserts what it reports, and beside it stands an observation that shows the assertion can fail.
//
// This is the isolated proof. No line of it runs in the managed engine, and it switches nothing (ADR-037#switch).
import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { Message, type LLMEvent } from "../../packages/ai/src/effect"
import { platformRequestCredentialHeader } from "../../packages/ext/src/platform-credential-header"
import { refuseOutsideProviderAllowList } from "../../packages/ext/src/provider-allow"
import { routePlatformUrl } from "../../packages/util/src/codepuppy-bootstrap"
import { Effect, HttpClientResponse } from "./effect"
import { EngineSession } from "./engine-session"
import { toEngineEvents } from "./engine-shapes"
import { Host, runTurn, type Decision, type HookEvent, type Tool } from "./host-turn"
import { LoopbackEndpoint, type Answer } from "./loopback-endpoint"
import { RustBridge, RustError, type ModelRef, type RustCall, type RustEvent } from "./rust-bridge"
import { described, engineSdk, PinnedSdk } from "./typescript-sdk"

type Recording = Answer & { origin: string; request: any }
export type Axes = {
  root: string
  pin: string
  work: string
  binary: string
  /** Keys of the environment that must never show up on the wire. */
  ambient: { env: Record<string, string>; canary: string }
  keys: Record<"platform" | "anthropic" | "google" | "custom", string>
  recorded: (file: string, index: number) => Recording
  refusal: (provider: "anthropic" | "google", status: number) => Answer
  within: <T>(what: string, promise: Promise<T>, ms?: number) => Promise<T>
}

const ROUTES = {
  anthropic: "POST /v1/messages?beta=true",
  google: "POST /v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
  chat: "POST /v1/chat/completions",
  custom: "POST /lab/v1/chat/completions",
} as const
/** The address each model is configured with. `.invalid` never resolves: only a hook brings a request to the endpoint. */
const MODELS = {
  platform: { provider: "openai-compatible", providerID: "codepuppy", baseURL: "http://gateway.invalid/v1", id: "platform-model" },
  anthropic: { provider: "anthropic", providerID: "anthropic", baseURL: "http://anthropic.invalid/v1", id: "claude-haiku-4-5" },
  google: { provider: "google", providerID: "google", baseURL: "http://google.invalid/v1beta", id: "gemini-2.5-flash" },
  custom: { provider: "openai-compatible", providerID: "my-lab", baseURL: "http://my-lab.invalid/lab/v1", id: "lab-model" },
} as const satisfies Record<string, ModelRef>
type Route = keyof typeof MODELS
const ROUTE_OF = { platform: ROUTES.chat, anthropic: ROUTES.anthropic, google: ROUTES.google, custom: ROUTES.custom } as const
const CREDENTIAL_HEADER = { platform: "authorization", anthropic: "x-api-key", google: "x-goog-api-key", custom: "authorization" } as const

const RECORDINGS = {
  chatTurn: "vercel-native/continues-chat-muse-reasoning-and-tools.json",
  chatReasoning: "venice-chat/deepseek-v4-flash-preserves-reasoning-through-a-tool-loop-and-follow-up.json",
  chatText: "deepinfra-chat/deepinfra-llama-3-3-70b-text.json",
  claudeThinking: "bedrock-mantle-messages/replays-signed-thinking-through-a-tool-loop-and-native-system-update.json",
  geminiTool: "google-vertex/calls-a-tool.json",
  geminiAnswer: "google-vertex/continues-after-a-tool-result.json",
} as const
const PROMPT = "What is the weather in Paris?"
/** Long enough for a request that nobody asked for to arrive. */
const SETTLE_MS = 300
const HANG_UP_MS = 1000
const TIMEOUT_MS = 1000

const weather = (output: string, name = "get_weather"): Tool & { runs: unknown[] } => {
  const runs: unknown[] = []
  return {
    name, description: "Get current weather for a city.", runs,
    inputSchema: { type: "object", properties: { city: { type: "string" } }, required: ["city"] },
    run: async input => { runs.push(input); return output },
  }
}
const json = <T>(value: T) => JSON.parse(JSON.stringify(value)) as T
const textOf = (events: readonly LLMEvent[]) => events.map(event => event.type === "text-delta" ? event.text : "").join("")
const bodyOf = (endpoint: LoopbackEndpoint, index: number) => JSON.parse(endpoint.requests[index]!.body)
const failure = (promise: Promise<unknown>) => promise.then(() => { throw new assert.AssertionError({ message: "the call was expected to fail" }) }, error => error as any)

/** Brings every request to `origin`, whatever address the model has. */
const to = (origin: string) => (event: HookEvent) => {
  const { pathname, search } = new URL(event.request.url)
  event.request = new Request(origin + pathname + search, event.request)
}

async function serving<T>(route: string, answer: Answer | Answer[], use: (endpoint: LoopbackEndpoint) => Promise<T>, hangUp = false) {
  const endpoint = await LoopbackEndpoint.start(route, answer)
  try {
    return await use(endpoint)
  } finally {
    await endpoint.close(hangUp)
  }
}

/** Every request the endpoint got was sent by the Rust process, and by no one else. This is what the inversion turns red. */
function assertSentByRust(endpoint: LoopbackEndpoint, bridge: RustBridge) {
  const claimed = endpoint.requests.map(request => request.headers["x-t12-rust-call"])
  assert(claimed.length > 0 && claimed.every(call => call && bridge.ends.get(call)?.sends === 1),
    "requests without a call of the Rust SDK: " + claimed.filter(call => !call).length + " of " + claimed.length)
}

// ── 1 credentials ───────────────────────────────────────────────────────────────────────────

async function credentials({ work, keys, ambient, recorded, refusal }: Axes, bridge: RustBridge) {
  const answers: Record<Route, Answer> = {
    platform: recorded(RECORDINGS.chatTurn, 1), custom: recorded(RECORDINGS.chatText, 0),
    anthropic: recorded("examples/providers/built-in.json", 2), google: recorded("examples/providers/built-in.json", 3),
  }
  const direct = join(work, "platform-route")
  writeFileSync(direct, "direct")
  const credentialFile = "/t12/platform-credential"

  // The paid gateway stays up for the whole scenario, so a request that strays to it from any other route is counted.
  return serving(ROUTES.chat, answers.platform, async gateway => {
    const host = async (name: string, key: string | undefined, own: LoopbackEndpoint | undefined) => {
      const made = await Host.start("credentials-" + name, bridge)
      // The hook of packages/ext/src/plugin.ts:460 with the product's functions: the credential and the address of the platform.
      const platform = { modelProxyBaseURL: MODELS.platform.baseURL, directModelProxyBaseURL: gateway.origin + "/v1", routeRef: "{file:" + direct + "}", credentialRef: "{file:" + credentialFile + "}" }
      await made.hook("http.request", event => {
        const authorization = platformRequestCredentialHeader({
          requestURL: event.request.url, platform: platform as never,
          readFile: path => { assert.equal(path, credentialFile); return keys.platform },
        })
        if (!authorization) return
        event.request.headers.set("authorization", authorization)
        event.request.headers.set("x-correlation-id", "corr-t12-" + name)
        const url = routePlatformUrl(event.request.url, platform.modelProxyBaseURL, platform.directModelProxyBaseURL, platform.routeRef)
        if (url !== event.request.url) event.request = new Request(url, event.request)
      })
      // A key of the user belongs to one provider and goes to that provider's address.
      await made.hook("http.request", event => {
        if (!own || event.model.providerID === MODELS.platform.providerID) return
        to(own.origin)(event)
        event.request.headers.set("x-correlation-id", "corr-t12-" + name)
        const header = CREDENTIAL_HEADER[name as Route]
        if (key) event.request.headers.set(header, header === "authorization" ? "Bearer " + key : key)
      })
      return made
    }
    const seen = (endpoint: LoopbackEndpoint, route: Route) => {
      const [request] = endpoint.requests
      assert.equal(endpoint.requests.length, 1, route + " leaves once")
      assert.equal(request!.method + " " + request!.path, ROUTE_OF[route])
      assert.equal(request!.headers["x-correlation-id"], "corr-t12-" + route, route + ": the header of the hook arrives")
      assert(!request!.raw.includes(ambient.canary), route + ": no key of the environment")
      return request!
    }
    const call = (route: Route) => ({ model: MODELS[route], messages: [Message.user(PROMPT)] })

    const platformHost = await host("platform", undefined, undefined)
    await platformHost.request(call("platform"))
    const request = seen(gateway, "platform")
    assert.equal(request.headers.authorization, "Bearer " + keys.platform)
    assertSentByRust(gateway, bridge)
    const bound: Record<string, unknown> = {
      platform: { configuredAddress: MODELS.platform.baseURL, outboundRequests: 1, request: ROUTE_OF.platform, credentialHeader: "authorization", credentialFromHook: true, ambientKeyOnTheWire: false,
        hook: "platformRequestCredentialHeader and routePlatformUrl of the product" },
    }
    const unbound: Record<string, unknown> = {}
    for (const route of ["anthropic", "google", "custom"] as const) {
      const header = CREDENTIAL_HEADER[route]
      const key = keys[route]
      await serving(ROUTE_OF[route], answers[route], async endpoint => {
        await (await host(route, key, endpoint)).request(call(route))
        const request = seen(endpoint, route)
        assert.equal(request.headers[header], header === "authorization" ? "Bearer " + key : key)
        assert(!request.raw.includes(keys.platform), route + ": the platform credential stays with the platform")
        assertSentByRust(endpoint, bridge)
        bound[route] = { configuredAddress: MODELS[route].baseURL, outboundRequests: 1, request: ROUTE_OF[route], credentialHeader: header, credentialFromHook: true, ambientKeyOnTheWire: false }
      })
      const refused: Answer = route === "custom" ? recorded("vercel-native/rejects-invalid-credentials-without-retryable-classification.json", 0) : refusal(route, 401)
      await serving(ROUTE_OF[route], refused, async endpoint => {
        const error = await failure((await host(route, undefined, endpoint)).request(call(route)))
        const request = seen(endpoint, route)
        const named = Object.keys(request.headers).filter(name => /key|auth|token/.test(name))
        assert.deepEqual(named, [], route + " without a key sends none")
        assert(error instanceof RustError)
        assert.deepEqual([error.detail.reason, error.detail.status, error.detail.retryable], ["Authentication", 401, false])
        unbound[route] = { outboundRequests: 1, answeredWith: 401, headersNamingACredential: named, error: error.detail.reason, retryable: false, platformRequests: 0 }
      })
    }
    await Bun.sleep(SETTLE_MS)
    assert.equal(gateway.requests.length, 1, "nothing but the platform route reached the paid gateway")
    // Were a call of another route sent there, the gateway would have counted it.
    const stray = await Host.start("credentials-stray", bridge)
    await stray.hook("http.request", event => { event.request = new Request(gateway.origin + "/v1/chat/completions", event.request) })
    await stray.request(call("custom"))
    assert.equal(gateway.requests.length, 2)
    return {
      bound, withoutKey: unbound, paidGateway: { requestsOfAllRoutes: 1, ofPlatformRoute: 1 },
      control: { shows: "a call of the custom route that is sent to the paid gateway is counted there", paidGatewayRequests: 2 },
    }
  })
}

// ── 2 tool runtime ──────────────────────────────────────────────────────────────────────────

/** The chat turn upstream recorded: a tool call, and the answer to its result. */
const chatAnswers = ({ recorded }: Axes) => [recorded(RECORDINGS.chatTurn, 0), recorded(RECORDINGS.chatTurn, 1)]
const CHAT_TOOL_OUTPUT = '{"temperature":22,"condition":"sunny"}'
const CHAT_CALL = { model: MODELS.custom, key: undefined as string | undefined }

async function routed(name: string, bridge: RustBridge, endpoint: LoopbackEndpoint, rustSdk = true) {
  const host = await Host.start(name, bridge, rustSdk)
  await host.hook("http.request", to(endpoint.origin))
  return host
}

async function toolRuntime(axes: Axes, bridge: RustBridge) {
  return serving(ROUTES.custom, chatAnswers(axes), async endpoint => {
    const host = await routed("tools", bridge, endpoint)
    const session = new EngineSession(MODELS.custom)
    session.prompt(PROMPT)
    let requestsWhileToolRan = -1
    const tool = weather(CHAT_TOOL_OUTPUT)
    const run = tool.run
    tool.run = async input => {
      const output = await run(input)
      // A loop inside the SDK would go on by itself in this time.
      await Bun.sleep(SETTLE_MS)
      requestsWhileToolRan = endpoint.requests.length
      return output
    }
    const messages = await runTurn(host, session, CHAT_CALL, tool, async () => "allow")
    await Bun.sleep(SETTLE_MS)
    assert.equal(requestsWhileToolRan, 1, "the second request waits for the host's tool")
    assert.deepEqual(tool.runs, [{ city: "Paris" }], "the host runs the tool, once")
    assert.equal(endpoint.requests.length, 2, "two requests: one for each step")
    assertSentByRust(endpoint, bridge)
    const [first, second] = [bodyOf(endpoint, 0), bodyOf(endpoint, 1)]
    // Upstream's TypeScript SDK sent these two messages to the real provider. `reasoning` is an extra of that provider.
    const { reasoning: _, ...assistant } = axes.recorded(RECORDINGS.chatTurn, 1).request.messages[2]
    assert.deepEqual(second.messages, [...first.messages, assistant, axes.recorded(RECORDINGS.chatTurn, 1).request.messages[3]])
    const answer = messages.at(-1)!.content.map((part: { text?: string }) => part.text ?? "").join("")
    assert.equal(answer, "Paris is sunny.")
    const source = await Bun.file(join(import.meta.dir, "t12-client.rs")).text()
    const loops = source.match(/\.agent_loop\(|\.collect_loop\(|\.execute\(/g) ?? []
    assert.deepEqual(loops, [], "the client asks for no loop")
    return {
      outboundRequests: { turn1: 1, turn2: 1, total: 2 }, toolCall: { name: "get_weather", input: tool.runs[0] },
      toolRuns: { host: 1, rust: 0 }, requestsWhileToolRan, agentLoopCalls: loops.length,
      turn2MessagesAsRecorded: "yes, but for reasoning, an extra of that provider", finalText: answer, answers: chatAnswers(axes).map(item => item.origin),
    }
  })
}

// ── 3 plugin hooks ──────────────────────────────────────────────────────────────────────────

async function pluginHooks(axes: Axes, bridge: RustBridge) {
  const text = axes.recorded(RECORDINGS.chatText, 0)
  const call = { model: MODELS.custom, messages: [Message.user(PROMPT)] }

  const allowList = () => serving(ROUTES.custom, text, async endpoint => {
    const host = await routed("allow-list", bridge, endpoint)
    // The hook of packages/ext/src/plugin.ts:468 with the product's function.
    await host.hook("model.request", event => refuseOutsideProviderAllowList(event, new Set(["codepuppy", "my-lab"])))
    const refused = await failure(host.request({ ...call, model: { ...MODELS.custom, providerID: "outsider" } }))
    assert.match(String(refused.message), /provider "outsider" is not in Code Puppy's allow list; the request was not sent/)
    await Bun.sleep(SETTLE_MS)
    const outsider = endpoint.requests.length
    assert.deepEqual([outsider, host.triggered], [0, ["model.request"]], "a refused provider reaches neither the SDK nor the network")
    assert.equal(textOf(await host.request(call)), "Hello!")
    assert.equal(endpoint.requests.length, 1)
    return { refusedProvider: { outboundRequests: 0, error: refused.message }, control: { shows: "a provider on the list is let through by the same hook", outboundRequests: 1 } }
  })

  const shortCircuit = () => serving(ROUTES.custom, text, async endpoint => {
    const host = await routed("short-circuit", bridge, endpoint)
    // The hook event of the engine has no answer to give; the `http` middleware it is called from has.
    const events = await host.request(call, { http: request => Effect.succeed(HttpClientResponse.fromWeb(request,
      new Response(text.first, { status: 200, headers: { "content-type": "text/event-stream" } }))) })
    await Bun.sleep(SETTLE_MS)
    const [end] = [...bridge.ends].filter(([id]) => id.startsWith("short-circuit")).map(([, end]) => end)
    assert.deepEqual([textOf(events), endpoint.requests.length, end!.sends], ["Hello!", 0, 0])
    return { outboundRequests: 0, sdkSends: 0, textFromTheHost: "Hello!" }
  })

  const rewriteAndResponse = () => serving(ROUTES.custom, { ...text, headers: { ...text.headers, "x-request-id": "req-t12-1" } }, async endpoint => {
    const host = await Host.start("rewrite", bridge)
    const responses: unknown[] = []
    await host.hook("http.request", event => {
      to(endpoint.origin)(event)
      event.request.headers.set("x-from-the-hook", "yes")
      event.request.headers.delete("accept")
    })
    await host.hook("http.response", event => { responses.push({ status: event.response.status, requestId: event.response.headers.get("x-request-id"), type: event.response.headers.get("content-type") }) })
    assert.equal(textOf(await host.request(call)), "Hello!")
    assert.deepEqual([endpoint.requests.length, endpoint.requests[0]!.headers["x-from-the-hook"]], [1, "yes"])
    assertSentByRust(endpoint, bridge)
    assert.deepEqual(host.triggered, ["http.request", "http.response"], "each hook runs once for the request")
    assert.deepEqual(responses, [{ status: 200, requestId: "req-t12-1", type: text.headers!["content-type"] }])
    return { rewrite: { configuredAddress: MODELS.custom.baseURL, outboundRequests: 1, headerOfTheHookOnTheWire: true }, response: { observed: responses, timesCalled: 1 } }
  })

  /** What two hooks change of one call: a header before the SDK gets it, and the body before it is sent. */
  const changedRequest = async () => {
    const note = "added by the hook"
    const send = (rustSdk: boolean, name: string, hooked: { header: boolean; body: boolean }) =>
      serving(ROUTES.custom, text, async endpoint => {
        const host = await Host.start("changed-" + name, bridge, rustSdk)
        if (hooked.header) await host.hook("model.request", event => { event.headers["x-from-model-request"] = "yes" })
        await host.hook("http.request", async event => {
          const [{ pathname, search }, body] = [new URL(event.request.url), await event.request.clone().json()]
          if (hooked.body) body.messages.push({ role: "user", content: note })
          event.request = new Request(endpoint.origin + pathname + search, { method: "POST", headers: event.request.headers, body: JSON.stringify(body) })
        })
        assert.equal(textOf(await host.request(call)), "Hello!")
        assert.equal(endpoint.requests.length, 1)
        assert.equal(endpoint.requests[0]!.headers["x-t12-rust-call"] !== undefined, rustSdk, "the request takes the path it is meant to")
        return endpoint.requests[0]!
      }, !rustSdk) // The TypeScript client keeps its connection.
    /** The claim about one request on the wire. */
    const assertChanged = (request: { headers: Record<string, string>; body: string }) => {
      assert.equal(request.headers["x-from-model-request"], "yes", "the header of model.request is not on the wire")
      assert.deepEqual(JSON.parse(request.body).messages, [{ role: "user", content: PROMPT }, { role: "user", content: note }], "the body of http.request is not on the wire")
    }
    const both = { header: true, body: true }
    const [rust, typescript] = await Promise.all([send(true, "rust", both), send(false, "typescript", both)])
    for (const request of [rust, typescript]) assertChanged(request)
    assert.deepEqual(JSON.parse(rust.body), JSON.parse(typescript.body), "both paths send the same body")
    // The same claim about a request that lacks one of the changes, on either path.
    const lost: Record<string, string> = {}
    for (const rustSdk of [true, false]) for (const what of ["header", "body"] as const) {
      const name = (rustSdk ? "rust" : "typescript") + "-without-the-" + what
      const request = await send(rustSdk, name, { ...both, [what]: false })
      assert.throws(() => assertChanged(request), error => { lost[name] = (error as Error).message.split("\n")[0]!; return true }, name)
    }
    return { paths: ["Rust SDK", "TypeScript SDK"], headerOfModelRequestOnTheWire: true, bodyOfHttpRequestOnTheWire: true, sameBodyOnBothPaths: true,
      control: { shows: "a request that lacks either change fails the same claim", failedWith: lost } }
  }

  const refusedResponse = () => serving(ROUTES.anthropic, axes.refusal("anthropic", 429), async endpoint => {
    const host = await routed("refused-response", bridge, endpoint)
    const responses: unknown[] = []
    await host.hook("http.response", event => { responses.push({ status: event.response.status, retryAfter: event.response.headers.get("retry-after") }) })
    const error = await failure(host.request({ ...call, model: MODELS.anthropic }))
    assert.deepEqual([error.detail.reason, responses, endpoint.requests.length], ["RateLimit", [{ status: 429, retryAfter: "1" }], 1])
    return { observed: responses, outboundRequests: 1 }
  })

  /** A hook that throws once the provider has answered. */
  const throwing = () => serving(ROUTES.custom, text, async endpoint => {
    const host = await routed("throwing-response", bridge, endpoint)
    await host.hook("http.response", () => { throw new Error("the hook refuses this response") })
    const seen: string[] = []
    const error = await failure(axes.within("the refusal", host.request(call, { onEvent: type => seen.push(type) })))
    assert.match(String(error.message), /the hook refuses this response/)
    assert.deepEqual([endpoint.requests.length, seen], [1, []], "a refused response gives no event and no second request")
    return { outboundRequests: 1, eventsOfTheSdk: 0, error: "the hook refuses this response" }
  })

  /** The signal of the engine, fired while text arrives and while a hook is still thinking. */
  const abort = async () => {
    // A process of its own, so that what is left in it is left by these calls.
    const own = new RustBridge(axes.binary, axes.work, axes.ambient.env)
    try {
      const { status, headers, first, origin } = axes.recorded(RECORDINGS.chatTurn, 0)
      const cut = first.indexOf("\n\n", first.indexOf('"content":"')) + 2
      const midStream = await serving(ROUTES.custom, { status, headers, first: first.slice(0, cut), held: first.slice(cut) }, async endpoint => {
        const host = await routed("abort", own, endpoint)
        const abort = new AbortController()
        const error = await failure(axes.within("the abort", host.request(call, { signal: abort.signal, onEvent: () => abort.abort(new Error("stopped by the user")) })))
        assert.equal(error.message, "stopped by the user")
        await axes.within("the hang-up", endpoint.disconnected, HANG_UP_MS)
        const [dropped] = own.drops.values()
        const seen = { outboundRequests: endpoint.requests.length, endpointSawHangUpBeforeTheRest: endpoint.disconnectedWhileHeld, restSent: endpoint.heldPartSent,
          rustStreamDropped: dropped!.cancelled, rustProcessAlive: own.alive, tasksLeft: dropped!.tasksAlive, socketsLeft: endpoint.open }
        assert.deepEqual(seen, { outboundRequests: 1, endpointSawHangUpBeforeTheRest: true, restSent: false, rustStreamDropped: true, rustProcessAlive: true, tasksLeft: 0, socketsLeft: 0 })
        return { ...seen, hangUpWithinMs: HANG_UP_MS, answer: origin }
      })
      const inHook = await serving(ROUTES.custom, text, async endpoint => {
        const host = await Host.start("abort-in-hook", own)
        const abort = new AbortController()
        await host.hook("http.request", async event => {
          abort.abort(new Error("stopped by the user"))
          await Bun.sleep(50)
          to(endpoint.origin)(event)
        })
        assert.equal((await failure(axes.within("the abort", host.request(call, { signal: abort.signal })))).message, "stopped by the user")
        await Bun.sleep(SETTLE_MS)
        assert.equal(endpoint.requests.length, 0, "the late answer of the hook sends nothing")
        return { outboundRequests: 0 }
      })
      const next = await serving(ROUTES.custom, text, async endpoint => textOf(await (await routed("after-abort", own, endpoint)).request(call)))
      assert.equal(next, "Hello!")
      // The same held answer without an abort: the connection stays.
      const control = await serving(ROUTES.custom, { status, headers, first: first.slice(0, cut), held: first.slice(cut) }, async endpoint => {
        const request = (await routed("no-abort", own, endpoint)).request(call)
        await endpoint.received
        await Bun.sleep(SETTLE_MS)
        const hungUp = endpoint.disconnectedWhileHeld
        endpoint.release()
        await request
        assert.deepEqual([hungUp, endpoint.heldPartSent], [false, true])
        return { shows: "without the signal the stream stays connected and is read to its end", endpointSawHangUp: false }
      })
      await axes.within("the end of the bridge", own.close())
      return { midStream, whileAHookWaits: inHook, nextCallInTheSameProcess: next, control }
    } finally {
      own.kill()
    }
  }

  const [modelRequest, direct, rewritten, changed, refused, thrown, aborted] = await Promise.all([allowList(), shortCircuit(), rewriteAndResponse(), changedRequest(), refusedResponse(), throwing(), abort()])
  return { seam: "a process and JSON lines in place of Node-API", modelRequest, httpRequest: { shortCircuit: direct, rewrite: rewritten.rewrite }, changedByHooks: changed, httpResponse: { ok: rewritten.response, refusedByTheProvider: refused, hookThrows: thrown }, abortSignal: aborted }
}

// ── 4 events ────────────────────────────────────────────────────────────────────────────────

const MESSAGE = "finish.message: only Rust repeats the whole message"
const INPUT = "tool-input-delta.input: only TypeScript parses the input so far"
const ORDER = "order: Rust closes the text before the tool call, TypeScript after it"
const usageKey = (key: string) => "finish.usage.native." + key + ": only Rust keeps it"
const ESTIMATE = "finish.usage.cost: only TypeScript estimates a price from its catalog"
/**
 * Where the events of `opencode-ai` are not those of `AI.Service`. Each is taken out here and named, and whatever is
 * left must be equal. No publisher reads any of them, of today's engine or of the pinned one, which both take a price
 * from the SDK only when the provider named it.
 */
function differences(rust: RustEvent[], typescript: RustEvent[]) {
  const named = new Set<string>()
  const block = (event: RustEvent) => event.type.replace(/-(?:start|delta|end)$/, "") + ":" + (event.id ?? "")
  const alike = rust.map((event): RustEvent => {
    if (event.type !== "finish") return event
    const { message, ...rest } = structuredClone(event) as any
    if (message) named.add(MESSAGE)
    const theirs = (typescript.at(-1) as any)?.usage?.native
    for (const [provider, usage] of Object.entries<Record<string, unknown>>(rest.usage?.native ?? {})) {
      for (const key of Object.keys(usage)) {
        if (theirs?.[provider] && !(key in theirs[provider])) {
          named.add(usageKey(key))
          delete usage[key]
        }
      }
    }
    return rest
  })
  const parsesInput = rust.some(event => event.type === "tool-input-delta" && "input" in event)
  const price = (rust.at(-1) as any)?.usage?.cost
  const expected = typescript.map((event): RustEvent => {
    if (event.type === "tool-input-delta" && "input" in event && !parsesInput) {
      named.add(INPUT)
      const { input: _, ...rest } = event
      return rest as RustEvent
    }
    if (event.type === "finish" && (event as any).usage?.cost?.source === "estimate" && !price) {
      named.add(ESTIMATE)
      const { cost: _, ...usage } = (event as any).usage
      return { ...event, usage }
    }
    return event
  })
  // Order inside a block always counts. Blocks may close in another order.
  const order = (events: RustEvent[]) => events.map(event => event.type + " " + block(event)).join()
  if (order(alike) !== order(expected)) {
    named.add(ORDER)
    const byBlock = (events: RustEvent[]) => Map.groupBy(events, block)
    assert.deepEqual([...byBlock(alike)], [...byBlock(expected)])
    const others = (events: RustEvent[]) => events.filter(event => event.type !== "text-end")
    assert.deepEqual(others(alike), others(expected), "only the end of a text may move")
  } else assert.deepEqual(alike, expected)
  return [...named].sort()
}

const GOOGLE_USAGE = ["candidatesTokensDetails", "promptTokensDetails", "trafficType"].map(usageKey)
/** The whole list for each recording. One more or one less fails the run. */
const EVENT_CASES: Array<[name: string, model: ModelRef, file: string, index: number, differs: string[]]> = [
  ["chat: text and a tool call", MODELS.custom, RECORDINGS.chatTurn, 0, [MESSAGE, ORDER, INPUT]],
  ["chat: reasoning and a tool call", MODELS.custom, RECORDINGS.chatReasoning, 0, [MESSAGE, INPUT]],
  ["chat: text", MODELS.custom, RECORDINGS.chatText, 0, [MESSAGE]],
  ["anthropic: signed thinking, text and a tool call", MODELS.anthropic, RECORDINGS.claudeThinking, 0, [MESSAGE, ESTIMATE]],
  ["google: a signed tool call", MODELS.google, RECORDINGS.geminiTool, 0, [MESSAGE, ...GOOGLE_USAGE]],
  ["google: text with a signature", MODELS.google, RECORDINGS.geminiAnswer, 0, [MESSAGE, ...GOOGLE_USAGE]],
]

async function events(axes: Axes, bridge: RustBridge) {
  const pinned = await PinnedSdk.load(axes.root, axes.pin, axes.work)
  const tools = [{ name: "get_weather", description: "Get current weather for a city.", inputSchema: weather("").inputSchema }]
  const routeOf = (model: ModelRef) => model === MODELS.anthropic ? ROUTES.anthropic : model === MODELS.google ? ROUTES.google : ROUTES.custom
  const at = (model: ModelRef, endpoint: LoopbackEndpoint): ModelRef => ({ ...model, baseURL: endpoint.origin + new URL(model.baseURL).pathname })
  const messages = [{ role: "user", content: [{ type: "text", text: PROMPT }] }]
  /** The same bytes, cut at the same places, to each of the three. */
  const three = async (name: string, model: ModelRef, answer: Answer) => {
    const each = <T>(run: (model: ModelRef) => Promise<T>, hangUp = true) => serving(routeOf(model), answer, async endpoint => {
      const [outcome] = await Promise.allSettled([run(at(model, endpoint))])
      assert.equal(endpoint.requests.length, 1)
      return { outcome: outcome!, body: bodyOf(endpoint, 0) }
    }, hangUp)
    const job = (model: ModelRef): RustCall => ({ model, key: "t12-not-a-secret", messages, tools })
    const [rust, typescript, engine] = await Promise.all([
      each(model => bridge.stream("events-" + name, job(model)), false),
      each(model => pinned.stream(job(model))),
      each(model => engineSdk.stream({ model, key: "t12-not-a-secret", messages: [Message.user(PROMPT)], tools })),
    ])
    assert.deepEqual(rust.body, typescript.body, name + ": the request is the same as that of AI.Service")
    assert.deepEqual(rust.body, engine.body, name + ": the request is the same as that of today's engine")
    return [rust.outcome, typescript.outcome, engine.outcome] as const
  }
  const value = <T>(outcome: PromiseSettledResult<T>) => {
    if (outcome.status === "rejected") throw outcome.reason
    return outcome.value
  }

  const streams = await Promise.all(EVENT_CASES.map(async ([name, model, file, index, differs]) => {
    const recording = axes.recorded(file, index)
    const outcomes = await three(name, model, recording)
    const [rust, typescript, engine] = [value(outcomes[0]), value(outcomes[1]), value(outcomes[2])]
    const found = differences(rust, typescript)
    assert.deepEqual(found, [...differs].sort(), name)
    // What counts for the engine: today's publisher and reducer store the same message from either SDK.
    const store = async (events: LLMEvent[]) => {
      const session = new EngineSession(model)
      session.prompt(PROMPT)
      await session.step(events, async () => ({ output: "done" }))
      return session.rows
    }
    const translated = toEngineEvents(rust)
    assert.deepEqual(await store(translated), await store(engine), name + ": the stored message is the same")
    const count = (type: string) => rust.filter(event => event.type === type).length
    const { reason, raw, usage } = rust.at(-1) as any
    return [name, {
      recording: recording.origin, events: rust.length,
      deltas: { text: count("text-delta"), reasoning: count("reasoning-delta"), toolInput: count("tool-input-delta") }, toolCalls: count("tool-call"),
      finish: { reason, raw }, usage: { input: usage.inputTokens, output: usage.outputTokens, reasoning: usage.reasoningTokens ?? null, total: usage.totalTokens },
      sameRequestBody: true, sameEventsButFor: found, sameStoredMessage: true,
    }] as const
  }))
  const totals = streams.map(([, seen]) => seen.deltas)
  assert(["text", "reasoning", "toolInput"].every(kind => totals.some(deltas => deltas[kind as keyof typeof deltas] > 1)), "the recordings stream each kind in parts")

  const errors = await Promise.all((["anthropic", "google"] as const).flatMap(provider => [429, 503].map(async status => {
    const [rust, typescript, engine] = await three(provider + "-" + status, MODELS[provider], axes.refusal(provider, status))
    const [ours, upstream, today] = [rust, typescript, engine].map(outcome => { assert(outcome.status === "rejected"); return outcome.reason })
    const { status: answered, message, ...said } = (ours as RustError).detail
    const { message: theirs, ...expected } = pinned.describe(upstream)
    assert.deepEqual([said, message], [expected, theirs], provider + " " + status + ": the same reason, words and advice")
    const old = described(today)
    assert.deepEqual([said.retryable, said.retryAfterMs], [old.retryable, old.retryAfterMs], "today's engine decides the same")
    assert.deepEqual([answered, said.retryable], [status, true])
    return [provider + " " + status, { ...said, reasonInTodaysEngine: old.reason }] as const
  })))

  // One changed token must not pass for equal.
  const [sample] = EVENT_CASES
  const rust = await serving(ROUTES.custom, axes.recorded(sample![2], sample![3]), endpoint => bridge.stream("events-control", { model: at(MODELS.custom, endpoint), messages, tools }))
  const changed = json(rust).map(event => event.type === "text-delta" ? { ...event, text: event.text + "!" } : event)
  assert.throws(() => differences(changed, rust), assert.AssertionError)
  return {
    contract: { service: "AI.Service.stream", version: pinned.version, dependencies: "installed for this repository; none downloaded", otherVersions: pinned.otherVersions },
    todaysEngine: { service: "LLMClient.stream", version: JSON.parse(await Bun.file(join(axes.root, "packages/ai/package.json")).text()).version,
      translation: "native to providerMetadata, finish to step-finish and finish, a price of the provider to usage.cost, step-start added" },
    streams: Object.fromEntries(streams), errors: Object.fromEntries(errors),
    control: { shows: "one changed text delta fails the comparison", failed: true },
  }
}

// ── 5 persistence ───────────────────────────────────────────────────────────────────────────

async function persistence(axes: Axes, bridge: RustBridge) {
  const digest = (text: string) => createHash("sha256").update(text).digest("hex").slice(0, 16)
  const turn = async (name: string, model: ModelRef, route: string, answers: Answer[], prompt: string, tool: Tool, forget = false) => serving(route, answers, async endpoint => {
    const host = await routed("persistence-" + name, bridge, endpoint)
    const session = new EngineSession(model)
    session.prompt(prompt)
    if (forget) {
      const run = tool.run
      tool = { ...tool, run: async input => {
        // The row as it would be if the engine lost what only the provider understands.
        session.rows[1] = JSON.stringify(JSON.parse(session.rows[1]!), (key, value) => key === "native" ? undefined : value)
        return run(input)
      } }
    }
    await runTurn(host, session, { model }, tool, async () => "allow")
    assert.equal(endpoint.requests.length, 2)
    assertSentByRust(endpoint, bridge)
    return { stored: JSON.parse(session.rows[1]!), wire: bodyOf(endpoint, 1) }
  })

  const claude = [axes.recorded(RECORDINGS.claudeThinking, 0), axes.recorded(RECORDINGS.claudeThinking, 1)]
  const [, assistant, result] = claude[1]!.request.messages
  const signature = assistant.content[0].signature as string
  const ask = claude[0]!.request.messages[0].content[0].text as string
  const claudeTurn = (forget?: boolean) => turn(forget ? "claude-forgets" : "claude", MODELS.anthropic, ROUTES.anthropic, claude, ask, weather(result.content[0].content), forget)
  /** `cache_control` is placed by the request, not kept by the message. */
  const uncached = (value: unknown) => JSON.parse(JSON.stringify(value, (key, item) => key === "cache_control" ? undefined : item))

  const gemini = [axes.recorded(RECORDINGS.geminiTool, 0), axes.recorded(RECORDINGS.geminiAnswer, 0)]
  const thought = /"thoughtSignature": "([^"]+)"/.exec(gemini[0]!.first)![1]!
  const geminiTurn = (forget?: boolean) => turn(forget ? "gemini-forgets" : "gemini", MODELS.google, ROUTES.google, gemini, PROMPT, weather("18C, light rain", "lookup_weather"), forget)

  const [thinking, thinkingLost, call, callLost] = await Promise.all([claudeTurn(), claudeTurn(true), geminiTurn(), geminiTurn(true)])
  assert.equal(thinking.stored.content[0].native.signature, signature, "the row keeps the signature")
  // Upstream's TypeScript SDK sent this message back to the real provider, which took it.
  assert.deepEqual(uncached(thinking.wire.messages.slice(1, 3)), uncached([assistant, result]))
  const callPart = (turn: typeof call) => turn.wire.contents[1].parts.find((part: Record<string, unknown>) => part.functionCall)
  const storedCall = call.stored.content.find((part: { type: string }) => part.type === "tool")
  assert.equal(storedCall.native.thoughtSignature, thought)
  assert.equal(callPart(call).thoughtSignature, thought)
  const lost = [JSON.stringify(thinkingLost.wire).includes(signature), JSON.stringify(callLost.wire).includes(thought)]
  assert.deepEqual(lost, [false, false])
  return {
    storedBy: "createLLMEventPublisher, SessionMessageUpdater, SessionMessage.Info as JSON text, toLLMMessages",
    anthropic: { part: "reasoning", metadata: "native.signature", length: signature.length, sha256: digest(signature), inTheRow: true, inTheNextRequest: true, assistantAndResultAsRecorded: "yes, but for cache_control", answers: claude.map(item => item.origin) },
    google: { part: "tool", metadata: "native.thoughtSignature", length: thought.length, sha256: digest(thought), inTheRow: true, inTheNextRequest: true, answers: gemini.map(item => item.origin) },
    control: { shows: "a row that lost its native part sends no signature", anthropicSignatureInTheNextRequest: false, googleSignatureInTheNextRequest: false },
  }
}

// ── 6 approvals and the inversion ───────────────────────────────────────────────────────────

async function approvals(axes: Axes, bridge: RustBridge) {
  const [callsTool, answers] = chatAnswers(axes)
  const FEEDBACK = "Ask me for the city first."
  const decide = (name: string, decision: Decision) => serving(ROUTES.custom, [callsTool!, answers!, answers!], async endpoint => {
    const host = await routed("approval-" + name, bridge, endpoint)
    const session = new EngineSession(MODELS.custom)
    session.prompt(PROMPT)
    const tool = weather(CHAT_TOOL_OUTPUT)
    const whileAsked: unknown[] = []
    const approve = async () => {
      await Bun.sleep(TIMEOUT_MS / 2)
      whileAsked.push({ requests: endpoint.requests.length, toolRuns: tool.runs.length })
      return decision === "no answer" ? new Promise<Decision>(() => undefined) : decision
    }
    const messages = await runTurn(host, session, CHAT_CALL, tool, approve, TIMEOUT_MS)
    await Bun.sleep(SETTLE_MS)
    assert.deepEqual(whileAsked, [{ requests: 1, toolRuns: 0 }], "nothing happens while the card is open")
    const part = messages[0]!.content.find((item: { type: string }) => item.type === "tool")
    const outcome = { toolRuns: tool.runs.length, outboundRequests: endpoint.requests.length, tool: part.state.status as string, error: part.state.error?.message.split("\n")[0] ?? null }
    if (outcome.outboundRequests === 1) {
      // The turn is over. The error goes to the model with whatever the user says next.
      session.prompt("Go on without it.")
      await host.request({ ...CHAT_CALL, messages: session.history() })
    }
    const returned = bodyOf(endpoint, 1).messages.find((message: { role: string }) => message.role === "tool").content as string
    assert.equal(returned.includes(CHAT_TOOL_OUTPUT), decision === "allow", "the output exists only if the tool ran")
    if (outcome.error) assert(JSON.stringify(JSON.parse(returned)).includes(JSON.stringify(outcome.error).slice(1, -1)), "the model is told why")
    assertSentByRust(endpoint, bridge)
    return { ...outcome, whileAsked: whileAsked[0], modelReads: decision === "allow" ? "the output" : "the error" }
  })
  const [allow, deny, feedback, timeout] = await Promise.all([decide("allow", "allow"), decide("deny", "deny"), decide("feedback", { feedback: FEEDBACK }), decide("timeout", "no answer")])
  const short = ({ toolRuns, outboundRequests, tool }: typeof allow) => [toolRuns, outboundRequests, tool]
  assert.deepEqual([allow, deny, feedback, timeout].map(short), [[1, 2, "completed"], [0, 1, "error"], [0, 2, "error"], [0, 1, "error"]])
  assert.deepEqual([deny.error, feedback.error], ["The user declined this tool call", FEEDBACK])
  assert(timeout.error)

  /** The same turn, with the switch on and off. Only the process that sends is another. */
  const turn = (name: string, rustSdk: boolean) => serving(ROUTES.custom, [callsTool!, answers!], async endpoint => {
    const host = await routed("inversion-" + name, bridge, endpoint, rustSdk)
    const session = new EngineSession(MODELS.custom)
    session.prompt(PROMPT)
    await runTurn(host, session, CHAT_CALL, weather(CHAT_TOOL_OUTPUT), async () => "allow")
    let correlation = "passed"
    try {
      assertSentByRust(endpoint, bridge)
    } catch (error) {
      assert(error instanceof assert.AssertionError)
      correlation = "failed: " + error.message
    }
    return { rows: session.rows, bodies: endpoint.requests.map(request => JSON.parse(request.body)), hooks: host.triggered, correlation }
  }, true)
  const runs = await Promise.all([0, 1, 2].flatMap(run => [turn("on-" + run, true), turn("off-" + run, false)]))
  const [on, off] = [runs.filter((_, index) => index % 2 === 0), runs.filter((_, index) => index % 2 === 1)]
  assert.deepEqual(on.map(run => run.correlation), ["passed", "passed", "passed"])
  assert.deepEqual(new Set(off.map(run => run.correlation)), new Set(["failed: requests without a call of the Rust SDK: 2 of 2"]))
  for (const run of runs) assert.deepEqual([run.rows, run.bodies, run.hooks], [on[0]!.rows, on[0]!.bodies, on[0]!.hooks], "the turn itself is the same either way")
  return {
    allow, deny, denyWithFeedback: feedback, timeout: { ...timeout, afterMs: TIMEOUT_MS },
    inversion: {
      switch: "Host.rustSdk of the probe; production has no such switch",
      rustSdkOn: { runs: 3, outboundRequests: 2, sentByRust: "passed" },
      rustSdkOff: { runs: 3, outboundRequests: 2, client: "LLMClient.stream of packages/ai", sentByRust: off[0]!.correlation },
      sameRequestBodies: true, sameStoredMessages: true, sameHooks: true,
    },
  }
}

export async function switchAxes(axes: Axes) {
  mkdirSync(axes.work, { recursive: true })
  const bridge = new RustBridge(axes.binary, axes.work, axes.ambient.env)
  try {
    const named: Record<string, (axes: Axes, bridge: RustBridge) => Promise<object>> = { credentials, toolRuntime, pluginHooks, events, persistence, approvals }
    const proofs = await Promise.all(Object.entries(named).map(async ([axis, prove]) => {
      try {
        return [axis, { isolatedProof: "passed", ...await axes.within("axis " + axis, prove(axes, bridge), 60_000) }] as const
      } catch (cause) {
        throw new Error("axis " + axis + ": " + (cause as Error).message, { cause })
      }
    }))
    const sendsToOtherHosts = [...bridge.ends.values()].reduce((sum, end) => sum + end.sendsToOtherHosts, 0)
    assert.equal(sendsToOtherHosts, 0, "the bridge dialled another host")
    await axes.within("the end of the bridge", bridge.close())
    return { sendsToOtherHosts, proofs: Object.fromEntries(proofs) }
  } finally {
    bridge.kill()
  }
}
