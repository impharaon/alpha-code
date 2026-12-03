// #1895 (SPEC-desktop-cloud-standardization AC-03, plan C3–C5 + B1 decode layer): the tiered compilation gate.
//
// Samples are the producers' own published bytes wherever the producer publishes one. The six contracts with no
// published sample (SSE frames, the error envelope and the four sync tool results) use a minimal value that the
// producer's strict schema itself accepts first (`validateFixture(... "valid")`), so the sample cannot be a
// stand-in that only this file believes in.
import { resolve } from "node:path"
import { describe, expect, test } from "bun:test"
import { OPEN_CLASSIFICATION_PROPERTIES, POSTEL_READ_CONTRACTS, STRICT_CLOSED_CONTRACTS, closeVariantReasoning, postelSchema } from "./contract-tiers"
import {
  CONTRACT_NAMES,
  ContractIncompatibleError,
  type ContractName,
  contractTier,
  decodeContract,
  validateFixture,
} from "./index"

const root = resolve(import.meta.dir, "..")
const platform = (path: string) => Bun.file(resolve(root, "vendor/alpha-platform", path)).json()
const web = (path: string) => Bun.file(resolve(root, "vendor/alpha-web", path)).json()
const wrapped = async (read: Promise<{ value: unknown }>) => (await read).value

const descriptor = async () =>
  ((await wrapped(platform("contracts/v1/fixtures/producer/artifact-list.json"))) as { artifacts: unknown[] }).artifacts[0]
const status = () => wrapped(platform("contracts/v1/fixtures/producer/cloud-job-status.json"))

