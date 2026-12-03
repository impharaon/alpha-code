// Endpoint precedence: CODEPUPPY_*_URL > settings pin > discovery > selected environment registry.
import fs from "node:fs"
import { ContractIncompatibleError } from "@codepuppy/contracts-consumer"
import { type CodePuppyEndpoints } from "../shared/codepuppy-config"
import { environmentRegistry, alphaEnvironment } from "./platform-config"
import { resolveEndpointRoute, type RouteSelection } from "./endpoint-routing"
import { layoutPaths } from "./user-data-layout"
import { writeLayerFile } from "./layer-file"
import { readUserSettings } from "./layer-state"
import { mainOutboundFetch } from "./main-outbound"

// Capture before applyAuthEnv can fill these. App-filled values are never user exports.
let inherited: { model: boolean; cloud: boolean } | undefined
export function inheritedEngineEndpointEnv() {
  return inherited ??= { model: Boolean(process.env.CODEPUPPY_BASE_URL), cloud: Boolean(process.env.CODEPUPPY_CLOUD_MCP_URL) }
}
export type EndpointRoute = "preferred" | "direct"
let route: EndpointRoute = "preferred"
let revision = 0
let interval: ReturnType<typeof setInterval> | undefined
let probe: Promise<void> | undefined
let routeLog: (line: string) => void = () => {}

const ENV_KEYS: Record<keyof CodePuppyEndpoints, string> = {
  web: "CODEPUPPY_WEB_URL",
  platform: "CODEPUPPY_PLATFORM_URL",
  account: "CODEPUPPY_ACCOUNT_URL",
  cloud: "CODEPUPPY_CLOUD_URL",
  mcp: "CODEPUPPY_MCP_URL",
}
const KEYS = ["web", "platform", "account", "cloud", "mcp"] as const

let userDataPath = ""
let override: Partial<CodePuppyEndpoints> = {} // <userData>/settings.json.endpoints — manual pin, read at init
let discovered: Partial<CodePuppyEndpoints> = {} // from the login token response (①), persisted across restarts

const strip = (u?: string | null): string | undefined => {
  const v = u?.replace(/\/+$/, "")
  if (!v) return undefined
  // A pin/discovery/env value resolves into CODEPUPPY_BASE_URL — the bearer-carrying proxy target — so a
  // tampered plain-http or attacker host would exfil the JWT. Accept https only (loopback http for dev);
  // anything else falls through to the next precedence tier / hardcoded default (C26).
  try {
    const p = new URL(v)
    const loopback = p.hostname === "localhost" || p.hostname === "127.0.0.1" || p.hostname === "[::1]"
    if (p.protocol === "https:" || (p.protocol === "http:" && loopback)) return v
  } catch {
    /* not a valid URL — reject */
  }
  return undefined
}
const discoveredFile = () => layoutPaths(userDataPath).discoveredEndpoints
const isRecord = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === "object" && !Array.isArray(value)

function readPinnedEndpoints(): Partial<CodePuppyEndpoints> {
  try {
    const d: unknown = readUserSettings(userDataPath).endpoints
    if (!isRecord(d)) return {}
    const out: Partial<CodePuppyEndpoints> = {}
    for (const k of KEYS) {
      const s = strip(typeof d[k] === "string" ? d[k] : undefined)
      if (s) out[k] = s
    }
    return out
  } catch {
    return {}
  }
}

function readDiscovery(file: string, reportContractFailure: (error: unknown) => void): Partial<CodePuppyEndpoints> {
  if (!fs.existsSync(file)) return {}
  try {
    return decodeEndpointDiscovery(JSON.parse(fs.readFileSync(file, "utf8")))
  } catch (error) {
    const failure =
      error instanceof ContractIncompatibleError
        ? error
        : new ContractIncompatibleError({
            surface: "endpoint-discovery",
            received_version: "unknown",
            reason: "schema-validation",
          })
    try {
      fs.rmSync(file, { force: true })
    } catch {
      /* invalid persisted discovery remains untrusted even when cleanup is unavailable */
    }
    reportContractFailure(failure)
    return {}
  }
}

