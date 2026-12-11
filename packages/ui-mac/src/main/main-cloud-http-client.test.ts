// #1895 H1–H7:MainCloudHttpClient 的判据。全部从假 fetch 观察真实发出的请求(URL、authorization、
// x-request-id、次数),不断言内部调用。
import { describe, expect, test } from "bun:test"
import { ContractIncompatibleError, isContractIncompatibleError, type RoutePurpose } from "@codepuppy/contracts-consumer"
import type { RenewalResult } from "./codepuppy-auth"
import { CLOUD_MAX_ATTEMPTS, createMainCloudHttpClient, type MainCloudHttpDeps } from "./main-cloud-http-client"

type Sent = { url: string; method: string; authorization: string | null; requestId: string | null }

function harness(over: Partial<MainCloudHttpDeps> & { respond?: (sent: Sent, n: number) => Response | Promise<Response> } = {}) {
  const sent: Sent[] = []
  const warnings: string[] = []
  const reported: unknown[] = []
  let refreshes = 0
  const state = { token: "tok.old", epoch: 1 }
  const respond = over.respond ?? (() => new Response("{}"))
  const client = createMainCloudHttpClient({
    fetch: (async (input: string | URL | Request, init?: RequestInit) => {
      const headers = new Headers(init?.headers)
      const record = {
        url: String(input),
        method: init?.method ?? "GET",
        authorization: headers.get("authorization"),
        requestId: headers.get("x-request-id"),
      }
      sent.push(record)
      return respond(record, sent.length)
    }) as typeof fetch,
    accessToken: (purpose: RoutePurpose) => (state.token ? `${state.token}.${purpose}` : undefined),
    archiveToken: () => (state.token ? `${state.token}.archive` : undefined),
    refreshTokens: async (): Promise<RenewalResult> => {
      refreshes++
      await Promise.resolve()
      state.token = "tok.new"
      return { outcome: "refreshed", generation: refreshes }
    },
    authIdentityEpoch: () => state.epoch,
    isContractIncompatibleError,
    reportContractFailure: (error) => reported.push(error),
    warn: (message) => warnings.push(message),
    sleep: async () => {},
    ...over,
  })
  return { client, sent, warnings, reported, state, refreshes: () => refreshes }
}

const json = (text: string) => JSON.parse(text) as Record<string, unknown>
const PLATFORM = { tokenDomain: "platform_access", purpose: "account.read" } as const

describe("H1 bearer, purpose and token domain", () => {
  test("each domain sends its own credential, and every request carries x-request-id", async () => {
    const h = harness()
    await h.client.send(PLATFORM, "https://account.test/v1/account/summary")
    await h.client.send({ tokenDomain: "platform_access", purpose: "cloud.dispatch" }, "https://cloud.test/v1/cloud/jobs", { method: "POST" })
    await h.client.send({ tokenDomain: "archive_access" }, "https://web.test/api/archive")
    expect(h.sent.map((s) => s.authorization)).toEqual([
      "Bearer tok.old.account.read",
      "Bearer tok.old.cloud.dispatch",
      "Bearer tok.old.archive",
    ])
    expect(h.sent.every((s) => /^[0-9a-f-]{36}$/.test(s.requestId ?? ""))).toBe(true)
    expect(new Set(h.sent.map((s) => s.requestId)).size).toBe(3)
  })

  test("none carries no authorization, even when the caller wrote one", async () => {
    const h = harness()
    await h.client.send({ tokenDomain: "none" }, "https://platform.test/v1/byok-catalog", { headers: { authorization: "Bearer leaked" } })
    expect(h.sent[0]!.authorization).toBeNull()
    expect(h.sent[0]!.requestId).not.toBeNull()
  })

  test("the caller's authorization never overrides the domain's bearer", async () => {
    const h = harness()
    await h.client.send(PLATFORM, "https://account.test/x", { headers: { authorization: "Bearer someone-else" } })
    expect(h.sent[0]!.authorization).toBe("Bearer tok.old.account.read")
  })

  test("a pinned token is sent verbatim; a missing token is not-authenticated and sends nothing", async () => {
    const h = harness()
    await h.client.send({ ...PLATFORM, token: "tok.pinned" }, "https://account.test/x")
    expect(h.sent[0]!.authorization).toBe("Bearer tok.pinned")
    h.state.token = ""
    expect(await h.client.request(PLATFORM, "https://account.test/x", {}, json)).toEqual({ error: "not-authenticated" })
    expect(h.sent).toHaveLength(1)
  })

  test("optional auth without a token still sends, with no authorization", async () => {
    const h = harness()
    h.state.token = ""
    const res = await h.client.send({ tokenDomain: "platform_access", purpose: "model.invoke", optional: true }, "https://platform.test/v1/models")
    expect(res.status).toBe(200)
    expect(h.sent[0]!.authorization).toBeNull()
  })
})

