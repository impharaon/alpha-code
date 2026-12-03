// #1895: deterministic JSON Schema → TypeScript for the vendored producer contracts (zero dependencies).
//
// The producers publish JSON Schemas, not TypeScript; hand-written types drifted from them. This emitter covers
// exactly the keyword subset the vendored schemas use and FAILS on anything else, so a producer introducing a
// keyword it does not understand turns `check:vendor` red instead of silently emitting a wrong type.
//
// The output is the producer's (closed) shape. Postel tolerance (`src/contract-tiers.ts`) is a runtime
// property of the validators, not a type-level one: a consumer that switches exhaustively over a classification
// code still has to handle values it does not know at runtime.
import { readFileSync } from "node:fs"
import { resolve } from "node:path"

type Schema = Record<string, unknown>

/** The contracts the consumer compiles. Types for their transitive `$ref`s are emitted too. */
export const CONTRACT_ROOTS: ReadonlyArray<{ name: string; file: string; pointer?: string }> = [
  ...[
    "TokenClaimsV1",
    "UploadManifestV1",
    "LedgerPageV1",
    "CloudJobRequestV1",
    "CloudJobAcceptedV1",
    "CloudJobStatusV1",
    "CloudJobSseEventV1",
    "CloudJobCancelResultV1",
    "ArtifactListV1",
    "AccountStatusV1",
    "ApiErrorV1",
    "WebSearchResultV1",
    "WebFetchResultV1",
    "VisionResultV1",
    "DecideResultV1",
    // #1897: the native cloud tools send these from main (strict, desktop-produced) and read the sync image result.
    "WebSearchRequestV1",
    "WebFetchRequestV1",
    "VisionRequestV1",
    "DecideRequestV1",
    "ImageGenerationInputV1",
    "ImageGenerationResultV1",
  ].map((name) => ({ name, file: "alpha-platform/contracts/v1/alpha-wire-contracts.schema.json", pointer: name })),
  ...["VideoUnderstandingInputV1", "VideoModelsV1", "VideoUnderstandingResultV1", "VideoJobResultV1"].map((name) => ({
    name,
    file: "alpha-platform/contracts/v1/video-understanding.schema.json",
    pointer: name,
  })),
  { name: "ArtifactDescriptorV1", file: "alpha-platform/contracts/v1/artifact-descriptor.schema.json" },
  { name: "ByokCatalogV2", file: "alpha-platform/contracts/v2/byok-catalog.schema.json" },
  { name: "ModelCatalogV4", file: "alpha-platform/contracts/v4/model-catalog.schema.json" },
  { name: "AccountSummaryV1", file: "alpha-web/contracts/web-account/account-summary.v1.schema.json" },
  { name: "ChatArchiveTurnRequestV1", file: "alpha-web/contracts/web-chat-archive/turn-upload-request.v1.schema.json" },
  { name: "ChatArchiveTurnResponseV1", file: "alpha-web/contracts/web-chat-archive/turn-upload-response.v1.schema.json" },
  { name: "ChatArchiveKeywordsResponseV1", file: "alpha-web/contracts/web-chat-archive/keywords-response.v1.schema.json" },
  { name: "CatalogTrustV1", file: "alpha-web/contracts/catalog-channels/trust.v1.schema.json" },
  { name: "CatalogChannelMetadataV1", file: "alpha-web/contracts/catalog-channels/channel-metadata.v1.schema.json" },
  { name: "CatalogSnapshotV1", file: "alpha-web/contracts/catalog-channels/snapshot.v1.schema.json" },
]

// Keywords that only constrain values; they carry no type information.
const VALIDATION_ONLY = new Set([
  "$schema", "$id", "$comment", "title", "description", "default", "examples", "format", "pattern",
  "minLength", "maxLength", "minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf",
  "minItems", "maxItems", "uniqueItems", "minProperties", "maxProperties", "propertyNames", "$defs",
])
const STRUCTURAL = new Set([
  "type", "properties", "required", "additionalProperties", "const", "enum", "items", "prefixItems",
  "$ref", "anyOf", "oneOf",
])
const IDENTIFIER = /^[A-Za-z_$][A-Za-z0-9_$]*$/

