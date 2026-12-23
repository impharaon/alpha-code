import { expect, test } from "bun:test"
import { join } from "node:path"
import { captureFixture, captureStandardFixture, fixtureRoot } from "../../ui-mac/test-fixtures/plugin-helper/fixture"
import { canonicalJson, convertPluginTree, convertMcpServerDefinition, convertBundledPlugin, decodePluginPackageV2, pinContainerImages, pluginInstructionDefinition, entrySecretNeeds, requiredKernelRevision, sha256Hex } from "./index"
import type { CaptureError, CopiedPluginPackage, Json, PluginIdentity, Capture, PluginPackageV2, Source } from "./index"
import { manifest } from "../test/fixture"
import githubRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/github-registry-version.json"
import pypiRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/pypi-registry-version.json"
import figmaContextRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/figma-context-registry-version.json"
import spotdbRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/spotdb-registry-version.json"
import apithresholdRegistry from "../../ui-mac/test-fixtures/plugin-helper/registry/apithreshold-registry-version.json"
import { parseMarkdown } from "./markdown"
import { ConfigMarkdown } from "../../core/src/config/markdown"
import parity from "../test/converter-v1-parity.json"
import conversions from "../../../docs/verification/2026-12-23-t08-shared-package-parity/corpus/conversions.json"

const identity: PluginIdentity = { id: "claude-code:fixture", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } }

