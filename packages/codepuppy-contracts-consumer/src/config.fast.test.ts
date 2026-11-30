import { expect, test } from "bun:test"
import { ENVIRONMENTS, LIMITS, loadEnvironments, loadLimits, selectEnvironment } from "./config"

test("bundled registries validate and freeze; ALPHA_ENV is explicit and registered", () => {
  expect(Object.isFrozen(loadEnvironments(structuredClone(ENVIRONMENTS)).environments.prod!.direct)).toBe(true)
  expect(Object.isFrozen(loadLimits(structuredClone(LIMITS)).archive)).toBe(true)
  expect(selectEnvironment("prod", ENVIRONMENTS)).toBe("prod")
  for (const id of [undefined, "", "latest", "staging"]) expect(() => selectEnvironment(id, ENVIRONMENTS)).toThrow("[environments] ALPHA_ENV")
  for (const url of ["https://bad.test/path", "https://user:pass@bad.test", "https://bad.test?key=x", "https://bad.test:0", "https://bad.test "]) {
    const data = structuredClone(ENVIRONMENTS)
    data.environments.prod!.direct.web = url
    expect(() => loadEnvironments(data)).toThrow("[environments]")
  }
  const data = structuredClone(ENVIRONMENTS)
  data.environments.prod!.direct.mcp = "https://wrong.test/mcp"
  expect(() => loadEnvironments(data)).toThrow("direct/mcp")
})

test("limits reject unsafe values and broken cross-layer budgets with field and relation", () => {
  for (const [change, error] of [
    [(data: typeof LIMITS) => { data.billing.settle_first_retry_delay_s = 1800 }, "L2"],
    [(data: typeof LIMITS) => { data.billing.document_hold_ttl_ms = 790000 }, "L4"],
    [(data: typeof LIMITS) => { data.billing.settle_first_retry_delay_s = 1801 }, "L1"],
    [(data: typeof LIMITS) => { data.timeouts.model_chunk_ms = 1000000 }, "/timeouts/relay_read_s"],
    [(data: typeof LIMITS) => { data.archive.attachment_max_bytes = Number.MAX_SAFE_INTEGER + 1 }, "[limits] /archive"],
    [(data: typeof LIMITS) => { data.archive.attachment_max_bytes = Number.MAX_SAFE_INTEGER }, "safe request size"],
  ] as const) {
    const data = structuredClone(LIMITS)
    change(data)
    expect(() => loadLimits(data)).toThrow(error)
  }
})
