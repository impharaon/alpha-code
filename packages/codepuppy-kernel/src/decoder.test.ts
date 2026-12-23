import { expect, test } from "bun:test"
import { canonicalJsonBytes } from "./canonical-json"
import { decodePluginPackageV2 } from "./decoder"
import { decodePluginCatalogV2 } from "./plugin-catalog"
import { pluginTreeDigest, validatePluginStructure } from "./plugin-package"
import type { Json } from "./plugin-package"
import { sha256Hex } from "./sha256"
import { manifest } from "../test/fixture"
import corpus from "../../../docs/verification/2026-12-23-t08-shared-package-parity/corpus/definitions.json"

// Pure decoder regressions using the existing package fixture and its native TreeNode grammar.
test("copy tree resolves symlink chains, loops and symlink ancestors within the package", () => {
  const value = manifest()
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  for (const [links, accepted] of [
    [[ ["a", "b"], ["b", "../.."] ], false],
    [[ ["a", "a"] ], false],
    [[ ["a", "b"], ["b", "a"] ], false],
    [[ ["a", "a/child"] ], false],
    [[ ["dir", ".."], ["dir/sub", "x"] ], false],
    [[ ["dir/sub", ".."], ["dir", "."] ], false],
    [[ ["a", "b/../.."], ["b", "."] ], false],
    [[ ["a", "b"], ["b", "safe/file"] ], true],
    [[ ["a", "b/../b/file"], ["b", "safe"] ], true],
    [[ ["a", "safe/../file"] ], true],
  ] as const) {
    const tree = [...value.tree, ...links.map(([path, target]) => ({ kind: "symlink" as const, path, target }))]
    const result = decodePluginPackageV2({ ...value, tree, treeDigest: pluginTreeDigest(tree) })
    expect(result.ok).toBe(accepted)
    if (!accepted && !result.ok) expect(result.errors).toContainEqual({ code: "path-escape", path: "/tree/" + value.tree.length + "/target", detail: "Symlink escapes the package" })
  }
})

// The corpus codepuppy-extensions (Rust) reads too: one recorded answer per definition and catalog, whoever judges it (T08).
type CorpusCase = { name: string; base?: string; remove?: string[]; change?: Record<string, Json>; text?: string; kernel: "ok" | [string, string][]; definitionSha256?: string }
const corpusCases = corpus.cases as CorpusCase[]
function corpusDefinition(item: CorpusCase): Record<string, unknown> {
  if (item.text !== undefined) return JSON.parse(item.text)
  const value = structuredClone(corpus.bases[item.base as keyof typeof corpus.bases]) as Record<string, unknown>
  const locate = (pointer: string): [any, string] => {
    const path = pointer.split("/").slice(1).map(part => part.replaceAll("~1", "/").replaceAll("~0", "~"))
    return [path.slice(0, -1).reduce((part: any, key) => part[key], value), path.at(-1)!]
  }
  for (const pointer of item.remove ?? []) { const [parent, key] = locate(pointer); delete parent[key] }
  for (const [pointer, next] of Object.entries(item.change ?? {})) { const [parent, key] = locate(pointer); parent[key] = next }
  return value
}
const codes = (errors: readonly { code: string; path: string }[]) => [...new Set(errors.map(error => error.code + " " + error.path))].sort()
const expected = (errors: readonly (readonly string[])[]) => errors.map(error => error.join(" ")).sort()

test("shared package corpus: every definition decodes to its recorded digest or its recorded errors", () => {
  for (const item of corpusCases) {
    const value = corpusDefinition(item)
    const result = decodePluginPackageV2(value)
    if (item.kernel !== "ok") { expect(result.ok ? [] : codes(result.errors), item.name).toEqual(expected(item.kernel)); continue }
    expect(result.ok ? [] : codes(result.errors), item.name).toEqual([])
    expect(sha256Hex(canonicalJsonBytes(value)), item.name).toBe(item.definitionSha256!)
    // The engine reads each entry of the runtime snapshot with this same rule (extension-runtime-snapshot-read.ts).
    expect((value.entries as unknown[]).every(entry => validatePluginStructure(entry, "entry").valid), item.name).toBe(true)
  }
})

test("shared package corpus: a sign-in callback is an address that URL reads", () => {
  for (const [redirectUri, accepted] of corpus.callbackAddresses as [string, boolean][]) {
    const result = decodePluginPackageV2(corpusDefinition({ name: redirectUri, base: "bundle", change: { "/entries/4/oauth/oauth/redirectUri": redirectUri }, kernel: "ok" }))
    expect(result.ok ? [] : codes(result.errors), redirectUri).toEqual(accepted ? [] : ["schema /entries/4"])
  }
})

test("shared package corpus: one package never decides for its catalog siblings unless it is malformed", () => {
  for (const item of corpus.catalogs) {
    const packages = item.packages.map(({ case: name, ...envelope }) => {
      const manifest = corpusDefinition(corpusCases.find(item => item.name === name)!)
      return { id: manifest.id, manifest, ...envelope }
    })
    const result = decodePluginCatalogV2({ schema: "codepuppy.plugin-catalog.v2", version: "2026-12-23.1", generatedAt: "2026-12-23T00:00:00Z", kernelRevision: item.kernelRevision ?? 9, packages })
    if (Array.isArray(item.kernel)) expect(result.ok ? [] : codes(result.errors), item.name).toEqual(expected(item.kernel))
    else expect(result.ok && { usable: result.usable.map(entry => entry.manifest.id), needsNewerApp: result.needsNewerApp }, item.name).toEqual(item.kernel)
  }
})
