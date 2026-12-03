import { layoutPaths } from "./user-data-layout"
import { writeLayerFile } from "./layer-file"
import { afterAll, expect, mock, test, vi } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { ENVIRONMENTS, LIMITS, loadEnvironments } from "@codepuppy/contracts-consumer"
// Controlled staging mutation of platform@1bb0924 environments.v1.json, following the producer's
// canonical-origin-surface test. These fixture hosts do not claim a staging deployment exists.
const CODEPUPPY_ENDPOINTS = { web: "https://staging-web.test", platform: "https://staging-gateway.test", account: "https://staging-account.test", cloud: "https://staging-cloud.test", mcp: "https://staging-cloud.test/mcp" }
const stagingRelay = { platform: "https://staging-gateway-relay.test", cloud: "https://staging-cloud-relay.test", mcp: "https://staging-cloud-relay.test/mcp" }
const environmentRegistry = loadEnvironments({ ...ENVIRONMENTS, environments: { ...ENVIRONMENTS.environments, staging: { ...ENVIRONMENTS.environments.prod!, issuer: "https://staging-issuer.test", direct: CODEPUPPY_ENDPOINTS, relay: stagingRelay } } })
mock.module("./platform-config", () => ({ environmentRegistry, alphaEnvironment: () => "staging", platformLimits: LIMITS }))
import { initCodePuppyEnvironment } from "./codepuppy-environment"
import { setMainOutboundFetch } from "./main-outbound"
import { fetchStub } from "../../test-component/fetch-stub"

// Frozen endpoint functions have no test-only transport option. Intercept the one IO boundary;
// every nonfixture host is refused, including compiled defaults. No real DNS/network is used.
const originalFetch = globalThis.fetch
const health = await Bun.file(new URL("./fixtures/relay-route/health-cloud.json", import.meta.url)).text()
const gatewayHealth = await Bun.file(new URL("./fixtures/relay-route/health-gateway.json", import.meta.url)).text()
const sample = (url: string) => url.includes("gateway") ? gatewayHealth : health
const calls: string[] = []
let respond: (url: string, init?: RequestInit) => Promise<Response> = async (url) => new Response(sample(url), { headers: { "content-type": "application/json" } })
globalThis.fetch = (async (input: Request | string | URL, init?: RequestInit) => {
  const url = String(input)
  if (!new URL(url).hostname.endsWith(".test") && !Object.values(ENVIRONMENTS.environments.prod!.relay!).some((base) => url.startsWith(base))) throw new Error("unexpected test destination")
  calls.push(url)
  return respond(url, init)
}) as typeof fetch
delete process.env.CODEPUPPY_BASE_URL
delete process.env.CODEPUPPY_CLOUD_MCP_URL
for (const key of ["WEB", "PLATFORM", "ACCOUNT", "CLOUD", "MCP"]) delete process.env[`CODEPUPPY_${key}_URL`]
const endpoints = await import("./codepuppy-endpoints")
const root = mkdtempSync(join(tmpdir(), "endpoint-route-"))
mkdirSync(join(root, "home"))
const environment = initCodePuppyEnvironment({ userDataPath: join(root, "appData") + "/userData", isPackaged: true, channel: "prod", appDataDir: join(root, "appData"), homeDir: join(root, "home") })
const data = join(root, "data")
mkdirSync(data)
const logs: string[] = []
const preferred = stagingRelay
const flush = async () => { for (let i = 0; i < 30; i++) await Promise.resolve() }
const configure = (pin: Record<string, string> = {}) => {
  writeLayerFile(layoutPaths(data).settings, JSON.stringify({ v: 1, endpoints: pin === preferred ? {} : pin }))
  writeLayerFile(layoutPaths(data).discoveredEndpoints, JSON.stringify({ schema_version: 1, ...CODEPUPPY_ENDPOINTS, ...(pin === preferred ? preferred : {}) }))
  endpoints.initEndpoints(data, () => {}, (line) => logs.push(line))
}
afterAll(() => { configure(); vi.useRealTimers(); globalThis.fetch = originalFetch })

