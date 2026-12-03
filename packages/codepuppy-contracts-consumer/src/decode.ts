import Ajv2020 from "ajv/dist/2020.js"
import addFormats from "ajv-formats"
// #1895: two producer pins, one vendor subtree each (alpha-platform.lock.json / alpha-web.lock.json).
import artifactDescriptorSchema from "../vendor/alpha-platform/contracts/v1/artifact-descriptor.schema.json"
import wireSchema from "../vendor/alpha-platform/contracts/v1/alpha-wire-contracts.schema.json"
import limits from "../vendor/alpha-platform/contracts/v1/limits.json"
import videoSchema from "../vendor/alpha-platform/contracts/v1/video-understanding.schema.json"
import byokCatalogV2Schema from "../vendor/alpha-platform/contracts/v2/byok-catalog.schema.json"
import modelCatalogV4Schema from "../vendor/alpha-platform/contracts/v4/model-catalog.schema.json"
import catalogChannelMetadataSchema from "../vendor/alpha-web/contracts/catalog-channels/channel-metadata.v1.schema.json"
import catalogSnapshotSchema from "../vendor/alpha-web/contracts/catalog-channels/snapshot.v1.schema.json"
import catalogTrustSchema from "../vendor/alpha-web/contracts/catalog-channels/trust.v1.schema.json"
import accountSummarySchema from "../vendor/alpha-web/contracts/web-account/account-summary.v1.schema.json"
import chatArchiveKeywordsSchema from "../vendor/alpha-web/contracts/web-chat-archive/keywords-response.v1.schema.json"
import chatArchiveTurnRequestSchema from "../vendor/alpha-web/contracts/web-chat-archive/turn-upload-request.v1.schema.json"
import chatArchiveTurnResponseSchema from "../vendor/alpha-web/contracts/web-chat-archive/turn-upload-response.v1.schema.json"
import { POSTEL_READ_CONTRACTS, STRICT_CLOSED_CONTRACTS, closeVariantReasoning, postelSchema } from "./contract-tiers"
import { ContractIncompatibleError, type ContractSurface } from "./error"
import type { ContractValues, RoutePurpose, TokenClaimsV1, UploadConsentClaimsV1 } from "./types"

export const CODEPUPPY_CONTRACT_VERSION = 1 as const
export const CONTROL_ENVELOPE_MAX_BYTES = limits.CONTROL_ENVELOPE_MAX_BYTES
export const NON_STREAMING_PAYLOAD_MAX_BYTES = limits.NON_STREAMING_PAYLOAD_MAX_BYTES

const SCHEMAS = [
  artifactDescriptorSchema,
  wireSchema,
  videoSchema,
  modelCatalogV4Schema,
  byokCatalogV2Schema,
  accountSummarySchema,
  chatArchiveTurnRequestSchema,
  chatArchiveTurnResponseSchema,
  chatArchiveKeywordsSchema,
  catalogTrustSchema,
  catalogChannelMetadataSchema,
  catalogSnapshotSchema,
]