describe("H2 single-flight 401", () => {
  test("N concurrent 401s refresh once and each request is resent exactly once", async () => {
    const h = harness({
      respond: (s) => (s.authorization?.includes("tok.old") ? new Response("", { status: 401 }) : new Response('{"ok":true}')),
    })
    const results = await Promise.all(Array.from({ length: 5 }, () => h.client.request(PLATFORM, "https://account.test/x", {}, json)))
    expect(results).toEqual(Array.from({ length: 5 }, () => ({ ok: true })))
    expect(h.refreshes()).toBe(1)
    expect(h.sent).toHaveLength(10)
    // the resend keeps the request id of the logical request
    const ids = h.sent.map((s) => s.requestId)
    expect(new Set(ids).size).toBe(5)
  })

  test("a 401 that lands after another request already rotated the token resends without refreshing again", async () => {
    let release!: () => void
    const gate = new Promise<void>((resolve) => (release = resolve))
    const h = harness({
      respond: async (s, n) => {
        if (n === 2) await gate // the slow request's first 401 arrives after the fast one's refresh finished
        return s.authorization?.includes("tok.old") ? new Response("", { status: 401 }) : new Response('{"ok":true}')
      },
    })
    const fast = h.client.request(PLATFORM, "https://account.test/fast", {}, json)
    const slow = h.client.request(PLATFORM, "https://account.test/slow", {}, json)
    expect(await fast).toEqual({ ok: true })
    release()
    expect(await slow).toEqual({ ok: true })
    expect(h.refreshes()).toBe(1)
  })

  test("still 401 after a refresh ends as unauthorized, and the key stays locked until the identity changes", async () => {
    const h = harness({ respond: () => new Response("", { status: 401 }) })
    expect(await h.client.request(PLATFORM, "https://account.test/x", {}, json)).toEqual({ error: "unauthorized" })
    expect(h.sent).toHaveLength(2)
    expect(h.refreshes()).toBe(1)
    // locked: a later 401 does not drive another refresh
    expect(await h.client.request(PLATFORM, "https://account.test/x", {}, json)).toEqual({ error: "unauthorized" })
    expect(h.refreshes()).toBe(1)
    expect(h.sent).toHaveLength(3)
    // a new identity unlocks it
    h.state.epoch = 2
    h.state.token = "tok.old"
    await h.client.request(PLATFORM, "https://account.test/x", {}, json)
    expect(h.refreshes()).toBe(2)
  })

  test("a refresh that is not 'refreshed' hands back the 401 without resending", async () => {
    const h = harness({
      respond: () => new Response("", { status: 401 }),
      refreshTokens: async () => ({ outcome: "transient-failure", generation: 0 }),
    })
    expect(await h.client.request(PLATFORM, "https://account.test/x", {}, json)).toEqual({ error: "unauthorized" })
    expect(h.sent).toHaveLength(1)
  })

  test("a pinned token is never refreshed or resent", async () => {
    const h = harness({ respond: () => new Response("", { status: 401 }) })
    expect(await h.client.request({ ...PLATFORM, token: "tok.pinned" }, "https://account.test/x", {}, json)).toEqual({ error: "unauthorized" })
    expect(h.refreshes()).toBe(0)
    expect(h.sent).toHaveLength(1)
  })
})

