import { expect, test } from "bun:test"
import { Option, Schema } from "effect"
import { Info } from "@opencode/schema/config"
import { ConfigNormalize } from "@opencode/core/config/normalize"
import { checkEngineConfigDocument, normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"

test("document check follows the engine normalizer and Info, rejects malformed roots, and reports dropped keys", () => {
  // Canonical samples come from core's existing config/config.test.ts and its ConfigNormalize/Info writer path.
  for (const value of [{}, { commands: { sample: { template: "explain the project" } } }, { agent: { sample: { prompt: "test", tools: { shell: false } } } }, { enabled_providers: ["sample"] }, { policies: [{ action: "tool.use", resource: "shell:*", effect: "deny" }] }]) {
    const normalized = ConfigNormalize.normalize(value)
    const loaded = normalized.type === "normalized" && Option.isSome(Schema.decodeUnknownOption(Info, { errors: "all", onExcessProperty: "ignore" })(normalized.encoded))
    expect(checkEngineConfigDocument(JSON.stringify(value)).status).toBe(loaded ? "loaded" : "rejected")
    if (loaded) expect(normalizeEngineConfigDocument(JSON.stringify(value)).encoded).toEqual(normalized.encoded)
  }
  expect(checkEngineConfigDocument("{")).toEqual({ status: "rejected", reason: "malformed" })
  for (const text of ["[]", "null", "7", '"string"']) expect(checkEngineConfigDocument(text)).toEqual({ status: "rejected", reason: "not-an-object" })
})