// Where each contract lives. #681 / #1896 hard cuts: there is no ModelCatalogV1/V2/V3 entry — "the desktop no longer
// decodes previous generations" is a property of this table, not a claim in a comment.
const REFS: Record<ContractName, string> = {
  VideoUnderstandingInputV1: "video-understanding.schema.json#/$defs/VideoUnderstandingInputV1",
  VideoModelsV1: "video-understanding.schema.json#/$defs/VideoModelsV1",
  VideoUnderstandingResultV1: "video-understanding.schema.json#/$defs/VideoUnderstandingResultV1",
  VideoJobResultV1: "video-understanding.schema.json#/$defs/VideoJobResultV1",
  TokenClaimsV1: "alpha-wire-contracts.schema.json#/$defs/TokenClaimsV1",
  UploadManifestV1: "alpha-wire-contracts.schema.json#/$defs/UploadManifestV1",
  LedgerPageV1: "alpha-wire-contracts.schema.json#/$defs/LedgerPageV1",
  ModelCatalogV4: "model-catalog.v4.schema.json",
  // `#1556`: the BYOK preset catalog closes every object, so a document carrying an endpoint / key name /
  // adapter (`baseURL`, `keyEnv`, `compat`, `npm`) is rejected whole — those stay in ui-mac byok-adapters.ts.
  ByokCatalogV2: "byok-catalog.v2.schema.json",
  CloudJobRequestV1: "alpha-wire-contracts.schema.json#/$defs/CloudJobRequestV1",
  CloudJobAcceptedV1: "alpha-wire-contracts.schema.json#/$defs/CloudJobAcceptedV1",
  CloudJobStatusV1: "alpha-wire-contracts.schema.json#/$defs/CloudJobStatusV1",
  CloudJobSseEventV1: "alpha-wire-contracts.schema.json#/$defs/CloudJobSseEventV1",
  // #400 / platform#255: the server-side decidable cancel outcome; nothing is shown as cancelled without it.
  CloudJobCancelResultV1: "alpha-wire-contracts.schema.json#/$defs/CloudJobCancelResultV1",
  ArtifactListV1: "alpha-wire-contracts.schema.json#/$defs/ArtifactListV1",
  ArtifactDescriptorV1: "artifact-descriptor.schema.json",
  // #1686 / platform#582: the read-only preflight of a cloud task form (GET /v1/cloud/account-status).
  AccountStatusV1: "alpha-wire-contracts.schema.json#/$defs/AccountStatusV1",
  ApiErrorV1: "alpha-wire-contracts.schema.json#/$defs/ApiErrorV1",
  WebSearchResultV1: "alpha-wire-contracts.schema.json#/$defs/WebSearchResultV1",
  WebFetchResultV1: "alpha-wire-contracts.schema.json#/$defs/WebFetchResultV1",
  VisionResultV1: "alpha-wire-contracts.schema.json#/$defs/VisionResultV1",
  DecideResultV1: "alpha-wire-contracts.schema.json#/$defs/DecideResultV1",
  // #1897: native cloud tool requests (desktop-produced, strict) and the sync image result (Postel).
  WebSearchRequestV1: "alpha-wire-contracts.schema.json#/$defs/WebSearchRequestV1",
  WebFetchRequestV1: "alpha-wire-contracts.schema.json#/$defs/WebFetchRequestV1",
  VisionRequestV1: "alpha-wire-contracts.schema.json#/$defs/VisionRequestV1",
  DecideRequestV1: "alpha-wire-contracts.schema.json#/$defs/DecideRequestV1",
  ImageGenerationInputV1: "alpha-wire-contracts.schema.json#/$defs/ImageGenerationInputV1",
  ImageGenerationResultV1: "alpha-wire-contracts.schema.json#/$defs/ImageGenerationResultV1",
  AccountSummaryV1: accountSummarySchema.$id,
  ChatArchiveTurnRequestV1: chatArchiveTurnRequestSchema.$id,
  ChatArchiveTurnResponseV1: chatArchiveTurnResponseSchema.$id,
  ChatArchiveKeywordsResponseV1: chatArchiveKeywordsSchema.$id,
  CatalogTrustV1: catalogTrustSchema.$id,
  CatalogChannelMetadataV1: catalogChannelMetadataSchema.$id,
  CatalogSnapshotV1: catalogSnapshotSchema.$id,
}

/** Every contract this package decodes (the keys of the location table). */
export const CONTRACT_NAMES = Object.keys(REFS) as ContractName[]

type Validator = ((value: unknown) => boolean) & { errors?: unknown }
const createAjv = (postel: boolean) => {
  // The Postel copy rewrites enums as `anyOf` siblings of scalar bounds, which strictTypes would flag; every
  // other strict-mode check still applies to it.
  const ajv = new Ajv2020({ strict: true, strictTypes: !postel, allErrors: true })
  addFormats(ajv)
  // The strict tier also closes the open reasoning sub-objects of a model variant (closeVariantReasoning, #1895 R1).
  for (const schema of SCHEMAS) ajv.addSchema(postel ? postelSchema(schema) : closeVariantReasoning(schema))
  return ajv
}

