import { resolve } from "node:path"
import { describe, expect, test } from "bun:test"
import { isContractIncompatibleError } from "@codepuppy/contracts-consumer"
import {
  PLAN_KEYS,
  SERIES_KEYS,
  SUMMARY_KEYS,
  USAGE_KEYS,
  WINDOW_KEYS,
  decodeAccountSummary,
} from "./codepuppy-account-contract"
import { decodeEndpointDiscovery } from "./codepuppy-endpoints"

// alpha-work#9 AC3, alpha-code half (#631). alpha-web publishes a consumer fixture per web-owned
// surface this desktop reads; both are vendored byte-identically and pinned in
// packages/codepuppy-contracts-consumer/alpha-web-contract.lock.json (`check:vendor` re-hashes them).
//
// This file is deliberately NOT a second copy of the shape. It feeds the fixture `value` into the
// SHIPPED decoders — decodeEndpointDiscovery(), and the decode function fetchAccountSummary()
// hands to createAuthedGet — so the only way an upstream change turns this red is the real
// consumer path rejecting it. Bumping the pin to a release with an incompatible shape fails here.

const vendorRoot = resolve(import.meta.dir, "../../../codepuppy-contracts-consumer/vendor/alpha-web")

type ConsumerFixture = { kind: string; contract: string; expect: string; value: unknown }
const fixture = async (path: string) => (await Bun.file(resolve(vendorRoot, path)).json()) as ConsumerFixture

type JsonSchema = { properties?: Record<string, unknown>; items?: JsonSchema }
const accountSummarySchema = () =>
  Bun.file(resolve(vendorRoot, "contracts/web-account/account-summary.v1.schema.json")).json() as Promise<JsonSchema>

const endpointDiscoveryFixture = () =>
  fixture("contracts/web-identity/fixtures/consumers/alpha-code/endpoint-discovery.json")
const accountSummaryFixture = () => fixture("contracts/web-account/fixtures/consumers/alpha-code/account-summary.json")

describe("alpha-web endpoint-discovery consumer fixture", () => {
  test("the pinned fixture decodes through the shipped decodeEndpointDiscovery", async () => {
    const published = await endpointDiscoveryFixture()
    expect(published.contract).toBe("codepuppy.web-identity.endpoint-discovery.v1")
    expect(published.expect).toBe("valid")

    // alpha-web#283 的 6154104 顺带带进了 #166 的品牌域名切换(web / account → codepuppy.cn);
    // platform / cloud / mcp 的域名迁移归 alpha-platform#556,不在本 pin 里。
    expect(decodeEndpointDiscovery(published.value)).toEqual({
      web: "https://codepuppy.cn",
      platform: "https://alpha-gateway.tidelabs.click",
      account: "https://account.codepuppy.cn",
      cloud: "https://alpha-cloud.tidelabs.click",
      mcp: "https://alpha-cloud.tidelabs.click/mcp",
    })
  })

  test("a breaking upstream rename of a published base is rejected by the same decoder", async () => {
    const { value } = await endpointDiscoveryFixture()
    const { platform, ...rest } = value as Record<string, unknown>
    expect(() => decodeEndpointDiscovery({ ...rest, gateway: platform })).toThrow()
    try {
      decodeEndpointDiscovery({ ...rest, gateway: platform })
    } catch (error) {
      expect(isContractIncompatibleError(error)).toBe(true)
    }
  })
})

