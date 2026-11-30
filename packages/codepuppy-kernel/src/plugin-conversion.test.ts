import { expect, test } from "bun:test"
import { join } from "node:path"
import { captureFixture, captureStandardFixture, fixtureRoot } from "../../ui-mac/test-fixtures/plugin-helper/fixture"
import { canonicalJson, convertPluginTree, convertMcpServerDefinition, convertBundledPlugin, decodePluginPackageV2, pluginInstructionDefinition, sha256Hex } from "./index"
import type { Json, PluginIdentity, Capture } from "./index"
import { manifest } from "../test/fixture"

const identity: PluginIdentity = { id: "claude-code:fixture", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } }

// Existing archives and their provenance.json pin real upstream Claude/Codex/OpenCode/registry bytes.
test("pure adapters preserve real Claude, Codex, skill, hooks, LSP and styles", async () => {
  for (const name of ["claude:feature-dev", "claude:plugin-dev", "codex:temporal", "codex:openai-developers", "claude:hookify", "claude:pyright-lsp", "claude:learning-output-style"]) {
    const capture = await captureStandardFixture(name)
    const result = await convertPluginTree(capture, identity)
    expect(result.package.entries.length).toBeGreaterThan(0)
    expect(result.package.provider).toBe(name.startsWith("codex:") ? "codex" : "claude-code")
    const decoded = decodePluginPackageV2(result.package)
    expect(decoded, name).toMatchObject({ ok: true })
    expect(JSON.parse(canonicalJson(result.package))).toEqual(result.package)
  }
  const superpowers = await captureFixture("plugins/frontend-design")
  const skill = await convertPluginTree({ ...superpowers, source: { kind: "folder", locator: "sample" }, nodes: superpowers.nodes.filter(node => node.path.endsWith("SKILL.md")) }, identity)
  expect(skill.package.entries.some(entry => entry.kind === "skill")).toBe(true)
  const instruction = new TextDecoder().decode(await superpowers.readFile("skills/frontend-design/SKILL.md"))
  const variant = instruction.replace(/^description:.*$/m, "description: test: with colon")
  const definition = pluginInstructionDefinition([variant, { binding: "pluginRoot" }])
  expect(definition.description).toBe("test: with colon")
  expect(definition.body.at(-1)).toEqual({ binding: "pluginRoot" })
  expect(definition.body[0]).toBe(variant.slice(variant.indexOf("\n---", 4) + 5))
})

test("OpenCode adapter emits host code entries without evaluating captured JavaScript", async () => {
  const capture = await captureFixture("superpowers", {}, "opencode")
  const result = await convertPluginTree(capture, identity)
  expect(result.package.provider).toBe("opencode")
  expect(result.package.risk.hostCode).toBe(true)
  expect(result.package.entries.some(entry => entry.kind === "opencode-plugin")).toBe(true)
  expect(result.package.diagnostics.some(item => item.code === "native-js-plugin")).toBe(false)
  expect(decodePluginPackageV2(result.package)).toMatchObject({ ok: true })
  const withModule = await captureFixture("superpowers", { "plugin/no-execute.ts": "throw Error('must never execute')" }, "opencode")
  const converted = await convertPluginTree(withModule, identity)
  expect(converted.package.entries).toContainEqual(expect.objectContaining({ kind: "opencode-plugin", target: { kind: "file", entry: "plugin/no-execute.ts" } }))
})

test("registry adapter supplies a valid sanitized tree and private credentials separately", async () => {
  const server = (await Bun.file(join(fixtureRoot, "registry", "github-registry-version.json")).json()).server as Json
  const converted = convertMcpServerDefinition(server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io", serverName: "github" }, identity)
  expect(converted.package.provider).toBe("mcp-registry")
  expect(converted.package.entries.some(entry => entry.kind === "mcp")).toBe(true)
  expect(decodePluginPackageV2(converted.package)).toMatchObject({ ok: true })
  const bytes = converted.replacements.get("server.json")!
  expect(converted.package.materialization === "copy" && converted.package.tree[0]).toMatchObject({ bytes: bytes.length, digest: "sha256:" + sha256Hex(bytes) })
})

test("bundled adapter decodes the in-memory appResources manifest", async () => {
  const value = { ...manifest(), provider: "bundled", source: { kind: "bundled", locator: "plugins/sample" } }
  const capture: Capture = { source: { kind: "folder", locator: "resources" }, materialization: "copy", nodes: [], readFile: async path => {
    expect(path).toBe("codepuppy-package.json")
    return new TextEncoder().encode(canonicalJson(value))
  } }
  expect((await convertBundledPlugin(capture)).package).toEqual(value)
  await expect(convertBundledPlugin({ ...capture, readFile: async () => new TextEncoder().encode('{"schema":"bad"}') })).rejects.toThrow()
})

test("OpenCode npm adapter preserves the real registry version and sha512 integrity", async () => {
  const metadata = await Bun.file(join(fixtureRoot, "opencode/npm/metadata.json")).json()
  const extracted = Bun.spawnSync(["tar", "-xOf", join(fixtureRoot, "opencode/npm/package.tgz"), "package/dist/index.js"])
  expect(extracted.exitCode).toBe(0)
  const files = new Map<string, Uint8Array>([
    ["package.json", await Bun.file(join(fixtureRoot, "opencode/npm/package.json")).bytes()],
    ["dist/index.js", extracted.stdout],
  ])
  const capture: Capture = { source: { kind: "npm", ecosystem: "opencode", locator: metadata.name, version: metadata.version, integrity: metadata.dist.integrity },
    materialization: "copy", nodes: [...files].map(([path, bytes]) => ({ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` })),
    readFile: async path => files.get(path)! }
  const result = await convertPluginTree(capture, identity)
  expect(result.package.entries).toContainEqual(expect.objectContaining({ kind: "opencode-plugin", target: { kind: "npm", package: metadata.name, version: metadata.version, integrity: metadata.dist.integrity } }))
  expect(decodePluginPackageV2(result.package)).toMatchObject({ ok: true })
  const missing = await convertPluginTree({ ...capture, source: { ...capture.source, integrity: undefined } }, identity)
  expect(missing.package.entries).toEqual([])
  expect(missing.package.diagnostics).toContainEqual(expect.objectContaining({ code: "invalid-definition" }))
})