describe("H3 identity epoch (#601)", () => {
  test("an identity change during the refresh ends the request as not-authenticated, never resent as the new identity", async () => {
    const h = harness({ respond: () => new Response("", { status: 401 }) })
    const result = h.client.request(PLATFORM, "https://account.test/x", {}, json)
    // the refresh runs while the user signs out and signs in as someone else
    h.state.epoch = 2
    expect(await result).toEqual({ error: "not-authenticated" })
    expect(h.sent).toHaveLength(1)
    expect(h.sent.some((s) => s.authorization?.includes("tok.new"))).toBe(false)
  })

  // R1 审计 Major 1:有界重试的退避期间换了账号。重发就此停下,任何身份的令牌都不再发出。
  test("an identity change during a retry backoff ends the request as not-authenticated; nothing more is sent", async () => {
    let onBackoff = () => {}
    const h = harness({ respond: () => new Response("", { status: 503 }), sleep: async () => onBackoff() })
    onBackoff = () => {
      h.state.epoch = 2
      h.state.token = "tok.b"
    }
    const archive = h.client.send({ tokenDomain: "archive_access" }, "https://web.test/api/chat-archive/turns", {
      method: "POST",
      idempotent: true,
    })
    await expect(archive).rejects.toMatchObject({ name: "CloudAuthError", code: "not-authenticated" })
    expect(h.sent).toHaveLength(1)
    expect(h.sent[0]?.authorization).toBe("Bearer tok.old.archive")

    h.state.epoch = 1
    h.state.token = "tok.old"
    const platform = await h.client.request(PLATFORM, "https://account.test/x", { idempotent: true }, json)
    expect(platform).toEqual({ error: "not-authenticated" })
    expect(h.sent).toHaveLength(2)
    expect(h.sent.some((s) => s.authorization?.includes("tok.b"))).toBe(false)
  })

  test("a request carrying no credential keeps its bounded retry across an identity change", async () => {
    let onBackoff = () => {}
    const h = harness({ respond: () => new Response("", { status: 503 }), sleep: async () => onBackoff() })
    onBackoff = () => {
      h.state.epoch += 1
    }
    expect((await h.client.send({ tokenDomain: "none" }, "https://catalog.test/c.json", { idempotent: true })).status).toBe(503)
    expect(h.sent).toHaveLength(CLOUD_MAX_ATTEMPTS)
  })

  test("a pinned archive token is sent as given and never swapped for the current account's token, nor refreshed", async () => {
    const h = harness({ respond: () => new Response("", { status: 401 }) })
    h.state.token = "tok.b" // the current account is already someone else
    const res = await h.client.send({ tokenDomain: "archive_access", token: "tok.a.archive", expectedEpoch: 1 }, "https://web.test/t", {})
    expect(res.status).toBe(401)
    expect(h.sent.map((s) => s.authorization)).toEqual(["Bearer tok.a.archive"])
    expect(h.refreshes()).toBe(0)
  })

  test.each(["archive_access", "platform_access", "none"] as const)("a %s send whose pinned identity epoch has passed sends nothing", async (tokenDomain) => {
    const h = harness()
    h.state.epoch = 2
    const send = h.client.send({ tokenDomain, purpose: "account.read", token: "tok.a.archive", expectedEpoch: 1 }, "https://web.test/t", {})
    await expect(send).rejects.toMatchObject({ name: "CloudAuthError", code: "not-authenticated" })
    expect(h.sent).toHaveLength(0)
  })
})

