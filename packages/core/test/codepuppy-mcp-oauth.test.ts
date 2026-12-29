// north-star:codepuppy-owned
// Code Puppy's rules for signing in to an MCP server, on OpenCode 2.6.7: coded, leak-free failures (#1994), a client the
// provider no longer knows is registered again (#2000), and RFC 7009 revocation (I-01). Upstream's own OAuth contract is
// test/mcp/oauth.test.ts.
import { afterAll, describe, expect, test } from "bun:test"
import { OAuthMetadataSchema } from "@modelcontextprotocol/core"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import { Credential } from "@opencode/core/credential"
import { Integration } from "@opencode/core/integration"
import { McpOAuth } from "@opencode/core/mcp/oauth"
import { McpTarget } from "@opencode/core/mcp/target"
import { Cause, Effect, Exit, Result } from "effect"
import { FetchHttpClient } from "effect/http"
import { parseFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { hostedEngine } from "./fixture/codepuppy-bootstrap"

hostedEngine()

const authServer = Bun.serve({ port: 0, fetch: () => new Response(null, { status: 404 }) })
afterAll(() => authServer.stop(true))

const integrationID = Integration.ID.make("mcp_test")
const methodID = Integration.MethodID.make("oauth")

const target = (config: typeof ConfigMCP.Remote.Type) => Result.getOrThrow(McpTarget.remote("test", config))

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
    refresh: (id, input) =>
      Effect.gen(function* () {
        const row = rows.get(id)
        if (row?.value.type !== "oauth" || !input.stale(row.value, Date.now())) return row?.value.type === "oauth" ? row.value : undefined
        const value = yield* input.refresh(row.value)
        rows.set(id, new Credential.Info({ ...row, value }))
        return value
      }),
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
    McpOAuth.connectProvider({ server: "test", target: target(config), credential: Array.from(store.rows.values()).at(-1) }).pipe(
      Effect.provideService(Credential.Service, store.service),
    ),
  )

// Serves authorization server metadata with the given capabilities and records DCR + token requests.
/** `refused` are the tokens it does not take back. */
const authorizationServer = (metadata: Record<string, unknown>, refused: ReadonlyArray<string> = []) => {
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
        const revocation = new URLSearchParams(await request.text())
        revocations.push(revocation)
        return new Response(null, { status: refused.includes(revocation.get("token") ?? "") ? 503 : 200 })
      }
      return new Response(null, { status: 404 })
    },
  })
  return { server, registrations, tokenRequests, revocations }
}

const start = (
  server: ReturnType<typeof Bun.serve>,
  oauth?: ConfigMCP.OAuth,
  store: ReturnType<typeof memoryCredentials> = memoryCredentials([]),
  anew = false,
  tookBack?: (confirmed: boolean) => void,
) =>
  Effect.gen(function* () {
    const authorization = yield* McpOAuth.authorize({
      name: "test",
      target: target(new ConfigMCP.Remote({ type: "remote", url: server.url.href, ...(oauth ? { oauth } : {}) })),
      integrationID,
      methodID,
      anew,
      ...(tookBack ? { tookBack } : {}),
    })
    return { authorization, url: new URL(authorization.url) }
  }).pipe(Effect.provideService(Credential.Service, store.service))

