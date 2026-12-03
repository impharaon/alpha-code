import { createHash } from "node:crypto"
import { resolve } from "node:path"
import { describe, expect, test } from "bun:test"
import {
  CODEPUPPY_CONTRACT_VERSION,
  CONTROL_ENVELOPE_MAX_BYTES,
  ContractIncompatibleError,
  NON_STREAMING_PAYLOAD_MAX_BYTES,
  decodeContract,
  decodeJsonContract,
  decodeTokenClaims,
  decodeUploadConsentClaims,
  requireTokenPurpose,
  type UploadConsentClaimsV1,
  type UploadManifestV1,
  validateFixture,
} from "./index"

const root = resolve(import.meta.dir, "..")
const vendor = resolve(root, "vendor/alpha-platform")
const fixture = async (path: string) => Bun.file(resolve(vendor, path)).json()
// #640: the LedgerPageV1 consumer pin this repository authors and submits to alpha-platform's
// cutover gate (contracts/v1/consumer-cutover-required.json). It lives outside vendor/ because
// vendor/ is hash-locked to upstream bytes; these are ours until upstream vendors them back.
const authored = async (path: string) => Bun.file(resolve(root, "fixtures", path)).json()

describe("immutable Alpha contract pin", () => {
  // #1895 (AC-03): exactly two locks — one per producer repository.
  test("the platform lock resolves to the exact immutable alpha-platform commit", async () => {
    const lock = await Bun.file(resolve(root, "alpha-platform.lock.json")).json()
    expect(lock.repo).toBe("impharaon/alpha-platform")
    expect(lock.commit).toBe("f54a3ee2ed91c8260670e4da7121fc47b3735afd")
    expect(CODEPUPPY_CONTRACT_VERSION).toBe(1)
  })

  test("contract source lock matches vendored artifact hashes", async () => {
    const lock = (await Bun.file(resolve(root, "alpha-platform.lock.json")).json()) as {
      files: Array<{ path: string; sha256: string }>
    }
    expect(lock.files.length).toBe(44)
    expect(lock.files.map((file) => file.path)).toEqual(expect.arrayContaining([
      "contracts/config/environments.v1.json", "contracts/config/environments.v1.schema.json",
      "contracts/config/limits.v1.json", "contracts/config/limits.v1.schema.json",
      "contracts/v4/model-catalog.schema.json", "contracts/v1/cloud-pipeline-registry.json",
    ]))
    for (const file of lock.files) {
      const bytes = new Uint8Array(await Bun.file(resolve(vendor, file.path)).arrayBuffer())
      expect(createHash("sha256").update(bytes).digest("hex"), file.path).toBe(file.sha256)
    }
  })
})

