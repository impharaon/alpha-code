import Ajv2020 from "ajv/dist/2020.js"
import addFormats from "ajv-formats"
import environments from "../vendor/alpha-platform/contracts/config/environments.v1.json"
import environmentSchema from "../vendor/alpha-platform/contracts/config/environments.v1.schema.json"
import limits from "../vendor/alpha-platform/contracts/config/limits.v1.json"
import limitsSchema from "../vendor/alpha-platform/contracts/config/limits.v1.schema.json"

export type EnvironmentId = "prod" | "staging" | "dev"
export type EndpointSet = { web: string; platform: string; account: string; cloud: string; mcp: string }
export type EnvironmentsV1 = {
  schema_version: number
  githubOwner: string
  githubContentRelayHost: string
  regionRouting: { dialCodeEditions: Record<string, "cn" | "intl">; otherEdition: "cn" | "intl" }
  environments: Partial<Record<EnvironmentId, {
    issuer: string
    direct: EndpointSet
    relay?: Pick<EndpointSet, "platform" | "cloud" | "mcp">
    routeMode: Record<"cn" | "intl", "relay" | "direct">
    serviceEndpoints: { account: string }
    edgeHosts: { cloudflare: string[]; nginx: string[] }
  }>>
}

function freeze<T>(value: T): T {
  if (value && typeof value === "object") {
    Object.values(value).forEach(freeze)
    Object.freeze(value)
  }
  return value
}

// JSON imports are inlined into the signed application. Importing from a renderer never runs Ajv eval.
export const ENVIRONMENTS = freeze(environments as EnvironmentsV1)
export const LIMITS = freeze(limits)

function validate(value: unknown, schema: object, group: string) {
  const ajv = new Ajv2020({ strict: true, allErrors: true })
  addFormats(ajv)
  const check = ajv.compile(schema)
  if (!check(value)) throw new Error(`[${group}] ${check.errors?.[0]?.instancePath ?? "/"} invalid configuration`)
}

export function loadEnvironments(value: unknown): EnvironmentsV1 {
  validate(value, environmentSchema, "environments")
  const registry = value as EnvironmentsV1
  for (const [id, env] of Object.entries(registry.environments)) {
    const checkUrl = (raw: string, pointer: string, origin: boolean) => {
      const url = URL.parse(raw)
      if (!url || /\s/.test(raw) || url.username || url.password || url.search || url.hash || (url.port && Number(url.port) < 1) || (origin && url.origin !== raw) || (id === "prod" && !pointer.includes("serviceEndpoints") && url.protocol !== "https:"))
        throw new Error(`[environments] /environments/${id}/${pointer} invalid URL`)
    }
    checkUrl(env.issuer, "issuer", true)
    for (const [key, raw] of Object.entries(env.direct)) checkUrl(raw, `direct/${key}`, key !== "mcp")
    for (const [key, raw] of Object.entries(env.relay ?? {})) checkUrl(raw, `relay/${key}`, key !== "mcp")
    checkUrl(env.serviceEndpoints.account, "serviceEndpoints/account", true)
    if (env.direct.mcp !== `${env.direct.cloud}/mcp`) throw new Error(`[environments] /environments/${id}/direct/mcp must equal cloud + /mcp`)
    if (Object.values(env.routeMode).includes("relay") && !env.relay) throw new Error(`[environments] /environments/${id}/relay required`)
    if (env.edgeHosts.cloudflare.some((host) => env.edgeHosts.nginx.includes(host))) throw new Error(`[environments] /environments/${id}/edgeHosts overlap`)
  }
  return freeze(registry)
}

export function selectEnvironment(id: unknown, registry: EnvironmentsV1): EnvironmentId {
  if ((id !== "prod" && id !== "staging" && id !== "dev") || !registry.environments[id]) throw new Error("[environments] ALPHA_ENV missing, unknown or unregistered")
  return id
}

export function loadLimits(value: unknown): typeof LIMITS {
  validate(value, limitsSchema, "limits")
  const data = value as typeof LIMITS
  const b = data.billing
  const t = data.timeouts
  const R1 = b.settle_first_retry_delay_s * 1000
  const R = b.settle_retry_delay_s * 1000
  const C = b.cron_period_s * 1000
  const S = b.settle_delivery_timeout_ms
  const Q = b.settle_queue_batch_timeout_s * 1000 + S
  const N = t.relay_wait_ms + t.relay_upstream_wait_ms + b.stream_grace_s * 1000
  const require = (ok: boolean, pointer: string, relation: string) => { if (!ok) throw new Error(`[limits] ${pointer} ${relation}`) }
  require(0 < R1 && R1 <= R, "/billing/settle_first_retry_delay_s", "L1")
  require(N + S + Q + R1 + Q < b.hold_ttl_ms, "/billing/hold_ttl_ms", "L2")
  require(N + C + S < b.hold_ttl_ms, "/billing/hold_ttl_ms", "L3")
  require(t.document_deadline_ms + C + S < b.document_hold_ttl_ms, "/billing/document_hold_ttl_ms", "L4")
  require(t.document_default_wall_s <= t.document_max_wall_s, "/timeouts/document_default_wall_s", "default <= max")
  require(t.relay_read_s * 1000 > Math.max(t.model_chunk_ms, t.relay_wait_ms + t.relay_upstream_wait_ms), "/timeouts/relay_read_s", "read > max(chunk, wait + upstream wait)")
  require(55 + data.auth.upload_consent_clock_tolerance_s <= 60, "/auth/upload_consent_clock_tolerance_s", "55 + tolerance <= 60")
  archiveRequestMaxBytes(data.archive)
  return freeze(data)
}

export function archiveRequestMaxBytes(archive: typeof LIMITS.archive): number {
  const bytes = archive.turn_json_max_bytes + archive.attachment_max_bytes * archive.attachments_per_turn_max + archive.multipart_overhead_bytes
  if (!Number.isSafeInteger(bytes)) throw new Error("[limits] /archive safe request size")
  return bytes
}
