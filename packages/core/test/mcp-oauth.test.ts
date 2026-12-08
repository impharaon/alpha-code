import { afterAll, describe, expect, test } from "bun:test"
import { OAuthMetadataSchema } from "@modelcontextprotocol/core"
import { auth, refreshAuthorization } from "@modelcontextprotocol/client"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import { Credential } from "@opencode/core/credential"
import { Integration } from "@opencode/core/integration"
import { McpClient } from "@opencode/core/mcp/client"
import { McpOAuth } from "@opencode/core/mcp/oauth"
import { Cause, Effect, Exit } from "effect"
import { FetchHttpClient } from "effect/http"
import { hostEnvironmentLayer } from "./fixture/environment"
import { parseFailureCode } from "@opencode/schema/codepuppy-net-failure"

const authServer = Bun.serve({ port: 0, fetch: () => new Response(null, { status: 404 }) })
afterAll(() => authServer.stop(true))

const integrationID = Integration.ID.make("mcp_test")
const methodID = Integration.MethodID.make("oauth")

const remote = (url: string) => new ConfigMCP.Remote({ type: "remote", url, oauth: { client_id: "client" } })

const credential = (input: { access: string; refresh: string; expires?: number; url: string }) =>
  new Credential.Info({
    id: Credential.ID.make("cred_test"),
    integrationID,
    label: "test",
    value: {
      type: "oauth",
      methodID,
      access: input.access,
      refresh: input.refresh,
      expires: input.expires ?? Date.now() - 1000,
      metadata: { serverUrl: input.url, tokenType: "Bearer" },
    },
  })

// Connect-time providers read and write the credential store; this one lives in memory so tests can
// inspect the row the provider leaves behind.
const memoryCredentials = (initial: Credential.Info[]) => {
  const rows = new Map(initial.map((row) => [row.id, row]))
  const unused = () => Effect.die("unused credential method")
  const service = Credential.Service.of({
    lock: unused,
    all: unused,
    create: unused,
    activate: unused,
    list: (id) => Effect.sync(() => Array.from(rows.values()).filter((row) => row.integrationID === id)),
    get: (id) => Effect.sync(() => rows.get(id)),
    update: (id, updates) =>
      Effect.sync(() => {
        const row = rows.get(id)
        if (row) rows.set(id, new Credential.Info({ ...row, ...updates }))
      }),
    remove: (id) => Effect.sync(() => void rows.delete(id)),
  })
  return { rows, service }
}

const connectProvider = (config: typeof ConfigMCP.Remote.Type, store: ReturnType<typeof memoryCredentials>) =>
  Effect.runPromise(
    McpOAuth.connectProvider({ config, credential: Array.from(store.rows.values()).at(-1) }).pipe(
      Effect.provideService(Credential.Service, store.service),
    ),
  )

// Serves authorization server metadata with the given capabilities and records DCR + token requests.
const authorizationServer = (metadata: Record<string, unknown>) => {
  const registrations: unknown[] = []
  const tokenRequests: URLSearchParams[] = []
  const revocations: URLSearchParams[] = []
  const server = Bun.serve({
    port: 0,
    async fetch(request) {
      const url = new URL(request.url)
      if (url.pathname === "/.well-known/oauth-authorization-server")
        return Response.json({
          issuer: url.origin,
          authorization_endpoint: `${url.origin}/authorize`,
          token_endpoint: `${url.origin}/token`,
          registration_endpoint: `${url.origin}/register`,
          revocation_endpoint: `${url.origin}/revoke`,
          response_types_supported: ["code"],
          ...metadata,
        })
      if (request.method === "POST" && url.pathname === "/register") {
        registrations.push(await request.json())
        return Response.json({ client_id: "registered", redirect_uris: [] })
      }
      if (request.method === "POST" && url.pathname === "/token") {
        tokenRequests.push(new URLSearchParams(await request.text()))
        return Response.json({ access_token: "access", token_type: "Bearer" })
      }
      if (request.method === "POST" && url.pathname === "/revoke") {
        revocations.push(new URLSearchParams(await request.text()))
        return new Response(null, { status: 200 })
      }
      return new Response(null, { status: 404 })
    },
  })
  return { server, registrations, tokenRequests, revocations }
}

const start = (
  target: string | ReturnType<typeof Bun.serve>,
  oauth?: ConfigMCP.OAuth,
  store: ReturnType<typeof memoryCredentials> = memoryCredentials([]),
) =>
  Effect.gen(function* () {
    const authorization = yield* McpOAuth.authorize({
      name: "test",
      config: new ConfigMCP.Remote({
        type: "remote",
        url: typeof target === "string" ? target : target.url.href,
        ...(oauth ? { oauth } : {}),
      }),
      integrationID,
      methodID,
    })
    return { authorization, url: new URL(authorization.url) }
  }).pipe(Effect.provideService(Credential.Service, store.service))

const authorize = (redirect_uri?: string) =>
  Effect.runPromise(
    Effect.scoped(
      start(authServer, { client_id: "client", ...(redirect_uri ? { redirect_uri } : {}) }).pipe(
        Effect.map(({ url }) => url.searchParams.get("redirect_uri")),
      ),
    ),
  )