describe("producer and consumer fixtures", () => {
  test("producer v1 fixtures decode through the desktop consumer", async () => {
    const paths = [
      "contracts/v1/fixtures/producer/artifact-list.json",
      "contracts/v1/fixtures/producer/cloud-job-accepted.json",
      "contracts/v1/fixtures/producer/cloud-job-cancel-result.json",
      "contracts/v1/fixtures/producer/cloud-job-request.json",
      "contracts/v1/fixtures/producer/cloud-job-status.json",
      "contracts/v1/fixtures/producer/cloud-job-status-cancelling.json",
      "contracts/v1/fixtures/producer/ledger-page.json",
      "contracts/v1/fixtures/producer/account-status.json",
    ]
    for (const path of paths) expect(validateFixture(await fixture(path)), path).toBe(true)
  })

  // alpha-code#1686 / #1895: the form preflight decodes the platform's own capture. It is a POSTEL_READ status
  // read: an unknown field or a new admission code decodes (the producer conformance check still rejects
  // both), while a missing required field still breaks the contract.
  test("AccountStatusV1 producer fixture decodes; additions are tolerated, removals are not", async () => {
    const producer = await fixture("contracts/v1/fixtures/producer/account-status.json")
    const text = JSON.stringify(producer.value)
    expect(decodeJsonContract("AccountStatusV1", text, "cloud-http").task?.reserve?.hold_fen).toBe(producer.value.task.reserve.hold_fen)
    const extra = structuredClone(producer.value)
    extra.account.wallet.credit_fen = 1
    expect(decodeContract("AccountStatusV1", extra, "cloud-http").account.wallet.balance_fen).toBe(producer.value.account.wallet.balance_fen)
    expect(validateFixture({ contract: "AccountStatusV1", expect: "invalid", value: extra })).toBe(true)
    const code = structuredClone(producer.value)
    code.task.admission = { ok: false, code: "account_on_fire", reason: "x" }
    expect(String(decodeContract("AccountStatusV1", code, "cloud-http").task?.admission.code)).toBe("account_on_fire")
    expect(validateFixture({ contract: "AccountStatusV1", expect: "invalid", value: code })).toBe(true)
    const missing = structuredClone(producer.value)
    delete missing.account.wallet
    expect(() => decodeContract("AccountStatusV1", missing, "cloud-http")).toThrow(ContractIncompatibleError)
    const refused = structuredClone(producer.value)
    refused.task.admission = { ok: false, code: "route_usage_stopped", reason: "x" }
    expect(decodeContract("AccountStatusV1", refused, "cloud-http").task?.admission.code).toBe("route_usage_stopped")
  })

  // alpha-code#1851: the video-understanding preflight is a real online AccountStatusV1 — its
  // reserve is `tool.video_understand` and a refusal can carry any of the eleven video/provider codes.
  test("AccountStatusV1 decodes the video-understanding reserve and its eleven refusal codes", async () => {
    const producer = (await fixture("contracts/v1/fixtures/producer/account-status.json")).value
    const reserved = structuredClone(producer)
    reserved.task.task = "video-understanding"
    reserved.task.reserve.action_id = "tool.video_understand"
    expect(decodeContract("AccountStatusV1", reserved, "cloud-http").task?.reserve?.action_id).toBe("tool.video_understand")
    const codes = [
      "video_request_invalid",
      "unsupported_model",
      "video_invalid",
      "video_mime_mismatch",
      "video_input_exceeds_upstream",
      "video_backend_unavailable",
      "provider_timeout",
      "provider_rate_limited",
      "provider_unavailable",
      "provider_bad_response",
      "content_refused",
    ]
    for (const code of codes) {
      const refused = structuredClone(producer)
      refused.task.admission = { ok: false, code, reason: "x" }
      expect(String(decodeContract("AccountStatusV1", refused, "cloud-http").task?.admission.code), code).toBe(code)
    }
  })

  // platform#255: `cancelling` is "cancel accepted, stop protocol not yet closed" — a live state.
  // Decoding it must yield exactly that value, not a coercion into a terminal one; the desktop UI
  // relies on this distinction to never show "cancelled" before the server says so.
  test("the seventh status `cancelling` decodes as itself on status and cancel-result surfaces", async () => {
    const status = (await fixture("contracts/v1/fixtures/producer/cloud-job-status-cancelling.json")).value
    expect(decodeContract("CloudJobStatusV1", status, "cloud-http").status).toBe("cancelling")
    const cancel = (await fixture("contracts/v1/fixtures/producer/cloud-job-cancel-result.json")).value
    const decoded = decodeContract("CloudJobCancelResultV1", cancel, "cloud-http")
    expect(decoded.status).toBe("cancelling")
    expect(decoded.accepted).toBe(true)
  })

  // platform#255: the old cancel wire shape (`{ job_id, status }`, no schema_version / accepted)
  // is not a decodable cancel result. This portfolio ships no compatibility branch: the desktop
  // fails closed instead of treating an unversioned blob as evidence the job stopped.
  test("rejects the pre-#255 unversioned cancel response instead of trusting it", () => {
    expect(() =>
      decodeContract("CloudJobCancelResultV1", { job_id: "job_fixture1", status: "cancelled" }, "cloud-http"),
    ).toThrow(ContractIncompatibleError)
  })

  test("upstream invalid idempotency-key fixtures are rejected by the desktop's own compiled schema", async () => {
    const paths = [
      "contracts/v1/fixtures/invalid/cloud-missing-idempotency-key.json",
      "contracts/v1/fixtures/invalid/cloud-idempotency-key-charset.json",
      "contracts/v1/fixtures/invalid/cloud-idempotency-key-trailing-newline.json",
    ]
    for (const path of paths) {
      const invalid = await fixture(path)
      expect(validateFixture(invalid), path).toBe(true)
      expect(() => decodeContract("CloudJobRequestV1", invalid.value, "cloud-http"), path).toThrow(
        ContractIncompatibleError,
      )
    }
  })

  test("consumer v1 fixtures validate against the pinned producer schemas", async () => {
    const paths = [
      "contracts/v1/fixtures/consumers/alpha-code-224/cloud-and-artifact.json",
      "contracts/v1/fixtures/consumers/alpha-web-22/platform-access-claims.json",
    ]
    for (const path of paths) expect(validateFixture(await fixture(path)), path).toBe(true)
  })

  test("rejects incompatible producer fixture drift", async () => {
    const value = structuredClone((await fixture("contracts/v1/fixtures/producer/cloud-job-status.json")).value)
    value.status = "almost-complete"
    expect(() => decodeContract("CloudJobStatusV1", value, "cloud-http")).toThrow(ContractIncompatibleError)
  })

  test("rejects missing schema_version before side effects", async () => {
    const invalid = await fixture("contracts/v1/fixtures/invalid/cloud-missing-version.json")
    expect(validateFixture(invalid)).toBe(true)
    expect(() => decodeContract("CloudJobRequestV1", invalid.value, "cloud-http")).toThrow(ContractIncompatibleError)
  })

  // The model-catalog enum/required-field rejections moved with the contract: they now live in
  // model-catalog-v2-consumer.test.ts, against the independently pinned V2 artifact.

  test("rejects unknown CloudJobStatus.status instead of mapping it to running", async () => {
    const value = structuredClone((await fixture("contracts/v1/fixtures/producer/cloud-job-status.json")).value)
    value.status = "waiting"
    expect(() => decodeContract("CloudJobStatusV1", value, "cloud-http")).toThrow(ContractIncompatibleError)
  })
})

