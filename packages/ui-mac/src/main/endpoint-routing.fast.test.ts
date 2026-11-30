import { expect, test } from "bun:test"
import { ENVIRONMENTS, loadEnvironments, type EnvironmentsV1 } from "@codepuppy/contracts-consumer"
import { resolveEndpointRoute } from "./endpoint-routing"

// Mutations of platform@1bb0924 contracts/config/environments.v1.json; staging URLs follow
// its test/canonical-origin-surface.integration.test.ts sample, not an invented deployment.
const prod = ENVIRONMENTS.environments.prod!
const direct = { ...prod.direct, platform: "https://staging-gateway.test", cloud: "https://staging-cloud.test", mcp: "https://staging-cloud.test/mcp" }
const registry: EnvironmentsV1 = loadEnvironments({ ...ENVIRONMENTS, environments: { ...ENVIRONMENTS.environments, staging: { ...prod, direct } } })

test("discovery relay is unconditional and fallback stays in staging; pins and custom discoveries stay direct", () => {
  const endpoints = { ...direct, ...prod.relay }
  expect(resolveEndpointRoute({ environment: "staging", endpoints, source: { kind: "discovery" } }, registry)).toEqual({ environment: "staging", routeMode: "relay", preferred: endpoints, direct })
  for (const kind of ["env", "pin"] as const) expect(resolveEndpointRoute({ environment: "staging", endpoints, source: { kind } }, registry)).toEqual({ environment: "staging", routeMode: "direct", preferred: endpoints })
  const custom = { ...endpoints, cloud: "https://custom.test", mcp: "https://custom.test/mcp" }
  expect(resolveEndpointRoute({ environment: "staging", endpoints: custom, source: { kind: "discovery" } }, registry)).toEqual({ environment: "staging", routeMode: "direct", preferred: custom })
  expect(resolveEndpointRoute({ environment: "staging", endpoints: direct, source: { kind: "registry", edition: "cn" } }, registry).routeMode).toBe("relay")
  expect(resolveEndpointRoute({ environment: "staging", endpoints: direct, source: { kind: "registry", edition: "intl" } }, registry)).toEqual({ environment: "staging", routeMode: "direct", preferred: direct })
  expect(() => resolveEndpointRoute({ environment: "dev", endpoints: direct, source: { kind: "registry", edition: "intl" } }, registry)).toThrow("[environments]")
})
