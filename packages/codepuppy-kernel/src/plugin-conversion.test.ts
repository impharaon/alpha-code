import { expect, test } from "bun:test"
import { join } from "node:path"
import { captureFixture, captureStandardFixture, fixtureRoot } from "../../ui-mac/test-fixtures/plugin-helper/fixture"
import { canonicalJson, convertPluginTree, convertMcpServerDefinition, convertBundledPlugin, decodePluginPackageV2, pluginInstructionDefinition, sha256Hex } from "./index"
import type { Json, PluginIdentity, Capture, PluginPackageV2 } from "./index"
import { manifest } from "../test/fixture"
import githubRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/github-registry-version.json"
import pypiRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/pypi-registry-version.json"
import figmaContextRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/figma-context-registry-version.json"
import { parseMarkdown } from "./markdown"
import { ConfigMarkdown } from "../../core/src/config/markdown"
import parity from "../test/converter-v1-parity.json"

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

test("registry secret pointers resolve in the exact sanitized materialized definition", () => {
  // Controlled credential variants of the recorded registry responses; no foreign format is invented.
  const literal = "audit-regression-literal"
  const remote = { ...githubRegistry.server, remotes: githubRegistry.server.remotes.map(remote => ({ ...remote,
    headers: remote.headers.map(header => ({ ...header, value: "Bearer " + literal })),
  })) }
  const defaults = { ...githubRegistry.server, remotes: githubRegistry.server.remotes.map(remote => ({ ...remote,
    headers: remote.headers.map(header => ({ ...header, default: literal })),
  })) }
  const variables = { ...githubRegistry.server, remotes: githubRegistry.server.remotes.map(remote => ({ ...remote,
    headers: remote.headers.map(header => ({ ...header, value: "Bearer {token}", variables: { token: { isSecret: true, default: literal } } })),
  })) }
  const local = { ...pypiRegistry.server, packages: pypiRegistry.server.packages.map(pkg => ({ ...pkg,
    environmentVariables: pkg.environmentVariables.map(env => ({ ...env, isSecret: true, value: literal })),
  })) }
  const command = { ...githubRegistry.server, remotes: [], packages: githubRegistry.server.packages.map(pkg => ({ ...pkg,
    runtimeArguments: pkg.runtimeArguments.map(arg => ({ ...arg, isSecret: true, value: literal, variables: {} })),
  })) }
  for (const server of [githubRegistry.server, remote, defaults, variables, local, command]) {
    const original = structuredClone(server)
    const converted = convertMcpServerDefinition(server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, identity)
    const bytes = converted.replacements.get("server.json")!
    const materialized = JSON.parse(new TextDecoder().decode(bytes))
    expect(materialized.name).toBe(server.name)
    expect(new TextDecoder().decode(bytes)).not.toContain(literal)
    expect(converted.package.secrets.length).toBeGreaterThan(0)
    for (const need of converted.package.secrets) for (const target of need.targets) {
      expect(target.file).toBe("server.json")
      const value = target.pointer.slice(1).split("/").reduce((value, part) => value?.[part.replaceAll("~1", "/").replaceAll("~0", "~")], materialized)
      expect(value).toContain("{secret:" + need.id + "}")
    }
    expect(converted.package.materialization === "copy" && converted.package.tree[0]).toMatchObject({ bytes: bytes.length, digest: "sha256:" + sha256Hex(bytes) })
    expect(decodePluginPackageV2(converted.package)).toMatchObject({ ok: true })
    expect(server).toEqual(original)
  }
})