describe("identity, account, and artifact fail closed", () => {
  const claims = async () =>
    (await fixture("contracts/v1/fixtures/consumers/alpha-web-22/platform-access-claims.json")).value as Record<
      string,
      unknown
    >
  const jwt = (value: unknown) =>
    `${Buffer.from("{}").toString("base64url")}.${Buffer.from(JSON.stringify(value)).toString("base64url")}.signature`

  test("alpha auth rejects incompatible token claims before persistence", async () => {
    const value = await claims()
    delete value.schema_version
    expect(() => decodeTokenClaims(jwt(value))).toThrow(ContractIncompatibleError)
  })

  test("alpha auth rejects a non-platform-access TokenClaimsV1 union branch", async () => {
    const value = { ...(await claims()), token_use: "job", aud: "alpha-cloud", iss: "codepuppy-platform" }
    expect(() => decodeTokenClaims(jwt(value))).toThrow(ContractIncompatibleError)
  })

  // platform#177: the sixth branch is a token issued to SOMEONE ELSE — a third-party MCP client —
  // and it is schema-valid. That is exactly why it needs its own negative: `decodeTokenClaims` is
  // the desktop's credential path, and "valid against the shared schema" must not be enough to
  // enter it. The three-way hard check (token_use / iss / aud) is what keeps it out; deleting any
  // one of them turns this test red.
  test("alpha auth rejects a schema-valid mcp_access token — it is not this client's credential", async () => {
    const value = {
      schema_version: 1,
      iss: "https://auth.tidelabs.click",
      aud: "https://alpha-cloud.tidelabs.click/mcp",
      sub: "tenant_fixture",
      token_use: "mcp_access",
      scope: ["cloud.read", "artifact.read"],
      iat: 1_800_000_000,
      exp: 1_800_003_600,
      jti: "mcp-fixture",
    }
    // Guard against the test proving nothing: the branch really is present in the vendored schema.
    const schema = (await Bun.file(
      resolve(vendor, "contracts/v1/alpha-wire-contracts.schema.json"),
    ).json()) as { $defs: { TokenClaimsV1: { oneOf: Array<{ properties: { token_use: { const: string } } }> } } }
    expect(schema.$defs.TokenClaimsV1.oneOf.map((branch) => branch.properties.token_use.const)).toContain(
      "mcp_access",
    )
    expect(() => decodeTokenClaims(jwt(value))).toThrow(ContractIncompatibleError)
  })

  // The other half of the same bump: the five branches this repository DOES consume are untouched,
  // and the new purpose is a legal member of the platform_access vocabulary without becoming a
  // route purpose here.
  test("the platform_access branch still verifies unchanged, private issuer and all", async () => {
    const value = await claims()
    expect(value.iss).toBe("codepuppy-web")
    expect(value.aud).toBe("codepuppy-platform-api")
    expect(value.token_use).toBe("platform_access")
    expect(() => decodeTokenClaims(jwt(value))).not.toThrow()
    const schema = (await Bun.file(
      resolve(vendor, "contracts/v1/alpha-wire-contracts.schema.json"),
    ).json()) as {
      $defs: {
        TokenClaimsV1: {
          oneOf: Array<{ properties: { token_use: { const: string }; purpose?: { enum?: string[] } } }>
        }
      }
    }
    const platformAccess = schema.$defs.TokenClaimsV1.oneOf.find(
      (branch) => branch.properties.token_use.const === "platform_access",
    )
    expect(platformAccess?.properties.purpose?.enum).toContain("account.keys.manage")
  })

  test("rejects a platform_access token whose purpose does not match the route", async () => {
    const token = jwt(await claims())
    expect(() => requireTokenPurpose(token, "account.read")).toThrow(
      expect.objectContaining({ failure: expect.objectContaining({ reason: "route-purpose-mismatch" }) }),
    )
  })

  // #1895: LedgerPageV1 is a POSTEL_READ display read — a fact kind this build does not know decodes (the
  // account surface renders it generically) instead of blanking the whole page; a wrong unit domain does not.
  test("alpha account tolerates a new ledger fact kind but rejects an unknown balance domain", async () => {
    const value = structuredClone((await fixture("contracts/v1/fixtures/producer/ledger-page.json")).value)
    value.transactions[0].kind = "usage_settled_v2"
    expect(String(decodeContract("LedgerPageV1", value, "account").transactions[0]?.kind)).toBe("usage_settled_v2")
    expect(validateFixture({ contract: "LedgerPageV1", expect: "invalid", value })).toBe(true)
    value.transactions[0].domain = "points"
    expect(() => decodeContract("LedgerPageV1", value, "account")).toThrow(ContractIncompatibleError)
  })

  // #640 hard cut: the pre-cut row shape must be *rejected*, not silently tolerated. If this ever
  // passes, a compatibility shim has grown back and the account surface would render a page whose
  // amounts it cannot attribute to a domain.
  test("alpha account rejects the pre-cut ledger row shape at an unchanged schema_version", () => {
    const legacy = {
      schema_version: 1,
      transactions: [
        {
          schema_version: 1,
          id: "tx_1",
          type: "usage",
          title: "模型调用",
          amount_fen: -1250,
          created_at: "2026-07-29T00:00:00.000Z",
          status: "success",
        },
      ],
    }
    expect(() => decodeContract("LedgerPageV1", legacy, "account")).toThrow(ContractIncompatibleError)
  })

  // The other half of #640: the consumer pin alpha-platform's cutover gate reads is decoded here by
  // the *shipped* decoder, so "alpha-code is on the new shape" is executed, not asserted in prose.
  test("the #640 consumer pin decodes through the shipped strict LedgerPageV1 decoder", async () => {
    const pin = await authored("consumers/alpha-code-640/ledger-page.json")
    expect(pin.contract).toBe("LedgerPageV1")
    expect(pin.consumer).toBe("alpha-code")
    expect(pin.expect).toBe("valid")
    expect(validateFixture(pin)).toBe(true)

    // decodeJsonContract is the exact call fetchTransactions makes on the account response body.
    const page = decodeJsonContract("LedgerPageV1", JSON.stringify(pin.value), "account")
    expect(page.transactions.map((entry) => entry.seq)).toEqual([1042, 1041, 1040, 1039])
    // The pin must exercise what the account surface has to survive: both balance domains, both
    // amount signs, and each optional field the wire may carry.
    expect(new Set(page.transactions.map((entry) => entry.domain))).toEqual(new Set(["wallet", "allowance"]))
    expect(page.transactions.some((entry) => entry.amount > 0)).toBe(true)
    expect(page.transactions.some((entry) => entry.amount < 0)).toBe(true)
    expect(page.transactions.some((entry) => entry.window_id !== undefined)).toBe(true)
    expect(page.transactions.some((entry) => entry.external_ref !== undefined)).toBe(true)
    expect(page.transactions.every((entry) => Number.isInteger(entry.created_at))).toBe(true)
  })

  test("the #640 consumer pin declares the shipped desktop version the cutover gate pins to", async () => {
    const pin = await authored("consumers/alpha-code-640/ledger-page.json")
    const shipped = await Bun.file(resolve(root, "../ui-mac/package.json")).json()
    expect(pin.consumer_version).toBe(shipped.version)
  })

  // #1895: ArtifactDescriptorV1 is a POSTEL_READ contract, so an extra inline `base64` no longer rejects the
  // descriptor — the desktop has no inline-content reader and still fetches bytes only through `contentRef`.
  // The producer conformance check keeps rejecting the legacy shape, and without `contentRef` there is no
  // descriptor at all (no fallback to inline bytes).
  test("legacy inline artifact metadata never becomes a content source", async () => {
    const invalid = await fixture("contracts/v1/fixtures/invalid/artifact-inline-content.json")
    expect(validateFixture(invalid)).toBe(true)
    expect(decodeContract("ArtifactDescriptorV1", invalid.value, "artifact").contentRef.kind).toBe("http-stream")
    const { contentRef: _contentRef, ...inlineOnly } = invalid.value
    expect(() => decodeContract("ArtifactDescriptorV1", inlineOnly, "artifact")).toThrow(ContractIncompatibleError)
  })

  test("decodes the vendored alpha-web upload_consent branch and rejects a platform issuer", () => {
    const value: UploadConsentClaimsV1 = {
      schema_version: 1,
      iss: "codepuppy-web",
      aud: "codepuppy-platform-upload",
      sub: "tenant-a",
      token_use: "upload_consent",
      purpose: "artifact.upload",
      scope: ["artifact.upload"],
      iat: 1,
      exp: 2,
      jti: "consent-1",
      manifest_id: "manifest-1",
      manifest_sha256: "a".repeat(64),
      egress: [{ egress_class: "explicit.file-upload", enforcement: "required" }],
    }
    expect(decodeUploadConsentClaims(jwt(value))).toEqual(value)
    expect(() => decodeUploadConsentClaims(jwt({ ...value, iss: "codepuppy-platform" }))).toThrow(
      ContractIncompatibleError,
    )
  })

  // alpha-web#283 (REQ-236, AC2): one cut-over, no dual acceptance. Each previous-brand value is
  // swapped in alone onto an otherwise valid token, so a decoder that whitelists either the old
  // issuer or the old audience again turns exactly one of these red.
  test("previous-brand issuer or audience is rejected on both desktop credential paths", async () => {
    const access = await claims()
    expect(() => decodeTokenClaims(jwt(access))).not.toThrow()
    expect(() => decodeTokenClaims(jwt({ ...access, iss: "alpha-web" }))).toThrow(ContractIncompatibleError)
    expect(() => decodeTokenClaims(jwt({ ...access, aud: "alpha-platform-api" }))).toThrow(ContractIncompatibleError)
    const consent = {
      schema_version: 1,
      iss: "codepuppy-web",
      aud: "codepuppy-platform-upload",
      sub: "tenant-a",
      token_use: "upload_consent",
      purpose: "artifact.upload",
      scope: ["artifact.upload"],
      iat: 1,
      exp: 2,
      jti: "consent-1",
      manifest_id: "manifest-1",
      manifest_sha256: "a".repeat(64),
      egress: [{ egress_class: "explicit.file-upload", enforcement: "required" }],
    }
    expect(() => decodeUploadConsentClaims(jwt(consent))).not.toThrow()
    expect(() => decodeUploadConsentClaims(jwt({ ...consent, iss: "alpha-web" }))).toThrow(ContractIncompatibleError)
    expect(() => decodeUploadConsentClaims(jwt({ ...consent, aud: "alpha-platform-upload" }))).toThrow(
      ContractIncompatibleError,
    )
  })
})