test("R1 no relay and explicit environment override stay inert", async () => {
  configure()
  expect(endpoints.relayConfigured()).toBe(false)
  expect(endpoints.resolveEndpoints()).toEqual(CODEPUPPY_ENDPOINTS)
  expect(endpoints.endpointRouteRef()).toBeUndefined()
  expect(calls).toEqual([])
  process.env.CODEPUPPY_PLATFORM_URL = "https://exported.test"
  configure(preferred)
  endpoints.noteRelayFailureSignal()
  await flush()
  expect(endpoints.relayConfigured()).toBe(false)
  expect(endpoints.resolveEndpoints().platform).toBe("https://exported.test")
  expect(calls).toEqual([])
  delete process.env.CODEPUPPY_PLATFORM_URL
  // A fresh process is essential: capture the user exports before the application's first fill.
  const fixture = join(root, "inherited-endpoints.test.ts")
  writeFileSync(fixture, `
    import { expect, mock, test } from "bun:test";
    import { writeFileSync, mkdtempSync } from "node:fs";
    import { tmpdir } from "node:os";
    import { join } from "node:path";
    import { mockElectron } from ${JSON.stringify(join(import.meta.dir, "../../test-component/electron-mock.ts"))};
    mockElectron(() => ({ app: { isPackaged: false, getVersion: () => "test" }, shell: {}, BrowserWindow: class {}, ipcMain: { handle() {} } }));
    mock.module(${JSON.stringify(join(import.meta.dir, "logging.ts"))}, () => ({ getLogger: () => ({ log() {}, warn() {}, error() {} }) }));
    const endpoints = await import(${JSON.stringify(join(import.meta.dir, "codepuppy-endpoints.ts"))});
    const { applyAuthEnv, initAuthEnv } = await import(${JSON.stringify(join(import.meta.dir, "codepuppy-auth.ts"))});
    const health = await Bun.file(${JSON.stringify(join(import.meta.dir, "fixtures/relay-route/health-cloud.json"))}).text();
    globalThis.fetch = (async (input) => {
      if (!new URL(String(input)).hostname.endsWith('.test')) throw new Error('nonfixture destination');
      return new Response(health, { headers: { 'content-type': 'application/json' } });
    }) as typeof fetch;
    const model = process.env.CODEPUPPY_BASE_URL, cloud = process.env.CODEPUPPY_CLOUD_MCP_URL;
    test("inherited values survive while app-filled values refresh", () => {
      const data = mkdtempSync(join(tmpdir(), "inherited-"));
      process.env.DEV_PLATFORM_TOKEN = Buffer.from('{}').toString('base64url') + '.' + Buffer.from(JSON.stringify({ schema_version: 1, iss: 'codepuppy-web', aud: 'codepuppy-platform-api', sub: 'fixture', token_use: 'platform_access', purpose: 'model.invoke', scope: ['model.invoke'], iat: 1, exp: 2, jti: 'export' })).toString('base64url') + '.signature';
      for (const version of ['one', 'two']) {
        writeFileSync(join(data, 'settings.json'), JSON.stringify({ v: 1, endpoints: { platform: 'https://gateway-' + version + '.test', cloud: 'https://cloud-' + version + '.test' } }));
        endpoints.initEndpoints(data, () => {});
        initAuthEnv(data);
        applyAuthEnv();
        expect(process.env.CODEPUPPY_BASE_URL).toBe(model || 'https://gateway-' + version + '.test/v1');
        expect(process.env.CODEPUPPY_CLOUD_MCP_URL).toBe(cloud || 'https://cloud-' + version + '.test/mcp');
        expect(endpoints.relayConfigured()).toBe(false);
      }
    });
  `)
  for (const exports of [{ CODEPUPPY_BASE_URL: "https://model-export.test/v1" }, { CODEPUPPY_CLOUD_MCP_URL: "https://cloud-export.test/mcp" }, { CODEPUPPY_BASE_URL: "https://model-export.test/v1", CODEPUPPY_CLOUD_MCP_URL: "https://cloud-export.test/mcp" }, { CODEPUPPY_BASE_URL: "" }, { CODEPUPPY_CLOUD_MCP_URL: "" }, { CODEPUPPY_BASE_URL: "", CODEPUPPY_CLOUD_MCP_URL: "" }, { CODEPUPPY_BASE_URL: "", CODEPUPPY_CLOUD_MCP_URL: "https://cloud-export.test/mcp" }, { CODEPUPPY_BASE_URL: "https://model-export.test/v1", CODEPUPPY_CLOUD_MCP_URL: "" }]) {
    const env = { ...process.env }
    delete env.CODEPUPPY_BASE_URL
    delete env.CODEPUPPY_CLOUD_MCP_URL
    const child = Bun.spawnSync([process.execPath, "test", "--max-concurrency", "2", fixture], { cwd: join(import.meta.dir, "../.."), env: { ...env, ...exports } })
    expect(child.exitCode, child.stderr.toString()).toBe(0)
    expect(child.stderr.toString()).toContain("1 pass")
  }
})

