import { expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { catalogFixture, catalogWithPackages, producerArchive } from "../../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { installDesktopPackageV1, readPackageAuthorizationV1, type PackageAdmissionDeps } from "./package-admission"
import { installedPackages } from "./packages-store/queries"
import { PACKAGE_MCP_OAUTH_REASON_CODES_V1, PACKAGE_MCP_OAUTH_RETRYABLE_REASONS_V1 } from "../shared/package-mcp-oauth"
import { cancelOAuthPrerequisite, createOAuthAttemptTracker, createPackageMcpOauthEngineV1 } from "./package-mcp-oauth"

test("OAuth status vocabulary keeps retryable and terminal states distinct", () => {
  expect(PACKAGE_MCP_OAUTH_REASON_CODES_V1.filter(code => !PACKAGE_MCP_OAUTH_RETRYABLE_REASONS_V1.includes(code) && code !== "mcp-oauth-ready")).toEqual(["mcp-oauth-profile-invalid"])
})

test("V2 content with an optional login installs on without authorizing, and its account status comes from the engine", async () => {
  const directory = mkdtempSync(join(tmpdir(), "oauth-v2-"))
  const userData = join(directory, "user-data")
  const ledger = packageStoreFixture(userData)
  try {
    const manifest = catalogFixture().usable.find(item => item.manifest.id === "package:supabase")!.manifest
    let additions = 0
    const reads: string[] = []
    const deps: PackageAdmissionDeps = { root: () => ledger.paths.engine, userDataPath: userData,
      loadVerifiedCatalog: async () => ({ source: "remote", catalog: catalogWithPackages(manifest), snapshotDigest: "a".repeat(64) }),
      fetchAsset: producerArchive, advisoryGate: () => ({ allowed: true }),
      mcpOauthEngine: { add: async () => { additions++; return { ok: false, reason: "install must not authorize" } }, read: async name => { reads.push(name); return { ok: true, authenticated: true, status: "connected" } } },
    }
    expect(await installDesktopPackageV1(manifest.id, deps)).not.toHaveProperty("installedDisabled")
    expect(additions).toBe(0)
    expect(installedPackages()[0]!.enabled).toBe(true)
    expect(await readPackageAuthorizationV1(manifest.id, deps)).toMatchObject({ ok: true, items: [{ kind: "mcp-oauth", authenticated: true, serviceName: "supabase" }] })
    expect(reads).toEqual(["supabase"])
    expect(await readPackageAuthorizationV1(manifest.id, { ...deps, mcpOauthEngine: undefined })).toMatchObject({ ok: true, items: [{ kind: "mcp-oauth", authenticated: false, status: "unavailable" }] })
  } finally { await ledger.close(); rmSync(directory, { recursive: true, force: true }) }
})

// ── #1994 D-1 / D-2:重置授权配置与 main 侧的尝试跟踪 ─────────────────────────────────────────────
const LISTED = [{ name: "github", integrationID: "int_github", status: { status: "needs_auth" } }, { name: "other", integrationID: "int_other", status: { status: "connected" } }]

function fakeEngine(
  connections: { type: string; id: string; method?: string }[],
  attempts: Record<string, { status: string; message?: string }> = {},
  open = ["/work/open"],
  listings: Record<string, unknown[]> = {},
) {
  const calls: string[] = []
  const requests: { method: string; path: string; directory: string | null }[] = []
  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = new Request(input, init)
    const url = new URL(request.url)
    const path = url.pathname
    calls.push(`${request.method} ${path}`)
    requests.push({ method: request.method, path, directory: url.searchParams.get("location[directory]") })
    if (request.method === "GET" && path === "/api/debug/location") return Response.json(open.map((directory) => ({ directory })))
    const json = (body: unknown) => Response.json({ location: { directory: "x" }, data: body })
    if (request.method === "GET" && path === "/api/mcp") return json(listings[url.searchParams.get("location[directory]") ?? ""] ?? LISTED)
    if (request.method === "GET" && path === "/api/integration/int_github")
      return json({ id: "int_github", name: "github", methods: [], connections: connections.map((c) => ({ label: c.id, ...c })) })
    const attempt = /^\/api\/integration\/int_github\/connect\/oauth\/([^/]+)$/.exec(path)
    if (attempt && request.method === "GET") return json({ ...attempts[attempt[1]!], time: { created: 0, expires: 1 } })
    if (attempt && request.method === "DELETE") return new Response(null, { status: 204 })
    if (request.method === "DELETE" && path.startsWith("/api/credential/")) return new Response(null, { status: 204 })
    return new Response("not found", { status: 404 })
  }) as typeof fetch
  return { calls, requests, engine: createPackageMcpOauthEngineV1(async () => ({ url: "http://127.0.0.1:1", password: "" }), fetchImpl) }
}

// #2000 (#2000 item 21): red on 08c18a2c30 — the status read, the attempt poll, reset and cancel all asked the engine without
// a folder, which the engine answers by opening its internal scratch folder (a whole Location, its connectors included).
test("#2000 the connector account status, attempt, reset and cancel ask only folders the engine already has open", async () => {
  const { requests, engine } = fakeEngine([{ type: "credential", id: "cred_oauth", method: "oauth" }], { att_1: { status: "pending" } })
  expect(await engine.read("github")).toMatchObject({ ok: true, status: "needs_auth", authenticated: true })
  expect(await engine.attempt!("int_github", "att_1")).toMatchObject({ ok: true, status: { status: "pending" } })
  expect(await engine.cancelAttempt!("github", "att_1")).toEqual({ ok: true })
  expect(await engine.resetClient!("github", "att_1")).toEqual({ ok: true })
  const folderScoped = requests.filter((request) => !request.path.startsWith("/api/debug/") && !request.path.startsWith("/api/credential/"))
  expect(folderScoped.length).toBeGreaterThanOrEqual(8)
  expect(folderScoped.filter((request) => request.directory !== "/work/open")).toEqual([])

  // Nothing open: nothing is asked of any folder, and the status reads as unavailable.
  const closed = fakeEngine([], {}, [])
  expect(await closed.engine.read("github")).toMatchObject({ ok: false })
  expect(closed.requests.map((request) => request.path)).toEqual(["/api/debug/location"])
})

