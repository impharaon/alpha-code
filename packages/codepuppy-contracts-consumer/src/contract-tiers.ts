// #1895: tiered contract compilation (design §4 "数据").
//
// STRICT_CLOSED contracts keep every `additionalProperties: false` and every enum: they are either credentials
// and consent (a field the desktop does not understand must not ride along), bytes the desktop sends, signed
// catalog documents, or catalogs whose contents reach the engine's request configuration (`ByokCatalogV2`
// `variants` could otherwise inject `baseURL` / `apiKey` / `headers`).
//
// POSTEL_READ contracts are display / status reads: a producer adding a field or a new classification code must
// not turn the desktop's reading of them into a ContractIncompatibleError. They are compiled from a transformed
// copy: objects are opened, `oneOf` becomes `anyOf` (opened branches may overlap), and enums owned by a
// classification property are opened to "any non-empty string". Semantic discriminators (`schema_version`,
// `status`, `event`, `domain`, `min_plan`, ...) stay closed, so a wrong generation or a wrong unit is still
// rejected, and scalar bounds are unchanged.
//
// `ModelCatalogV3` stays strict: it is the generation the production entry decodes today and is retired whole by
// the V4 hard cut (#1896), not loosened in place.
import type { ContractValues } from "./types"

type ContractName = keyof ContractValues

export const STRICT_CLOSED_CONTRACTS = [
  "TokenClaimsV1",
  "UploadManifestV1",
  "CloudJobRequestV1",
  "VideoUnderstandingInputV1",
  "ByokCatalogV2",
  "ModelCatalogV3",
  "ChatArchiveTurnRequestV1",
  "CatalogTrustV1",
  "CatalogChannelMetadataV1",
  "CatalogSnapshotV1",
] as const satisfies readonly ContractName[]

export const POSTEL_READ_CONTRACTS = [
  "ModelCatalogV4",
  "AccountSummaryV1",
  "LedgerPageV1",
  "AccountStatusV1",
  "CloudJobAcceptedV1",
  "CloudJobStatusV1",
  "CloudJobSseEventV1",
  "CloudJobCancelResultV1",
  "ArtifactListV1",
  "ArtifactDescriptorV1",
  "ApiErrorV1",
  "WebSearchResultV1",
  "WebFetchResultV1",
  "VisionResultV1",
  "DecideResultV1",
  "VideoModelsV1",
  "VideoUnderstandingResultV1",
  "VideoJobResultV1",
  "ChatArchiveTurnResponseV1",
  "ChatArchiveKeywordsResponseV1",
] as const satisfies readonly ContractName[]

/** Properties whose enum is a classification the producer may grow (refusal codes, fact kinds, phases, ...). */
export const OPEN_CLASSIFICATION_PROPERTIES: ReadonlySet<string> = new Set([
  "code",
  "reason",
  "kind",
  "phase",
  "action_id",
  "provider",
  "model",
  "windows",
])

type Node = Record<string, unknown>

const openEnum = (node: Node): Node => {
  const values = node.enum
  if (!Array.isArray(values) || !values.every((value) => typeof value === "string")) return node
  const { enum: _enum, type: _type, ...rest } = node
  return { ...rest, anyOf: [{ enum: values }, { type: "string", minLength: 1 }] }
}

/** Returns a Postel copy of `schema`; the input is never mutated. `$id`s are preserved so `$ref`s resolve. */
export function postelSchema<T>(schema: T): T {
  const walk = (value: unknown, owner?: string): unknown => {
    if (Array.isArray(value)) return value.map((item) => walk(item, owner))
    if (!value || typeof value !== "object") return value
    let node: Node = {}
    for (const [key, child] of Object.entries(value as Node)) {
      if (key === "properties" && child && typeof child === "object" && !Array.isArray(child)) {
        node.properties = Object.fromEntries(Object.entries(child as Node).map(([name, sub]) => [name, walk(sub, name)]))
      } else if (key === "$defs" && child && typeof child === "object") {
        node.$defs = Object.fromEntries(Object.entries(child as Node).map(([name, sub]) => [name, walk(sub)]))
      } else if (key === "items" || key === "anyOf" || key === "oneOf" || key === "prefixItems") {
        node[key] = walk(child, owner)
      } else if (key === "additionalProperties") {
        node.additionalProperties = child === false ? true : walk(child)
      } else {
        node[key] = walk(child)
      }
    }
    if ("oneOf" in node) {
      const { oneOf, ...rest } = node
      node = { ...rest, anyOf: oneOf }
    }
    return owner && OPEN_CLASSIFICATION_PROPERTIES.has(owner) ? openEnum(node) : node
  }
  return walk(schema) as T
}