test("R2 all three routed addresses switch together, leaving web/account and preferred intact", async () => {
  respond = async () => new Response("bad gateway", { status: 502 })
  configure(preferred)
  await flush()
  expect(endpoints.currentRoute()).toBe("direct")
  expect(endpoints.preferredEndpoints()).toMatchObject(preferred)
  expect(endpoints.resolveEndpoints()).toMatchObject({ platform: CODEPUPPY_ENDPOINTS.platform, cloud: CODEPUPPY_ENDPOINTS.cloud, mcp: `${CODEPUPPY_ENDPOINTS.cloud}/mcp`, web: CODEPUPPY_ENDPOINTS.web, account: CODEPUPPY_ENDPOINTS.account })
})

test("R3 both health entries require bounded, recognizable JSON; application 503 remains healthy", async () => {
  for (const entry of ["gateway", "cloud"]) for (const variant of ["ready", "unready", "html", "forbidden", "gateway-error", "missing", "json", "oversize", "tls"]) {
    respond = async (url) => {
      if (!url.includes(entry) || variant === "ready") return Response.json(JSON.parse(sample(url)))
      if (variant === "unready") return Response.json(JSON.parse(sample(url)), { status: 503 })
      if (variant === "tls") throw new TypeError("fixture TLS failure")
      return new Response(variant === "missing" ? "{}" : variant === "json" ? "{" : variant === "oversize" ? JSON.stringify({ ...JSON.parse(sample(url)), padding: " ".repeat(65537) }) : "<html>challenge</html>", { status: variant === "forbidden" ? 403 : variant === "gateway-error" ? 502 : 200, headers: { "content-type": variant === "html" ? "text/html" : "application/json" } })
    }
    configure(preferred)
    await flush()
    expect([entry, variant, endpoints.currentRoute()]).toEqual([entry, variant, ["ready", "unready"].includes(variant) ? "preferred" : "direct"])
  }
})

test("R3 body deadline covers 200 headers followed by an unending valid health body", async () => {
  vi.useFakeTimers()
  for (const entry of ["gateway", "cloud"]) {
    const bodies: ReadableStreamDefaultController<Uint8Array>[] = []
    respond = async (url, init) => {
      if (!url.includes(entry)) return Response.json(JSON.parse(sample(url)))
      return new Response(new ReadableStream<Uint8Array>({
        start(controller) {
          bodies.push(controller)
          controller.enqueue(new TextEncoder().encode(sample(url)))
          init?.signal?.addEventListener("abort", () => controller.error(new Error("fixture body aborted")), { once: true })
        },
      }), { headers: { "content-type": "application/json" } })
    }
    try {
      configure(preferred)
      await flush()
      expect(endpoints.currentRoute()).toBe("preferred")
      vi.advanceTimersByTime(4999)
      await flush()
      expect(endpoints.currentRoute()).toBe("preferred")
      vi.advanceTimersByTime(1)
      await flush()
      expect(endpoints.currentRoute()).toBe("direct")
    } finally {
      bodies.forEach((controller) => controller.error(new Error("fixture cleanup")))
      await flush()
    }
  }
  vi.useRealTimers()
})