// #2000 Codex review 1: red on 76b60d9a4c — a folder where the package does not apply lists the same name as a neutralised
// placeholder (codepuppy-config-injection: disabled, oauth off, so no integration). It was the first open folder, so the
// signed-in project connector read as not signed in and reset found no integration.
test("#2000 the connector's status and reset come from the open folder that owns its integration, not a placeholder", async () => {
  const placeholder = [{ name: "github", status: { status: "disabled" } }]
  const { requests, engine } = fakeEngine([{ type: "credential", id: "cred_oauth", method: "oauth" }], {}, ["/work/other", "/work/project"], { "/work/other": placeholder })
  expect(await engine.read("github")).toMatchObject({ ok: true, status: "needs_auth", authenticated: true, integrationID: "int_github" })
  expect(await engine.resetClient!("github")).toEqual({ ok: true })
  expect(requests.filter((request) => request.path === "/api/integration/int_github").map((request) => request.directory)).toEqual(["/work/project", "/work/project"])
  expect(requests.some((request) => request.method === "DELETE" && request.path === "/api/credential/cred_oauth")).toBe(true)

  // Only placeholders open: it still answers with what the engine lists (off), signed out.
  const off = fakeEngine([], {}, ["/work/other"], { "/work/other": placeholder })
  expect(await off.engine.read("github")).toEqual({ ok: true, status: "disabled", authenticated: false })
})

test("#1994 reset cancels the attempt first, then removes only this connector's OAuth credential rows", async () => {
  const { calls, engine } = fakeEngine([
    { type: "credential", id: "cred_oauth", method: "oauth" },
    { type: "credential", id: "cred_key", method: "key" },
    { type: "env", id: "GITHUB_TOKEN" },
  ])
  expect(await engine.resetClient!("github", "att_1")).toEqual({ ok: true })
  const mutations = calls.filter((call) => !call.startsWith("GET"))
  expect(mutations).toEqual(["DELETE /api/integration/int_github/connect/oauth/att_1", "DELETE /api/credential/cred_oauth"])
  expect(await engine.resetClient!("missing")).toMatchObject({ ok: false })
})

test("#1994 main follows a tracked attempt to its terminal state; client rejection is kept per connector, success clears it", async () => {
  const { engine } = fakeEngine([], {
    att_bad: { status: "failed", message: "[codepuppy:unrecognized_client_id] Unrecognized client_id" },
    att_ok: { status: "complete" },
    att_wait: { status: "pending" },
  })
  let changes = 0
  const tracker = createOAuthAttemptTracker(engine, () => changes++, async () => {})
  const key = { packageId: "package:github", scopeKey: "" }
  tracker.track({ ...key, componentId: "mcp", serviceName: "github", integrationID: "int_github", attemptID: "att_bad" })
  await Bun.sleep(5)
  expect(tracker.failure(key, "mcp")).toEqual({ code: "unrecognized_client_id", message: "Unrecognized client_id" })
  expect(tracker.failure({ packageId: "package:other", scopeKey: "" }, "mcp")).toBeUndefined()
  tracker.track({ ...key, componentId: "mcp", serviceName: "github", integrationID: "int_github", attemptID: "att_ok" })
  await Bun.sleep(5)
  expect(tracker.failure(key, "mcp")).toBeUndefined()
  expect(changes).toBeGreaterThanOrEqual(2)
  tracker.clear(key, "mcp")
  expect(tracker.lastAttempt(key, "mcp")).toBeUndefined()
})

// #1994 R1 #1:取消「切换账户」(或安装后的授权框)只结束进行中的尝试 —— 已登录的账户凭据必须还在。
test("#1994 cancelling a prerequisite ends only the in-flight attempt and keeps the stored OAuth credential", async () => {
  const { calls, engine } = fakeEngine([{ type: "credential", id: "cred_oauth", method: "oauth" }], { att_switch: { status: "pending" } })
  const tracker = createOAuthAttemptTracker(engine, () => {}, () => new Promise(() => {}))
  const key = { packageId: "package:github", scopeKey: "" }
  tracker.track({ ...key, componentId: "mcp", serviceName: "github", integrationID: "int_github", attemptID: "att_switch" })
  await cancelOAuthPrerequisite(engine, tracker, key, "mcp")
  const mutations = calls.filter((call) => !call.startsWith("GET"))
  expect(mutations).toEqual(["DELETE /api/integration/int_github/connect/oauth/att_switch"])
  expect(mutations.some((call) => call.startsWith("DELETE /api/credential/"))).toBe(false)
  expect(tracker.lastAttempt(key, "mcp")).toBeUndefined()
  // 没有进行中的尝试:什么都不发。
  calls.length = 0
  await cancelOAuthPrerequisite(engine, tracker, key, "mcp")
  expect(calls.filter((call) => !call.startsWith("GET"))).toEqual([])
})