describe("alpha-web account-summary consumer fixture", () => {
  test("the pinned fixture decodes through the shipped account-summary decoder", async () => {
    const published = await accountSummaryFixture()
    expect(published.contract).toBe("codepuppy.web-account.summary.v1")
    expect(published.expect).toBe("valid")

    // The production path receives a response body, so drive the decoder the way authedGet does.
    const summary = decodeAccountSummary(JSON.stringify(published.value))
    expect(summary).toEqual({
      balanceFen: 18650,
      walletUsedFen: 4200,
      plan: {
        id: "pro",
        name: "Pro",
        status: "active",
        window5h: { usedCredits: 1300, limitCredits: 2000, resetsInMin: 92 },
        window7d: { usedCredits: 10400, limitCredits: 16000, resetsInMin: 5520 },
        renewsAt: "2026-08-22",
        daysLeft: 31,
      },
      usage: { todayTokens: 1900000, weekTokens: 25400000, tasksThisMonth: 47 },
      usageSeries: [
        { date: "2026-07-21", tokens: 5300000 },
        { date: "2026-07-22", tokens: 1900000 },
      ],
    })
  })

  test("an active PRO plan with omitted window5h decodes without synthesizing a window", async () => {
    // Current alpha-web producer sample, with the PRO omission from alpha-platform@ddb9ed2.
    const published = await accountSummaryFixture()
    const value = structuredClone(published.value)
    delete value.plan.window5h
    const summary = decodeAccountSummary(JSON.stringify(value))
    expect(summary.plan.status).toBe("active")
    expect(summary.plan).not.toHaveProperty("window5h")
    expect(summary.plan).toMatchObject({ window7d: value.plan.window7d })
  })

  // The consumer fixture alpha-web publishes only covers an ACTIVE plan, so the inactive branch of
  // the decoder is not pinned by a vendored byte. alpha-platform#106 (emptyPlan(),
  // packages/gateway/src/account.ts) emits the wire below for every user without a plan, and the
  // published contract requires only { id, status } on a plan with `name` optional. Refusing it
  // would turn every plan-less account's summary into contract-incompatible.
  test("the inactive-plan wire alpha-platform#106 emits decodes", () => {
    const wire = {
      schema_version: 1,
      schema: "codepuppy.web-account.summary.v1",
      balanceFen: 0,
      walletUsedFen: 0,
      plan: { id: "none", name: "None", status: "none" },
      usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
      usageSeries: [],
    }
    expect(decodeAccountSummary(JSON.stringify(wire))).toEqual({
      balanceFen: 0,
      walletUsedFen: 0,
      plan: { id: "none", name: "None", status: "none" },
      usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
      usageSeries: [],
    })
  })

  // alpha-web#283 (REQ-236, AC1): the optional `schema` discriminator is constrained when present,
  // and only the codepuppy ID is accepted — the previous-brand ID is a contract break, not a synonym.
  test("an account summary carrying the previous-brand schema ID is contract-incompatible", () => {
    const wire = {
      schema_version: 1,
      schema: "codepuppy.web-account.summary.v1",
      balanceFen: 0,
      walletUsedFen: 0,
      plan: { id: "none", status: "none" },
      usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
      usageSeries: [],
    }
    expect(() => decodeAccountSummary(JSON.stringify(wire))).not.toThrow()
    let thrown: unknown
    try {
      decodeAccountSummary(JSON.stringify({ ...wire, schema: "alpha.web-account.summary.v1" }))
    } catch (error) {
      thrown = error
    }
    expect(isContractIncompatibleError(thrown)).toBe(true)
  })

  // The class fix, not the instance: the schema permits EVERY plan property alongside
  // `status: "none"`, so a conforming payload carrying all of them must decode. What the inactive
  // AccountPlan variant cannot represent is discarded, never rejected.
  test("an inactive plan carrying every optional property the schema permits decodes, discarding what it cannot represent", () => {
    const decoded = decodeAccountSummary(
      JSON.stringify({
        schema_version: 1,
        schema: "codepuppy.web-account.summary.v1",
        balanceFen: 0,
        walletUsedFen: 0,
        plan: {
          id: "legacy-trial",
          name: "Legacy trial",
          status: "none",
          window5h: { usedCredits: 0, limitCredits: 0, resetsInMin: 0 },
          window7d: { usedCredits: 0, limitCredits: 0, resetsInMin: 0 },
          renewsAt: "2026-09-01",
          daysLeft: 0,
        },
        usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
        usageSeries: [],
      }),
    )
    expect(decoded.plan).toEqual({ id: "legacy-trial", name: "Legacy trial", status: "none" })
    // Discarded, not merely unread: they must not appear on the value handed to the renderer.
    for (const dropped of ["window5h", "window7d", "renewsAt", "daysLeft"])
      expect(Object.keys(decoded.plan)).not.toContain(dropped)
  })

  // Discarding is right; discarding UNVALIDATED is not. The schema does not require these plan
  // properties on an inactive plan but it does constrain their values (schema.properties.plan), so
  // a malformed one is a producer contract violation. Letting it through would route a violating
  // payload around `contract-incompatible` and around the contract-health alert — a silent pass in
  // the exact place this ticket exists to make loud.
  const inactiveWire = (plan: Record<string, unknown>) =>
    JSON.stringify({
      balanceFen: 0,
      walletUsedFen: 0,
      plan: { id: "none", status: "none", ...plan },
      usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
      usageSeries: [],
    })

  const violations: Array<[string, Record<string, unknown>]> = [
    ["a window of the wrong type", { window5h: "bad" }],
    ["a window carrying a negative credit count", { window7d: { usedCredits: -1, limitCredits: 2, resetsInMin: 3 } }],
    ["a window carrying an undeclared key", { window5h: { usedCredits: 0, limitCredits: 0, resetsInMin: 0, x: 1 } }],
    ["a renewsAt that is not a calendar date", { renewsAt: "tomorrow" }],
    ["a fractional daysLeft", { daysLeft: 0.5 }],
    ["a negative daysLeft", { daysLeft: -1 }],
    // The key-set dimension must stay closed while the value dimension is added.
    ["a plan property the schema does not declare", { trialEndsAt: "2026-09-01" }],
  ]
  for (const [label, plan] of violations)
    test(`an inactive plan carrying ${label} is rejected, not silently discarded`, () => {
      expect(() => decodeAccountSummary(inactiveWire(plan))).toThrow()
      try {
        decodeAccountSummary(inactiveWire(plan))
      } catch (error) {
        expect(isContractIncompatibleError(error)).toBe(true)
      }
    })

  // The other side of the same judgement: tightening the value checks must not cost acceptance of
  // anything the schema permits. Exhaustive over every optional-property subset — 2^5 plan subsets
  // × 2^2 top-level discriminator subsets = 128 payloads, all schema-valid, all required to decode.
  test("every inactive payload the schema permits still decodes (exhaustive optional-property matrix)", () => {
    const planOptional: Array<[string, unknown]> = [
      ["name", "None"],
      ["window5h", { usedCredits: 0, limitCredits: 0, resetsInMin: 0 }],
      ["window7d", { usedCredits: 1, limitCredits: 2, resetsInMin: 3 }],
      ["renewsAt", "2026-09-01"],
      ["daysLeft", 0],
    ]
    const topOptional: Array<[string, unknown]> = [
      ["schema_version", 1],
      ["schema", "codepuppy.web-account.summary.v1"],
    ]
    let checked = 0
    for (let p = 0; p < 1 << planOptional.length; p++)
      for (let t = 0; t < 1 << topOptional.length; t++) {
        const plan: Record<string, unknown> = { id: "none", status: "none" }
        planOptional.forEach(([key, sample], i) => {
          if (p & (1 << i)) plan[key] = sample
        })
        const top: Record<string, unknown> = {}
        topOptional.forEach(([key, sample], i) => {
          if (t & (1 << i)) top[key] = sample
        })
        const decoded = decodeAccountSummary(
          JSON.stringify({
            ...top,
            balanceFen: 0,
            walletUsedFen: 0,
            plan,
            usage: { todayTokens: 0, weekTokens: 0, tasksThisMonth: 0 },
            usageSeries: [],
          }),
        )
        // Only what the inactive variant can represent survives; the validated rest is discarded.
        expect(Object.keys(decoded.plan).sort(), JSON.stringify(plan)).toEqual(
          plan.name === undefined ? ["id", "status"] : ["id", "name", "status"],
        )
        checked++
      }
    expect(checked).toBe(128)
  })

  test("a breaking upstream rename of a published field is rejected by the same decoder", async () => {
    const { value } = await accountSummaryFixture()
    const { balanceFen, ...rest } = value as Record<string, unknown>
    expect(() => decodeAccountSummary(JSON.stringify({ ...rest, balance_fen: balanceFen }))).toThrow()
    try {
      decodeAccountSummary(JSON.stringify({ ...rest, balance_fen: balanceFen }))
    } catch (error) {
      expect(isContractIncompatibleError(error)).toBe(true)
    }
  })
})