test("R4 initial, periodic and coalesced immediate probes obey the deadline and recover", async () => {
  vi.useFakeTimers()
  calls.length = 0
  respond = async (_url, init) => new Promise((_, reject) => init?.signal?.addEventListener("abort", () => reject(new Error("timed out")), { once: true }))
  configure(preferred)
  endpoints.noteRelayFailureSignal()
  endpoints.noteRelayFailureSignal()
  expect(calls).toHaveLength(2)
  vi.advanceTimersByTime(5000)
  await flush()
  expect(endpoints.currentRoute()).toBe("direct")
  respond = async (url) => Response.json(JSON.parse(sample(url)))
  vi.advanceTimersByTime(55_000)
  await flush()
  expect(endpoints.currentRoute()).toBe("preferred")
  expect(calls).toHaveLength(4)
  endpoints.noteRelayFailureSignal()
  await flush()
  expect(calls).toHaveLength(6)
  vi.useRealTimers()
})

test("R5 route file is canonical, private, atomic-word-only and reset on initialization", async () => {
  configure(preferred)
  await flush()
  const file = layoutPaths(data).endpointRoute
  expect(endpoints.endpointRouteRef()).toBe(`{file:${file}}`)
  expect(readFileSync(file, "utf8")).toBe("preferred")
  expect(statSync(file).mode & 0o777).toBe(0o600)
  respond = async () => new Response(null, { status: 504 })
  endpoints.noteRelayFailureSignal()
  await flush()
  expect(readFileSync(file, "utf8")).toBe("direct")
  configure(preferred)
  expect(readFileSync(file, "utf8")).toBe("preferred")
  await flush()
  expect(existsSync(`${file}.${process.pid}.tmp`)).toBe(false)
  expect(logs.some((line) => line.includes("preferred -> direct"))).toBe(true)
  expect(logs.every((line) => !line.includes("https:"))).toBe(true)
})

test("R6 a late old probe cannot overwrite the route for newly discovered preferred endpoints", async () => {
  configure()
  const before = logs.length
  const release = Promise.withResolvers<Response>()
  respond = async () => release.promise.then((response) => response.clone())
  endpoints.setDiscoveredEndpoints({ schema_version: 1, ...CODEPUPPY_ENDPOINTS, ...preferred })
  respond = async (url) => Response.json(JSON.parse(sample(url)))
  endpoints.setDiscoveredEndpoints({ schema_version: 1, ...CODEPUPPY_ENDPOINTS, platform: "https://new-gateway.test", cloud: "https://new-cloud.test" })
  release.resolve(new Response(null, { status: 502 }))
  await flush()
  expect(endpoints.currentRoute()).toBe("preferred")
  expect(logs.slice(before).some((line) => line.includes("-> direct"))).toBe(false)
  expect(endpoints.preferredEndpoints().platform).toBe("https://new-gateway.test")
  expect(calls.some((url) => url === "https://new-cloud.test/health")).toBe(false)
})

test("relay health probes use the configured main outbound transport", async () => {
  configure()
  await flush()
  const outbound: string[] = []
  const previous = globalThis.fetch
  globalThis.fetch = fetchStub(async () => { throw new Error("direct egress unavailable") })
  setMainOutboundFetch(fetchStub(async (input) => {
    outbound.push(String(input))
    return new Response(sample(String(input)), { headers: { "content-type": "application/json" } })
  }))
  try {
    configure(preferred)
    await flush()
    expect(outbound.sort()).toEqual([preferred.platform + "/health", preferred.cloud + "/health"].sort())
    expect(endpoints.currentRoute()).toBe("preferred")
  } finally {
    globalThis.fetch = previous
    setMainOutboundFetch(((input, init) => globalThis.fetch(input, init)) as typeof fetch)
  }
})
