import { selectEnvironment, type EndpointSet, type EnvironmentsV1, type EnvironmentId } from "@codepuppy/contracts-consumer"

export type { EndpointSet, EnvironmentId }
export type RouteSelection =
  | { environment: EnvironmentId; routeMode: "direct"; preferred: EndpointSet }
  | { environment: EnvironmentId; routeMode: "relay"; preferred: EndpointSet; direct: EndpointSet }
export type TripleSource = { kind: "registry"; edition: "cn" | "intl" } | { kind: "discovery" | "pin" | "env" }

export function resolveEndpointRoute(input: {
  environment: EnvironmentId
  endpoints: Omit<EndpointSet, "mcp"> & { mcp?: string }
  source: TripleSource
}, registry: EnvironmentsV1): RouteSelection {
  const environment = selectEnvironment(input.environment, registry)
  const env = registry.environments[environment]!
  const preferred = { ...input.endpoints, mcp: input.endpoints.mcp ?? `${input.endpoints.cloud}/mcp` }
  const relay = input.source.kind === "registry"
    ? env.routeMode[input.source.edition] === "relay"
    : input.source.kind === "discovery" && !!env.relay && (["platform", "cloud", "mcp"] as const).every((key) => preferred[key] === env.relay![key])
  if (!relay) return { environment, routeMode: "direct", preferred: input.source.kind === "registry" ? env.direct : preferred }
  return { environment, routeMode: "relay", preferred: input.source.kind === "registry" ? { ...env.direct, ...env.relay } : preferred, direct: env.direct }
}