// #2000 C9: a local stdio connector that needs a cloud key (the real Registry record of figma-developer-mcp). Its package arguments
// (`--stdio`) follow the package, or the server starts in its HTTP mode and the connector never answers; the secret environment
// variable becomes a key the user enters, never a value in the definition.
test("registry stdio package keeps its package arguments after the package and asks for its secret variable", () => {
  const record = figmaContextRegistry.server
  const converted = convertMcpServerDefinition(structuredClone(record), { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, identity)
  const [entry] = converted.package.entries
  expect(entry).toMatchObject({ kind: "mcp", transport: "stdio", command: [["npx"], ["-y"], ["figma-developer-mcp@0.13.2"], ["--stdio"]] })
  expect(converted.package.secrets).toMatchObject([{ label: "FIGMA_API_KEY" }])
  expect(entry!.kind === "mcp" && entry!.transport === "stdio" && entry!.environment.FIGMA_API_KEY).toEqual([{ secret: converted.package.secrets[0]!.id }])
  expect(decodePluginPackageV2(converted.package)).toMatchObject({ ok: true })
})

test("nested source command names remain raw and round-trip through V2", async () => {
  const captured = await captureStandardFixture("claude:feature-dev")
  const original = captured.materialization === "copy" && captured.nodes.find(node => node.path.startsWith("commands/") && node.path.endsWith(".md"))
  if (!original) throw Error("Missing recorded command")
  const source = new TextDecoder().decode(await captured.readFile(original.path))
  const converted = await convertPluginTree(await captureStandardFixture("claude:feature-dev", { "commands/git/commit.md": source }), identity)
  expect(converted.package.entries).toContainEqual(expect.objectContaining({ sourcePath: "commands/git/commit.md", sourceName: "git/commit" }))
  expect(decodePluginPackageV2(JSON.parse(canonicalJson(converted.package)))).toEqual({ ok: true, value: converted.package })
})

test("Markdown unclosed and empty frontmatter match the v1 parser and conversion behavior", async () => {
  const captured = await captureStandardFixture("claude:feature-dev")
  const original = captured.materialization === "copy" && captured.nodes.find(node => node.path.startsWith("commands/") && node.path.endsWith(".md"))
  if (!original) throw Error("Missing recorded command")
  const source = new TextDecoder().decode(await captured.readFile(original.path))
  const body = ConfigMarkdown.parse(source).content
  const trimmed = body.replace(/^\n/, "")
  for (const [header, expected] of [["---\nname: x\nbody", undefined], ["---\n---\n" + body, { data: {}, content: body }], ["---\r\n---\r" + trimmed, { data: {}, content: trimmed }]] as const) {
    const parsed = ConfigMarkdown.parseOption(header)
    expect(parsed && { data: parsed.data, content: parsed.content }).toEqual(expected)
    expect(parseMarkdown(header)).toEqual(expected)
    const converted = await convertPluginTree(await captureStandardFixture("claude:feature-dev", { [original.path]: header }), identity)
    const entry = converted.package.entries.find(entry => entry.sourcePath === original.path)
    if (expected) {
      expect(entry?.kind).toBe("command")
      expect(entry && "instruction" in entry && pluginInstructionDefinition(entry.instruction).body).toEqual([expected.content])
    } else {
      expect(entry).toBeUndefined()
      expect(converted.package.diagnostics).toContainEqual(expect.objectContaining({ path: original.path, code: "invalid-definition" }))
    }
  }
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
  const scopedFiles = new Map(files)
  scopedFiles.set("package.json", new TextEncoder().encode(JSON.stringify({ ...JSON.parse(new TextDecoder().decode(files.get("package.json")!)), name: "@scope/x" })))
  const scoped = await convertPluginTree({ ...capture, source: { ...capture.source, locator: "@scope/x" },
    nodes: [...scopedFiles].map(([path, bytes]) => ({ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` })), readFile: async path => scopedFiles.get(path)! }, identity)
  expect(scoped.package.name).toBe("scope-x")
  expect(scoped.package.entries).toContainEqual(expect.objectContaining({ sourceName: "@scope/x", target: expect.objectContaining({ package: "@scope/x" }) }))
  expect(decodePluginPackageV2(JSON.parse(canonicalJson(scoped.package)))).toEqual({ ok: true, value: scoped.package })
})

test("recorded v1 converter parity covers Claude, Codex, OpenCode, registry, skill and bundled", async () => {
  // Generated by the actual v1 converter at parity.producerCommit over the pinned shared captures.
  // Keep the historical baselines after lane C removes that implementation; never regenerate from V2.
  const digest = (value: PluginPackageV2) => sha256Hex(new TextEncoder().encode(canonicalJson({
    ...Object.fromEntries(parity.fields.map(key => [key, value[key as keyof PluginPackageV2]])),
    entries: value.entries.filter(entry => entry.kind !== "opencode-plugin"),
    diagnostics: value.diagnostics.filter(item => item.code !== "native-js-plugin"),
  })))
  for (const name of ["claude:feature-dev", "claude:plugin-dev", "codex:temporal", "codex:openai-developers", "claude:hookify", "claude:pyright-lsp", "claude:learning-output-style"] as const)
    expect(digest((await convertPluginTree(await captureStandardFixture(name), identity)).package), name).toBe(parity.samples[name])
  expect(digest((await convertPluginTree(await captureFixture("superpowers", {}, "opencode"), identity)).package)).toBe(parity.samples.opencode)
  const captured = await captureFixture("plugins/frontend-design")
  expect(digest((await convertPluginTree({ ...captured, source: { kind: "folder", locator: "sample" }, nodes: captured.nodes.filter(node => node.path.endsWith("SKILL.md")) }, identity)).package)).toBe(parity.samples.skill)
  for (const [name, server] of [["github-registry-version.json", githubRegistry.server], ["pypi-registry-version.json", pypiRegistry.server]] as const)
    expect(digest(convertMcpServerDefinition(server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, identity).package), name).toBe(parity.samples[name])
  const bundled = { ...manifest(), provider: "bundled", source: { kind: "bundled", locator: "plugins/sample" } }
  expect(digest((await convertBundledPlugin({ source: { kind: "folder", locator: "resources" }, materialization: "copy", nodes: [], readFile: async () => new TextEncoder().encode(canonicalJson(bundled)) })).package)).toBe(parity.samples.bundled)
})

// Integration layer: controlled OAuth variant of the pinned OpenCode config capture,
// using the existing ui-mac mcp-server-derivation callback sample.
test("OpenCode MCP conversion preserves OAuth callback URLs through strict V2 decoding", async () => {
  const redirectUri = "https://client.example.com/callback"
  for (const callback of [{ redirectUri }, { redirect_uri: redirectUri }]) {
    const capture = await captureFixture("superpowers", { "opencode.json": JSON.stringify({ mcp: { callback: { type: "remote", url: "https://mcp.example.com/mcp", oauth: { clientId: "public-client-id", scope: "read", ...callback } } } }) }, "opencode")
    const converted = await convertPluginTree(capture, identity)
    const entry = converted.package.entries.find(entry => entry.kind === "mcp" && entry.sourceName === "callback")
    expect(entry).toMatchObject({ oauth: { oauth: { clientId: "public-client-id", scopes: ["read"], redirectUri } } })
    expect(decodePluginPackageV2(converted.package)).toMatchObject({ ok: true })
  }
})