describe("Code Puppy MCP OAuth", () => {
  test("dynamic registration names Code Puppy and claims no upstream logo", async () => {
    const { server, registrations } = authorizationServer({})
    await Effect.runPromise(Effect.scoped(start(server))).finally(() => server.stop(true))
    expect(registrations).toHaveLength(1)
    expect(registrations[0]).toMatchObject({ client_name: "Code Puppy", client_uri: "https://codepuppy.cn" })
    expect(registrations[0]).not.toHaveProperty("logo_uri")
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

  const freePort = () => {
    const probe = Bun.serve({ port: 0, fetch: () => new Response(null) })
    const { port } = probe
    probe.stop(true)
    return port
  }

  // The browser comes back from the page of a sign-in.
  const comesBack = (page: URL, answer: Record<string, string>) => {
    const back = new URL(page.searchParams.get("redirect_uri")!)
    for (const [name, value] of Object.entries({ ...answer, state: page.searchParams.get("state")! })) back.searchParams.set(name, value)
    return Effect.promise(() => fetch(back))
  }

  // alpha-work#366: the next sign-in listens on the port of the one the user cancelled, whose page is still open.
  test.each([
    ["a code", { code: "of-the-cancelled-one" }],
    ["a denial", { error: "access_denied", error_description: "user said no" }],
  ])("a page of a cancelled sign-in that comes back with %s ends nothing of the next one, whose own page counts once", async (_, answer) => {
    const { server, tokenRequests } = authorizationServer({})
    await Effect.runPromise(
      Effect.gen(function* () {
        const oauth = { client_id: "client", callback_port: freePort() }
        const cancelled = yield* Effect.scoped(start(server, oauth))
        yield* Effect.scoped(
          Effect.gen(function* () {
            const { authorization, url } = yield* start(server, oauth)
            expect(url.searchParams.get("redirect_uri")).toBe(cancelled.url.searchParams.get("redirect_uri"))
            const late = yield* comesBack(cancelled.url, answer)
            expect(late.status).toBe(400)
            const page = yield* Effect.promise(() => late.text())
            expect(page).toContain("This URL belongs to a different sign-in")
            expect(page).not.toContain("user said no")
            expect((yield* comesBack(url, { code: "accepted" })).status).toBe(200)
            expect((yield* authorization.callback).access).toBe("access")
            expect((yield* comesBack(url, { code: "once-more" })).status).toBe(409)
          }),
        )
      }),
    ).finally(() => server.stop(true))
    expect(tokenRequests.map((body) => body.get("code"))).toEqual(["accepted"])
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

  // alpha-work#366: a service that knows the client may let the same account in without a question.
  test("a change of account registers a fresh client: given up it leaves the sign-in there is in use, complete it takes its place", async () => {
    const { server, registrations, revocations } = authorizationServer({})
    const free = freePort()
    const client = { client_id: "kept", issuer: server.url.origin, redirect_uris: ["127.0.0.1", "localhost"].map((host) => `http://${host}:${free}/callback`) }
    const { value, ...row } = credential({ access: "old", refresh: "old-refresh", expires: Date.now() + 3_600_000, url: server.url.href })
    const signedIn = new Credential.Info({ ...row, value: { ...value, metadata: { ...value.metadata, client } } })
    const store = memoryCredentials([signedIn])
    try {
      const { url } = await Effect.runPromise(Effect.scoped(start(server, undefined, store, true)))
      expect([url.searchParams.get("client_id"), registrations.length]).toEqual(["registered", 1])
      expect([Array.from(store.rows.values()), revocations]).toEqual([[signedIn], []])
      const provider = await connectProvider(new ConfigMCP.Remote({ type: "remote", url: server.url.href }), store)
      expect(await provider.token()).toBe("old")

      const next = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
        const { authorization, url } = yield* start(server, undefined, store, true)
        yield* comesBack(url, { code: "of-another-account" })
        return yield* authorization.callback
      })))
      expect([next.access, (next.metadata?.client as { client_id?: string } | undefined)?.client_id]).toEqual(["access", "registered"])
      expect(store.rows.size).toBe(0)
      expect(revocations.map((body) => [body.get("token"), body.get("client_id")])).toEqual([["old-refresh", "kept"], ["old", "kept"]])
    } finally {
      server.stop(true)
    }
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
    const client = { client_id: "kept", issuer: server.url.origin, redirect_uris: ["127.0.0.1", "localhost"].map((host) => `http://${host}:${free}/callback`) } // both, as 2.6.7 registers them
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
    const provider = await connectProvider(remote(server.url.href), store)
    await provider.token()
    // What the transport does with the MCP server's 401.
    await expect(provider.onUnauthorized?.({ response: new Response(null, { status: 401 }), serverUrl: server.url, fetchFn: fetch })).rejects.toThrow()
    server.stop(true)
    expect(store.rows.size).toBe(0)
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

  // alpha-work#366: the user is told of a key the service may still take, as after an explicit sign-out.
  test.each([
    ["nothing", undefined, [], true],
    ["a sign-in the service takes back", "old-refresh", [], true],
    ["a sign-in the service keeps", "old-refresh", ["old-refresh"], false],
  ] as const)("a completed login that replaces %s says whether that was confirmed, and one given up says nothing", async (_, refresh, refused, confirmed) => {
    const { server } = authorizationServer({}, refused)
    const store = memoryCredentials(refresh ? [credential({ access: "old-access", refresh, url: server.url.href })] : [])
    const told: boolean[] = []
    const begin = () => start(server, { client_id: "client" }, store, true, (value) => void told.push(value))
    try {
      await Effect.runPromise(Effect.scoped(begin()))
      expect(told).toEqual([])
      await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
        const { authorization, url } = yield* begin()
        yield* comesBack(url, { code: "accepted" })
        return yield* authorization.callback
      })))
      expect(told).toEqual([confirmed])
      expect(store.rows.size).toBe(0)
    } finally {
      server.stop(true)
    }
  })

  test.each(["client_secret_basic", "client_secret_post", "none"] as const)("revocation uses the advertised %s client authentication", async (method) => {
    const { server, revocations } = authorizationServer({ revocation_endpoint_auth_methods_supported: [method] })
    const headers: Headers[] = []
    const send: typeof fetch = Object.assign((input: string | URL | Request, init?: RequestInit) => {
      if (new URL(String(input)).pathname === "/revoke") headers.push(new Headers(init?.headers))
      return fetch(input, init)
    }, { preconnect: fetch.preconnect })
    const confirmed = await Effect.runPromise(McpOAuth.revoke({
      name: "test", target: target(new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", ...(method === "none" ? {} : { client_secret: "s+e:cret" }) } })),
      credential: credential({ access: "access-only", refresh: "", url: server.url.href }).value as Credential.OAuth,
    }).pipe(Effect.provideService(FetchHttpClient.Fetch, send))).finally(() => server.stop(true))
    expect(confirmed).toBe(true)
    expect(revocations).toHaveLength(1)
    expect(revocations[0]?.get("token_type_hint")).toBe("access_token")
    expect(headers[0]?.get("authorization")).toBe(method === "client_secret_basic" ? `Basic ${Buffer.from("client:s%2Be%3Acret").toString("base64")}` : null)
    expect(revocations[0]?.get("client_secret")).toBe(method === "client_secret_post" ? "s+e:cret" : null)
  })

  // Everything there is counts: one key the service keeps is still the user's access there.
  test.each([[[], true], [["r"], false], [["a"], false], [["a", "r"], false]] as const)("a service that refuses to take back %j has confirmed: %p", async (refused, confirmed) => {
    const { server, revocations } = authorizationServer({}, refused)
    const answer = await Effect.runPromise(McpOAuth.revoke({ name: "test", target: target(remote(server.url.href)), credential: credential({ access: "a", refresh: "r", url: server.url.href }).value as Credential.OAuth }))
      .finally(() => server.stop(true))
    expect(answer).toBe(confirmed)
    expect(revocations.map((body) => body.get("token"))).toEqual(["r", "a"])
  })

  test.each(["unadvertised", "unreachable"] as const)("an %s revocation endpoint does not fail logout and confirms nothing", async (mode) => {
    const { server, revocations } = authorizationServer({ revocation_endpoint: mode === "unreachable" ? "http://127.0.0.1:1/revoke" : undefined })
    const exit = await Effect.runPromise(McpOAuth.revoke({ name: "test", target: target(remote(server.url.href)), credential: credential({ access: "a", refresh: "r", url: server.url.href }).value as Credential.OAuth }).pipe(Effect.exit))
      .finally(() => server.stop(true))
    expect(exit).toEqual(Exit.succeed(false))
    expect(revocations).toHaveLength(0)
  })

  test("revocation rejects a 307 without forwarding tokens or the client secret", async () => {
    const leaked: string[] = []
    const elsewhere = Bun.serve({ port: 0, async fetch(request) {
      leaked.push(await request.text())
      return new Response(null, { status: 200 })
    } })
    const redirect = Bun.serve({ port: 0, fetch: () => new Response(null, { status: 307, headers: { location: `${elsewhere.url.origin}/stolen` } }) })
    const { server } = authorizationServer({ revocation_endpoint: `${redirect.url.origin}/revoke` })
    try {
      await Effect.runPromise(McpOAuth.revoke({ name: "test", target: target(new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", client_secret: "secret" } })), credential: credential({ access: "a", refresh: "r", url: server.url.href }).value as Credential.OAuth }))
      expect(leaked).toEqual([])
    } finally {
      server.stop(true)
      redirect.stop(true)
      elsewhere.stop(true)
    }
  })

  test("revocation rejects a remote authorization server directing tokens to loopback HTTP", async () => {
    const { server, revocations } = authorizationServer({ issuer: "https://auth.example" })
    try {
      await Effect.runPromise(McpOAuth.revoke({ name: "test", target: target(new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", auth_server_metadata_url: `${server.url.origin}/.well-known/oauth-authorization-server` } })), credential: credential({ access: "a", refresh: "r", url: server.url.href }).value as Credential.OAuth }))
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
      await Effect.runPromise(McpOAuth.revoke({ name: "test", target: target(new ConfigMCP.Remote({ type: "remote", url: server.url.href, oauth: { client_id: "client", client_secret: "secret" } })), credential: Credential.OAuth.make({ type: "oauth", methodID, access: "a", refresh: "", expires: 0, metadata: { issuer: server.url.origin } }) }).pipe(Effect.provideService(FetchHttpClient.Fetch, send)))
      expect(revocations.map(body => Object.fromEntries(body))).toEqual([{ token: "a", token_type_hint: "access_token", client_id: "client", client_secret: "secret" }])
    } finally {
      server.stop(true)
    }
  })

  test.each(["client_secret_basic", "client_secret_post"] as const)("revocation omits a missing secret for %s", async (method) => {
    const { server, revocations } = authorizationServer({ revocation_endpoint_auth_methods_supported: [method] })
    try {
      await Effect.runPromise(McpOAuth.revoke({ name: "test", target: target(remote(server.url.href)), credential: Credential.OAuth.make({ type: "oauth", methodID, access: "a", refresh: "", expires: 0, metadata: { client: { client_id: "client", token_endpoint_auth_method: method } } }) }))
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
      name: "test", target: target(remote(authServer.url.href)),
      credential: Credential.OAuth.make({ type: "oauth", methodID, access: "a", refresh: "r", expires: 0, metadata: { issuer: server.url.origin } }),
    })).finally(() => server.stop(true))
    expect(revocations).toHaveLength(2)
  })
})