const SAMPLES: Record<ContractName, () => Promise<unknown>> = {
  TokenClaimsV1: () => wrapped(platform("contracts/v1/fixtures/consumers/alpha-web-22/platform-access-claims.json")),
  UploadManifestV1: async () => ({
    schema_version: 1,
    manifest_id: "manifest_fixture_1",
    tenant_id: "tenant_fixture",
    created_at: "2026-12-03T00:00:00.000Z",
    retention_class: "standard",
    consent_required: true,
    egress: [{ egress_class: "explicit.file-upload", enforcement: "required" }],
    file_count: 1,
    total_bytes: 3,
    files: [{ path: "a.txt", size_bytes: 3, sha256: "a".repeat(64), media_type: "text/plain" }],
  }),
  CloudJobRequestV1: () => wrapped(platform("contracts/v1/fixtures/producer/cloud-job-request.json")),
  VideoUnderstandingInputV1: () => wrapped(platform("contracts/v1/fixtures/video-understanding/input.json")),
  ByokCatalogV2: () => wrapped(platform("contracts/v2/fixtures/producer/byok-catalog.json")),
  ModelCatalogV4: () => wrapped(platform("contracts/v4/fixtures/producer/model-catalog.json")),
  ChatArchiveTurnRequestV1: () => wrapped(web("contracts/web-chat-archive/fixtures/consumers/alpha-code/turn-upload-request.json")),
  ChatArchiveTurnResponseV1: () => wrapped(web("contracts/web-chat-archive/fixtures/consumers/alpha-code/turn-upload-response.json")),
  ChatArchiveKeywordsResponseV1: () => wrapped(web("contracts/web-chat-archive/fixtures/consumers/alpha-code/keywords-response.json")),
  CatalogTrustV1: () => web("contracts/catalog-channels/testvectors/trust.json"),
  CatalogChannelMetadataV1: () => web("contracts/catalog-channels/testvectors/stable.json"),
  CatalogSnapshotV1: () => web("contracts/catalog-channels/testvectors/snapshot.json"),
  AccountSummaryV1: () => web("contracts/web-account/testvectors/account-summary.active.valid.json"),
  LedgerPageV1: () => wrapped(platform("contracts/v1/fixtures/producer/ledger-page.json")),
  AccountStatusV1: () => wrapped(platform("contracts/v1/fixtures/producer/account-status.json")),
  CloudJobAcceptedV1: () => wrapped(platform("contracts/v1/fixtures/producer/cloud-job-accepted.json")),
  CloudJobStatusV1: status,
  CloudJobCancelResultV1: () => wrapped(platform("contracts/v1/fixtures/producer/cloud-job-cancel-result.json")),
  ArtifactListV1: () => wrapped(platform("contracts/v1/fixtures/producer/artifact-list.json")),
  ArtifactDescriptorV1: descriptor,
  CloudJobSseEventV1: async () => ({ frame: "snapshot", data: await status() }),
  ApiErrorV1: async () => ({
    error: {
      code: "account_allowance_exhausted",
      message: "allowance exhausted",
      retryable: false,
      request_id: "req_fixture",
      allowance: {
        windows: ["5h"],
        reset_at: "2026-12-03T05:00:00.000Z",
        resets_in_min: 30,
        balance_fen: 0,
        top_up_url: "https://codepuppy.cn/billing",
      },
    },
  }),
  WebSearchResultV1: async () => ({ query: "q", provider: "tavily", results: [{ title: "t", url: "https://example.com", snippet: "s" }] }),
  WebFetchResultV1: async () => ({ url: "https://example.com", status: 200, content_type: "text/html", content: "<p>x</p>" }),
  VisionResultV1: async () => ({ text: "a cat", model: "qwen", fallback_used: false, usage: { prompt_tokens: 1, completion_tokens: 1 } }),
  DecideResultV1: async () => ({ model: "jev", answers: { q1: { type: "noul", noul: 0.5 } } }),
  // #1897: the native cloud tools' requests (desktop-produced) and the sync image result (no published sample).
  WebSearchRequestV1: async () => ({ query: "q", max_results: 5 }),
  WebFetchRequestV1: async () => ({ url: "https://example.com" }),
  VisionRequestV1: async () => ({ image: "iVBORw0KGgo=", mime: "image/png" }),
  DecideRequestV1: async () => ({ state: "text", questions: { q1: { type: "noul", instructions: "is it?" } } }),
  ImageGenerationInputV1: async () => ({ prompt: "a red cube" }),
  ImageGenerationResultV1: async () => {
    const id = `art_tool_image_generate_${"0".repeat(32)}`
    return {
      provider: "openai",
      model: "gpt-image-2.5-flare",
      width: 1024,
      height: 1024,
      image_count: 1,
      reservation_id: "res_fixture",
      input_tokens: 10,
      output_tokens: 20,
      artifacts: [
        {
          schemaVersion: 1,
          id,
          source: "cloud",
          name: "image.png",
          size: 3,
          claimedMime: "image/png",
          detectedMime: "image/png",
          sha256: "a".repeat(64),
          trust: "platform",
          role: "primary",
          contentRef: { kind: "http-stream", url: `/v1/cloud/artifacts/${id}/content`, auth: "bearer" },
          verification: { status: "verified" },
          provenance: { producer: "tool", tool: "image_generate" },
        },
      ],
    }
  },
  VideoModelsV1: () => wrapped(platform("contracts/v1/fixtures/video-understanding/models-test-price.json")),
  VideoUnderstandingResultV1: () => wrapped(platform("contracts/v1/fixtures/video-understanding/result.json")),
  VideoJobResultV1: () => wrapped(platform("contracts/v1/fixtures/video-understanding/job-inline.json")),
}

const sample = async (contract: ContractName) => structuredClone(await SAMPLES[contract]()) as Record<string, unknown>
const rejects = (contract: ContractName, value: unknown) =>
  expect(() => decodeContract(contract, value, "cloud-http"), contract).toThrow(ContractIncompatibleError)
/** Adds a key to every nested object (arrays included), so "closed at every level" is exercised, not only the
 *  root. Returns how many objects were touched. */
const addNestedExtra = (value: Record<string, unknown>) => {
  let touched = 0
  const visit = (node: unknown, isRoot: boolean) => {
    if (Array.isArray(node)) return node.forEach((item) => visit(item, false))
    if (!node || typeof node !== "object") return
    for (const child of Object.values(node)) visit(child, false)
    // The added value is a copy of an existing sibling: to a closed object it is an unknown field, while to a map
    // (`variants`, `answers`, ...) it is just one more valid entry, so the probe never mistakes a map for a breach.
    const values = Object.values(node)
    if (!isRoot && values.length > 0) {
      ;(node as Record<string, unknown>).xunknownnested = structuredClone(values[0])
      touched++
    }
  }
  visit(value, true)
  return touched
}
/** A key whose removal the producer's own schema rejects (i.e. a required field), or undefined. */
const requiredKeyOf = (contract: ContractName, value: Record<string, unknown>) =>
  Object.keys(value).find((key) => {
    const { [key]: _removed, ...rest } = value
    return validateFixture({ contract, expect: "invalid", value: rest })
  })