// #1853 / alpha-web#326: `balanceFen` is a SIGNED integer — a negative value is debt, reported as the
// ledger holds it. The verdicts come from the vectors alpha-web publishes for this schema (vendored
// with it), so the decoder is judged against the producer's own valid/invalid set, not a copy of it.
describe("alpha-web account-summary test vectors", () => {
  const vectorsDir = "contracts/web-account/testvectors"
  const vectorText = (file: string) => Bun.file(resolve(vendorRoot, vectorsDir, file)).text()
  const vectors = () =>
    Bun.file(resolve(vendorRoot, vectorsDir, "vectors.json")).json() as Promise<{
      valid: Array<{ file: string }>
      invalid: Array<{ file: string }>
    }>
  const decodeError = (text: string) => {
    try {
      decodeAccountSummary(text)
    } catch (error) {
      return error
    }
  }

  test("every published vector is accepted or rejected by the shipped decoder as the producer says", async () => {
    const { valid, invalid } = await vectors()
    for (const { file } of valid) expect(decodeError(await vectorText(file)), file).toBeUndefined()
    for (const { file } of invalid) expect(isContractIncompatibleError(decodeError(await vectorText(file))), file).toBe(true)
    // Real counts of what ran: a vector set that shrinks or empties is not a passing judgement.
    expect([valid.length, invalid.length]).toEqual([4, 12])
  })

  test("the in-debt vector decodes as the signed ledger value, never clamped to 0", async () => {
    expect(decodeAccountSummary(await vectorText("account-summary.in-debt.valid.json")).balanceFen).toBe(-50)
  })

  test("a balance that is not a safe integer is contract-incompatible", async () => {
    const debt = JSON.parse(await vectorText("account-summary.in-debt.valid.json")) as Record<string, unknown>
    const withBalance = (raw: string) => JSON.stringify({ ...debt, balanceFen: 0 }).replace('"balanceFen":0', `"balanceFen":${raw}`)
    expect(decodeAccountSummary(withBalance("0")).balanceFen).toBe(0)
    // -0.5 fractional, "10" string, null (what NaN serializes to), 1e999 (parses to Infinity), 2^53 + 2 (unsafe).
    for (const raw of ["-0.5", '"10"', "null", "1e999", "9007199254740994"])
      expect(isContractIncompatibleError(decodeError(withBalance(raw))), raw).toBe(true)
  })
})

