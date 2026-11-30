// north-star:codepuppy-owned
import { parse, type ParseError } from "jsonc-parser"
import { Option, Schema } from "effect"
import { Info } from "@opencode/schema/config"
import { ConfigNormalize } from "./normalize.js"

import type { EngineDocumentCheck } from "./codepuppy-document-shape.js"
export type { EngineDocumentCheck } from "./codepuppy-document-shape.js"

/** The main-owned importer needs canonical keys; validation uses the engine's actual normalizer and Info. */
export function normalizeEngineConfigDocument(text: string): { check: EngineDocumentCheck; encoded?: Record<string, unknown> } {
  const errors: ParseError[] = []
  const input: unknown = parse(text, errors, { allowTrailingComma: true })
  if (errors.length) return { check: { status: "rejected", reason: "malformed" } }
  if (!input || typeof input !== "object" || Array.isArray(input)) return { check: { status: "rejected", reason: "not-an-object" } }
  const normalized = ConfigNormalize.normalize(input)
  if (normalized.type === "rejected") return { check: { status: "rejected", reason: "normalize-rejected" } }
  if (Option.isNone(Schema.decodeUnknownOption(Info, { errors: "all", onExcessProperty: "ignore" })(normalized.encoded))) return { check: { status: "rejected", reason: "schema-rejected" } }
  return {
    check: { status: "loaded", ignored: normalized.diagnostics.map(diagnostic => diagnostic.path[0] === "$" ? "$" : `$.${diagnostic.path.join(".")}`) },
    encoded: normalized.encoded,
  }
}

export function checkEngineConfigDocument(text: string): EngineDocumentCheck {
  return normalizeEngineConfigDocument(text).check
}