describe("H4 bounded retry", () => {
  const POST = { tokenDomain: "platform_access", purpose: "cloud.dispatch" } as const

  test("an idempotent request retries 502/503/504 to the cap and no further", async () => {
    const h = harness({ respond: () => new Response("", { status: 503 }) })
    const result = await h.client.request(POST, "https://cloud.test/jobs", { method: "POST", idempotent: true }, json)
    expect(result).toEqual({ error: "http-503", status: 503 })
    expect(h.sent).toHaveLength(CLOUD_MAX_ATTEMPTS)
    expect(CLOUD_MAX_ATTEMPTS).toBe(3)
  })

  test("a transient failure followed by success returns the success", async () => {
    const h = harness({ respond: (_s, n) => (n === 1 ? new Response("", { status: 502 }) : new Response('{"job":1}')) })
    expect(await h.client.request(POST, "https://cloud.test/jobs", { method: "POST", idempotent: true }, json)).toEqual({ job: 1 })
    expect(h.sent).toHaveLength(2)
  })

  test("connection failures are retried to the cap, then reported as network", async () => {
    const h = harness({
      respond: () => {
        throw Object.assign(new TypeError("fetch failed"), { cause: { code: "ECONNREFUSED" } })
      },
    })
    const result = await h.client.request(POST, "https://cloud.test/jobs", { method: "POST", idempotent: true }, json)
    expect((result as { error: string }).error).toBe("network")
    expect(h.sent).toHaveLength(3)
  })

  test("4xx is never retried, and a request not declared idempotent is sent once", async () => {
    const bad = harness({ respond: () => new Response("", { status: 400 }) })
    await bad.client.request(POST, "https://cloud.test/jobs", { method: "POST", idempotent: true }, json)
    expect(bad.sent).toHaveLength(1)
    const once = harness({ respond: () => new Response("", { status: 503 }) })
    await once.client.request(POST, "https://cloud.test/jobs", { method: "POST" }, json)
    expect(once.sent).toHaveLength(1)
  })
})

describe("H5 error code", () => {
  const codeOf = async (status: number, body: unknown) => {
    const h = harness({ respond: () => new Response(JSON.stringify(body), { status }) })
    return h.client.request(PLATFORM, "https://account.test/x", {}, json)
  }

  test("an ApiErrorV1 envelope yields its error.code", async () => {
    expect(
      await codeOf(402, { schema_version: 1, error: { code: "route_usage_stopped", message: "Billing is paused for this route." } }),
    ).toEqual({ error: "route_usage_stopped", status: 402 })
  })

  test("the legacy top-level code envelope still yields its code", async () => {
    expect(await codeOf(402, { code: "insufficient_balance" })).toEqual({ error: "insufficient_balance", status: 402 })
  })

  test("prose never becomes an error code; the status stands", async () => {
    expect(await codeOf(500, { error: "Something went wrong, please try again." })).toEqual({ error: "http-500", status: 500 })
  })

  test("401 is unauthorized, without a status", async () => {
    const h = harness({ respond: () => new Response("", { status: 401 }), refreshTokens: async () => ({ outcome: "invalid-grant", generation: 0 }) })
    expect(await h.client.request(PLATFORM, "https://account.test/x", {}, json)).toEqual({ error: "unauthorized" })
  })
})

describe("H6 contract failure", () => {
  test("a decode failure is reported to contract health and returned by name", async () => {
    const h = harness({ respond: () => new Response('{"schema_version":9}') })
    const failure = new ContractIncompatibleError({ surface: "account", expected_version: 1, received_version: 9, reason: "version" })
    const result = await h.client.request(PLATFORM, "https://account.test/x", {}, () => {
      throw failure
    })
    expect(result).toEqual({ error: "contract-incompatible" })
    expect(h.reported).toEqual([failure])
  })
})

describe("H7 logs carry no secret", () => {
  test("a failure logs only the network layer and code — no token, query or body", async () => {
    const h = harness({
      respond: (s) => {
        throw Object.assign(new TypeError(`fetch failed ${s.url} ${s.authorization}`), { cause: { code: "ECONNRESET" } })
      },
    })
    await h.client.request(PLATFORM, "https://account.test/v1/x?token=query-secret", { label: "codepuppy-account" }, json)
    expect(h.warnings).toHaveLength(1)
    const line = h.warnings[0]!
    expect(line).toMatch(/^codepuppy-account: fetch failed layer=\S+ code=\S+ cause=ECONNRESET$/)
    for (const secret of ["query-secret", "tok.old", "Bearer", "account.test", "?"]) expect(line).not.toContain(secret)
  })

  test("an HTTP refusal writes no log line carrying its body", async () => {
    const h = harness({ respond: () => new Response('{"error":"body-secret"}', { status: 500 }) })
    await h.client.request(PLATFORM, "https://account.test/x", {}, json)
    expect(h.warnings.join("\n")).not.toContain("body-secret")
  })
})
