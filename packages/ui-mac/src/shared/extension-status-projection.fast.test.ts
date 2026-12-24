import { describe, expect, test } from "bun:test"
import {
  aggregateReadiness,
  diagnosticProjection,
  decodeCredentialValues,
  decodeInstallReference,
  decodePackageScopeKey,
  hostCodeReadiness,
  projectExtensionDisplay,
  type ExtensionReadiness,
} from "../../../ext/host/shared/extension-status-projection"

const ready = (over: Partial<ExtensionReadiness> = {}): ExtensionReadiness => ({ auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "loaded", ...over })
const display = (readiness: ExtensionReadiness, enabled = true) => projectExtensionDisplay({ installed: true, enabled, readiness })

describe("#1994 §4.3.1 display order", () => {
  test.each([
    ["live needs_auth beats a stored credential", ready({ auth: { kind: "needs_auth" }, connection: { kind: "disconnected", canReconnect: true } }), "needs_auth", ["authorize"]],
    ["authorized but the tool process is not connected", ready({ auth: { kind: "authenticated" }, connection: { kind: "disconnected", canReconnect: true } }), "authorized_disconnected", ["reconnect", "reauthorize"]],
    ["a required key is missing", ready({ auth: { kind: "needs_api_key", missingKeys: [{ id: "K", label: "Key" }] } }), "needs_config", ["configure", "get_api_key"]],
    ["the authorization server rejected the client", ready({ auth: { kind: "client_config_error", code: "unrecognized_client_id", message: "x" } }), "error", ["reset_auth", "retry", "copy_diagnostic"]],
    ["a quarantined host-code plugin", ready({ loaded: "tripped", connection: { kind: "tripped", error: "startup-stall" } }), "startup_isolated", ["details", "retry"]],
    ["connecting is a static state", ready({ connection: { kind: "connecting" }, loaded: "unknown" }), "connecting", ["details"]],
    ["everything ready: a connected tool connection can be tested", ready({ connection: { kind: "connected", toolCount: 3 } }), "enabled", ["reconnect", "details"]],
    ["a ready package without a tool connection", ready(), "enabled", ["details"]],
    ["a connector that does not apply to this folder is not a failure and offers no reconnect", ready({ connection: { kind: "inapplicable", reason: "not_git_repo" } }), "inapplicable", ["details"]],
  ] as const)("%s", (_name, readiness, state, actions) => {
    expect(display(readiness)).toEqual({ state, actions: [...actions] })
  })

  test("disabled and not installed are decided before readiness", () => {
    expect(display(ready({ auth: { kind: "needs_auth" } }), false).state).toBe("disabled")
    expect(projectExtensionDisplay({ installed: false, enabled: false, readiness: ready() })).toEqual({ state: "not_installed", actions: ["install"] })
  })

  test("a mixed package is not enabled because one component is connected", () => {
    const aggregate = aggregateReadiness([ready({ connection: { kind: "connected", toolCount: 2 } }), ready({ auth: { kind: "needs_auth" } })])
    expect(display(aggregate).state).toBe("needs_auth")
    const all = aggregateReadiness([ready({ connection: { kind: "connected", toolCount: 2 } }), ready({ connection: { kind: "connected", toolCount: 3 } })])
    expect(all.connection).toEqual({ kind: "connected", toolCount: 5 })
    expect(aggregateReadiness([ready({ loaded: "tripped", connection: { kind: "tripped", error: "x" } }), ready({ auth: { kind: "client_config_error", code: "c", message: "m" } })]).loaded).toBe("tripped")
    expect(aggregateReadiness([ready({ connection: { kind: "connected", toolCount: 2 } }), ready({ connection: { kind: "inapplicable", reason: "not_git_repo" } })]).connection.kind).toBe("inapplicable")
  })
})

describe("#1994 §2.2-E host-code readiness", () => {
  test("a generation-starting pending is not an operation: unknown and unobserved, never connecting", () => {
    const pending = hostCodeReadiness({ state: "pending" }, { kind: "not_required" })
    expect(pending).toEqual({ readiness: { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "unknown" }, observed: false })
    expect(display(pending.readiness).state).toBe("unknown")
    expect(display(hostCodeReadiness({ state: "quarantined", tripReason: "startup-stall" }, { kind: "not_required" }).readiness).state).toBe("startup_isolated")
    expect(display(hostCodeReadiness({ state: "normal" }, { kind: "not_required" }).readiness).state).toBe("enabled")
    expect(hostCodeReadiness({ state: "pending", reason: "runtime-unavailable" }, { kind: "not_required" }).observed).toBe(false)
  })

  test("a deterministic admission refusal is an error, not a steady state", () => {
    for (const reason of ["policy-denied", "project-untrusted", "abi-incompatible", "consent-required"]) {
      const refused = hostCodeReadiness({ state: "pending", reason }, { kind: "not_required" })
      expect(refused.observed).toBe(true)
      expect(display(refused.readiness).state).toBe("error")
    }
  })
})

describe("renderer input decoding", () => {
  test("unknown keys and non-string values are refused", () => {
    expect(decodePackageScopeKey({ packageId: "p", scopeKey: "" })).toEqual({ packageId: "p", scopeKey: "" })
    expect(decodePackageScopeKey({ packageId: "p", scopeKey: "", extra: 1 })).toBeUndefined()
    expect(decodeInstallReference({ kind: "catalog", id: "package:x" })).toEqual({ kind: "catalog", id: "package:x" })
    expect(decodeInstallReference({ kind: "catalog", id: "/etc/passwd" })).toBeUndefined()
    expect(decodeCredentialValues({ TOKEN: "v" })).toEqual({ TOKEN: "v" })
    expect(decodeCredentialValues({ TOKEN: 1 })).toBeUndefined()
  })
})

// Fast layer: the sanitizer carries the connector contract and strips undeclared fields.
test("connector enabled and Hub-only tool metadata survive the diagnostic whitelist", () => {
  const raw = { v: 1, packageId: "package:multi", scopeKey: "", revision: 1, observedAt: 1, installed: true, enabled: true, operation: { kind: "idle" }, readiness: ready(), observation: "current", display: { state: "enabled", actions: ["details"] }, components: [{ ...ready(), componentId: "connector", kind: "mcp", enabled: false, displayName: "行情", shortDescription: "查询市场行情", authKind: "secret", waitingAppName: "金融终端", tools: [{ name: "quote", title: "查询行情", risk: "high", secret: "hidden" }], secret: "hidden" }] }
  expect(diagnosticProjection(raw)?.components[0]).toMatchObject({ enabled: false, displayName: "行情", shortDescription: "查询市场行情", authKind: "secret", waitingAppName: "金融终端", tools: [{ name: "quote", title: "查询行情", risk: "high" }] })
  expect(JSON.stringify(diagnosticProjection(raw))).not.toContain("hidden")
})