/** Called once at startup (index.ts), AFTER preferAppEnv and BEFORE initAuthEnv — so applyAuthEnv
 *  resolves the proxy URL with the pin + persisted discovery already loaded. */
export function initEndpoints(dataPath: string, reportContractFailure: (error: unknown) => void, log: (line: string) => void = () => {}) {
  userDataPath = dataPath
  override = readPinnedEndpoints()
  discovered = readDiscovery(discoveredFile(), reportContractFailure)
  routeLog = log
  route = "preferred"
  configureRoute()
}

/** ① The alpha-web /auth/token response carries
 *  `{ endpoints: { platform, account, cloud, mcp, web } }`. Persist accepted values so the next
 *  sidecar fork resolves the right services without a desktop release. A present payload is
 *  accepted atomically; an invalid version or endpoint throws without changing discovery state. */
export function setDiscoveredEndpoints(payload: unknown) {
  discovered = decodeEndpointDiscovery(payload)
  try {
    writeLayerFile(discoveredFile(), JSON.stringify({ schema_version: 1, ...discovered }))
  } catch {
    /* persistence is best-effort; the validated in-memory discovery remains authoritative */
  }
  configureRoute()
}

export function decodeEndpointDiscovery(payload: unknown): CodePuppyEndpoints {
  const value = isRecord(payload) ? payload : null
  const keys = value ? Object.keys(value) : []
  const allowed = new Set(["schema_version", ...KEYS])
  const web = strip(typeof value?.web === "string" ? value.web : undefined)
  const platform = strip(typeof value?.platform === "string" ? value.platform : undefined)
  const account = strip(typeof value?.account === "string" ? value.account : undefined)
  const cloud = strip(typeof value?.cloud === "string" ? value.cloud : undefined)
  const mcp = strip(typeof value?.mcp === "string" ? value.mcp : undefined)
  if (
    !value ||
    value.schema_version !== 1 ||
    keys.some((key) => !allowed.has(key)) ||
    !web ||
    !platform ||
    !account ||
    !cloud ||
    (value.mcp !== undefined && !mcp)
  ) {
    throw new ContractIncompatibleError({
      surface: "endpoint-discovery",
      received_version:
        value && "schema_version" in value
          ? typeof value.schema_version === "number"
            ? value.schema_version
            : "unknown"
          : "missing",
      reason: "schema-validation",
    })
  }
  return { web, platform, account, cloud, ...(mcp ? { mcp } : {}) }
}

/** Resolve all endpoints. Precedence (highest first): env override (dev/staging) > userData pin >
 *  login discovery > hardcoded default. `mcp` is omitted unless someone provides it; callers derive
 *  `${cloud}/mcp`. */
export function resolveEndpoints(): CodePuppyEndpoints {
  const selection = endpointRouteSelection()
  return selection.routeMode === "relay" && currentRoute(selection) === "direct" ? selection.direct : selection.preferred
}

export function endpointRouteSelection(): RouteSelection {
  const environment = alphaEnvironment()
  const direct = environmentRegistry.environments[environment]!.direct
  const pick = (key: keyof CodePuppyEndpoints) => strip(process.env[ENV_KEYS[key]]) ?? override[key] ?? discovered[key]
  const triple = ["platform", "cloud", "mcp"] as const
  const source = triple.some((key) => strip(process.env[ENV_KEYS[key]])) ? { kind: "env" as const }
    : triple.some((key) => override[key]) ? { kind: "pin" as const }
    : triple.some((key) => discovered[key]) ? { kind: "discovery" as const }
    : { kind: "registry" as const, edition: environmentRegistry.regionRouting.otherEdition }
  const selection = resolveEndpointRoute({ environment, source, endpoints: {
    web: pick("web") ?? direct.web, platform: pick("platform") ?? direct.platform,
    account: pick("account") ?? direct.account, cloud: pick("cloud") ?? direct.cloud, mcp: pick("mcp"),
  } }, environmentRegistry)
  return { ...selection, preferred: { ...selection.preferred, web: pick("web") ?? selection.preferred.web, account: pick("account") ?? selection.preferred.account } }
}