// Ajv compiles schemas with `new Function` (runtime eval). Building the validators eagerly at module load would
// run that eval the moment this module is imported — fatal in the renderer, whose CSP forbids `unsafe-eval`.
// Build them lazily on first use so the import itself never evals; the main process is unaffected.
//
// `producer` validators compile the strict schemas for every contract (the vendored bytes, with only the variant
// reasoning sub-objects closed): they are the producer conformance check behind `validateFixture`. `decoders` choose the tier: a POSTEL_READ contract decodes through
// its opened copy, everything else through the strict schema.
function buildValidators() {
  const strict = createAjv(false)
  const postel = createAjv(true)
  const producer = {} as Record<ContractName, Validator>
  const decoders = {} as Record<ContractName, Validator>
  const postelSet = new Set<string>(POSTEL_READ_CONTRACTS)
  for (const contract of Object.keys(REFS) as ContractName[]) {
    producer[contract] = strict.compile({ $ref: REFS[contract] })
    decoders[contract] = postelSet.has(contract) ? postel.compile({ $ref: REFS[contract] }) : producer[contract]
  }
  return { producer, decoders }
}

let _validators: ReturnType<typeof buildValidators> | undefined
function getValidators() {
  return (_validators ??= buildValidators())
}

/** Which tier a contract decodes under. Every contract is in exactly one tier (contract-tiers.test.ts). */
export function contractTier(contract: ContractName): "strict-closed" | "postel-read" {
  if ((POSTEL_READ_CONTRACTS as readonly string[]).includes(contract)) return "postel-read"
  if ((STRICT_CLOSED_CONTRACTS as readonly string[]).includes(contract)) return "strict-closed"
  throw new Error(`contract ${contract} has no tier`)
}

export type ContractName = keyof ContractValues

// #681: a contract's generation is now per-contract, so the reported `expected_version` has to be too —
// otherwise a rejected V1 catalog would be reported as "expected v1, received 1", which reads as if the
// producer were fine. Anything not listed here is still generation 1. Always resolved to a defined value
// (never spread as `undefined`), so the failure record can't silently lose the field.
const EXPECTED_VERSION: Partial<Record<ContractName, 1 | 2 | 3 | 4>> = { ModelCatalogV4: 4, ByokCatalogV2: 2 }
const expectedVersionOf = (contract: ContractName): 1 | 2 | 3 | 4 => EXPECTED_VERSION[contract] ?? 1

export function decodeContract<Name extends ContractName>(
  contract: Name,
  value: unknown,
  surface: ContractSurface,
): ContractValues[Name] {
  contractTier(contract)
  if (!getValidators().decoders[contract](value)) {
    throw new ContractIncompatibleError({
      surface,
      expected_version: expectedVersionOf(contract),
      received_version: receivedVersion(value, contract === "ArtifactDescriptorV1" ? "schemaVersion" : "schema_version"),
      reason: "schema-validation",
    })
  }
  if (contract === "UploadManifestV1" && !uploadManifestInvariants(value)) {
    throw new ContractIncompatibleError({
      surface,
      expected_version: expectedVersionOf(contract),
      received_version: receivedVersion(value, "schema_version"),
      reason: "schema-validation",
    })
  }
  if (contract.startsWith("Video") && value && typeof value === "object" && "source_range" in value) {
    const range = value.source_range as {start_ms: number; end_ms: number}
    if (range.end_ms <= range.start_ms) throw new ContractIncompatibleError({ surface, received_version: 1, reason: "schema-validation" })
  }
  return value as ContractValues[Name]
}

export function decodeJsonContract<Name extends ContractName>(
  contract: Name,
  text: string,
  surface: ContractSurface,
): ContractValues[Name] {
  if (new TextEncoder().encode(text).byteLength > NON_STREAMING_PAYLOAD_MAX_BYTES) {
    throw new ContractIncompatibleError({
      surface,
      expected_version: expectedVersionOf(contract),
      received_version: "unknown",
      reason: "size-limit",
    })
  }
  try {
    return decodeContract(contract, JSON.parse(text), surface)
  } catch (error) {
    if (error instanceof ContractIncompatibleError) throw error
    throw new ContractIncompatibleError({
      surface,
      expected_version: expectedVersionOf(contract),
      received_version: "unknown",
      reason: "schema-validation",
    })
  }
}