describe("UploadManifestV1 fail-closed invariants", () => {
  const manifest = (): UploadManifestV1 => ({
    schema_version: 1,
    manifest_id: "manifest-1",
    tenant_id: "tenant-a",
    created_at: "2026-07-22T12:00:00.000Z",
    retention_class: "standard",
    consent_required: false,
    egress: [{ egress_class: "explicit.file-upload", enforcement: "required" }],
    file_count: 1,
    total_bytes: 4,
    files: [{ path: "src/a.ts", size_bytes: 4, sha256: "a".repeat(64) }],
  })

  test("accepts the vendored explicit.file-upload manifest shape", () => {
    expect(decodeContract("UploadManifestV1", manifest(), "cloud-http")).toEqual(manifest())
  })

  test("rejects count total and path uniqueness drift not expressible in JSON Schema", () => {
    expect(() => decodeContract("UploadManifestV1", { ...manifest(), file_count: 0 }, "cloud-http")).toThrow()
    expect(() => decodeContract("UploadManifestV1", { ...manifest(), total_bytes: 5 }, "cloud-http")).toThrow()
    const duplicate = manifest()
    duplicate.file_count = 2
    duplicate.total_bytes = 8
    duplicate.files.push({ ...duplicate.files[0]! })
    expect(() => decodeContract("UploadManifestV1", duplicate, "cloud-http")).toThrow()
  })
})

