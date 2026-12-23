// The Node half of the seam between the engine and the Rust SDK: one `t12-client` process in bridge mode, spoken to in
// JSON lines. It stands where `LLMClient.stream(request, { http })` stands in the engine and takes the same `http`
// middleware, so what the engine does with its `http.request` and `http.response` hooks works here unchanged.
//
// The process gets no key it was not handed for the call. A call without a key is sent with `AuthSource::None`.
import assert from "node:assert/strict"
import { spawn, type ChildProcess } from "node:child_process"
import { createInterface } from "node:readline"
import type { StreamOptions } from "../../packages/ai/src/route/client"
import { Effect, HttpClientRequest, HttpClientResponse } from "./effect"

export type HttpMiddleware = NonNullable<StreamOptions["http"]>
export type ModelRef = {
  provider: "anthropic" | "google" | "openai-compatible"
  /** The id the engine knows the provider by. */
  providerID: string
  baseURL: string
  id: string
}
/** One model call in the JSON shape of `opencode-ai`, which is that of the pinned TypeScript SDK as well. */
export type RustCall = {
  model: ModelRef
  key?: string
  system?: string
  messages: readonly unknown[]
  tools?: readonly unknown[]
  maxTokens?: number
  headers?: Record<string, string>
}
export type CallOptions<Event> = { http?: HttpMiddleware; signal?: AbortSignal; onEvent?: (event: Event) => void }
export type RustEvent = { type: string } & Record<string, unknown>

type Facts = { method: string; url: string; headers: Record<string, string>; body: string | null }
type Failure = { reason: string; message: string; status: number | null; retryable: boolean; retryAfterMs: number | null }
type End = { sends: number; sendsToOtherHosts: number; error: Failure | null; failure: string | null }
type Said =
  | { call: string; ask: number; hook: "http.request"; facts: Facts }
  | { call: string; ask: number; hook: "http.response"; facts: { status: number; headers: Record<string, string> } }
  | { call: string; event: RustEvent }
  | { call: string; end: End }
  | { call: string; dropped: { cancelled: boolean; tasksAlive: number } }

/** The SDK refused or failed the call. The fields are what `opencode-ai` made of it. */
export class RustError extends Error {
  constructor(readonly detail: Failure) {
    super(detail.message)
  }
}

export class RustBridge {
  /** Every process that has not ended, for whoever has to clean up after a signal. */
  static readonly running = new Set<RustBridge>()
  /** What the process reported for each call it finished. */
  readonly ends = new Map<string, End>()
  /** What was left of each call after it was cancelled. */
  readonly drops = new Map<string, { cancelled: boolean; tasksAlive: number }>()
  #calls = new Map<string, (said: Said) => void>()
  #child: ChildProcess
  #exit: Promise<number | null>
  #complaint = ""

  constructor(binary: string, cwd: string, env: Record<string, string>) {
    this.#child = spawn(binary, [], { cwd, env, stdio: ["pipe", "pipe", "pipe"] })
    this.#child.stderr!.on("data", data => { this.#complaint += data })
    RustBridge.running.add(this)
    this.#exit = new Promise<number | null>((done, failed) => this.#child.once("error", failed).once("close", done))
      .finally(() => RustBridge.running.delete(this))
    createInterface({ input: this.#child.stdout! }).on("line", line => {
      const said = JSON.parse(line) as Said
      this.#calls.get(said.call)?.(said)
    })
    this.#tell({ bridge: true })
  }

  get alive() {
    return this.#child.exitCode === null && this.#child.signalCode === null
  }