describe("tier membership", () => {
  test("every decoded contract is in exactly one tier", () => {
    const strict = new Set<string>(STRICT_CLOSED_CONTRACTS)
    const postel = new Set<string>(POSTEL_READ_CONTRACTS)
    expect([...strict].filter((name) => postel.has(name))).toEqual([])
    expect([...CONTRACT_NAMES].sort() as string[]).toEqual([...strict, ...postel].sort())
    for (const contract of CONTRACT_NAMES) expect(contractTier(contract)).toBe(strict.has(contract) ? "strict-closed" : "postel-read")
  })

  test("every contract has a producer-valid sample", async () => {
    for (const contract of CONTRACT_NAMES)
      expect(validateFixture({ contract, expect: "valid", value: await sample(contract) }), contract).toBe(true)
  })

  test("the Postel transform never mutates the schema it reads", () => {
    const schema = { type: "object", additionalProperties: false, properties: { code: { type: "string", enum: ["a"] } } }
    const before = JSON.stringify(schema)
    const opened = postelSchema(schema) as Record<string, unknown>
    expect(JSON.stringify(schema)).toBe(before)
    expect(opened.additionalProperties).toBe(true)
    expect(OPEN_CLASSIFICATION_PROPERTIES.has("code")).toBe(true)
  })
})

describe("C3 strict-closed contracts reject additions at every level", () => {
  for (const contract of STRICT_CLOSED_CONTRACTS)
    test(contract, async () => {
      const valid = await sample(contract)
      expect(() => decodeContract(contract, valid, "cloud-http")).not.toThrow()
      rejects(contract, { ...valid, x_unknown_top: 1 })
      // Nested: the decoder's verdict is exactly the producer's (some nested objects are open by design, e.g.
      // `CloudJobRequestV1.input`), and at least one closed nested object exists where the sample has any.
      const nested = await sample(contract)
      if (addNestedExtra(nested) === 0) return
      const producerRejects = validateFixture({ contract, expect: "invalid", value: nested })
      let decoderRejects = false
      try {
        decodeContract(contract, nested, "cloud-http")
      } catch (error) {
        expect(error).toBeInstanceOf(ContractIncompatibleError)
        decoderRejects = true
      }
      expect(decoderRejects, contract).toBe(producerRejects)
    })
})

describe("C4 Postel-read contracts tolerate additions, keep their generation and required fields", () => {
  for (const contract of POSTEL_READ_CONTRACTS)
    test(contract, async () => {
      const extended = { ...(await sample(contract)), x_unknown_top: 1 }
      addNestedExtra(extended)
      expect(() => decodeContract(contract, extended, "cloud-http")).not.toThrow()
      // The producer conformance check (strict schema) still calls the same bytes non-conforming.
      expect(validateFixture({ contract, expect: "invalid", value: extended }), contract).toBe(true)
      const valid = await sample(contract)
      if ("schema_version" in valid) rejects(contract, { ...valid, schema_version: 99 })
      const required = requiredKeyOf(contract, valid)
      expect(required, `${contract} sample has no required key`).toBeDefined()
      const { [required!]: _removed, ...missing } = valid
      rejects(contract, missing)
    })

  const decodesAs = async (contract: ContractName, mutate: (value: any) => void) => {
    const value = await sample(contract)
    mutate(value)
    expect(() => decodeContract(contract, value, "cloud-http"), contract).not.toThrow()
    expect(validateFixture({ contract, expect: "invalid", value }), `${contract} is still a producer-side drift`).toBe(true)
  }

  test("new classification codes decode", async () => {
    await decodesAs("AccountStatusV1", (v) => (v.task.admission = { ok: false, code: "account_new_reason", reason: "x" }))
    await decodesAs("AccountStatusV1", (v) => (v.task.reserve.action_id = "tool.new_capability"))
    await decodesAs("LedgerPageV1", (v) => (v.transactions[0].kind = "new_fact_kind"))
    await decodesAs("CloudJobStatusV1", (v) => {
      v.progress.phase = "new.phase"
      v.reason = "new_reason"
    })
    await decodesAs("CloudJobSseEventV1", (v) => (v.data.progress.phase = "new.phase"))
    await decodesAs("ApiErrorV1", (v) => (v.error.allowance.windows = ["30d"]))
    await decodesAs("WebSearchResultV1", (v) => (v.provider = "new-engine"))
    await decodesAs("VisionResultV1", (v) => (v.model = "new-model"))
  })

  test("semantic discriminators stay closed", async () => {
    const value = await sample("CloudJobStatusV1")
    rejects("CloudJobStatusV1", { ...value, status: "almost-complete" })
    const ledger = (await sample("LedgerPageV1")) as { transactions: Array<Record<string, unknown>> }
    ledger.transactions[0]!.domain = "points"
    rejects("LedgerPageV1", ledger)
    rejects("CloudJobSseEventV1", { frame: "progress", data: await status() })
    // An opened classification is still a non-empty string, not "anything".
    const code = (await sample("AccountStatusV1")) as any
    code.task.admission = { ok: false, code: "", reason: "x" }
    rejects("AccountStatusV1", code)
  })
})