export function decodeTokenClaims(token: string): TokenClaimsV1 {
  try {
    const claims = decodeContract("TokenClaimsV1", decodeJwtPayload(token), "identity")
    if (claims.token_use !== "platform_access" || claims.iss !== "codepuppy-web" || claims.aud !== "codepuppy-platform-api") {
      throw new ContractIncompatibleError({
        surface: "identity",
        received_version: claims.schema_version,
        reason: "schema-validation",
      })
    }
    return claims
  } catch (error) {
    if (error instanceof ContractIncompatibleError) throw error
    throw new ContractIncompatibleError({ surface: "identity", received_version: "unknown", reason: "schema-validation" })
  }
}

export function decodeUploadConsentClaims(token: string): UploadConsentClaimsV1 {
  try {
    const claims = decodeContract("TokenClaimsV1", decodeJwtPayload(token), "identity") as unknown as UploadConsentClaimsV1
    if (
      claims.token_use !== "upload_consent" ||
      claims.iss !== "codepuppy-web" ||
      claims.aud !== "codepuppy-platform-upload" ||
      claims.purpose !== "artifact.upload" ||
      !claims.scope.includes("artifact.upload")
    ) {
      throw new ContractIncompatibleError({
        surface: "identity",
        received_version: claims.schema_version,
        reason: "schema-validation",
      })
    }
    return claims
  } catch (error) {
    if (error instanceof ContractIncompatibleError) throw error
    throw new ContractIncompatibleError({ surface: "identity", received_version: "unknown", reason: "schema-validation" })
  }
}

export function requireTokenPurpose(token: string, purpose: RoutePurpose): TokenClaimsV1 {
  const claims = decodeTokenClaims(token)
  if (claims.purpose !== purpose || !claims.scope.includes(purpose)) {
    throw new ContractIncompatibleError({
      surface: "identity",
      received_version: claims.schema_version,
      reason: "route-purpose-mismatch",
    })
  }
  return claims
}

export function validateFixture(fixture: unknown): boolean {
  if (!fixture || typeof fixture !== "object" || Array.isArray(fixture)) return false
  const record = fixture as { contract?: unknown; expect?: unknown; value?: unknown }
  const { producer } = getValidators()
  if (typeof record.contract !== "string" || !(record.contract in producer)) return false
  const valid = producer[record.contract as ContractName](record.value)
  return record.expect === "valid" ? valid : record.expect === "invalid" ? !valid : false
}

function receivedVersion(value: unknown, field: "schema_version" | "schemaVersion") {
  if (!value || typeof value !== "object" || Array.isArray(value) || !(field in value)) return "missing" as const
  const version = (value as Record<string, unknown>)[field]
  return typeof version === "number" ? version : ("unknown" as const)
}

function decodeJwtPayload(token: string) {
  const parts = token.split(".")
  if (parts.length !== 3 || !parts[1]) {
    throw new ContractIncompatibleError({ surface: "identity", received_version: "missing", reason: "schema-validation" })
  }
  return JSON.parse(Buffer.from(parts[1], "base64url").toString("utf8"))
}

function uploadManifestInvariants(value: unknown) {
  const manifest = value as ContractValues["UploadManifestV1"]
  return (
    manifest.file_count === manifest.files.length &&
    manifest.total_bytes === manifest.files.reduce((total, file) => total + file.size_bytes, 0) &&
    new Set(manifest.files.map((file) => file.path)).size === manifest.files.length
  )
}


export const VIDEO_MODEL_KEYS = videoSchema.$defs.VideoUnderstandingInputV1.properties.model.enum as ["gemini"]
export const videoUnderstandingResultSchema = videoSchema.$defs.VideoUnderstandingResultV1

/** #1897(ADR-055):原生云工具的入参 schema 直接取平台线上契约的定义原文(main 再用同一份严格解码),不在 ext 另抄一份。 */
export type CloudToolRequestContract = "WebSearchRequestV1" | "WebFetchRequestV1" | "DecideRequestV1" | "ImageGenerationInputV1"
export function cloudToolRequestSchema(name: CloudToolRequestContract): Record<string, unknown> {
  return structuredClone(wireSchema.$defs[name]) as Record<string, unknown>
}