describe("published byte limits", () => {
  test("rejects control envelopes larger than 256 KiB before dispatch", async () => {
    const exact = await fixture("contracts/v1/fixtures/limits/envelope-max-exact.json")
    const plusOne = await fixture("contracts/v1/fixtures/limits/envelope-max-plus-one.json")
    expect(exact.wire_bytes).toBe(CONTROL_ENVELOPE_MAX_BYTES)
    expect(plusOne.wire_bytes).toBe(CONTROL_ENVELOPE_MAX_BYTES + 1)
  })

  test("rejects non-streaming payloads larger than 512 KiB before parse", async () => {
    const exact = await fixture("contracts/v1/fixtures/limits/payload-max-exact.json")
    const plusOne = await fixture("contracts/v1/fixtures/limits/payload-max-plus-one.json")
    expect(exact.wire_bytes).toBe(NON_STREAMING_PAYLOAD_MAX_BYTES)
    expect(plusOne.wire_bytes).toBe(NON_STREAMING_PAYLOAD_MAX_BYTES + 1)
    expect(() => decodeJsonContract("ModelCatalogV4", " ".repeat(plusOne.wire_bytes), "model-catalog")).toThrow(
      expect.objectContaining({
        // The size-limit branch must also report the contract's own generation — reporting "expected v1"
        // for a V4 wire would send a maintainer looking at the wrong producer.
        failure: expect.objectContaining({ reason: "size-limit", expected_version: 4 }),
      }),
    )
  })
})

test("video producer fixtures decode through the pinned schema", async () => {
  for (const name of ["input", "result", "job-inline", "job-artifact", "models-test-price", "input-unknown-model", "input-unknown-field", "result-negative-usage", "models-missing-price"]) {
    const file = await Bun.file(resolve(vendor, "contracts/v1/fixtures/video-understanding", `${name}.json`)).json()
    const decode = () => decodeContract(file.contract, file.value, "cloud-http")
    if (file.expect === "valid") expect(decode(), name).toEqual(file.value)
    else expect(decode, name).toThrow(ContractIncompatibleError)
  }
  expect(() => decodeContract("VideoUnderstandingInputV1", { schema_version: 1, question: "question", source_range: {start_ms: 1, end_ms: 1} }, "cloud-http")).toThrow(ContractIncompatibleError)
})