// The mechanism, not another one-off judgement. The decoder screens each object against a key set;
// if upstream adds an optional property and that key set is not updated, the decoder silently
// becomes over-strict and starts rejecting conforming payloads — the exact defect that shipped
// twice on the inactive-plan branch. Binding each key set to the vendored schema's declared
// property set makes that drift a red gate at the moment the pin is bumped, rather than a
// production incident discovered by plan-less users.
describe("account decoder key sets are bound to the vendored schema", () => {
  const cases: Array<{ path: string[]; keys: string[] }> = [
    { path: [], keys: SUMMARY_KEYS },
    { path: ["plan"], keys: PLAN_KEYS },
    { path: ["plan", "window5h"], keys: WINDOW_KEYS },
    { path: ["plan", "window7d"], keys: WINDOW_KEYS },
    { path: ["usage"], keys: USAGE_KEYS },
    { path: ["usageSeries", "[]"], keys: SERIES_KEYS },
  ]

  test("every accepted key set equals the schema's declared property set", async () => {
    const schema = await accountSummarySchema()
    for (const { path, keys } of cases) {
      let node: JsonSchema | undefined = schema
      for (const step of path) node = step === "[]" ? node?.items : (node?.properties?.[step] as JsonSchema | undefined)
      const declared = Object.keys(node?.properties ?? {})
      const label = path.length === 0 ? "<root>" : path.join(".")
      expect(declared.length, `${label}: schema declares no properties — path is wrong`).toBeGreaterThan(0)
      expect([...declared].sort(), label).toEqual([...keys].sort())
    }
  })
})
