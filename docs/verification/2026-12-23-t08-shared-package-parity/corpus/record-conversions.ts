// Refreshes the `recorded` part of conversions.json: what the kernel's own converter makes of each capture. The captures and
// what is expected of them are written by hand. Run from the repository root after a deliberate converter change, never to make
// a failing test pass:
//   bun docs/verification/2026-12-23-t08-shared-package-parity/corpus/record-conversions.ts
// Contents are base64 because foreign Markdown stays out of the tree in readable form (plugin-helper/fixture.ts).
import { join } from "node:path"
import { captureStandardFixture } from "../../../../packages/ui-mac/test-fixtures/plugin-helper/fixture"
import { canonicalJson, convertPluginTree, sha256Hex } from "../../../../packages/codepuppy-kernel/src/index"
import type { Capture, Source } from "../../../../packages/codepuppy-kernel/src/index"

const target = join(import.meta.dir, "conversions.json")
const corpus = await Bun.file(target).json()
const encoder = new TextEncoder()
const base64 = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64")

async function capture(from: { sample: string; keep?: string[]; change?: Record<string, string> } | { source: Source; files: Record<string, string> }): Promise<Extract<Capture, { materialization: "copy" }>> {
  if ("sample" in from) {
    const sample = await captureStandardFixture(from.sample, from.change)
    if (sample.materialization !== "copy") throw Error(from.sample + " is not a copied sample")
    return { ...sample, nodes: sample.nodes.filter(node => !from.keep || from.keep.includes(node.path)) }
  }
  const files = new Map(Object.entries(from.files).map(([path, text]) => [path, encoder.encode(text)]))
  return {
    source: from.source,
    materialization: "copy",
    nodes: [...files].map(([path, bytes]) => ({ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` })),
    readFile: async path => files.get(path) ?? Promise.reject(Error("Missing file")),
  }
}

for (const item of corpus.cases) {
  const captured = await capture(item.capture)
  const converted = await convertPluginTree(captured, corpus.identity)
  if (converted.package.materialization !== "copy") throw Error(item.name + " is not a copied package")
  const files: Record<string, string> = {}
  for (const node of converted.package.tree) if (node.kind === "file") files[node.path] = base64(converted.replacements.get(node.path) ?? (await captured.readFile(node.path)))
  const definition = encoder.encode(canonicalJson(converted.package))
  item.recorded = { definition: base64(definition), definitionSha256: sha256Hex(definition), treeDigest: converted.package.treeDigest, files }
}
await Bun.write(target, JSON.stringify(corpus, null, 1) + "\n")