  #tell(line: Record<string, unknown>) {
    this.#child.stdin!.write(JSON.stringify(line) + "\n")
  }

  /** Runs one call to its end and returns its events, or rejects with what stopped it. */
  async stream(call: string, job: RustCall, options: CallOptions<RustEvent> = {}): Promise<RustEvent[]> {
    options.signal?.throwIfAborted()
    assert(!this.#calls.has(call), "call " + call + " was made before")
    const { model, key, ...request } = job
    const events: RustEvent[] = []
    const done = Promise.withResolvers<void>()
    // The middleware's own error is the reason the call failed. The SDK only knows that its transport did.
    let refused: { error: unknown } | undefined
    let response: PromiseWithResolvers<Extract<Said, { hook: "http.response" }>> | undefined

    const answer = (ask: number, value: Record<string, unknown>) => this.#tell({ do: "answer", call, ask, answer: value })
    const exchange = async (ask: number, facts: Facts) => {
      const http = options.http ?? ((request, handler) => handler(request))
      const head = HttpClientRequest.fromWeb(new Request(facts.url, { headers: facts.headers, method: facts.method }))
      // Bytes and no stream, as the engine's own requests have, so that a hook can read them and they can still be sent.
      const request = facts.body === null ? head : HttpClientRequest.bodyUint8Array(head, new TextEncoder().encode(facts.body), facts.headers["content-type"])
      const returned = await Effect.runPromise(http(request, sent => Effect.promise(async () => {
        assert(!response, "the bridge sends a request once; retrying belongs to the engine")
        response = Promise.withResolvers()
        const web = await Effect.runPromise(HttpClientRequest.toWeb(sent))
        // The transport counts the bytes it sends itself.
        const { "content-length": _, ...headers } = Object.fromEntries(web.headers)
        answer(ask, { send: { url: web.url, headers, body: web.body ? await web.text() : null } })
        const { facts } = await response.promise
        return HttpClientResponse.fromWeb(sent, new Response(null, facts))
      })))
      // The body stays in Rust. A middleware that wants to read or replace it is not served by this seam.
      if (response) answer((await response.promise).ask, { status: returned.status, headers: returned.headers })
      else answer(ask, { respond: { status: returned.status, headers: returned.headers, body: await Effect.runPromise(returned.text) } })
    }

    this.#calls.set(call, said => {
      if ("event" in said) {
        events.push(said.event)
        options.onEvent?.(said.event)
      } else if ("ask" in said) {
        if (said.hook === "http.response") return response!.resolve(said)
        exchange(said.ask, said.facts).catch(async error => {
          refused = { error }
          // A hook may refuse before the request leaves or once it has seen the response.
          const ask = response ? (await response.promise).ask : said.ask
          answer(ask, { refuse: "refused by the host" })
        }).catch(() => undefined)
      } else if ("end" in said) {
        this.ends.set(call, said.end)
        // Without a response the middleware is still waiting for one.
        response?.reject(new Error("the request failed before a response"))
        if (refused) done.reject(refused.error)
        else if (said.end.error) done.reject(new RustError(said.end.error))
        else if (said.end.failure) done.reject(new Error(said.end.failure))
        else done.resolve()
      } else {
        this.drops.set(call, said.dropped)
        response?.reject(options.signal!.reason)
        done.reject(options.signal!.reason)
      }
    })
    const cancel = () => this.#tell({ do: "cancel", call })
    options.signal?.addEventListener("abort", cancel, { once: true })
    this.#tell({ do: "start", call, job: {
      ...request, tools: job.tools ?? [], provider: model.provider, providerId: model.providerID, baseUrl: model.baseURL, model: model.id,
      ...(key === undefined ? { auth: "none" } : { auth: "explicit", key }),
    } })
    const died = this.#exit.then(code => { throw new Error("the bridge ended with " + code + ": " + this.#complaint) })
    try {
      await Promise.race([done.promise, died])
      return events
    } finally {
      options.signal?.removeEventListener("abort", cancel)
      this.#calls.delete(call)
    }
  }

  async close() {
    this.#child.stdin!.end()
    assert.equal(await this.#exit, 0, "the bridge failed: " + this.#complaint)
  }

  kill() {
    this.#child.kill("SIGKILL")
  }
}
