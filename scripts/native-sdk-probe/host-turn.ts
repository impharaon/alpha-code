// The host of the probe: a turn as the engine runs it, over a model client that is either the Rust SDK behind the bridge
// or the TypeScript client of today's engine. The hooks sit in the engine's own registry, `PluginHooks`, and are called
// the way `session/model-request.ts` calls them. Tools and approvals live here. Neither client ever sees more of a tool
// than its declaration.
import type { LLMEvent } from "../../packages/ai/src/effect"
import { Permission } from "../../packages/core/src/permission"
import { PluginHooks } from "../../packages/core/src/plugin/hooks"
import { toSessionError } from "../../packages/core/src/session/to-session-error"
import { LayerNode } from "../../packages/util/src/effect/layer-node"
import { Effect, HttpClientRequest, HttpClientResponse, Scope, Stream } from "./effect"
import type { EngineSession, Settled, ToolCall } from "./engine-session"
import { toEngineEvents, toRustMessages } from "./engine-shapes"
import type { HttpMiddleware, RustBridge } from "./rust-bridge"
import { engineSdk, type EngineCall } from "./typescript-sdk"

type Hooks = PluginHooks.Interface
type SessionHook = "model.request" | "http.request" | "http.response"
export type HookEvent = { readonly model: { readonly providerID: string }; baseURL?: string; headers: Record<string, string>; request: Request; response: Response }

export class Host {
  /** Every hook the engine's registry ran, in order. */
  readonly triggered: SessionHook[] = []
  #calls = 0
  #hooks: Hooks

  /** `rustSdk` is the switch of the probe. Production has none: its engine calls TypeScript. */
  private constructor(readonly name: string, readonly bridge: RustBridge, readonly rustSdk: boolean, hooks: Hooks) {
    this.#hooks = hooks
  }

  static async start(name: string, bridge: RustBridge, rustSdk = true) {
    const hooks = await Effect.runPromise(Effect.gen(function* () { return yield* PluginHooks.Service }).pipe(
      Effect.provide(LayerNode.compile(PluginHooks.node as never))) as Effect.Effect<Hooks>)
    return new Host(name, bridge, rustSdk, hooks)
  }

  /** What `context.session.hook(name, callback)` does for a plugin. A callback that throws stops the request. */
  async hook(name: SessionHook, callback: (event: HookEvent) => void | Promise<void>) {
    const scope = await Effect.runPromise(Scope.make())
    await Effect.runPromise(this.#hooks.register("session", name, ((event: HookEvent) => Effect.promise(async () => {
      this.triggered.push(name)
      await callback(event)
    })) as never).pipe(Effect.provideService(Scope.Scope, scope)))
  }

  #trigger<Event>(name: SessionHook, event: Event) {
    return this.#hooks.trigger("session", name, event as never) as unknown as Effect.Effect<Event>
  }

  /** One model request with its hooks: `prepare` of model-request.ts and the call in step.ts. */
  async request(call: EngineCall, options: { http?: HttpMiddleware; signal?: AbortSignal; onEvent?: (type: string) => void } = {}): Promise<LLMEvent[]> {
    const scope = { sessionID: "ses_t12", agent: "build", kind: "primary", model: { id: call.model.id, providerID: call.model.providerID } }
    const { baseURL, headers } = await Effect.runPromise(this.#trigger("model.request", { ...scope, baseURL: call.model.baseURL, headers: { ...call.headers } }))
    const changed = { ...call, model: { ...call.model, baseURL }, headers: Object.keys(headers).length === 0 ? undefined : headers }
    const http = options.http ?? ((request, handler) => Effect.gen({ self: this }, function* () {
      const web = yield* HttpClientRequest.toWeb(request).pipe(Effect.orDie)
      const before = yield* this.#trigger("http.request", { ...scope, request: web })
      // Only a hook that kept the request object cannot have replaced its body.
      const sent = before.request === web ? HttpClientRequest.setBody(HttpClientRequest.fromWeb(web), request.body)
        : before.request.body ? HttpClientRequest.bodyUint8Array(HttpClientRequest.fromWeb(before.request),
          new Uint8Array(yield* Effect.promise(() => before.request.clone().arrayBuffer())), before.request.headers.get("content-type") ?? undefined)
        : HttpClientRequest.fromWeb(before.request)
      const { status, headers, stream } = yield* handler(sent)
      const body = [204, 205, 304].includes(status) ? null : yield* Stream.toReadableStreamEffect(stream)
      const after = yield* this.#trigger("http.response", { ...scope, request: before.request, response: new Response(body, { status, headers }) })
      return HttpClientResponse.fromWeb(sent, after.response)
    })) as HttpMiddleware
    const { signal, onEvent } = options
    if (!this.rustSdk) return engineSdk.stream(changed, { http, signal, onEvent: event => onEvent?.(event.type) })
    const events = await this.bridge.stream(this.name + "-" + this.#calls++, { ...changed, messages: toRustMessages(call.messages) },
      { http, signal, onEvent: event => onEvent?.(event.type) })
    return toEngineEvents(events)
  }
}

/** What the person at the approval card does. Nobody answering is the engine's own error for it. */
export type Decision = "allow" | "deny" | { feedback: string } | "no answer"
export type Tool = { name: string; description: string; inputSchema: Record<string, unknown>; run: (input: unknown) => Promise<string> }

/**
 * The turn: ask the model, settle its tool calls, ask again with the results, until there are none. As in the engine a
 * tool runs only after its approval, a plain "no" and an unanswered card end the turn with the error on the tool, and a
 * "no" with feedback goes back to the model as the tool's error.
 */
export async function runTurn(host: Host, session: EngineSession, call: Omit<EngineCall, "messages" | "tools">, tool: Tool, approve: (call: ToolCall) => Promise<Decision>, askTimeoutMs = 5000) {
  const messages: Record<string, any>[] = []
  for (;;) {
    let ended = false
    const settle = async (asked: ToolCall): Promise<Settled> => {
      const deadline = Promise.withResolvers<Decision>()
      const timer = setTimeout(() => deadline.resolve("no answer"), askTimeoutMs)
      const decision = await Promise.race([approve(asked), deadline.promise]).finally(() => clearTimeout(timer))
      if (decision === "allow") return { output: await tool.run(asked.input) }
      if (typeof decision === "object") return { error: toSessionError(new Permission.CorrectedError({ feedback: decision.feedback })) }
      ended = true
      // The words of step.ts for both.
      return { error: { type: "aborted", message: decision === "deny" ? "The user declined this tool call"
        : Permission.unansweredError({ action: asked.name, resources: ["*"], timeoutMs: askTimeoutMs }).message } }
    }
    const { run: _, ...declared } = tool
    const { message, outcomes } = await session.step(await host.request({ ...call, messages: session.history(), tools: [declared] }), settle)
    messages.push(message)
    if (ended || !outcomes.length) return messages
  }
}