export function generateContractTypes(vendorRoot: string): string {
  const documents = new Map<string, Schema>()
  const load = (file: string) => {
    let document = documents.get(file)
    if (!document) {
      document = JSON.parse(readFileSync(resolve(vendorRoot, file), "utf8")) as Schema
      documents.set(file, document)
    }
    return document
  }
  // `$id` → the file that declares it, so cross-document `$ref`s resolve without network or path guessing.
  const byId = new Map<string, string>()
  const rootNameOf = new Map<string, string>()
  for (const root of CONTRACT_ROOTS) {
    const id = load(root.file).$id
    if (typeof id === "string") byId.set(id, root.file)
    if (!root.pointer) rootNameOf.set(root.file, root.name)
  }

  const emitted = new Map<string, string>()
  const queue: Array<{ name: string; file: string; pointer?: string }> = [...CONTRACT_ROOTS]
  const nameFor = (file: string, pointer?: string) => {
    if (!pointer) {
      const name = rootNameOf.get(file)
      if (!name) throw new Error(`no type name for the root of ${file}; add it to CONTRACT_ROOTS`)
      return name
    }
    return pointer
  }
  const resolveRef = (file: string, ref: string) => {
    const [target, fragment = ""] = ref.split("#")
    const targetFile = target ? byId.get(target) : file
    if (!targetFile) throw new Error(`unresolvable $ref ${ref} in ${file}`)
    if (fragment && !fragment.startsWith("/$defs/")) throw new Error(`unsupported $ref fragment ${ref} in ${file}`)
    const pointer = fragment ? fragment.slice("/$defs/".length) : undefined
    const name = nameFor(targetFile, pointer)
    if (!emitted.has(name) && !queue.some((item) => item.name === name)) queue.push({ name, file: targetFile, pointer })
    return name
  }

  const emit = (file: string, node: unknown, depth: number): string => {
    if (node === true || (node && typeof node === "object" && Object.keys(node).every((key) => VALIDATION_ONLY.has(key))))
      return "unknown"
    if (node === false) return "never"
    if (!node || typeof node !== "object" || Array.isArray(node)) throw new Error(`invalid schema node in ${file}`)
    const schema = node as Schema
    for (const key of Object.keys(schema))
      if (!VALIDATION_ONLY.has(key) && !STRUCTURAL.has(key))
        throw new Error(`unsupported JSON Schema keyword "${key}" in ${file}; extend generate-contract-types.ts`)
    if (typeof schema.$ref === "string") return resolveRef(file, schema.$ref)
    if ("const" in schema) return JSON.stringify(schema.const)
    if (Array.isArray(schema.enum)) return schema.enum.map((value) => JSON.stringify(value)).join(" | ")
    const union = (schema.oneOf ?? schema.anyOf) as unknown[] | undefined
    const { oneOf: _oneOf, anyOf: _anyOf, ...rest } = schema
    const hasBase = Object.keys(rest).some((key) => STRUCTURAL.has(key))
    if (union) {
      const members = union.map((member) => paren(emit(file, member, depth))).join(" | ")
      return hasBase ? `${paren(emit(file, rest, depth))} & (${members})` : members
    }
    if (Array.isArray(schema.type)) return schema.type.map((type) => paren(emit(file, { ...rest, type }, depth))).join(" | ")
    switch (schema.type) {
      case "string":
        return "string"
      case "integer":
      case "number":
        return "number"
      case "boolean":
        return "boolean"
      case "null":
        return "null"
      case "array":
        return emitArray(file, schema, depth)
      case "object":
      case undefined:
        if (schema.type === undefined && !("properties" in schema) && !("additionalProperties" in schema)) return "unknown"
        return emitObject(file, schema, depth)
      default:
        throw new Error(`unsupported type ${JSON.stringify(schema.type)} in ${file}`)
    }
  }
  const emitArray = (file: string, schema: Schema, depth: number) => {
    if (Array.isArray(schema.prefixItems)) {
      const head = schema.prefixItems.map((item) => emit(file, item, depth))
      if (schema.items === false) return `[${head.join(", ")}]`
      return `[${[...head, `...${paren(emit(file, schema.items ?? true, depth))}[]`].join(", ")}]`
    }
    return `${paren(emit(file, schema.items ?? true, depth))}[]`
  }
  const emitObject = (file: string, schema: Schema, depth: number) => {
    const properties = (schema.properties ?? {}) as Record<string, unknown>
    const required = new Set((schema.required ?? []) as string[])
    const additional = schema.additionalProperties
    const keys = Object.keys(properties)
    if (keys.length === 0) {
      if (additional === false) return "Record<string, never>"
      return `Record<string, ${additional === undefined || additional === true ? "unknown" : emit(file, additional, depth)}>`
    }
    const pad = "  ".repeat(depth + 1)
    const lines = keys.map((key) => {
      const label = IDENTIFIER.test(key) ? key : JSON.stringify(key)
      return `${pad}${label}${required.has(key) ? "" : "?"}: ${emit(file, properties[key], depth + 1)}`
    })
    // An open object (additionalProperties absent / true / a schema) keeps an index signature; its value type is
    // `unknown` because TypeScript requires it to cover every declared property.
    if (additional !== false) lines.push(`${pad}[key: string]: unknown`)
    return `{\n${lines.join("\n")}\n${"  ".repeat(depth)}}`
  }

  while (queue.length > 0) {
    const item = queue.shift()!
    if (emitted.has(item.name)) continue
    const document = load(item.file)
    const node = item.pointer ? (document.$defs as Record<string, unknown> | undefined)?.[item.pointer] : document
    if (!node) throw new Error(`${item.file} has no $defs/${item.pointer}`)
    emitted.set(item.name, "")
    emitted.set(item.name, emit(item.file, node, 0))
  }

  const header = [
    "// GENERATED by scripts/generate-contract-types.ts from the vendored producer schemas — do not edit.",
    "// Regenerate with `bun run vendor`; `bun run check:vendor` fails when this file drifts from the schemas.",
    "/* eslint-disable */",
    "",
  ]
  const body = [...emitted.keys()]
    .sort()
    .map((name) => `export type ${name} = ${emitted.get(name)}\n`)
  return `${header.join("\n")}\n${body.join("\n")}`
}

function paren(type: string) {
  return /^[A-Za-z0-9_$"'.\-[\]<>, ]+$/.test(type) && !type.includes(" | ") && !type.includes(" & ") ? type : `(${type})`
}