export function preferredEndpoints(): CodePuppyEndpoints {
  return endpointRouteSelection().preferred
}

export function relayConfigured(selection: RouteSelection = endpointRouteSelection()): boolean {
  const exported = inheritedEngineEndpointEnv()
  return !exported.model && !exported.cloud && selection.routeMode === "relay"
}

export function currentRoute(selection: RouteSelection = endpointRouteSelection()): EndpointRoute {
  return relayConfigured(selection) ? route : "preferred"
}

/** Same path is published to the engine; no consumer derives it a second time. */
export function endpointRouteRef(selection: RouteSelection = endpointRouteSelection()): `{file:${string}}` | undefined {
  if (!relayConfigured(selection)) return undefined
  return userDataPath ? `{file:${layoutPaths(userDataPath).endpointRoute}}` : undefined
}

export function noteRelayFailureSignal(): void {
  void probeRelay("egress-failure")
}

function configureRoute() {
  revision++
  clearInterval(interval)
  interval = undefined
  if (!relayConfigured()) return
  publishRoute(route, "configured")
  interval = setInterval(() => void probeRelay("periodic"), 60_000)
  interval.unref()
  void probeRelay("configured")
}

function probeRelay(reason: string): Promise<void> | undefined {
  if (!relayConfigured()) return
  if (probe) return probe
  const version = revision
  const endpoints = preferredEndpoints()
  probe = Promise.all([entryHealthy(endpoints.platform), entryHealthy(endpoints.cloud)]).then((healthy) => {
    if (version === revision && relayConfigured()) publishRoute(healthy.every(Boolean) ? "preferred" : "direct", reason)
  }).finally(() => {
    probe = undefined
    if (version !== revision) void probeRelay("endpoints-changed")
  })
  return probe
}

async function entryHealthy(base: string): Promise<boolean> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), 5000)
  let reader: ReadableStreamDefaultReader<Uint8Array> | undefined
  let response: Response | undefined
  try {
    response = await mainOutboundFetch(`${base}/health`, { signal: controller.signal, redirect: "error" })
    if (![200, 503].includes(response.status) || !/^application\/(?:[\w.-]+\+)?json(?:\s*;|$)/i.test(response.headers.get("content-type") ?? "")) return false
    reader = response.body?.getReader()
    if (!reader) return false
    const chunks: Uint8Array[] = []
    let size = 0
    for (;;) {
      const chunk = await reader.read()
      if (chunk.done) break
      size += chunk.value.byteLength
      if (size > 65_536) return false
      chunks.push(chunk.value)
    }
    const body: unknown = JSON.parse(Buffer.concat(chunks).toString("utf8"))
    return isRecord(body) && isRecord(body.readiness) && typeof body.readiness.state === "string"
  } catch {
    return false
  } finally {
    clearTimeout(timer)
    if (reader) void reader.cancel().catch(() => {})
    else if (response?.body) void response.body.cancel().catch(() => {})
  }
}

function publishRoute(next: EndpointRoute, reason: string) {
  const previous = route
  const ref = endpointRouteRef()
  if (ref && (next !== route || reason === "configured" || !fs.existsSync(ref.slice(6, -1)))) {
    const file = ref.slice(6, -1)
    try {
      writeLayerFile(file, next)
    } catch {
      routeLog("endpoint route publication failed")
    }
  }
  route = next
  if (previous !== next) routeLog(`endpoint route ${previous} -> ${next} (${reason})`)
}