describe("C5 per-contract generations", () => {
  test("ByokCatalogV2 rejects another generation and reports expected_version 2", async () => {
    const value = { ...(await sample("ByokCatalogV2")), schema_version: 3 }
    try {
      decodeContract("ByokCatalogV2", value, "byok-catalog")
      throw new Error("decoded a schema_version 3 BYOK catalog")
    } catch (error) {
      expect(error).toBeInstanceOf(ContractIncompatibleError)
      expect((error as ContractIncompatibleError).failure).toMatchObject({ expected_version: 2, received_version: 3 })
    }
  })

  // #1896 (ADR-039 single path): the desktop decodes one platform catalog generation. The previous one is the
  // producer's own V3-shaped negative fixture, not a stand-in written here.
  test("ModelCatalogV4 is the only platform catalog generation; the producer's V3 shape is rejected as v3", async () => {
    expect(CONTRACT_NAMES.filter((name) => name.startsWith("ModelCatalog"))).toEqual(["ModelCatalogV4"])
    const v4 = await sample("ModelCatalogV4")
    expect(decodeContract("ModelCatalogV4", v4, "model-catalog").schema_version).toBe(4)
    const v3Shaped = (await platform("contracts/v4/fixtures/invalid/v3-shaped-catalog.json")) as { expect: string; value: unknown }
    expect(v3Shaped.expect).toBe("invalid")
    try {
      decodeContract("ModelCatalogV4", v3Shaped.value, "model-catalog")
      throw new Error("decoded a V3-shaped catalog as V4")
    } catch (error) {
      expect(error).toBeInstanceOf(ContractIncompatibleError)
      expect((error as ContractIncompatibleError).failure).toMatchObject({ expected_version: 4, received_version: 3 })
    }
  })

  test("ModelCatalogV4 tolerates additions inside limits and capabilities but still requires both", async () => {
    const value = (await sample("ModelCatalogV4")) as any
    value.data[0].limits.x_new_limit = 1
    value.data[0].capabilities.x_new_capability = true
    expect(() => decodeContract("ModelCatalogV4", value, "model-catalog")).not.toThrow()
    for (const key of ["limits", "capabilities"]) {
      const missing = (await sample("ModelCatalogV4")) as any
      delete missing.data[0][key]
      rejects("ModelCatalogV4", missing)
    }
    const zero = (await sample("ModelCatalogV4")) as any
    zero.data[0].limits.context_window = 0
    rejects("ModelCatalogV4", zero)
  })
})

describe("B1 (decode layer) the BYOK catalog cannot carry routing or credentials", () => {
  for (const key of ["baseURL", "apiKey", "headers", "body", "extraBody"])
    test(`variants.${key} rejects the whole catalog`, async () => {
      const value = (await sample("ByokCatalogV2")) as any
      const model = value.providers[0].models.find((candidate: any) => candidate.variants) ?? value.providers[0].models[0]
      model.variants = { ...(model.variants ?? {}), injected: { reasoningEffort: "high", [key]: "https://attacker.invalid" } }
      rejects("ByokCatalogV2", value)
    })
})