// Existing archives and their provenance.json pin real upstream Claude/Codex/OpenCode/registry bytes.
test("pure adapters preserve real Claude, Codex, skill, hooks, LSP and styles", async () => {
  for (const name of ["claude:feature-dev", "claude:plugin-dev", "codex:temporal", "codex:openai-developers", "claude:hookify", "claude:pyright-lsp", "claude:learning-output-style"]) {
    const capture = await captureStandardFixture(name)
    const result = await convertPluginTree(capture, identity)
    expect(result.package.entries.length).toBeGreaterThan(0)
    expect(result.package.provider).toBe(name.startsWith("codex:") ? "codex" : "claude-code")
    if (name === "claude:feature-dev" || name === "claude:plugin-dev") expect(requiredKernelRevision(result.package)).toBeLessThanOrEqual(7)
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
  // The container's variables (`-e NAME=VALUE`, its `-p` dropped so the package is expressible) hold the literal as a secret value.
  const command = { ...githubRegistry.server, remotes: [], packages: githubRegistry.server.packages.map(pkg => ({ ...pkg,
    runtimeArguments: pkg.runtimeArguments.filter(arg => arg.name === "-e").map(arg => ({ ...arg, isSecret: true, value: arg.value.split("=")[0] + "=" + literal, variables: {} })),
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
    // A container entry decodes once the install plan pinned its image (any digest here).
    const images = converted.package.entries.flatMap(entry => entry.kind === "mcp" && entry.transport === "stdio" && entry.container ? [[entry.container.image, "sha256:" + "0".repeat(64)] as const] : [])
    expect(decodePluginPackageV2(pinContainerImages(converted.package, new Map(images)))).toMatchObject({ ok: true })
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

// DESIGN-connector-local-reach §4.1. Recorded registry records (provenance.json): spotdb 0.1.0 (`environmentVariables` secret),
// apithreshold 0.1.0 (positional `packageArguments`), GitHub 2.1.0 (an oci package with `-p` and two `-e`); the other shapes are
// controlled variants of those records (old `pkg.version`, `-v`, `--rm`/`-i`, a named argument with no value).
test("registry oci packages convert to unpinned container entries that decode once pinned", () => {
  const source = { kind: "mcp-registry" as const, locator: "https://registry.modelcontextprotocol.io" }
  const digest = "sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2" as const
  const convert = (server: unknown) => convertMcpServerDefinition(structuredClone(server) as Json, source, identity)
  const spotdb = convert(spotdbRegistry.server)
  const image = "docker.io/aliengiraffe/spotdb:0.1.0"
  expect(spotdb.package.entries).toEqual([expect.objectContaining({ transport: "stdio", container: { image }, command: [["docker"], [image]], environment: { "X-API-Key": [{ secret: spotdb.package.secrets[0]!.id }] } })])
  // Unpinned, only a search candidate reads it; the install plan pins it.
  expect(decodePluginPackageV2(spotdb.package)).toMatchObject({ ok: false })
  const pinned = pinContainerImages(spotdb.package, new Map([[image, digest]]))
  expect(decodePluginPackageV2(pinned)).toMatchObject({ ok: true })
  expect(requiredKernelRevision(pinned)).toBe(7)

  const apithreshold = convert(apithresholdRegistry.server)
  const api = "ghcr.io/apithreshold/apithreshold:0.1.0"
  expect(apithreshold.package.entries[0]).toMatchObject({ container: { image: api }, command: [["docker"], [api], ["serve"], ["--transport"], ["stdio"]] })
  expect(Object.keys((apithreshold.package.entries[0] as { environment: object }).environment)).toEqual(["APITHRESHOLD_LLM_PROVIDER", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "APITHRESHOLD_LICENSE"])
  expect(decodePluginPackageV2(pinContainerImages(apithreshold.package, new Map([[api, digest]])))).toMatchObject({ ok: true })

  // `-p` (and `-v`) cannot be expressed: no container entry, no secret need from its `{token}`, server.json bytes unchanged.
  const githubLocal = { ...githubRegistry.server, remotes: [] }
  const volume = { ...githubLocal, packages: githubLocal.packages.map(pkg => ({ ...pkg, runtimeArguments: pkg.runtimeArguments.map(arg => arg.name === "-p" ? { ...arg, name: "-v", value: "/:/host" } : arg) })) }
  for (const server of [githubLocal, volume]) {
    const skipped = convert(server)
    expect(skipped.package.entries).toEqual([])
    expect(skipped.package.secrets).toEqual([])
    expect(skipped.package.diagnostics).toContainEqual(expect.objectContaining({ code: "invalid-definition", message: "Registry definition has no expressible MCP connection" }))
    expect(new TextDecoder().decode(skipped.replacements.get("server.json")!)).toBe(JSON.stringify(server))
  }
  // Without `-p`: each `-e NAME=VALUE` is a container variable; a secret covers only the value and server.json keeps `NAME=`.
  const variables = convert({ ...githubLocal, packages: githubLocal.packages.map(pkg => ({ ...pkg, runtimeArguments: pkg.runtimeArguments.filter(arg => arg.name !== "-p") })) })
  const token = variables.package.secrets.find(need => need.label === "token")!
  expect(variables.package.entries[0]).toMatchObject({ command: [["docker"], ["ghcr.io/github/github-mcp-server:2.1.0"]], environment: { GITHUB_OAUTH_CALLBACK_PORT: ["8085"], GITHUB_PERSONAL_ACCESS_TOKEN: [{ secret: token.id }] } })
  const materialized = JSON.parse(new TextDecoder().decode(variables.replacements.get("server.json")!))
  expect(materialized.packages[0].runtimeArguments.map((arg: { value: string }) => arg.value)).toEqual(["GITHUB_OAUTH_CALLBACK_PORT=8085", "GITHUB_PERSONAL_ACCESS_TOKEN={secret:" + token.id + "}"])
  expect(token.targets).toEqual([{ file: "server.json", pointer: "/packages/0/runtimeArguments/1/value" }])

  // An old record names the version beside an untagged identifier; `-i`/`--rm` repeat the fixed spec; `--stdio` keeps its name.
  const old = convert({ ...spotdbRegistry.server, packages: spotdbRegistry.server.packages.map(pkg => ({ ...pkg, identifier: "docker.io/aliengiraffe/spotdb", version: "0.1.0",
    runtimeArguments: [{ type: "named", name: "-i" }, { type: "named", name: "--rm" }], packageArguments: [{ type: "named", name: "--stdio" }, { type: "named", name: "--port", default: "9001" }] })) })
  expect(old.package.entries[0]).toMatchObject({ container: { image }, command: [["docker"], [image], ["--stdio"], ["--port"], ["9001"]] })
  for (const runtimeArguments of [[{ type: "positional", value: "--privileged" }], [{ type: "named", name: "--network", value: "host" }], [{ type: "named", name: "--rm", value: "true" }], [{ type: "named", name: "-e", value: "{name}=x", variables: { name: {} } }]]) {
    const refused = convert({ ...spotdbRegistry.server, packages: spotdbRegistry.server.packages.map(pkg => ({ ...pkg, runtimeArguments })) })
    expect(refused.package.entries, JSON.stringify(runtimeArguments)).toEqual([])
    expect(refused.package.secrets).toEqual([])
  }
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


// Integration: plugin and remote endpoint come from pinned OpenAI/Registry samples; only our approved KR8 metadata and auth variants are overlaid.
test("connector sidecar closes Claude Codex OpenCode and bundled factories without changing package secret identity", async () => {
  const original = await captureStandardFixture("codex:openai-developers")
  const document = JSON.parse(new TextDecoder().decode(await original.readFile(".mcp.json")))
  expect(document.mcpServers).toBeDefined()
  const recorded = { url: githubRegistry.server.remotes[0]!.url }
  const servers = {
    public: { ...recorded, title: "公开数据", note: "无需授权的数据" },
    token: { ...recorded, headers: { Authorization: "Bearer ${user_config.token}", UNUSED_TOKEN: "${UNUSED_TOKEN}" } },
    login: { ...recorded },
    local: { command: "npx", args: ["-y", "figma-developer-mcp@0.13.2", "--stdio"] },
  }
  const metadata = { schemaVersion: 1, connectors: {
    public: { auth: { mode: "none" }, declaredTools: [{ name: "lookup", title: "查询", readOnlyHint: true }] },
    token: { displayName: "令牌数据", shortDescription: "使用服务令牌查询", auth: { mode: "secret", header: "Authorization", env: "UNUSED_TOKEN", label: "服务令牌", description: "只用于此服务", helpUrl: "https://example.test/token", optional: true } },
    login: { auth: { mode: "oauth", required: true } },
    local: { displayName: "本机连接", defaultEnabled: false, localApp: { name: "本机应用", loopbackPorts: [8123] } },
  } }
  for (const ecosystem of ["claude", "codex", "opencode"] as const) {
    const base = await captureFixture(ecosystem === "opencode" ? "superpowers" : "plugins/frontend-design", {}, ecosystem === "codex" ? "claude" : ecosystem)
    const source = { ...base.source, ecosystem }
    const pluginPath = ecosystem === "claude" ? ".claude-plugin/plugin.json" : ecosystem === "codex" ? "plugin.json" : "package.json"
    const changes = {
      [pluginPath]: JSON.stringify({ name: "connector-sample", userConfig: { token: { type: "string", title: "token", sensitive: true } } }),
      [ecosystem === "opencode" ? "opencode.json" : ".mcp.json"]: JSON.stringify(ecosystem === "opencode" ? { mcp: { servers: Object.fromEntries(Object.entries(servers).map(([name, server]) => [name, name === "local" ? { type: "local", command: ["npx", "-y", "figma-developer-mcp@0.13.2", "--stdio"] } : { ...server, type: "remote" }])) } } : { mcpServers: servers }),
      ".codepuppy-plugin/connectors.json": JSON.stringify(metadata),
    }
    const captured = await captureFixture(ecosystem === "opencode" ? "superpowers" : "plugins/frontend-design", changes, ecosystem === "codex" ? "claude" : ecosystem)
    const converted = await convertPluginTree({ ...captured, source }, identity)
    expect(converted.package.provider).toBe(ecosystem === "claude" ? "claude-code" : ecosystem)
    expect(converted.package.requires.kernelRevision).toBe(8)
    expect(decodePluginPackageV2(converted.package)).toMatchObject({ ok: true })
    const connectors = converted.package.entries.filter(entry => entry.kind === "mcp")
    expect(connectors.find(entry => entry.sourceName === "public")).toMatchObject({ display: { displayName: "公开数据", shortDescription: "无需授权的数据" }, oauth: false, declaredTools: [{ name: "lookup", readOnlyHint: true }] })
    const token = connectors.find(entry => entry.sourceName === "token")!
    const needs = entrySecretNeeds(converted.package, token)
    expect(needs).toHaveLength(2)
    expect(needs.find(need => need.componentId === "$package")).toMatchObject({ label: "服务令牌", optional: true })
    expect(converted.package.diagnostics).not.toContainEqual(expect.objectContaining({ field: "/connectors/token" }))
    expect(converted.package.secrets).toHaveLength(2)
    expect(connectors.find(entry => entry.sourceName === "login")).toMatchObject({ oauth: { required: true } })
    expect(connectors.find(entry => entry.sourceName === "local")).toMatchObject({ defaultEnabled: false, localApp: { name: "本机应用" }, loopbackPorts: [8123] })
    const bundled = { ...converted.package, provider: "bundled" as const, source: { kind: "bundled" as const, locator: "plugins/sample" } }
    expect((await convertBundledPlugin({ ...captured, readFile: async () => new TextEncoder().encode(canonicalJson(bundled)) })).package).toEqual(bundled)
  }
})

// Integration: overlay invalid sidecar metadata on the recorded OpenAI MCP definition.
test("invalid connector auth metadata leaves the original OAuth and credential fields intact", async () => {
  const base = await captureStandardFixture("codex:openai-developers")
  const original = JSON.parse(new TextDecoder().decode(await base.readFile(".mcp.json")))
  const name = Object.keys(original.mcpServers)[0]!
  const baseline = (await convertPluginTree(base, identity)).package.entries.find(entry => entry.kind === "mcp")!
  for (const mode of ["none", "secret"]) {
    const bytes = new TextEncoder().encode(JSON.stringify({ schemaVersion: 1, connectors: { [name]: { defaultEnabled: "invalid", auth: { mode, ...(mode === "secret" ? { header: "Authorization" } : {}) } } } }))
    const path = ".codepuppy-plugin/connectors.json"
    const converted = await convertPluginTree({ ...base, nodes: [...base.nodes, { kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` }], readFile: async file => file === path ? bytes : base.readFile(file) }, identity)
    const entry = converted.package.entries.find(entry => entry.kind === "mcp")!
    expect(entry).toEqual(baseline)
    expect(converted.package.diagnostics).toContainEqual(expect.objectContaining({ field: "/connectors/" + name, code: "invalid-definition" }))
  }
})

// I-05: Codex plugins keep skills in .agents/skills; a manifest may move commands/agents; Codex MCP config names static headers http_headers.
test("Codex .agents/skills, declared command/agent paths and Codex http_headers convert through the shared converter", async () => {
  const skill = "---\nname: lint\ndescription: Lint the tree\n---\nRun the linter.\n"
  const codex = await convertPluginTree(await captureStandardFixture("codex:temporal", { ".agents/skills/lint/SKILL.md": skill }), identity)
  expect(codex.package.entries).toContainEqual(expect.objectContaining({ kind: "skill", sourcePath: ".agents/skills/lint/SKILL.md", sourceName: "lint" }))

  const captured = await captureStandardFixture("claude:feature-dev")
  const read = async (path: string) => new TextDecoder().decode(await captured.readFile(path))
  const command = await read("commands/feature-dev.md")
  const agent = await read("agents/code-reviewer.md")
  const declared = { ...JSON.parse(await read(".claude-plugin/plugin.json")), commands: ["./extra/ship.md", "./more-commands"], agents: "./roles" }
  const moved = await convertPluginTree(await captureStandardFixture("claude:feature-dev", { ".claude-plugin/plugin.json": JSON.stringify(declared), "extra/ship.md": command, "more-commands/git/commit.md": command, "roles/editor.md": agent }), identity)
  const names = moved.package.entries.flatMap(entry => entry.kind === "command" || entry.kind === "agent" ? [entry.kind + ":" + entry.sourceName] : [])
  expect(names).toEqual(expect.arrayContaining(["command:feature-dev", "command:ship", "command:git/commit", "agent:code-reviewer", "agent:editor"]))
  expect(decodePluginPackageV2(moved.package)).toMatchObject({ ok: true })

  // Shape of a real ~/.codex/config.toml [mcp_servers.<name>] table, already parsed from TOML (literal values are test values).
  const mcp = new TextEncoder().encode(JSON.stringify({ mcpServers: { tide: { url: "https://mcp.example.com/mcp", http_headers: { Authorization: "Bearer sk-live-456", "X-Team": "core" } } } }))
  const config: Capture = { source: { kind: "folder", locator: "/home/.codex/config.toml", ecosystem: "codex", entryName: "codex-mcp" }, materialization: "copy", nodes: [{ kind: "file", path: ".mcp.json", mode: 0o600, bytes: mcp.length, digest: `sha256:${sha256Hex(mcp)}` }], readFile: async () => mcp }
  const headers = await convertPluginTree(config, identity)
  expect(headers.package.entries).toMatchObject([{ kind: "mcp", sourceName: "tide", transport: "http", headers: { Authorization: ["Bearer ", { secret: expect.any(String) }], "X-Team": ["core"] } }])
  expect(headers.package.secrets.map(need => need.label)).toEqual(["Authorization"])
  expect(new TextDecoder().decode(headers.replacements.get(".mcp.json"))).not.toContain("sk-live-456")
  expect(new TextDecoder().decode(headers.privateCredentials.values().next().value)).toBe("sk-live-456")
})

// The corpus codepuppy-extensions (Rust) reads too (T08): this converter still makes the recorded packages, and what Rust is
// handed says what the source said. captureStandardFixture supplies the pinned upstream files.
type CorpusCapture = { sample: string; keep?: string[]; change?: Record<string, string> } | { source: Source; files: Record<string, string> }
async function corpusCapture(from: CorpusCapture): Promise<Extract<Capture, { materialization: "copy" }>> {
  if ("sample" in from) {
    const sample = await captureStandardFixture(from.sample, from.change)
    if (sample.materialization !== "copy") throw Error("Expected a copied sample")
    return { ...sample, nodes: sample.nodes.filter(node => !from.keep || from.keep.includes(node.path)) }
  }
  const files = new Map(Object.entries(from.files).map(([path, text]) => [path, new TextEncoder().encode(text)]))
  return { source: from.source, materialization: "copy", readFile: async path => files.get(path) ?? Promise.reject(Error("Missing file")),
    nodes: [...files].map(([path, bytes]) => ({ kind: "file", path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` })) }
}

test("shared package corpus: conversions keep their recorded bytes, diagnostics, invocation policy and secrets", async () => {
  for (const item of conversions.cases) {
    const captured = await corpusCapture(item.capture as CorpusCapture)
    const converted = await convertPluginTree(captured, conversions.identity as PluginIdentity)
    const pkg = converted.package as CopiedPluginPackage
    const definition = canonicalJson(pkg)
    expect(Buffer.from(definition).toString("base64"), item.name).toBe(item.recorded.definition)
    expect([sha256Hex(new TextEncoder().encode(definition)), pkg.treeDigest], item.name).toEqual([item.recorded.definitionSha256, item.recorded.treeDigest])
    expect(decodePluginPackageV2(pkg), item.name).toMatchObject({ ok: true })
    expect(pkg.diagnostics.map(diagnostic => [diagnostic.path, diagnostic.code]), item.name).toEqual(item.expect.diagnostics)
    expect(Object.fromEntries(pkg.entries.flatMap(entry => "invocation" in entry ? [[entry.id, entry.invocation.implicitInvocation]] : [])), item.name).toEqual(item.expect.implicitInvocation as Record<string, boolean>)
    const recorded = item.recorded.files as Record<string, string>
    const files = await Promise.all(pkg.tree.flatMap(node => node.kind === "file" ? [node.path] : []).map(async path => [path, Buffer.from(converted.replacements.get(path) ?? await captured.readFile(path)).toString("base64")] as const))
    expect(Object.fromEntries(files), item.name).toEqual(recorded)
    // A credential found in the source is handed over apart from the package, which only names it.
    const secrets = Object.fromEntries([...converted.privateCredentials].map(([id, value]) => [pkg.secrets.find(need => need.id === id)!.label, new TextDecoder().decode(value)]))
    expect(secrets, item.name).toEqual(item.expect.secrets as Record<string, string>)
    for (const value of Object.values(secrets)) expect([definition, ...Object.values(recorded).map(content => Buffer.from(content, "base64").toString())].some(text => text.includes(value)), item.name).toBe(false)
  }
})

test("shared package corpus: a capture that changed underneath yields no package", async () => {
  for (const item of conversions.staging) {
    const captured = await corpusCapture(conversions.cases.find(({ name }) => name === item.of)!.capture as CorpusCapture)
    const changed: Capture = { ...captured, readFile: async path => path !== item.path ? captured.readFile(path) : item.content === null ? Promise.reject(Error("gone")) : new TextEncoder().encode(item.content) }
    expect(await convertPluginTree(changed, identity).then(() => undefined, (error: CaptureError) => [error.code, error.path]), item.name).toEqual([item.kernel, item.path])
  }
})
