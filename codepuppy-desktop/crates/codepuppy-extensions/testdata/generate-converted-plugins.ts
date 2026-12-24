// Writes converted-plugins.json: what the kernel's own converter makes of the pinned plugin fixtures, for the Rust side to be
// held against (T08). Run from the repository root after a deliberate converter change, never to make a failing Rust test pass:
//   bun codepuppy-desktop/crates/codepuppy-extensions/testdata/generate-converted-plugins.ts
// Contents are base64 because foreign Markdown stays out of the tree in readable form (plugin-helper/fixture.ts).
import { join } from "node:path"
import { captureFixture, captureStandardFixture } from "../../../../packages/ext/test-fixtures/plugin-helper/fixture"
import { canonicalJson, convertMcpServerDefinition, convertPluginTree, decodePluginPackageV2, sha256Hex } from "../../../../packages/codepuppy-kernel/src/index"
import type { Capture, ConvertedPlugin, PluginIdentity } from "../../../../packages/codepuppy-kernel/src/index"
import githubRegistry from "../../../../packages/ext/test-fixtures/plugin-helper/registry/github-registry-version.json"
import pypiRegistry from "../../../../packages/ext/test-fixtures/plugin-helper/registry/pypi-registry-version.json"

// The identity of plugin-conversion.test.ts, so the v1 parity digests apply to these samples unchanged.
const identity: PluginIdentity = { id: "claude-code:fixture", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } }
const base64 = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64")
const samples: Record<string, unknown> = {}

async function record(name: string, converted: ConvertedPlugin, readFile: (path: string) => Promise<Uint8Array>) {
  const pkg = converted.package
  if (pkg.materialization !== "copy") throw Error(name + " is not a copied package")
  const files: Record<string, string> = {}
  for (const node of pkg.tree) if (node.kind === "file") files[node.path] = base64(converted.replacements.get(node.path) ?? (await readFile(node.path)))
  const text = canonicalJson(pkg)
  samples[name] = {
    definition: base64(new TextEncoder().encode(text)),
    definitionSha256: sha256Hex(new TextEncoder().encode(text)),
    decodes: decodePluginPackageV2(pkg).ok,
    diagnostics: pkg.diagnostics.map(item => [item.path, item.code]),
    files,
  }
}
const tree = async (name: string, capture: Capture) => record(name, await convertPluginTree(capture, identity), capture.readFile)

for (const name of ["claude:feature-dev", "codex:openai-developers", "claude:hookify", "claude:pyright-lsp", "claude:learning-output-style"]) await tree(name, await captureStandardFixture(name))
// A controlled variant of a recorded command (plugin-conversion.test.ts, unclosed frontmatter): what cannot be converted is named.
await tree("claude:feature-dev unclosed", await captureStandardFixture("claude:feature-dev", { "commands/feature-dev.md": "---\nname: x\nbody" }))
await tree("opencode", await captureFixture("superpowers", {}, "opencode"))
const skill = await captureFixture("plugins/frontend-design")
await tree("skill", { ...skill, source: { kind: "folder", locator: "sample" }, nodes: skill.nodes.filter(node => node.path.endsWith("SKILL.md")) })
for (const [name, server] of [["github-registry-version.json", githubRegistry.server], ["pypi-registry-version.json", pypiRegistry.server]] as const)
  await record(name, convertMcpServerDefinition(server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, identity), () => Promise.reject(Error("a registry record has no files")))

// How the catalog orders versions is not the converter's: what `catalogVersionLess` of the released client said of every pair
// (packages/ui-mac/src/main/catalog-channels.ts at cd1f46d9b6) is recorded in the file and stays as it is.
const target = join(import.meta.dir, "converted-plugins.json")
const { versionOrder } = await Bun.file(target).json()
await Bun.write(target, JSON.stringify({ source: "packages/codepuppy-kernel/src/plugin-conversion.ts over packages/ext/test-fixtures/plugin-helper", samples, versionOrder }) + "\n")