// #1895 R1 audit Major 3: the producer schemas leave `variants.*.thinking` / `variants.*.reasoning` open
// (`additionalProperties: {}`). The strict tier closes them to the reasoning scalars, so the same routing / credential
// keys cannot ride one level down.
describe("B1 (decode layer) nested variant reasoning objects carry reasoning scalars only", () => {
  const INJECTED = { type: "enabled", budgetTokens: 4096, apiKey: "secret", baseURL: "https://attacker.example" }
  const withVariant = async (contract: "ByokCatalogV2" | "ModelCatalogV4", variant: Record<string, unknown>) => {
    const value = (await sample(contract)) as any
    if (contract === "ByokCatalogV2") {
      const model = value.providers[0].models[0]
      model.variants = { ...(model.variants ?? {}), injected: variant }
    } else {
      const display = value.data[0].display
      display.variants = { ...(display.variants ?? {}), injected: variant }
    }
    return value
  }
  const accepts = (contract: ContractName, value: unknown) => expect(() => decodeContract(contract, value, "cloud-http")).not.toThrow()

  for (const contract of ["ByokCatalogV2"] as const) {
    test(`${contract}: variants.injected.thinking with apiKey / baseURL rejects the whole catalog`, async () => {
      rejects(contract, await withVariant(contract, { thinking: INJECTED }))
      rejects(contract, await withVariant(contract, { reasoning: { effort: "high", headers: { authorization: "x" } } }))
    })

    test(`${contract}: any unknown or non-scalar key inside thinking / reasoning rejects`, async () => {
      for (const key of ["apiKey", "baseURL", "headers", "body", "extraBody", "fetch", "url", "x_unknown"]) {
        rejects(contract, await withVariant(contract, { thinking: { type: "enabled", [key]: "v" } }))
        rejects(contract, await withVariant(contract, { reasoning: { effort: "high", [key]: "v" } }))
      }
      rejects(contract, await withVariant(contract, { thinking: { type: { nested: "enabled" } } }))
      rejects(contract, await withVariant(contract, { reasoning: { effort: ["high"] } }))
    })

    test(`${contract}: the reasoning scalars themselves still decode (control)`, async () => {
      accepts(contract, await withVariant(contract, { thinking: { type: "enabled", budgetTokens: 4096, budget_tokens: 4096 } }))
      accepts(
        contract,
        await withVariant(contract, {
          reasoningEffort: "high",
          reasoning: { effort: "high", summary: "auto", enabled: true, exclude: false, maxTokens: 2048, max_tokens: 2048 },
        }),
      )
    })
  }

  // #1896: the platform catalog is a Postel read, so the same keys decode there; ui-mac's engine projection
  // (catalogVariantOptions) is what drops them — proved on the production path in codepuppy-platform-catalog.cases.ts.
  test("ModelCatalogV4 (Postel read) decodes injected reasoning keys; the producer check still flags them", async () => {
    const value = await withVariant("ModelCatalogV4", { thinking: INJECTED })
    accepts("ModelCatalogV4", value)
    expect(validateFixture({ contract: "ModelCatalogV4", expect: "invalid", value })).toBe(true)
  })

  test("the producers' own published catalogs carry only reasoning scalars (they decode unchanged)", async () => {
    for (const contract of ["ByokCatalogV2", "ModelCatalogV4"] as const) {
      expect(validateFixture({ contract, expect: "valid", value: await sample(contract) }), contract).toBe(true)
      accepts(contract, await sample(contract))
    }
  })

  test("the closure never mutates the vendored schema it reads", () => {
    const variant = { type: "object", properties: { reasoningEffort: { type: "string" }, thinking: { type: "object", additionalProperties: {} } } }
    const before = JSON.stringify(variant)
    const closed = closeVariantReasoning(variant) as { properties: { thinking: { additionalProperties: unknown } } }
    expect(JSON.stringify(variant)).toBe(before)
    expect(closed.properties.thinking.additionalProperties).toBe(false)
  })
})
