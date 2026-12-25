// #1572 settle on OpenCode 2 (#1662 L4 Unit B; #1666 rulings 6737930969 and 6756103246 item 2): a model request that
// fails at the network layer settles (session/runner/step.ts → toSessionError) with the layer Code Puppy's classifier
// attributes, as a registered prefix on the message the desktop reads back with parseFailureCode. Replaces v1's
// packages/opencode/test/session/codepuppy-net-failure-settle.test.ts.
//
// Where the failures come from (not hand-written stand-ins for the AI package's errors):
//   · refused — the real @opencode/ai RequestExecutor over fetch, sent to a local port that was just closed;
//   · dns     — the same executor's mapping, fed Node's undici shape (`TypeError: fetch failed` caused by the
//               getaddrinfo error), the runtime the engine has in Electron's utilityProcess;
//   · timeout — the AI package's own Timeout class with the fields packages/ai/src/route/executor.ts `timeoutError` sets
//               when no response headers arrive in time (scope "headers", no cause).
// Red if the Transport branch stops calling the classifier or stops prefixing (the first three read nothing back), or
// prefixes what the classifier does not attribute (the last one).
import { describe, expect, test } from "bun:test"
import { createServer, type AddressInfo } from "node:net"
import { Effect, Layer } from "effect"
import { HttpClientRequest } from "effect/http"
import { AIError } from "@opencode/ai/effect"
import { RequestExecutor } from "../../ai/src/route/executor"
import { BodyTimeoutError } from "../../ai/src/route/executor-service"
import { parseFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { toSessionError } from "@opencode/core/session/to-session-error"
import { __resetCodePuppyBootstrapForTests, publishCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { tmpdir } from "node:os"
import { hostedConfigDocument } from "./fixture/codepuppy-bootstrap"

const closedPort = () =>
  new Promise<number>((resolve) => {
    const server = createServer()
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address() as AddressInfo
      server.close(() => resolve(port))
    })
  })

const send = (url: string, fetch?: typeof globalThis.fetch) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const executor = yield* RequestExecutor.Service
      return yield* executor.execute(HttpClientRequest.post(url), RequestExecutor.withFetch(fetch)).pipe(Effect.flip)
    }).pipe(Effect.provide(RequestExecutor.layer.pipe(Layer.provide(RequestExecutor.fetchHttp)))),
  )

describe("#1572 settle: a model request's network failure carries Code Puppy's layer", () => {
  test("a refused request settles as provider.transport with tcp ahead of upstream's text", async () => {
    const failure = await send(`http://127.0.0.1:${await closedPort()}/v1/chat/completions`)
    expect(failure.reason._tag).toBe("Network")
    const error = toSessionError(failure)
    expect(error.type).toBe("provider.transport")
    // DESIGN-v033-plugins-preview-office §4.3:请求的主机名随层一起写进前缀。
    expect(parseFailureCode(error.message)).toEqual({ code: "tcp", host: "127.0.0.1", text: failure.reason.message })
  })

  test("a host that does not resolve keeps the unreachable wording and carries dns", async () => {
    const lookup = Object.assign(new Error("getaddrinfo ENOTFOUND api.example.test"), {
      code: "ENOTFOUND",
      syscall: "getaddrinfo",
      hostname: "api.example.test",
    })
    const fetch = (() => Promise.reject(Object.assign(new TypeError("fetch failed"), { cause: lookup }))) as unknown as typeof globalThis.fetch
    const error = toSessionError(await send("https://api.example.test/v1/chat/completions", fetch))
    expect(error.type).toBe("provider.transport")
    expect(parseFailureCode(error.message)).toEqual({
      code: "dns",
      host: "api.example.test",
      text: "Can't reach api.example.test. Check the network connection. (getaddrinfo ENOTFOUND api.example.test)",
    })
  })

  test("the request's own header timer settles as timeout", () => {
    const failure = new AIError({
      reason: new AIError.Timeout({
        message: "Timed out waiting for response headers",
        operation: "request",
        scope: "headers",
        url: "https://api.example.test/v1/chat/completions",
      }),
    })
    const error = toSessionError(failure)
    expect(error.type).toBe("provider.transport")
    expect(parseFailureCode(error.message)).toEqual({ code: "timeout", host: "api.example.test", text: "Timed out waiting for response headers" })
  })

  // The real body limit: headers arrive, then the stream stalls. Red if a stalled reply settles without its cause.
  test("a reply that stalls after its headers settles as timeout", () => {
    const cause = new BodyTimeoutError("chunk", 100)
    const failure = new AIError({
      reason: new AIError.Timeout({ message: cause.message, cause, operation: "read", scope: "chunk", timeoutMs: 100, url: "https://api.example.test/v1/chat/completions" }),
    })
    expect(parseFailureCode(toSessionError(failure).message)).toEqual({ code: "timeout", host: "api.example.test", text: cause.message })
  })

  test("a transport failure the classifier does not attribute keeps upstream's text, with no code", () => {
    const error = toSessionError(
      new AIError({ reason: new AIError.Network({ message: "Provider unavailable", transport: "http", operation: "request" }) }),
    )
    expect(error).toEqual({ type: "provider.transport", message: "Provider unavailable" })
    expect(parseFailureCode(error.message)).toBeUndefined()
  })

  test("a URL the request cannot parse carries the layer without a host", () => {
    const failure = new AIError({
      reason: new AIError.Timeout({
        message: "Timed out waiting for response headers",
        operation: "request",
        scope: "headers",
        url: "not a url",
      }),
    })
    const parsed = parseFailureCode(toSessionError(failure).message)
    expect(parsed).toEqual({ code: "timeout", text: "Timed out waiting for response headers" })
    expect(parsed && "host" in parsed).toBe(false)
  })
})

// #1994 DESIGN-desktop-sole-authority-and-ux §4.1.4 Tier 3: a hosted engine's usage-limit messages name no upstream
// subscription or console; the type, status and the way on stay. Red if the upstream wording reaches a hosted session.
describe("#1994: usage-limit wording when hosted", () => {
  const fail = (url: string, body: unknown) =>
    RequestExecutor.httpFailure({ message: "Rate limit exceeded.", url, status: 429, responseBody: JSON.stringify(body) })
  const free = () => fail("https://opencode.ai/inference/openai/v1/chat/completions", { type: "error", error: { type: "FreeUsageLimitError", message: "Rate limit exceeded." } })
  const go = () => fail("https://opencode.ai/inference/go/openai/v1/chat/completions", { type: "error", error: { type: "GoUsageLimitError", message: "Go usage limit exceeded" }, metadata: { limitName: "5 hour" } })

  test("hosted: neutral wording, same types", () => {
    __resetCodePuppyBootstrapForTests()
    publishCodePuppyBootstrap(hostedConfigDocument(tmpdir()))
    try {
      const freeError = toSessionError(free())
      const goError = toSessionError(go())
      expect(freeError).toMatchObject({ type: "provider.free-limit", status: 429, message: "Free usage limit reached. Connect a provider or switch models to keep going." })
      expect(goError).toMatchObject({ type: "provider.go-limit", status: 429, message: "5 hour usage limit reached. Switch to a free model to keep going." })
      expect(`${freeError.message} ${goError.message}`).not.toMatch(/opencode/i)
    } finally { __resetCodePuppyBootstrapForTests() }
  })

  test("not hosted: upstream wording unchanged", () => {
    __resetCodePuppyBootstrapForTests()
    expect(toSessionError(free()).message).toContain("OpenCode Go")
    expect(toSessionError(go()).message).toContain("OpenCode Console")
  })
})