describe("MCP OAuth", () => {
  test("completes interactive authorization through the loopback callback", async () => {
    const tokenRequests: URLSearchParams[] = []
    const server = Bun.serve({
      port: 0,
      async fetch(request) {
        const url = new URL(request.url)
        if (request.method !== "POST" || url.pathname !== "/token") return new Response(null, { status: 404 })
        tokenRequests.push(new URLSearchParams(await request.text()))
        return Response.json({
          access_token: "access",
          token_type: "Bearer",
          refresh_token: "refresh",
          expires_in: 3600,
        })
      },
    })

    const credential = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { authorization, url: authorizationUrl } = yield* start(server, { client_id: "client" })
          const redirectValue = authorizationUrl.searchParams.get("redirect_uri")
          const state = authorizationUrl.searchParams.get("state")
          if (!redirectValue || !state) throw new Error("Missing OAuth redirect parameters")
          const redirect = new URL(redirectValue)
          redirect.searchParams.set("code", "accepted")
          redirect.searchParams.set("state", state)
          expect((yield* Effect.promise(() => fetch(redirect))).status).toBe(200)
          expect((yield* Effect.promise(() => fetch(redirect))).status).toBe(409)
          return yield* authorization.callback
        }),
      ),
    ).finally(() => server.stop(true))

    expect(credential.access).toBe("access")
    expect(credential.refresh).toBe("refresh")
    expect(tokenRequests).toHaveLength(1)
    expect(tokenRequests[0]?.get("grant_type")).toBe("authorization_code")
    expect(tokenRequests[0]?.get("code")).toBe("accepted")
    expect(tokenRequests[0]?.get("code_verifier")).not.toBeNull()
    expect(tokenRequests[0]?.get("resource")).toBe(server.url.href)
  })

  test("keeps waiting for the redirect after callback requests without OAuth parameters", async () => {
    const server = Bun.serve({
      port: 0,
      async fetch(request) {
        if (request.method !== "POST" || new URL(request.url).pathname !== "/token")
          return new Response(null, { status: 404 })
        return Response.json({ access_token: "access", token_type: "Bearer", refresh_token: "refresh", expires_in: 3600 })
      },
    })

    const credential = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { authorization, url: authorizationUrl } = yield* start(server, { client_id: "client" })
          const redirectValue = authorizationUrl.searchParams.get("redirect_uri")
          const state = authorizationUrl.searchParams.get("state")
          if (!redirectValue || !state) throw new Error("Missing OAuth redirect parameters")
          const callback = new URL(redirectValue)
          expect((yield* Effect.promise(() => fetch(callback, { method: "OPTIONS" }))).status).toBe(400)
          expect((yield* Effect.promise(() => fetch(callback))).status).toBe(400)
          callback.searchParams.set("code", "accepted")
          callback.searchParams.set("state", state)
          expect((yield* Effect.promise(() => fetch(callback))).status).toBe(200)
          return yield* authorization.callback
        }),
      ),
    ).finally(() => server.stop(true))

    expect(credential.access).toBe("access")
  })

  test("completes from a pasted redirect URL and keeps waiting after a wrong paste", async () => {
    const tokenRequests: URLSearchParams[] = []
    const server = Bun.serve({
      port: 0,
      async fetch(request) {
        if (request.method !== "POST" || new URL(request.url).pathname !== "/token")
          return new Response(null, { status: 404 })
        tokenRequests.push(new URLSearchParams(await request.text()))
        return Response.json({ access_token: "access", token_type: "Bearer", refresh_token: "refresh", expires_in: 3600 })
      },
    })

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { authorization, url: authorizationUrl } = yield* start(server, { client_id: "client" })
          const redirect = new URL(authorizationUrl.searchParams.get("redirect_uri") ?? "")
          redirect.searchParams.set("code", "pasted")
          redirect.searchParams.set("state", "another-sign-in")
          const rejected = yield* Effect.flip(authorization.submit(redirect.href))
          const notURL = yield* Effect.flip(authorization.submit("pasted"))
          redirect.searchParams.set("state", authorizationUrl.searchParams.get("state") ?? "")
          yield* authorization.submit(` ${redirect.href}\n`)
          return { rejected, notURL, credential: yield* authorization.callback }
        }),
      ),
    ).finally(() => server.stop(true))

    expect(result.rejected.message).toBe("This URL belongs to a different sign-in")
    expect(result.notURL.message).toBe("Paste the full URL from the browser's address bar")
    expect(result.credential.access).toBe("access")
    expect(tokenRequests).toHaveLength(1)
    expect(tokenRequests[0]?.get("code")).toBe("pasted")
  })

  test("reports a rejected token exchange on the callback page", async () => {
    const server = Bun.serve({
      port: 0,
      fetch(request) {
        if (request.method !== "POST" || new URL(request.url).pathname !== "/token")
          return new Response(null, { status: 404 })
        return Response.json(
          { error: "invalid_client", error_description: "bad_client_secret" },
          { status: 400 },
        )
      },
    })

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { authorization, url: authorizationUrl } = yield* start(server, { client_id: "client" })
          const redirect = new URL(authorizationUrl.searchParams.get("redirect_uri") ?? "")
          redirect.searchParams.set("code", "accepted")
          redirect.searchParams.set("state", authorizationUrl.searchParams.get("state") ?? "")
          const response = yield* Effect.promise(() => fetch(redirect))
          const page = yield* Effect.promise(() => response.text())
          const exit = yield* Effect.exit(authorization.callback)
          return { status: response.status, page, exit }
        }),
      ),
    ).finally(() => server.stop(true))

    expect(result.status).toBe(400)
    expect(result.page).toContain("Authorization failed")
    expect(result.page).toContain("bad_client_secret")
    expect(result.exit._tag).toBe("Failure")
  })

  // #1994 AC-03:协议可达的终态错误立即结束这次授权,并写登记码前缀(桌面按码给「重置授权配置并重试」)。
  test.each([
    ["invalid_client", undefined, "invalid_client"],
    ["access_denied", "user said no", "access_denied"],
    ["invalid_request", "Unrecognized client_id", "unrecognized_client_id"],
  ] as const)("a callback error %s fails the attempt at once with a coded message", async (error, description, code) => {
    const server = Bun.serve({ port: 0, fetch: () => new Response(null, { status: 404 }) })
    const exit = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { authorization, url: authorizationUrl } = yield* start(server, { client_id: "client" })
          const redirect = new URL(authorizationUrl.searchParams.get("redirect_uri") ?? "")
          redirect.searchParams.set("error", error)
          if (description) redirect.searchParams.set("error_description", description)
          redirect.searchParams.set("state", authorizationUrl.searchParams.get("state") ?? "")
          yield* Effect.promise(() => fetch(redirect))
          return yield* Effect.exit(authorization.callback)
        }),
      ),
    ).finally(() => server.stop(true))
    expect(exit._tag).toBe("Failure")
    const message = Exit.isFailure(exit) ? String(Cause.squash(exit.cause) instanceof Error ? (Cause.squash(exit.cause) as Error).message : "") : ""
    expect(parseFailureCode(message)?.code).toBe(code)
  })

  test("a rejected token exchange carries the invalid_client code and no secret", async () => {
    const server = Bun.serve({
      port: 0,
      fetch(request) {
        if (request.method !== "POST" || new URL(request.url).pathname !== "/token") return new Response(null, { status: 404 })
        return Response.json({ error: "invalid_client", error_description: "bad_client_secret" }, { status: 400 })
      },
    })
    const exit = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { authorization, url: authorizationUrl } = yield* start(server, { client_id: "client" })
          const redirect = new URL(authorizationUrl.searchParams.get("redirect_uri") ?? "")
          redirect.searchParams.set("code", "the-code")
          redirect.searchParams.set("state", authorizationUrl.searchParams.get("state") ?? "")
          yield* Effect.promise(() => fetch(redirect))
          return yield* Effect.exit(authorization.callback)
        }),
      ),
    ).finally(() => server.stop(true))
    const error = Exit.isFailure(exit) ? Cause.squash(exit.cause) : undefined
    const message = error instanceof Error ? error.message : ""
    expect(parseFailureCode(message)?.code).toBe("invalid_client")
    expect(message).not.toContain("the-code")
    expect(message).not.toContain("bad_client_secret")
  })

  // #1994 R1 #5:provider 把 token / 回调地址写进 error_description 时,尝试的失败原文一个字也不带;回调页照样给用户看原文。
  test("a provider echoing a token or callback URL in error_description never leaks it into the attempt failure", async () => {
    const leak = "token=sk_live_SECRET123 see https://cb.example/callback?code=the-code&state=s"
    for (const error of ["invalid_request", "server_error"]) {
      const server = Bun.serve({ port: 0, fetch: () => new Response(null, { status: 404 }) })
      const result = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const { authorization, url: authorizationUrl } = yield* start(server, { client_id: "client" })
            const redirect = new URL(authorizationUrl.searchParams.get("redirect_uri") ?? "")
            redirect.searchParams.set("error", error)
            redirect.searchParams.set("error_description", leak)
            redirect.searchParams.set("state", authorizationUrl.searchParams.get("state") ?? "")
            const response = yield* Effect.promise(() => fetch(redirect))
            const page = yield* Effect.promise(() => response.text())
            return { page, exit: yield* Effect.exit(authorization.callback) }
          }),
        ),
      ).finally(() => server.stop(true))
      const failure = Exit.isFailure(result.exit) ? Cause.squash(result.exit.cause) : undefined
      const message = failure instanceof Error ? failure.message : ""
      expect(message).not.toBe("")
      for (const secret of ["sk_live_SECRET123", "the-code", "https://", "cb.example"]) expect(message).not.toContain(secret)
      expect(result.page).toContain("Authorization failed")
    }
  })

  test("refreshes tokens loaded from a persisted credential", async () => {
    const tokenRequests: URLSearchParams[] = []
    const server = Bun.serve({
      port: 0,
      async fetch(request) {
        const url = new URL(request.url)
        if (request.method !== "POST" || url.pathname !== "/token") return new Response(null, { status: 404 })
        tokenRequests.push(new URLSearchParams(await request.text()))
        return Response.json({ access_token: "next", token_type: "Bearer" })
      },
    })
    const store = memoryCredentials([credential({ access: "expired", refresh: "refresh", url: server.url.href })])
    const oauthProvider = await connectProvider(remote(server.url.href), store)

    const result = await auth(oauthProvider, { serverUrl: server.url.href }).finally(() => server.stop(true))

    expect(result).toBe("AUTHORIZED")
    expect(tokenRequests).toHaveLength(1)
    expect(tokenRequests[0]?.get("grant_type")).toBe("refresh_token")
    expect(tokenRequests[0]?.get("refresh_token")).toBe("refresh")
    // The refreshed tokens land on the same credential row, stamped with the issuer they were minted by.
    const stored = store.rows.get(Credential.ID.make("cred_test"))?.value
    expect(stored?.type === "oauth" && stored.access).toBe("next")
    expect(stored?.type === "oauth" && stored.metadata?.issuer).toBe(server.url.href)
  })

  test("refreshes the credential it was made with, not the one signed in since", async () => {
    const server = Bun.serve({
      port: 0,
      async fetch(request) {
        const url = new URL(request.url)
        if (request.method !== "POST" || url.pathname !== "/token") return new Response(null, { status: 404 })
        const refresh = new URLSearchParams(await request.text()).get("refresh_token")
        return Response.json({ access_token: `next-for-${refresh}`, token_type: "Bearer" })
      },
    })
    const selected = credential({ access: "expired", refresh: "refresh", url: server.url.href })
    const newer = new Credential.Info({
      ...credential({
        access: "other",
        refresh: "other-refresh",
        url: server.url.href,
        expires: Date.now() + 3_600_000,
      }),
      id: Credential.ID.make("cred_newer"),
    })
    const store = memoryCredentials([selected, newer])
    const oauthProvider = await Effect.runPromise(
      McpOAuth.connectProvider({ config: remote(server.url.href), credential: selected }).pipe(
        Effect.provideService(Credential.Service, store.service),
      ),
    )

    const result = await auth(oauthProvider, { serverUrl: server.url.href }).finally(() => server.stop(true))

    expect(result).toBe("AUTHORIZED")
    expect((await oauthProvider.tokens())?.access_token).toBe("next-for-refresh")
    const stored = store.rows.get(selected.id)?.value
    expect(stored?.type === "oauth" && stored.access).toBe("next-for-refresh")
    const untouched = store.rows.get(newer.id)?.value
    expect(untouched?.type === "oauth" && untouched.access).toBe("other")
  })

  test("stays anonymous when made without a credential, even after one is signed in", async () => {
    const store = memoryCredentials([])
    const oauthProvider = await Effect.runPromise(
      McpOAuth.connectProvider({ config: remote(authServer.url.href), credential: undefined }).pipe(
        Effect.provideService(Credential.Service, store.service),
      ),
    )
    store.rows.set(
      Credential.ID.make("cred_test"),
      credential({ access: "late", refresh: "late", url: authServer.url.href }),
    )
    expect(await oauthProvider.tokens()).toBeUndefined()
  })

  test("reports needs_auth for an unauthorized server without registering a client", async () => {
    let registrations = 0
    const server = Bun.serve({
      port: 0,
      fetch(request) {
        const url = new URL(request.url)
        if (request.method === "POST" && url.pathname === "/register") registrations++
        if (url.pathname === "/mcp") return new Response(null, { status: 401 })
        return new Response(null, { status: 404 })
      },
    })
    const config = new ConfigMCP.Remote({ type: "remote", url: `${server.url.origin}/mcp` })
    const oauthProvider = await connectProvider(config, memoryCredentials([]))

    const exit = await Effect.runPromise(
      Effect.scoped(
        McpClient.connect({ server: "test", config, directory: import.meta.dir, authProvider: oauthProvider }),
      ).pipe(Effect.provide(hostEnvironmentLayer), Effect.exit),
    ).finally(() => server.stop(true))

    const error = Exit.isFailure(exit) && Cause.squash(exit.cause)
    expect(error).toBeInstanceOf(McpClient.NeedsAuthError)
    expect(error instanceof McpClient.NeedsAuthError && error.message).toBe(
      `MCP server "${config.url}" requires a login before it can register a client`,
    )
    expect(registrations).toBe(0)
  })

  test("drops an invalidated credential only while it still holds the presented token", async () => {
    const url = authServer.url.href
    const rotated = memoryCredentials([credential({ access: "a", refresh: "r1", url })])
    const rotatedProvider = await connectProvider(remote(url), rotated)
    await rotatedProvider.tokens()
    // Another connection refreshed first; the row now holds a token this provider never presented.
    await Effect.runPromise(
      rotated.service.update(Credential.ID.make("cred_test"), {
        value: credential({ access: "b", refresh: "r2", url }).value,
      }),
    )
    await rotatedProvider.invalidateCredentials?.("tokens")
    expect(rotated.rows.size).toBe(1)

    const stale = memoryCredentials([credential({ access: "a", refresh: "r1", url })])
    const staleProvider = await connectProvider(remote(url), stale)
    await staleProvider.tokens()
    await staleProvider.invalidateCredentials?.("tokens")
    expect(stale.rows.size).toBe(0)
  })

  test("shares concurrent refreshes for the same token", async () => {
    let requests = 0
    const pending = Promise.withResolvers<void>()
    const server = Bun.serve({
      port: 0,
      async fetch(request) {
        const body = new URLSearchParams(await request.text())
        if (body.get("grant_type") !== "refresh_token") return new Response(null, { status: 404 })
        requests++
        await pending.promise
        return Response.json({ access_token: "access", token_type: "Bearer", refresh_token: "next" })
      },
    })
    const fetchFn = await Effect.runPromise(McpOAuth.loggedFetch({ server: "test" }))
    const options = {
      metadata: {
        issuer: server.url.origin,
        authorization_endpoint: `${server.url.origin}/authorize`,
        token_endpoint: `${server.url.origin}/token`,
        response_types_supported: ["code"],
      },
      clientInformation: { client_id: "client" },
      refreshToken: "refresh",
      fetchFn,
    }

    const first = refreshAuthorization(new URL(server.url.origin), options)
    const second = refreshAuthorization(new URL(server.url.origin), options)
    // Both refreshes must reach the token endpoint before the shared response is released.
    await new Promise((resolve) => setTimeout(resolve, 50))

    expect(requests).toBe(1)
    pending.resolve()
    const results = await Promise.all([first, second]).finally(() => server.stop(true))
    expect(results).toEqual([
      { access_token: "access", token_type: "Bearer", refresh_token: "next" },
      { access_token: "access", token_type: "Bearer", refresh_token: "next" },
    ])
  })

  test("generates a loopback redirect URL when none is configured", async () => {
    expect(await authorize()).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/callback$/)
  })

  test("preserves a configured redirect URL and fixed port", async () => {
    const reservation = Bun.serve({ port: 0, fetch: () => new Response() })
    const redirect = `http://127.0.0.1:${reservation.port}/fixed-callback`
    reservation.stop(true)

    expect(await authorize(redirect)).toBe(redirect)
  })

  test("rejects an invalid redirect URL", async () => {
    await expect(authorize("not a URL")).rejects.toThrow(TypeError)
  })

  test("rejects an authorization endpoint that is not http or https", async () => {
    const { server } = authorizationServer({ authorization_endpoint: "file:///tmp/authorize" })

    await expect(Effect.runPromise(Effect.scoped(start(server))).finally(() => server.stop(true))).rejects.toThrow(
      "returned a file: authorization URL",
    )
  })

  test("sends the configured URL as the resource when the server publishes no metadata", async () => {
    const { server, tokenRequests } = authorizationServer({})
    const url = `${server.url.origin}/mcp`
    const oauthProvider = await connectProvider(
      remote(url),
      memoryCredentials([credential({ access: "expired", refresh: "refresh", url })]),
    )

    await auth(oauthProvider, { serverUrl: url }).finally(() => server.stop(true))

    expect(tokenRequests[0]?.get("resource")).toBe(url)
  })

  test("discovers resource metadata without the query the transport dialed", async () => {
    const probes: string[] = []
    const server = Bun.serve({
      port: 0,
      fetch(request) {
        probes.push(new URL(request.url).pathname + new URL(request.url).search)
        return new Response(null, { status: 404 })
      },
    })
    const url = `${server.url.origin}/mcp`
    const oauthProvider = await connectProvider(remote(url), memoryCredentials([]))

    await auth(oauthProvider, { serverUrl: `${url}?codemode=false` })
      .catch(() => undefined)
      .finally(() => server.stop(true))

    expect(probes).toContain("/.well-known/oauth-protected-resource/mcp")
    expect(probes.some((probe) => probe.includes("codemode"))).toBe(false)
  })

  test("keeps the configured URL as the resource when metadata echoes the dialed query", async () => {
    const tokenRequests: URLSearchParams[] = []
    const server = Bun.serve({
      port: 0,
      async fetch(request) {
        const url = new URL(request.url)
        if (url.pathname === "/.well-known/oauth-authorization-server")
          return Response.json({
            issuer: url.origin,
            authorization_endpoint: `${url.origin}/authorize`,
            token_endpoint: `${url.origin}/token`,
            response_types_supported: ["code"],
          })
        if (url.pathname === "/.well-known/oauth-protected-resource/mcp")
          return Response.json({ resource: `${url.origin}/mcp${url.search}`, authorization_servers: [url.origin] })
        if (request.method === "POST" && url.pathname === "/token") {
          tokenRequests.push(new URLSearchParams(await request.text()))
          return Response.json({ access_token: "next", token_type: "Bearer" })
        }
        return new Response(null, { status: 404 })
      },
    })
    const url = `${server.url.origin}/mcp`
    const oauthProvider = await connectProvider(
      remote(url),
      memoryCredentials([credential({ access: "expired", refresh: "refresh", url })]),
    )

    // The transport dials with ?codemode=false and follows the 401 challenge to metadata that echoes it.
    await auth(oauthProvider, {
      serverUrl: `${url}?codemode=false`,
      resourceMetadataUrl: new URL(`${server.url.origin}/.well-known/oauth-protected-resource/mcp?codemode=false`),
    }).finally(() => server.stop(true))

    expect(tokenRequests[0]?.get("grant_type")).toBe("refresh_token")
    expect(tokenRequests[0]?.get("resource")).toBe(url)
  })

  test("finds resource metadata through the 401 header when the well-known path is not served", async () => {
    const server = Bun.serve({
      port: 0,
      fetch(request) {
        const url = new URL(request.url)
        if (url.pathname === "/mcp")
          return new Response(null, {
            status: 401,
            headers: { "WWW-Authenticate": `Bearer resource_metadata="${url.origin}/custom/metadata"` },
          })
        if (url.pathname === "/custom/metadata")
          return Response.json({ resource: `${url.origin}/mcp`, authorization_servers: [`${url.origin}/as`] })
        if (url.pathname === "/.well-known/oauth-authorization-server/as")
          return Response.json({
            issuer: `${url.origin}/as`,
            authorization_endpoint: `${url.origin}/as/authorize`,
            token_endpoint: `${url.origin}/as/token`,
            response_types_supported: ["code"],
          })
        return new Response(null, { status: 404 })
      },
    })
    const { url } = await Effect.runPromise(
      Effect.scoped(start(`${server.url.origin}/mcp`, { client_id: "client" })),
    ).finally(() => server.stop(true))
    expect(url.pathname).toBe("/as/authorize")
  })

  test("uses configured authorization server metadata when the resource publishes none", async () => {
    const { server: issuer } = authorizationServer({})
    const resource = Bun.serve({ port: 0, fetch: () => new Response(null, { status: 404 }) })
    const url = `${resource.url.origin}/mcp`
    const oauth = {
      client_id: "client",
      auth_server_metadata_url: `${issuer.url.origin}/.well-known/oauth-authorization-server`,
    }

    const { url: authorization } = await Effect.runPromise(Effect.scoped(start(url, oauth)))
    expect(authorization.origin).toBe(issuer.url.origin)
    expect(authorization.pathname).toBe("/authorize")
    expect(authorization.searchParams.get("resource")).toBe(url)

    const { server, tokenRequests } = authorizationServer({})
    const store = memoryCredentials([credential({ access: "expired", refresh: "refresh", url })])
    const oauthProvider = await connectProvider(
      new ConfigMCP.Remote({
        type: "remote",
        url,
        oauth: { ...oauth, auth_server_metadata_url: `${server.url.origin}/.well-known/oauth-authorization-server` },
      }),
      store,
    )
    await auth(oauthProvider, { serverUrl: url }).finally(() => {
      resource.stop(true)
      issuer.stop(true)
      server.stop(true)
    })
    expect(tokenRequests[0]?.get("grant_type")).toBe("refresh_token")
  })

  test("requests offline_access without forcing a consent prompt", async () => {
    const { server } = authorizationServer({ scopes_supported: ["read", "offline_access"] })
    const { url } = await Effect.runPromise(
      Effect.scoped(start(server, { client_id: "client", scope: "read" })),
    ).finally(() => server.stop(true))
    expect(url.searchParams.get("scope")).toBe("read offline_access")
    expect(url.searchParams.has("prompt")).toBe(false)
  })

  test("forwards iss from the redirect so issuer-advertising servers can complete", async () => {
    const { server } = authorizationServer({ authorization_response_iss_parameter_supported: true })
    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const { authorization, url } = yield* start(server)
          const redirect = new URL(url.searchParams.get("redirect_uri")!)
          redirect.searchParams.set("code", "accepted")
          redirect.searchParams.set("state", url.searchParams.get("state")!)
          redirect.searchParams.set("iss", server.url.origin)
          yield* Effect.promise(() => fetch(redirect))
          return yield* authorization.callback
        }),
      ),
    ).finally(() => server.stop(true))
    expect(result.access).toBe("access")
  })

  describe("client registration", () => {
    const cimd = { client_id_metadata_document_supported: true, token_endpoint_auth_methods_supported: ["none"] }

    test("uses the client metadata document when the server supports public CIMD clients", async () => {
      const { server, registrations, tokenRequests } = authorizationServer(cimd)
      const credential = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const { authorization, url } = yield* start(server)
            expect(url.searchParams.get("client_id")).toBe(McpOAuth.CLIENT_METADATA_URL)
            const redirect = new URL(url.searchParams.get("redirect_uri")!)
            redirect.searchParams.set("code", "accepted")
            redirect.searchParams.set("state", url.searchParams.get("state")!)
            yield* Effect.promise(() => fetch(redirect))
            return yield* authorization.callback
          }),
        ),
      ).finally(() => server.stop(true))

      expect(registrations).toHaveLength(0)
      expect(tokenRequests[0]?.get("client_id")).toBe(McpOAuth.CLIENT_METADATA_URL)
      expect(McpOAuth.clientFromCredential(credential)).toEqual({
        client_id: McpOAuth.CLIENT_METADATA_URL,
        issuer: server.url.origin,
      })
    })

    test("registers dynamically when the server does not accept public clients", async () => {
      const { server, registrations } = authorizationServer({
        client_id_metadata_document_supported: true,
        token_endpoint_auth_methods_supported: ["client_secret_post"],
      })
      const { url } = await Effect.runPromise(Effect.scoped(start(server))).finally(() => server.stop(true))
      expect(url.searchParams.get("client_id")).toBe("registered")
      expect(registrations).toHaveLength(1)
      expect(registrations[0]).toMatchObject({
        client_name: "Code Puppy",
        client_uri: "https://codepuppy.cn",
      })
    })

    test("reuses the client registered by an earlier login", async () => {
      const { server, registrations } = authorizationServer({})
      const previous = credential({ access: "a", refresh: "r", url: server.url.href })
      const client = { client_id: "registered", issuer: server.url.origin }
      const store = memoryCredentials([
        new Credential.Info({ ...previous, value: { ...previous.value, metadata: { client } } }),
      ])
      const { url } = await Effect.runPromise(Effect.scoped(start(server, undefined, store))).finally(() =>
        server.stop(true),
      )
      expect(url.searchParams.get("client_id")).toBe("registered")
      expect(registrations).toHaveLength(0)
    })

    // #2000:Supabase 不再认得 12-05 注册的客户端 —— 授权页回 422 JSON、不跳转,浏览器永远等着。
    const supabaseLike = (known: (clientID: string | null) => boolean) => {
      let issued = 0
      const registrations: unknown[] = []
      const authorizeRequests: string[] = []
      const server = Bun.serve({
        port: 0,
        async fetch(request) {
          const url = new URL(request.url)
          if (url.pathname === "/.well-known/oauth-authorization-server")
            return Response.json({ issuer: url.origin, authorization_endpoint: `${url.origin}/authorize`, token_endpoint: `${url.origin}/token`, registration_endpoint: `${url.origin}/register`, response_types_supported: ["code"] })
          if (request.method === "POST" && url.pathname === "/register") {
            const body = (await request.json()) as { redirect_uris: string[] }
            registrations.push(body)
            return Response.json({ client_id: `fresh-${++issued}`, redirect_uris: body.redirect_uris })
          }
          if (url.pathname === "/authorize") {
            authorizeRequests.push(url.searchParams.get("client_id") ?? "")
            return known(url.searchParams.get("client_id")) ? new Response(null, { status: 302, headers: { location: `${url.origin}/login` } }) : Response.json({ message: "Unrecognized client_id" }, { status: 422 })
          }
          if (request.method === "POST" && url.pathname === "/token") return Response.json({ message: "Unrecognized client_id" }, { status: 422 })
          return new Response(null, { status: 404 })
        },
      })
      return { server, registrations, authorizeRequests }
    }

    test("a stored client the provider no longer recognizes is forgotten and registered again once, before the browser opens", async () => {
      const { server, registrations, authorizeRequests } = supabaseLike((id) => id !== "dead")
      const previous = credential({ access: "a", refresh: "r", url: server.url.href })
      const store = memoryCredentials([new Credential.Info({ ...previous, value: { ...previous.value, metadata: { client: { client_id: "dead", issuer: server.url.origin } } } })])
      const { url } = await Effect.runPromise(Effect.scoped(start(server, undefined, store))).finally(() => server.stop(true))
      expect(url.searchParams.get("client_id")).toBe("fresh-1")
      expect(registrations).toHaveLength(1)
      expect(authorizeRequests).toEqual(["dead", "fresh-1"])
      // The stored row is replaced only when the new sign-in succeeds; until then it stays as it was.
      const row = store.rows.get(Credential.ID.make("cred_test"))?.value
      expect(row?.type === "oauth" && (row.metadata?.client as { client_id?: string } | undefined)?.client_id).toBe("dead")
    })

    test("a reused client whose loopback port is taken registers a fresh client for this attempt and keeps the stored one until it succeeds", async () => {
      const taken = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response(null) })
      const { server, registrations } = supabaseLike(() => true)
      const previous = credential({ access: "a", refresh: "r", url: server.url.href })
      const client = { client_id: "kept", issuer: server.url.origin, redirect_uris: [`http://127.0.0.1:${taken.port}/callback`] }
      const store = memoryCredentials([new Credential.Info({ ...previous, value: { ...previous.value, metadata: { client } } })])
      const { url } = await Effect.runPromise(Effect.scoped(start(server, undefined, store))).finally(() => {
        server.stop(true)
        taken.stop(true)
      })
      expect(url.searchParams.get("client_id")).toBe("fresh-1")
      expect(url.searchParams.get("redirect_uri")).not.toBe(`http://127.0.0.1:${taken.port}/callback`)
      expect(registrations).toHaveLength(1)
      // The user may still cancel: the old refresh token must keep its client.
      const row = store.rows.get(Credential.ID.make("cred_test"))?.value
      expect(row?.type === "oauth" && [(row.metadata?.client as { client_id?: string } | undefined)?.client_id, row.refresh]).toEqual(["kept", "r"])
    })

    test("a client still refused after registering again ends the sign-in at once with the concrete reason", async () => {
      const { server, registrations } = supabaseLike(() => false)
      const exit = await Effect.runPromise(Effect.scoped(start(server)).pipe(Effect.exit)).finally(() => server.stop(true))
      const error = Exit.isFailure(exit) ? Cause.squash(exit.cause) : undefined
      expect(parseFailureCode(error instanceof Error ? error.message : "")?.code).toBe("unrecognized_client_id")
      expect(registrations).toHaveLength(1)
    })

    test("a reused client listens on the loopback port it registered, so its redirect URI still matches", async () => {
      const probe = Bun.serve({ port: 0, fetch: () => new Response(null) })
      const free = probe.port
      probe.stop(true)
      const { server, registrations } = supabaseLike(() => true)
      const previous = credential({ access: "a", refresh: "r", url: server.url.href })
      const client = { client_id: "kept", issuer: server.url.origin, redirect_uris: [`http://127.0.0.1:${free}/callback`] }
      const store = memoryCredentials([new Credential.Info({ ...previous, value: { ...previous.value, metadata: { client } } })])
      const { url } = await Effect.runPromise(Effect.scoped(start(server, undefined, store))).finally(() => server.stop(true))
      expect(url.searchParams.get("client_id")).toBe("kept")
      expect(url.searchParams.get("redirect_uri")).toBe(`http://127.0.0.1:${free}/callback`)
      expect(registrations).toHaveLength(0)
    })

    test("a refresh the provider answers with a non-standard unrecognized client body drops the stored registration", async () => {
      const { server } = supabaseLike(() => true)
      const previous = credential({ access: "expired", refresh: "r", url: server.url.href })
      const store = memoryCredentials([new Credential.Info({ ...previous, value: { ...previous.value, metadata: { client: { client_id: "dead", issuer: server.url.origin } } } })])
      const oauthProvider = await connectProvider(remote(server.url.href), store)
      // The transport hands the SDK the same host fetch a connection uses (client.ts: McpOAuth.loggedFetch).
      const fetchFn = await Effect.runPromise(McpOAuth.loggedFetch({ server: "test" }))
      await auth(oauthProvider, { serverUrl: server.url.href, fetchFn }).catch(() => undefined).finally(() => server.stop(true))
      expect(store.rows.size).toBe(0)
    })

    test("registers dynamically when a custom redirect_uri is configured", async () => {
      const { server, registrations } = authorizationServer(cimd)
      const { url } = await Effect.runPromise(
        Effect.scoped(start(server, { redirect_uri: "http://127.0.0.1:0/custom" })),
      ).finally(() => server.stop(true))
      expect(url.searchParams.get("client_id")).toBe("registered")
      expect(registrations).toHaveLength(1)
    })
  })

  test("successful reauthorization revokes the previous tokens after the exchange", async () => {
    const { server, revocations } = authorizationServer({})
    const store = memoryCredentials([credential({ access: "old-access", refresh: "old-refresh", url: server.url.href })])
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const { authorization, url } = yield* start(server, { client_id: "client" }, store)
      expect(revocations).toHaveLength(0)
      const redirect = new URL(url.searchParams.get("redirect_uri")!)
      redirect.searchParams.set("code", "accepted")
      redirect.searchParams.set("state", url.searchParams.get("state")!)
      yield* Effect.promise(() => fetch(redirect))
      return yield* authorization.callback
    }))).finally(() => server.stop(true))
    expect(result.access).toBe("access")
    expect(revocations.map((body) => Object.fromEntries(body))).toEqual([
      { token: "old-refresh", token_type_hint: "refresh_token", client_id: "client" },
      { token: "old-access", token_type_hint: "access_token", client_id: "client" },
    ])
  })

  test.each(["client_secret_basic", "client_secret_post", "none"] as const)("revocation uses the advertised %s client authentication", async (method) => {
    const { server, revocations } = authorizationServer({ revocation_endpoint_auth_methods_supported: [method] })
    const headers: Headers[] = []
    const send: typeof fetch = Object.assign((input: string | URL | Request, init?: RequestInit) => {
      if (new URL(String(input)).pathname === "/revoke") headers.push(new Headers(init?.headers))
      return fetch(input, init)
    }, { preconnect: fetch.preconnect })
    await Effect.runPromise(McpOAuth.revoke({
      name: "test", config: new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", ...(method === "none" ? {} : { client_secret: "s+e:cret" }) } }),
      credential: credential({ access: "access-only", refresh: "", url: server.url.href }).value as Credential.OAuth,
    }).pipe(Effect.provideService(FetchHttpClient.Fetch, send))).finally(() => server.stop(true))
    expect(revocations).toHaveLength(1)
    expect(revocations[0]?.get("token_type_hint")).toBe("access_token")
    expect(headers[0]?.get("authorization")).toBe(method === "client_secret_basic" ? `Basic ${Buffer.from("client:s%2Be%3Acret").toString("base64")}` : null)
    expect(revocations[0]?.get("client_secret")).toBe(method === "client_secret_post" ? "s+e:cret" : null)
  })

  test.each(["unadvertised", "unreachable"] as const)("an %s revocation endpoint does not fail logout", async (mode) => {
    const { server, revocations } = authorizationServer({ revocation_endpoint: mode === "unreachable" ? "http://127.0.0.1:1/revoke" : undefined })
    const exit = await Effect.runPromise(McpOAuth.revoke({ name: "test", config: remote(server.url.href), credential: credential({ access: "a", refresh: "r", url: server.url.href }).value as Credential.OAuth }).pipe(Effect.exit))
      .finally(() => server.stop(true))
    expect(Exit.isSuccess(exit)).toBe(true)
    expect(revocations).toHaveLength(0)
  })

  test("revocation rejects a 307 without forwarding tokens or the client secret", async () => {
    const leaked: string[] = []
    const target = Bun.serve({ port: 0, async fetch(request) {
      leaked.push(await request.text())
      return new Response(null, { status: 200 })
    } })
    const redirect = Bun.serve({ port: 0, fetch: () => new Response(null, { status: 307, headers: { location: `${target.url.origin}/stolen` } }) })
    const { server } = authorizationServer({ revocation_endpoint: `${redirect.url.origin}/revoke` })
    try {
      await Effect.runPromise(McpOAuth.revoke({ name: "test", config: new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", client_secret: "secret" } }), credential: credential({ access: "a", refresh: "r", url: server.url.href }).value as Credential.OAuth }))
      expect(leaked).toEqual([])
    } finally {
      server.stop(true)
      redirect.stop(true)
      target.stop(true)
    }
  })

  test("revocation rejects a remote authorization server directing tokens to loopback HTTP", async () => {
    const { server, revocations } = authorizationServer({ issuer: "https://auth.example" })
    try {
      await Effect.runPromise(McpOAuth.revoke({ name: "test", config: new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", auth_server_metadata_url: `${server.url.origin}/.well-known/oauth-authorization-server` } }), credential: credential({ access: "a", refresh: "r", url: server.url.href }).value as Credential.OAuth }))
      expect(revocations).toEqual([])
    } finally {
      server.stop(true)
    }
  })

  test("revocation retains the raw OIDC endpoint and its client authentication methods", async () => {
    const { server, revocations } = authorizationServer({})
    // Derive from the live AS fixture above and add the OIDC-required metadata fields.
    const metadata = OAuthMetadataSchema.parse(await (await fetch(`${server.url.origin}/.well-known/oauth-authorization-server`)).json())
    const send: typeof fetch = Object.assign((input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(String(input))
      if (url.pathname === "/.well-known/oauth-authorization-server") return Promise.resolve(new Response(null, { status: 404 }))
      if (url.pathname === "/.well-known/openid-configuration") return Promise.resolve(Response.json({ ...metadata, jwks_uri: `${server.url.origin}/jwks`, subject_types_supported: ["public"], id_token_signing_alg_values_supported: ["RS256"], revocation_endpoint_auth_methods_supported: ["client_secret_post"] }))
      return fetch(input, init)
    }, { preconnect: fetch.preconnect })
    try {
      await Effect.runPromise(McpOAuth.revoke({ name: "test", config: new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", client_secret: "secret" } }), credential: Credential.OAuth.make({ type: "oauth", methodID, access: "a", refresh: "", expires: 0, metadata: { issuer: server.url.origin } }) }).pipe(Effect.provideService(FetchHttpClient.Fetch, send)))
      expect(revocations.map(body => Object.fromEntries(body))).toEqual([{ token: "a", token_type_hint: "access_token", client_id: "client", client_secret: "secret" }])
    } finally {
      server.stop(true)
    }
  })

  test.each(["client_secret_basic", "client_secret_post"] as const)("revocation omits a missing secret for %s", async (method) => {
    const { server, revocations } = authorizationServer({ revocation_endpoint_auth_methods_supported: [method] })
    try {
      await Effect.runPromise(McpOAuth.revoke({ name: "test", config: remote(server.url.href), credential: Credential.OAuth.make({ type: "oauth", methodID, access: "a", refresh: "", expires: 0, metadata: { client: { client_id: "client", token_endpoint_auth_method: method } } }) }))
      expect(revocations).toEqual([])
    } finally {
      server.stop(true)
    }
  })

  test("replacement login revokes the latest rotated credential and removes its row", async () => {
    const { server, revocations } = authorizationServer({})
    const old = credential({ access: "old", refresh: "old-refresh", url: server.url.href })
    const store = memoryCredentials([old])
    try {
      await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
        const { authorization, url } = yield* start(server, { client_id: "client" }, store)
        yield* store.service.update(old.id, { value: { ...old.value, access: "rotated", refresh: "rotated-refresh" } as Credential.OAuth })
        const redirect = new URL(url.searchParams.get("redirect_uri")!)
        redirect.searchParams.set("code", "accepted")
        redirect.searchParams.set("state", url.searchParams.get("state")!)
        yield* Effect.promise(() => fetch(redirect))
        yield* authorization.callback
      })))
      expect(revocations.map(body => body.get("token"))).toEqual(["rotated-refresh", "rotated"])
      expect(store.rows.has(old.id)).toBe(false)
    } finally {
      server.stop(true)
    }
  })

  test("revocation discovers the stored issuer when the resource publishes no metadata", async () => {
    const { server, revocations } = authorizationServer({})
    await Effect.runPromise(McpOAuth.revoke({
      name: "test", config: remote(authServer.url.href),
      credential: Credential.OAuth.make({ type: "oauth", methodID, access: "a", refresh: "r", expires: 0, metadata: { issuer: server.url.origin } }),
    })).finally(() => server.stop(true))
    expect(revocations).toHaveLength(2)
  })
})
