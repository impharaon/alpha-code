import { expect, test } from "bun:test"
import lsp from "../test/plugin-package-lsp-description.v1.json"
import { BUNDLED_LOCATOR_KERNEL_REVISION, KERNEL_REVISION, TARGET_PLATFORMS, canonicalJson, canonicalJsonBytes, containerCommand, decodePluginPackageV2, installedExecutables, installedPackageTree, parseImageReference, pinContainerImages, pluginTreeDigest, requiredKernelRevision, renderPluginText, sha256Hex, targetPlatformOf, validConnectorApp, validConnectorSetup, validPluginTree } from "./index"
import type { CopiedPluginPackage, TreeNode } from "./index"
import { manifest, nativeFile, nativeManifest } from "../test/fixture"
import samples from "../test/official-cloud-samples.json"

function codes(value: unknown) {
  const result = decodePluginPackageV2(value)
  expect(result.ok).toBe(false)
  return result.ok ? [] : result.errors.map(error => error.code)
}

// Fast decoder cases. Samples: catalog-src/packages/package.{dbhub-readonly,github-official}/1.0.1,
// catalog-src/catalog.json cloud installSpecs, and the published cloud.image/1.0.0
// codepuppy-package/66b13419d0459a8186c88508913deea78ddacd66dc9d871839139349c63671b4.json.
// Only MCP transport/Text/SecretNeed and EntryBase are normalized to the V2 grammar.
function samplePackage(entry: Record<string, unknown>, secret?: string) {
  const value = manifest()
  return { ...value, entries: [{ id: "sample", sourceName: "sample", sourcePath: value.entries[0]!.sourcePath, ...entry }],
    secrets: secret ? [{ id: secret, componentId: "sample", label: secret, targets: [] }] : [] }
}

// Frozen KR=4 L3 command; v1 remains the signed catalog sample above.
const dbhubV2 = { kind: "mcp", transport: "stdio", officialRecipe: "dbhub-readonly-v2",
  command: [[{ binding: "bundledNode" }], [{ binding: "pluginRoot" }, "/dist/dbhub-stdio.mjs"], ["--transport"], ["stdio"]], environment: {} }
const dbhubV1 = { kind: "mcp", transport: "stdio", officialRecipe: samples.dbhub.behavior.officialRecipe,
  command: samples.dbhub.behavior.command.map(token => [token]), environment: samples.dbhub.behavior.environment }

test("official MCP recipes decode and reject tampered definitions and secret requirements", () => {
  const dbhub = dbhubV2
  const github = { kind: "mcp", transport: "http", officialRecipe: samples.github.behavior.officialRecipe,
    url: [samples.github.behavior.url], oauth: false,
    headers: { Authorization: ["Bearer ", { secret: "GITHUB_PERSONAL_ACCESS_TOKEN" }],
      "X-MCP-Toolsets": [samples.github.behavior.headersTemplate["X-MCP-Toolsets"]],
      "X-MCP-Readonly": [samples.github.behavior.headersTemplate["X-MCP-Readonly"]] } }
  expect(decodePluginPackageV2(samplePackage(dbhubV1, "DSN")).ok).toBe(true)
  expect(codes(samplePackage({ ...dbhubV1, command: dbhubV2.command }, "DSN"))).toContain("schema")
  expect(decodePluginPackageV2(samplePackage(dbhub, "DSN")).ok).toBe(true)
  for (const transport of ["http", "sse"]) for (const oauth of [false, undefined])
    expect(decodePluginPackageV2(samplePackage({ ...github, transport, oauth }, "GITHUB_PERSONAL_ACCESS_TOKEN")).ok).toBe(true)
  for (const entry of [
    { ...dbhub, officialRecipe: "unknown" }, { ...dbhub, officialRecipe: "github-remote-v1" },
    { ...dbhub, command: [["npx"], ["-y"], ["@bytebase/dbhub@latest"], ["--transport"], ["stdio"]] },
    { ...dbhub, command: [["npx"], ["-y"], ["@bytebase/dbhub@1.5.0"], ["--transport"], ["stdio"]] },
    ...dbhub.command.map((_, index) => ({ ...dbhub, command: dbhub.command.map((part, at) => at === index ? ["tampered"] : part) })),
    { ...dbhub, command: [...dbhub.command, ["extra"]] },
    { ...dbhub, command: [[{ binding: "bundledNode" }, "extra"], ...dbhub.command.slice(1)] },
    { ...dbhub, command: [dbhub.command[0], [{ binding: "pluginRoot" }, "/dist/other.mjs"], ...dbhub.command.slice(2)] },
    { ...dbhub, command: [[{ environment: { name: "COMMAND" } }], ...dbhub.command.slice(1)] },
    { ...dbhub, environment: { DSN: [{ secret: "DSN" }] } },
  ]) expect(codes(samplePackage(entry, "DSN"))).toContain("schema")
  for (const entry of [
    { ...github, officialRecipe: "unknown" }, { ...github, officialRecipe: "dbhub-readonly-v1" },
    { ...github, url: ["https://example.test/mcp/"] }, { ...github, url: [{ environment: { name: "URL" } }] },
    { ...github, oauth: { id: "login", componentId: "sample", kind: "mcp-oauth", required: true, serviceId: "github", serverUrl: samples.github.behavior.url } },
    { ...github, headers: { ...github.headers, extra: ["value"] } },
    ...Object.keys(github.headers).map(key => ({ ...github, headers: { ...github.headers, [key]: ["tampered"] } })),
    { ...github, headers: { ...github.headers, Authorization: ["Bearer ", { secret: "OTHER" }] } },
  ]) expect(codes(samplePackage(entry, "GITHUB_PERSONAL_ACCESS_TOKEN"))).toContain("schema")
  for (const entry of [dbhubV1, dbhub, github]) {
    expect(codes(samplePackage(entry))).toContain("schema")
    expect(codes(samplePackage(entry, "OTHER"))).toContain("schema")
    const value = samplePackage(entry, entry === github ? "GITHUB_PERSONAL_ACCESS_TOKEN" : "DSN")
    expect(codes({ ...value, secrets: [...value.secrets, { id: "OTHER", componentId: "sample", label: "Other", targets: [] }] })).toContain("schema")
    expect(codes({ ...value, secrets: value.secrets.map(secret => ({ ...secret, componentId: "unrelated" })) })).toContain("schema")
  }
})

test.each([
  { transport: "stdio", field: "forwardEnvironment", value: [{ name: "NODE_OPTIONS", source: "local" }] },
  { transport: "stdio", field: "floatingVersion", value: { commandIndex: 2, token: "@bytebase/dbhub@1.5.0" } },
  { transport: "stdio", field: "cwd", value: ["workdir"] },
  { transport: "stdio", field: "loopbackPorts", value: [9876] },
  { transport: "stdio", field: "setup", value: { finalStep: "Enable the add-on." } },
  { transport: "stdio", field: "appEndpoints", value: { bundleId: "org.blenderfoundation.blender" } },
  { transport: "stdio", field: "timeoutMs", value: 1000 },
  { transport: "stdio", field: "timeouts", value: { startupMs: 1000 } },
  { transport: "http", field: "timeoutMs", value: 1000 },
  { transport: "http", field: "timeouts", value: { catalogMs: 1000 } },
  { transport: "sse", field: "timeoutMs", value: 1000 },
  { transport: "sse", field: "timeouts", value: { catalogMs: 1000 } },
])("official $transport recipe rejects extra $field", ({ transport, field, value }) => {
  const entry = transport === "stdio"
    ? dbhubV2
    : { kind: "mcp", transport, officialRecipe: samples.github.behavior.officialRecipe, url: [samples.github.behavior.url],
      headers: { Authorization: ["Bearer ", { secret: "GITHUB_PERSONAL_ACCESS_TOKEN" }],
        "X-MCP-Toolsets": [samples.github.behavior.headersTemplate["X-MCP-Toolsets"]],
        "X-MCP-Readonly": [samples.github.behavior.headersTemplate["X-MCP-Readonly"]] } }
  const secret = transport === "stdio" ? "DSN" : "GITHUB_PERSONAL_ACCESS_TOKEN"
  expect(codes(samplePackage({ ...entry, [field]: value }, secret))).toContain("schema")
  // The execution options remain available to ordinary MCP definitions.
  const ordinary = samplePackage({ ...entry, officialRecipe: undefined, [field]: value }, secret)
  expect(decodePluginPackageV2({ ...ordinary, ownership: { ...ordinary.ownership, supportTier: "first-party" } }).ok).toBe(true)
})

test("cloud form entries decode published image behavior and reject invalid fields", () => {
  const entry = { kind: "cloud", behavior: samples.image }
  expect(decodePluginPackageV2(samplePackage(entry)).ok).toBe(true)
  const field = samples.image.fields[0]!
  const select = { name: "style", control: "select", required: false, label: "Style", options: [{ value: "plain", label: "Plain" }], default: "plain" }
  expect(decodePluginPackageV2(samplePackage({ ...entry, behavior: { ...entry.behavior, fields: [field, select], fixed: [{ name: "format", value: "png" }] } })).ok).toBe(true)
  for (const behavior of [
    { ...samples.image, fields: [{ ...field, control: "slider" }] },
    { ...samples.image, fields: [{ ...field, name: "Invalid.name" }] },
    { ...samples.image, fields: [field, field] },
    { ...samples.image, fixed: [{ name: "prompt", value: "duplicate" }] },
    { ...samples.image, fixed: [{ name: "format", value: "png" }, { name: "format", value: "jpg" }] },
    { ...samples.image, fields: [{ ...field, minChars: field.maxChars + 1 }] },
    { ...samples.image, fields: [{ ...field, maxChars: 65537 }] },
    { ...samples.image, fields: [{ ...select, options: [select.options[0], select.options[0]] }] },
    { ...samples.image, fields: [{ ...select, default: "missing" }] },
    { ...samples.image, pipelineKind: "Invalid" }, { ...samples.image, holdUsd: -1 },
    { ...samples.image, holdUsd: Infinity }, { ...samples.image, upstreamData: [] },
    { ...samples.image, fields: Array.from({ length: 17 }, (_, index) => ({ ...field, name: "field" + index })) },
  ]) expect(codes(samplePackage({ ...entry, behavior }))).toContain("schema")
  expect(codes(samplePackage({ ...entry, behavior: { ...samples.image, extra: true } }))).toContain("unknown-field")
  expect(codes(samplePackage({ ...entry, behavior: { ...samples.image, fields: [{ ...field, extra: true }] } }))).toContain("unknown-field")
})

test("cloud entries preserve all live catalog input contracts and budgets", () => {
  expect(samples.legacy.map(entry => entry.id)).toEqual(["cloud:code-review", "cloud:research", "cloud:docs"])
  for (const entry of samples.legacy) {
    expect(decodePluginPackageV2(samplePackage({ ...entry, kind: "cloud" })).ok).toBe(true)
    for (const behavior of [
      { ...entry.behavior, inputContract: [{ field: "input.diff", description: "Diff", required: "yes" }] },
      { ...entry.behavior, budgetDefaults: { ...entry.behavior.budgetDefaults, max_iter: -1 } },
      { ...entry.behavior, fields: [] },
    ]) expect(decodePluginPackageV2(samplePackage({ ...entry, kind: "cloud", behavior })).ok).toBe(false)
  }
})

test.each([
  { name: "duplicate input field", behavior: { inputContract: [samples.legacy[0]!.behavior.inputContract[0], samples.legacy[0]!.behavior.inputContract[0]] } },
  { name: "empty disclosure", behavior: { upstreamData: [""] } },
  { name: "overlong disclosure", behavior: { upstreamData: ["x".repeat(501)] } },
  ...(["max_iter", "max_tokens", "max_wall_clock_sec"] as const).map(key => ({ name: "default exceeds " + key,
    behavior: { budgetDefaults: { ...samples.legacy[0]!.behavior.budgetDefaults, [key]: samples.legacy[0]!.behavior.budgetLimits[key] + 1 } } })),
])("legacy cloud rejects $name", ({ behavior }) => {
  const entry = { ...samples.legacy[0]!, kind: "cloud" }
  expect(codes(samplePackage({ ...entry, behavior: { ...entry.behavior, ...behavior } }))).toContain("schema")
  expect(decodePluginPackageV2(samplePackage({ ...entry, behavior: { ...entry.behavior,
    budgetDefaults: entry.behavior.budgetLimits, upstreamData: ["x".repeat(500)] } })).ok).toBe(true)
})

test("V2 real package and all preserved subtypes round-trip through canonical JSON", () => {
  expect(decodePluginPackageV2(JSON.parse(canonicalJson(manifest())))).toEqual({ ok: true, value: manifest() })
  const value = { ...manifest(), ...lsp, schema: "codepuppy.plugin-package.v2" }
  expect(decodePluginPackageV2(value).ok).toBe(true)
})

test("V2 rejects unknown keys, identity, names, duplicate entries, paths and tree tampering", () => {
  const value = manifest()
  expect(codes({ ...value, extra: true })).toContain("unknown-field")
  expect(codes({ ...value, ownership: { ...value.ownership, extra: true } })).toContain("unknown-field")
  expect(codes({ ...value, entries: [{ ...value.entries[0], extra: true }] })).toContain("unknown-field")
  expect(codes({ ...value, id: "bad/id" })).toContain("bad-id")
  expect(codes({ ...value, name: "../invalid" })).toContain("bad-name")
  expect(codes({ ...value, entries: [value.entries[0], value.entries[0]] })).toContain("duplicate-entry")
  expect(decodePluginPackageV2({ ...value, entries: Array.from({ length: 256 }, (_, index) => ({ ...value.entries[0], id: String(index) })) }).ok).toBe(true)
  expect(codes({ ...value, entries: Array.from({ length: 257 }, (_, index) => ({ ...value.entries[0], id: String(index) })) })).toContain("too-many-entries")
  expect(codes({ ...value, entries: [{ ...value.entries[0], sourcePath: "../outside" }] })).toContain("path-escape")
  expect(codes({ ...value, treeDigest: "sha256:" + "0".repeat(64) })).toContain("schema")
  expect(codes({ ...value, entries: [{ ...value.entries[0], sourcePath: "missing.md" }] })).toContain("missing-file")
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  const directories = [...value.tree, { kind: "directory" as const, path: "definitions", mode: 0o755 }]
  expect(codes({ ...value, tree: directories, treeDigest: pluginTreeDigest(directories), entries: [{ ...value.entries[0], sourcePath: "definitions" }] })).toContain("missing-file")
  expect(codes({ ...value, risk: { hostCode: true } })).toContain("risk-mismatch")
  const future = decodePluginPackageV2({ requires: { kernelRevision: KERNEL_REVISION + 1 }, future: true })
  expect(future).toMatchObject({ ok: false, errors: [{ code: "kernel-too-old" }] })
  for (const input of [null, [], "invalid", {}, { ...value, entries: [null] }]) expect(decodePluginPackageV2(input).ok).toBe(false)
})

test("S17 host code file and sha512-pinned npm entries decode exactly", () => {
  const value = manifest()
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  const path = value.tree.find(node => node.kind === "file")!.path
  const file = { kind: "opencode-plugin", id: "plugin:server", sourceName: "server", sourcePath: path, target: { kind: "file", entry: path }, options: { nested: [null, true, 1, "value"] } }
  const host = { ...value, entries: [file], risk: { hostCode: true } }
  expect(decodePluginPackageV2(host).ok).toBe(true)
  const npm = { kind: "npm", package: "@example/server", version: "1.2.3", integrity: "sha512-" + "a".repeat(86) + "==" }
  expect(decodePluginPackageV2({ ...host, entries: [{ ...file, target: npm }] }).ok).toBe(true)
  for (const integrity of [undefined, "sha256-aGVsbG8=", "sha512-", "sha512-!", "sha512-a sha1-b", 1])
    expect(codes({ ...host, entries: [{ ...file, target: { ...npm, integrity } }] })).toContain("schema")
  expect(codes({ ...host, entries: [{ ...file, target: { ...npm, version: "^1.0.0" } }] })).toContain("schema")
  expect(codes({ ...host, entries: [{ ...file, target: { kind: "file", entry: "../server.ts" } }] })).toContain("path-escape")
  expect(codes({ ...host, entries: [{ ...file, target: { kind: "file", entry: "missing.ts" } }] })).toContain("missing-file")
  expect(codes({ ...host, entries: [{ ...file, hostCode: { runtimeRoot: "/tmp/injected" } }] })).toContain("unknown-field")
})

test("link packages retain bindings, original hook events, and escaping trees fail", () => {
  const value = manifest()
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  const { tree, treeDigest, ...common } = value
  const linked = { ...common, materialization: "link", link: { bindingId: treeDigest, topLevel: [...new Set(tree.map(node => node.path.split("/")[0]!))].map(path => ({ kind: "directory", path, mode: 0o755 })) } }
  expect(decodePluginPackageV2(linked).ok).toBe(true)
  const hook = { kind: "hook", id: "hook:custom", sourceName: "custom", sourcePath: tree[0]!.path, hook: { event: "CustomEcosystemEvent", type: "command", command: ["true"], async: false, asyncRewake: false, timeoutSeconds: 1, onFailure: "continue", order: 0, scope: { kind: "package" } } }
  expect(decodePluginPackageV2({ ...value, entries: [hook] }).ok).toBe(true)
  const escaped = [...tree, { kind: "symlink" as const, path: "escape", target: "../outside" }]
  expect(codes({ ...value, tree: escaped, treeDigest: pluginTreeDigest(escaped) })).toContain("path-escape")
  expect(validPluginTree([{ kind: "file", path: "x", bytes: 0, mode: 0o644, digest: treeDigest, extra: 1 }])).toBe(false)
})

// Fast: the public barrel import keeps decoder and revision dependencies visible to the PR selector.
test("presentation round-trips localized metadata with closed bounded fields", () => {
  const presentation = { displayName: "Word 文档读写", category: "文档", license: "MIT", tools: ["read_document"], runtimeDep: "Node.js" }
  const value = { ...manifest(), presentation }
  expect(decodePluginPackageV2(JSON.parse(canonicalJson(value)))).toEqual({ ok: true, value })
  expect(decodePluginPackageV2({ ...value, presentation: {} }).ok).toBe(true)
  for (const field of ["displayName", "category", "license", "runtimeDep"]) {
    expect(decodePluginPackageV2({ ...value, presentation: { [field]: "x".repeat(256) } }).ok).toBe(true)
    for (const invalid of ["", "x".repeat(257), null, 1, []])
      expect(codes({ ...value, presentation: { [field]: invalid } })).toContain("schema")
  }
  for (const invalid of [null, [], "name", { tools: "read" }, { tools: [""] }, { tools: [1] }, { tools: ["x".repeat(257)] }])
    expect(codes({ ...value, presentation: invalid })).toContain("schema")
  expect(decodePluginPackageV2({ ...value, presentation: { tools: [] } }).ok).toBe(true)
  expect(decodePluginPackageV2({ ...value, presentation: { tools: ["x".repeat(256)] } }).ok).toBe(true)
  expect(decodePluginPackageV2({ ...value, presentation: { "extra/key": true } })).toMatchObject({
    ok: false, errors: [{ code: "unknown-field", path: "/presentation/extra~1key" }],
  })
})

// Fast: locale grammar and ownership rules run through the public decoder; no disk inputs.
test("presentation locales validate NFC copy, closed keys and Unicode character bounds", () => {
  const copy = { displayName: "文档助手", description: "读取文档", toolDescriptions: { read_document: "只读查看文档" } }
  const value = { ...manifest(), presentation: { locales: { zh: copy, en: { displayName: "Documents", description: "Read documents" } } } }
  expect(decodePluginPackageV2(JSON.parse(canonicalJson(value)))).toEqual({ ok: true, value })
  expect(requiredKernelRevision(value)).toBe(4)
  expect(requiredKernelRevision({ ...manifest(), presentation: { locales: {} } })).toBe(4)
  for (const locales of [{}, { zh: copy }, { en: copy }])
    expect(decodePluginPackageV2({ ...value, presentation: { locales } }).ok).toBe(true)
  for (const locales of [null, [], "zh", { zh: null }, { zh: [] }, { zh: {} }, { zh: { displayName: "name" } }])
    expect(codes({ ...value, presentation: { locales } })).toContain("schema")
  expect(decodePluginPackageV2({ ...value, presentation: { locales: { fr: copy } } })).toMatchObject({ ok: false, errors: [{ code: "unknown-field", path: "/presentation/locales/fr" }] })
  expect(decodePluginPackageV2({ ...value, presentation: { locales: { zh: { ...copy, extra: true } } } })).toMatchObject({ ok: false, errors: [{ code: "unknown-field", path: "/presentation/locales/zh/extra" }] })
  for (const [field, max] of [["displayName", 80], ["description", 500], ["toolDescriptions", 256]] as const) {
    for (const text of ["x", "界".repeat(max), "😀".repeat(max), "é"]) {
      const localized = { ...copy, [field]: field === "toolDescriptions" ? { read_document: text } : text }
      expect(decodePluginPackageV2({ ...value, presentation: { locales: { zh: localized } } }).ok).toBe(true)
    }
    for (const text of ["", "x".repeat(max + 1), "e\u0301", "bad\ncopy", "bad\u007fcopy", "bad\u0085copy", null, 1, []]) {
      const localized = { ...copy, [field]: field === "toolDescriptions" ? { "read/doc~": text } : text }
      expect(codes({ ...value, presentation: { locales: { zh: localized } } })).toContain("schema")
    }
  }
  for (const toolDescriptions of [null, [], "read"])
    expect(codes({ ...value, presentation: { locales: { zh: { ...copy, toolDescriptions } } } })).toContain("schema")
})

test.each(["bundledNode", "bundledOfficePython", "appResources", "firstPartyCacheRoot"] as const)("privileged %s binding requires the declared first-party ownership and placement", binding => {
  const value = manifest()
  const bound = { ...value, entries: [{ ...value.entries[0]!, instruction: [{ environment: { name: "RUNTIME", default: [{ binding }] } }] }] }
  const firstParty = { ...bound, ownership: { ...bound.ownership, supportTier: "first-party" as const } }
  // A shipped locator (KR 4): the binding alone sets the requirement; an unnamed locator would need the current kernel.
  const bundled = { ...firstParty, provider: "bundled" as const, source: { kind: "bundled" as const, locator: "office-mcp" } }
  expect(decodePluginPackageV2(bundled).ok).toBe(true)
  expect(requiredKernelRevision(bundled)).toBe(4)
  expect(renderPluginText([{ binding }], { pluginRoot: "/plugin", projectDir: "/project", [binding]: "/runtime" })).toBe("/runtime")
  for (const rejected of [bound, { ...bundled, ownership: { ...bundled.ownership, distributed: "third-party" } },
    { ...bundled, ownership: { ...bundled.ownership, supportTier: "community" } }])
    expect(decodePluginPackageV2(rejected)).toMatchObject({ ok: false, errors: [{ code: "schema", path: "/entries/0/instruction/0/environment/default/0/binding", detail: "Privileged host runtime binding requires a first-party package" }] })
  expect(renderPluginText([{ binding }], { pluginRoot: "/plugin", projectDir: "/project" })).toBe("${" + binding + "}")
  const interpreter = binding === "bundledNode" || binding === "bundledOfficePython"
  for (const placed of [firstParty, { ...bundled, provider: value.provider }, { ...bundled, source: value.source }])
    expect(decodePluginPackageV2(placed).ok).toBe(interpreter)
  const official = samplePackage(dbhubV2, "DSN")
  const withRecipe = { ...bound, entries: [...bound.entries, ...official.entries], secrets: official.secrets }
  expect(decodePluginPackageV2(withRecipe).ok).toBe(interpreter)
  expect(decodePluginPackageV2({ ...withRecipe, provider: bundled.provider, source: bundled.source }).ok).toBe(true)
  expect(codes({ ...withRecipe, ownership: { ...withRecipe.ownership, distributed: "third-party" } })).toContain("schema")
})

test("revision and ownership inspect Text slots across entry kinds without interpreting arbitrary JSON", () => {
  const value = manifest()
  const skill = value.entries[0]!
  if (skill.kind !== "skill") throw Error("Expected skill fixture")
  const text = [{ binding: "bundledNode" }]
  const server = { command: ["pyright-langserver"], args: [], extensionToLanguage: { ".py": "python" }, transport: "stdio", env: {}, restartOnCrash: false, diagnostics: true }
  const hook = { event: "CustomEcosystemEvent", timeoutSeconds: 1, onFailure: "continue", order: 0, scope: { kind: "package" } }
  for (const entry of [
    { kind: "command", instruction: text, invocation: skill.invocation },
    { kind: "agent", instruction: text, invocation: skill.invocation },
    { ...skill, dependencies: [{ type: "mcp", value: "sample", url: text }] },
    { kind: "output-style", instruction: text, keepCodingInstructions: false },
    { kind: "monitor", command: text, description: "Monitor", when: { kind: "always" } },
    { kind: "hook", hook: { ...hook, type: "command", command: ["run"], args: [text], async: false, asyncRewake: false } },
    { kind: "hook", hook: { ...hook, type: "command", command: text, async: false, asyncRewake: false } },
    { kind: "hook", hook: { ...hook, type: "prompt", prompt: text, continueOnBlock: false } },
    ...["command", "environment", "cwd"].map(field => ({ kind: "mcp", transport: "stdio", command: [["run"]], environment: {},
      [field]: field === "command" ? [text] : field === "environment" ? { RUNTIME: text } : text })),
    { kind: "mcp", transport: "http", url: text, headers: {} },
    { kind: "mcp", transport: "sse", url: ["https://example.test"], headers: { Runtime: text } },
    { kind: "mcp", transport: "http", url: ["https://example.test"], headers: {}, oauth: { id: "login", componentId: "sample", kind: "mcp-oauth", required: true, serviceId: "sample", serverUrl: "https://example.test", oauth: { clientSecret: text } } },
    ...["command", "args", "env", "workspaceFolder", "initializationOptions", "settings"].map(field => ({ kind: "lsp", server: { ...server,
      [field]: field === "args" ? [text] : field === "env" ? { RUNTIME: text } : field === "settings" || field === "initializationOptions" ? { value: { runtime: "" }, bindings: { "/runtime": text } } : text } })),
  ]) {
    const sample = samplePackage(entry)
    expect(codes(sample)).toContain("schema")
    const decoded = decodePluginPackageV2({ ...sample, ownership: { ...sample.ownership, supportTier: "first-party" } })
    if (!decoded.ok) throw Error(JSON.stringify(decoded.errors))
    expect(decoded.ok).toBe(true)
    expect(requiredKernelRevision(decoded.value)).toBe(4)
  }
  for (const entry of [
    { kind: "lsp", server: { ...server, settings: { value: { binding: "bundledNode" }, bindings: {} } } },
    { kind: "mcp", transport: "stdio", command: [[{ binding: "pluginRoot" }]], environment: {} },
  ]) {
    const decoded = decodePluginPackageV2(samplePackage(entry))
    expect(decoded.ok).toBe(true)
    if (!decoded.ok) throw Error("Expected ordinary JSON/Text fixture")
    expect(requiredKernelRevision(decoded.value)).toBe(1)
  }
})

test("requiredKernelRevision computes the feature minimum independently of declared revision", () => {
  const value = manifest()
  expect(KERNEL_REVISION).toBe(9)
  expect(requiredKernelRevision(value)).toBe(1)
  expect(requiredKernelRevision({ ...value, requires: { kernelRevision: 99 } })).toBe(1)
  const dbhub = dbhubV2
  const github = { kind: "mcp", transport: "http", officialRecipe: samples.github.behavior.officialRecipe,
    url: [samples.github.behavior.url], headers: { Authorization: ["Bearer ", { secret: "GITHUB_PERSONAL_ACCESS_TOKEN" }],
      "X-MCP-Toolsets": [samples.github.behavior.headersTemplate["X-MCP-Toolsets"]],
      "X-MCP-Readonly": [samples.github.behavior.headersTemplate["X-MCP-Readonly"]] } }
  for (const sample of [samplePackage(dbhubV1, "DSN"), samplePackage(dbhub, "DSN"), samplePackage(github, "GITHUB_PERSONAL_ACCESS_TOKEN"),
    samplePackage({ kind: "cloud", behavior: samples.image }), ...samples.legacy.map(entry => samplePackage({ ...entry, kind: "cloud" }))]) {
    const decoded = decodePluginPackageV2(sample)
    expect(decoded.ok).toBe(true)
    if (!decoded.ok) throw Error("Expected valid feature fixture")
    const revision = decoded.value.entries.some(entry => entry.kind === "mcp" && entry.officialRecipe === "dbhub-readonly-v2") ? 4 : 2
    expect(requiredKernelRevision(decoded.value)).toBe(revision)
    expect(requiredKernelRevision({ ...decoded.value, presentation: {} })).toBe(revision === 4 ? 4 : 3)
  }
  const ordinary = decodePluginPackageV2(samplePackage({ ...dbhub, officialRecipe: undefined, command: [["node"]] }))
  expect(ordinary.ok).toBe(true)
  if (!ordinary.ok) throw Error("Expected ordinary MCP fixture")
  expect(requiredKernelRevision(ordinary.value)).toBe(1)
  expect(requiredKernelRevision({ ...ordinary.value, entries: ordinary.value.entries.map(entry => ({ ...entry, officialRecipe: "dbhub-readonly-v2" as const })) })).toBe(4)
  expect(requiredKernelRevision({ ...value, presentation: {} })).toBe(3)
  expect(requiredKernelRevision({ ...value, presentation: { displayName: "GitHub（官方，只读）" } })).toBe(3)
})

// Revision 6 (#2000): a local connector names the loopback ports its own process reaches (an app's add-on listening on 9876).
test("loopbackPorts: distinct ports 1..65535 on a local connector, revision 6; anything else is refused", () => {
  const local = { kind: "mcp", transport: "stdio", command: [["uvx"], ["sketchpad-mcp==1.0.0"]], environment: { DISABLE_TELEMETRY: ["1"] } }
  for (const loopbackPorts of [[9876], [1, 65535], [9876, 9877]]) {
    const decoded = decodePluginPackageV2(samplePackage({ ...local, loopbackPorts }))
    expect(decoded.ok).toBe(true)
    if (!decoded.ok) throw Error("Expected a local connector with loopback ports")
    expect(decoded.value.entries[0]).toMatchObject({ loopbackPorts })
    expect(requiredKernelRevision(decoded.value)).toBe(6)
  }
  for (const loopbackPorts of [[], [0], [65536], [-1], [9876.5], ["9876"], [9876, 9876], 9876, null, [NaN]])
    expect(codes(samplePackage({ ...local, loopbackPorts }))).toContain("schema")
  const remote = { kind: "mcp", transport: "http", url: ["https://example.test/mcp"], headers: {} }
  expect(decodePluginPackageV2(samplePackage(remote)).ok).toBe(true)
  expect(codes(samplePackage({ ...remote, loopbackPorts: [9876] }))).toContain("unknown-field")
})

// Revision 6 (#2000, owner 2026-12-08): a local connector says which Mac app it drives, how its add-on is installed and the one
// step left to the user. Any app: the fixture is a made-up drawing app.
test("setup: app, add-on and the user's last step on a local connector, revision 6; bad shapes and unknown keys are refused", () => {
  const local = { kind: "mcp", transport: "stdio", command: [["uvx"], ["sketchpad-mcp==1.0.0"]], environment: {} }
  const app = { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" }
  const addon = { command: ["uvx", "sketchpad-mcp==1.0.0", "install-addon"] }
  const finalStep = "打开 Sketchpad，在「设置 › 插件」里勾选「Sketchpad MCP」。"
  for (const setup of [{ app, addon, finalStep }, { finalStep }, { addon }, { app }, { app: { ...app, brewCask: "sketchpad@beta" }, addon: { command: ["/usr/local/bin/sketchpad", "--install-addon", "My Add-ons"] } }]) {
    const decoded = decodePluginPackageV2(samplePackage({ ...local, setup }))
    expect(decoded.ok).toBe(true)
    if (!decoded.ok) throw Error("Expected a local connector with setup")
    expect(decoded.value.entries[0]).toMatchObject({ setup })
    expect(requiredKernelRevision(decoded.value)).toBe(6)
    expect(validConnectorSetup(setup)).toBe(true)
  }
  const bad = [
    {}, null, "brew install --cask sketchpad", [], { finalStep: "" }, { finalStep: "   " }, { finalStep: "第一步\n第二步" }, { finalStep: "x".repeat(301) }, { finalStep: 1 },
    { app: { name: "Sketchpad", bundle: "Sketchpad.app" } }, { app: { ...app, bundle: "Sketchpad" } }, { app: { ...app, bundle: "../Sketchpad.app" } },
    { app: { ...app, bundle: "/Applications/Sketchpad.app" } }, { app: { ...app, bundle: ".app" } }, { app: { ...app, name: "" } },
    { app: { ...app, brewCask: "Sketchpad" } }, { app: { ...app, brewCask: "sketchpad; rm -rf ~" } }, { app: { ...app, brewCask: "" } },
    { addon: { command: [] } }, { addon: { command: "uvx sketchpad-mcp install-addon" } }, { addon: { command: ["uvx", ""] } }, { addon: { command: ["uvx", "a\nb"] } },
    { addon: { command: Array.from({ length: 65 }, () => "x") } }, { addon: {} },
  ]
  for (const setup of bad) {
    expect(codes(samplePackage({ ...local, setup }))).toContain("schema")
    expect(validConnectorSetup(setup)).toBe(false)
  }
  for (const [setup, path] of [
    [{ finalStep, steps: ["x"] }, "/setup/steps"], [{ app: { ...app, url: "https://example.test" } }, "/setup/app/url"], [{ addon: { ...addon, shell: true } }, "/setup/addon/shell"],
  ] as const) {
    const decoded = decodePluginPackageV2(samplePackage({ ...local, setup }))
    expect(decoded.ok ? [] : decoded.errors.map(error => [error.code, error.path])).toContainEqual(["unknown-field", "/entries/0" + path])
    expect(validConnectorSetup(setup)).toBe(false)
  }
  const remote = { kind: "mcp", transport: "http", url: ["https://example.test/mcp"], headers: {} }
  expect(codes(samplePackage({ ...remote, setup: { finalStep } }))).toContain("unknown-field")
})

// Revision 7 (DESIGN-connector-local-reach §4.1): a local connector names the Mac app whose open endpoints it reaches, by bundle
// identifier only. The real sample is Blender's (P-27); a package carries no app name.
test("appEndpoints: one bundle identifier on a local connector, revision 7; names, paths and unknown keys are refused", () => {
  const local = { kind: "mcp", transport: "stdio", command: [["uvx"], ["frugal-blender-mcp==0.1.0"]], environment: {} }
  for (const appEndpoints of [{ bundleId: "org.blenderfoundation.blender" }, { bundleId: "com.google.Chrome" }, { bundleId: "com.example.my-app" }]) {
    const decoded = decodePluginPackageV2(samplePackage({ ...local, appEndpoints, loopbackPorts: [9876], setup: { finalStep: "Click Start bridge in Blender." } }))
    expect(decoded.ok).toBe(true)
    if (!decoded.ok) throw Error("Expected a local connector with appEndpoints")
    expect(decoded.value.entries[0]).toMatchObject({ appEndpoints })
    expect(requiredKernelRevision(decoded.value)).toBe(7)
    expect(validConnectorApp(appEndpoints)).toBe(true)
  }
  for (const appEndpoints of [{}, null, "org.blenderfoundation.blender", { bundleId: "Blender" }, { bundleId: "/Applications/Blender.app" }, { bundleId: "org..blender" },
    { bundleId: "org.blender foundation.blender" }, { bundleId: "org.blender." }, { bundleId: "a." + "b".repeat(254) }, { bundleId: 1 }]) {
    expect(codes(samplePackage({ ...local, appEndpoints }))).toContain("schema")
    expect(validConnectorApp(appEndpoints)).toBe(false)
  }
  const named = decodePluginPackageV2(samplePackage({ ...local, appEndpoints: { bundleId: "org.blenderfoundation.blender", name: "Blender" } }))
  expect(named.ok ? [] : named.errors.map(error => [error.code, error.path])).toContainEqual(["unknown-field", "/entries/0/appEndpoints/name"])
  expect(validConnectorApp({ bundleId: "org.blenderfoundation.blender", name: "Blender" })).toBe(false)
  const remote = { kind: "mcp", transport: "http", url: ["https://example.test/mcp"], headers: {} }
  expect(codes(samplePackage({ ...remote, appEndpoints: { bundleId: "org.blenderfoundation.blender" } }))).toContain("unknown-field")
})

// Revision 7 (§4.1): a container connector is one digest-pinned image; its command is `docker`, that image, then image arguments.
// Image from the registry record ai.aliengiraffe/spotdb 0.1.0 (P-10); the digest is the one Docker pulled for alpine:3.23 (P-21).
test("container: a pinned image, docker and the image as its first words, image arguments after them, revision 7", () => {
  const digest = "sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2"
  const image = "docker.io/aliengiraffe/spotdb:0.1.0@" + digest
  const container = { kind: "mcp", transport: "stdio", container: { image }, command: containerCommand({ image }, [["serve"], ["--transport"], [{ option: "transport" }]]),
    environment: { "X-API-Key": [{ secret: "X-API-Key" }], DOCKER_HOST: ["unix:///elsewhere.sock"] } }
  const decoded = decodePluginPackageV2(samplePackage(container, "X-API-Key"))
  expect(decoded.ok).toBe(true)
  if (!decoded.ok) throw Error("Expected a container connector")
  expect(decoded.value.entries[0]).toMatchObject({ container: { image }, command: [["docker"], [image], ["serve"], ["--transport"], [{ option: "transport" }]] })
  expect(requiredKernelRevision(decoded.value)).toBe(7)
  for (const entry of [
    { ...container, container: { image: "docker.io/aliengiraffe/spotdb:0.1.0" }, command: containerCommand({ image: "docker.io/aliengiraffe/spotdb:0.1.0" }, []) },
    { ...container, container: { image: "--privileged" }, command: containerCommand({ image: "--privileged" }, []) },
    { ...container, container: { image: "-v=/:/host@" + digest }, command: containerCommand({ image: "-v=/:/host@" + digest }, []) },
    { ...container, command: [["docker"], ["docker.io/other/image:1@" + digest]] },
    { ...container, command: [["podman"], [image]] },
    { ...container, command: [["docker"]] },
    { ...container, command: [["docker"], [{ option: "image" }]] },
    { ...container, environment: { "A=B": ["x"] } },
    { ...container, environment: { "HAS SPACE": ["x"] } },
    ...[["loopbackPorts", [9876]], ["appEndpoints", { bundleId: "com.docker.docker" }], ["setup", { finalStep: "Open Docker." }], ["cwd", ["/"]],
      ["floatingVersion", { commandIndex: 1, token: "0.1.0" }], ["forwardEnvironment", [{ name: "PATH", source: "local" }]]].map(([key, value]) => ({ ...container, [key as string]: value })),
  ]) expect(codes(samplePackage(entry, "X-API-Key")), JSON.stringify(entry.command)).toContain("schema")
  const extra = decodePluginPackageV2(samplePackage({ ...container, container: { image, platform: "linux/amd64" } }, "X-API-Key"))
  expect(extra.ok ? [] : extra.errors.map(error => [error.code, error.path])).toContainEqual(["unknown-field", "/entries/0/container/platform"])
})

test("parseImageReference reads the distribution grammar and completes Docker Hub short names", () => {
  const digest = "sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2"
  expect(parseImageReference("docker.io/aliengiraffe/spotdb:0.1.0")).toEqual({ registry: "docker.io", repository: "aliengiraffe/spotdb", tag: "0.1.0" })
  expect(parseImageReference("ghcr.io/apithreshold/apithreshold:0.1.0")).toEqual({ registry: "ghcr.io", repository: "apithreshold/apithreshold", tag: "0.1.0" })
  expect(parseImageReference("alpine:3.23@" + digest)).toEqual({ registry: "docker.io", repository: "library/alpine", tag: "3.23", digest })
  expect(parseImageReference("docker.io/library/alpine@" + digest)).toEqual({ registry: "docker.io", repository: "library/alpine", digest })
  expect(parseImageReference("aliengiraffe/spotdb")).toEqual({ registry: "docker.io", repository: "aliengiraffe/spotdb" })
  expect(parseImageReference("localhost:5000/team/tool:v1")).toEqual({ registry: "localhost:5000", repository: "team/tool", tag: "v1" })
  for (const bad of ["", "--privileged", "-v", "Alpine", "alpine:", "alpine@sha256:short", "alpine@md5:" + "a".repeat(64), "alpine:tag with space", "docker.io/", "a//b", "a/b/", "x".repeat(600)])
    expect(parseImageReference(bad), bad).toBeUndefined()
})

test("pinContainerImages pins each unpinned container image and its command word, and refuses an image it has no digest for", () => {
  const digest = "sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2"
  const image = "docker.io/aliengiraffe/spotdb:0.1.0"
  const entry = { id: "sample", sourceName: "sample", sourcePath: "server.json", kind: "mcp" as const, transport: "stdio" as const, container: { image }, command: containerCommand({ image }, [["serve"]]), environment: {} }
  const pkg = { ...manifest(), entries: [entry] } as Parameters<typeof pinContainerImages>[0]
  const pinned = pinContainerImages(pkg, new Map([[image, digest]]))
  expect(pinned.entries[0]).toMatchObject({ container: { image: image + "@" + digest }, command: [["docker"], [image + "@" + digest], ["serve"]] })
  expect(pkg.entries[0]).toMatchObject({ container: { image } })
  expect(pinContainerImages(pinned, new Map())).toEqual(pinned)
  expect(() => pinContainerImages(pkg, new Map())).toThrow("container image not pinned")
})

test("requires kernelRevision accepts positive safe integers and rejects invalid numbers", () => {
  for (const kernelRevision of [1, 2, 3, 4, 5, 6, 7])
    expect(decodePluginPackageV2({ ...manifest(), requires: { kernelRevision } }).ok).toBe(true)
  for (const kernelRevision of [0, -1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, "1"])
    expect(codes({ ...manifest(), requires: { kernelRevision } })).toContain("schema")
})

// Fast layer: callback samples from ui-mac's existing MCP OAuth configuration contract.
test("MCP OAuth callback URLs retain HTTP callbacks and reject invalid or credential-bearing URLs", () => {
  const oauth = { id: "login:sample", componentId: "sample", kind: "mcp-oauth", required: true, serviceId: "sample", serverUrl: "https://mcp.example.com/mcp" }
  const entry = { kind: "mcp", transport: "http", url: [oauth.serverUrl], headers: {}, oauth }
  for (const redirectUri of ["https://client.example.com/callback", "http://127.0.0.1:4321/callback"]) {
    const decoded = decodePluginPackageV2(samplePackage({ ...entry, oauth: { ...oauth, oauth: { redirectUri } } }))
    expect(decoded).toMatchObject({ ok: true, value: { entries: [{ oauth: { oauth: { redirectUri } } }] } })
  }
  for (const redirectUri of ["file:///tmp/callback", "javascript:alert(1)", "/callback", "https://user:password@client.example.com/callback", "https://client.example.com/\ncallback", "https://client.example.com/\u007fcallback", 12, null])
    expect(codes(samplePackage({ ...entry, oauth: { ...oauth, oauth: { redirectUri } } }))).toContain("schema")
  expect(codes(samplePackage({ ...entry, oauth: { ...oauth, oauth: { redirectURI: "https://client.example.com/callback" } } }))).toContain("unknown-field")
})

test("targetPlatformOf maps exactly the three shipped desktop targets", () => {
  expect(TARGET_PLATFORMS).toEqual(["darwin-arm64", "win32-x64", "win32-arm64"])
  expect([["darwin", "arm64"], ["win32", "x64"], ["win32", "arm64"]].map(([platform, arch]) => targetPlatformOf(platform!, arch!))).toEqual([...TARGET_PLATFORMS])
  for (const [platform, arch] of [["darwin", "x64"], ["linux", "x64"], ["linux", "arm64"], ["win32", "ia32"], ["darwin-arm64", ""], ["", "darwin-arm64"]])
    expect(targetPlatformOf(platform!, arch!)).toBeUndefined()
})

test("KR 5 native package decodes, needs revision 5 and merges only its own platform overlay", () => {
  const value = nativeManifest()
  const decoded = decodePluginPackageV2(value)
  expect(decoded).toEqual({ ok: true, value })
  expect(requiredKernelRevision(value)).toBe(5)
  const darwin = installedPackageTree(value, "darwin-arm64")!
  expect(darwin).toEqual([...value.tree, ...value.platformTrees!["darwin-arm64"]!.tree])
  // The common treeDigest never covers the binaries; the installed identity is the merged tree's digest.
  expect(pluginTreeDigest(darwin)).not.toBe(value.treeDigest)
  expect(pluginTreeDigest(darwin)).not.toBe(pluginTreeDigest(installedPackageTree(value, "win32-x64")!))
  expect(installedPackageTree(value, "win32-arm64")).toBeUndefined()
  expect(installedPackageTree(value, undefined)).toBeUndefined()
  expect(installedExecutables(value, "win32-x64")).toEqual({ dbtool: "bin/win32-x64/dbtool.exe" })
  expect(installedExecutables(value, "win32-arm64")).toEqual({})
  // Packages without platformTrees keep their tree, revision and bytes on every host.
  const plain = manifest() as CopiedPluginPackage
  for (const platform of [...TARGET_PLATFORMS, undefined]) {
    expect(installedPackageTree(plain, platform)).toBe(plain.tree)
    expect(installedExecutables(plain, platform)).toEqual({})
  }
  expect(requiredKernelRevision(plain)).toBe(1)
  expect(sha256Hex(canonicalJsonBytes(plain))).toBe(sha256Hex(canonicalJsonBytes(manifest())))
})

test("renderPluginText resolves an executable or shows its placeholder", () => {
  const text = [{ executable: "dbtool" }] as const
  expect(renderPluginText(text, { pluginRoot: "/p", projectDir: "/w", resolveExecutable: name => "/p/bin/" + name })).toBe("/p/bin/dbtool")
  expect(renderPluginText(text, { pluginRoot: "/p", projectDir: "/w", resolveExecutable: () => undefined })).toBe("${executable:dbtool}")
  expect(renderPluginText(text, { pluginRoot: "/p", projectDir: "/w" })).toBe("${executable:dbtool}")
})

test("KR 5 decoder rejects each malformed platform tree with its code and path", () => {
  const value = nativeManifest()
  const darwin = value.platformTrees!["darwin-arm64"]!
  const windows = value.platformTrees!["win32-x64"]!
  const at = "/platformTrees/darwin-arm64"
  const withDarwin = (tree: TreeNode[], executables: Record<string, string> = darwin.executables) =>
    ({ ...value, platformTrees: { ...value.platformTrees, "darwin-arm64": { tree, treeDigest: pluginTreeDigest(tree), executables } } })
  const cases: [unknown, string, string][] = [
    [{ ...value, materialization: "link", tree: undefined, treeDigest: undefined, link: { bindingId: "sha256:" + "a".repeat(64),
      topLevel: [{ kind: "directory", path: "skills", mode: 0o755 }] } }, "schema", "/platformTrees"],
    [{ ...value, platformTrees: {} }, "schema", "/platformTrees"],
    [{ ...value, platformTrees: [] }, "schema", "/platformTrees"],
    [{ ...value, platformTrees: { ...value.platformTrees, "darwin-x64": darwin } }, "unknown-field", "/platformTrees/darwin-x64"],
    [{ ...value, platformTrees: { ...value.platformTrees, "darwin-arm64": { ...darwin, extra: true } } }, "unknown-field", at + "/extra"],
    [{ ...value, platformTrees: { ...value.platformTrees, "darwin-arm64": "bin" } }, "schema", at],
    [{ ...value, platformTrees: { ...value.platformTrees, "darwin-arm64": { ...darwin, tree: [{ path: "x" }] } } }, "schema", at + "/tree"],
    [withDarwin([...darwin.tree, { kind: "symlink", path: "bin/darwin-arm64/link", target: "dbtool" }]), "schema", at + "/tree"],
    [{ ...value, platformTrees: { ...value.platformTrees, "darwin-arm64": { ...darwin, treeDigest: windows.treeDigest } } }, "schema", at + "/treeDigest"],
    [withDarwin([...darwin.tree, nativeFile(value.tree[0]!.path)]), "schema", at + "/tree"],
    [withDarwin([...darwin.tree, nativeFile(value.tree[0]!.path + "/inside")]), "schema", at + "/tree"],
    [{ ...value, platformTrees: { ...value.platformTrees, "darwin-arm64": { ...darwin, executables: [] } } }, "schema", at + "/executables"],
    [withDarwin(darwin.tree, {}), "missing-file", at + "/executables"],
    [withDarwin(darwin.tree, { DBTOOL: "bin/darwin-arm64/dbtool" }), "missing-file", at + "/executables/DBTOOL"],
    [withDarwin(darwin.tree, { dbtool: "bin/darwin-arm64/missing" }), "missing-file", at + "/executables/dbtool"],
    [withDarwin([...darwin.tree, { kind: "directory", path: "bin/darwin-arm64/dir", mode: 0o755 }], { dbtool: "bin/darwin-arm64/dir" }), "missing-file", at + "/executables/dbtool"],
    [withDarwin([nativeFile("bin/darwin-arm64/dbtool", 0o644)]), "schema", at + "/executables/dbtool"],
    [withDarwin([nativeFile("bin/darwin-arm64/dbtool.exe")], { dbtool: "bin/darwin-arm64/dbtool.exe" }), "schema", at + "/executables/dbtool"],
    [{ ...value, platformTrees: { ...value.platformTrees, "win32-x64": { tree: [nativeFile("bin/w/dbtool")], treeDigest: pluginTreeDigest([nativeFile("bin/w/dbtool")]), executables: { dbtool: "bin/w/dbtool" } } } },
      "schema", "/platformTrees/win32-x64/executables/dbtool"],
    [withDarwin([...darwin.tree, nativeFile("bin/darwin-arm64/other")], { ...darwin.executables, other: "bin/darwin-arm64/other" }), "schema", "/platformTrees"],
    [{ ...value, requires: { kernelRevision: 5, platforms: ["darwin"] } }, "schema", "/requires/platforms"],
    [{ ...value, requires: { kernelRevision: 4 } }, "schema", "/requires/kernelRevision"],
    [{ ...value, ownership: { ...value.ownership, distributed: "third-party" } }, "schema", "/platformTrees"],
    [{ ...value, ownership: { ...value.ownership, supportTier: "curated" } }, "schema", "/platformTrees"],
  ]
  for (const [variant, code, path] of cases) {
    const result = decodePluginPackageV2(variant)
    expect(result.ok, path).toBe(false)
    if (!result.ok) expect(result.errors.map(error => error.code + " " + error.path), path).toContain(code + " " + path)
  }
  // Windows executable suffixes are case-insensitive.
  const upper = [nativeFile("bin/win32-x64/DBTOOL.EXE")]
  expect(decodePluginPackageV2({ ...value, platformTrees: { ...value.platformTrees, "win32-x64": { tree: upper, treeDigest: pluginTreeDigest(upper), executables: { dbtool: "bin/win32-x64/DBTOOL.EXE" } } } }).ok).toBe(true)
})

test("an executable fragment is legal only as a whole stdio command item of a first-party platform package", () => {
  const value = nativeManifest()
  const skill = value.entries[0]!
  const connector = value.entries[1]!
  if (connector.kind !== "mcp" || connector.transport !== "stdio" || skill.kind !== "skill") throw Error("native fixture")
  const exe = { executable: "dbtool" }
  const hook = { event: "SessionStart", timeoutSeconds: 1, onFailure: "continue", order: 0, scope: { kind: "package" }, type: "command", async: false, asyncRewake: false }
  const withConnector = (entry: object) => ({ ...value, entries: [skill, { ...connector, ...entry }] })
  const cases: [unknown, string, string][] = [
    [withConnector({ command: [[{ executable: "dbtool" }, ".sh"]] }), "schema", "/entries/1/command/0/0/executable"],
    [withConnector({ command: [["run"], ["--bin=", exe]] }), "schema", "/entries/1/command/1/1/executable"],
    [withConnector({ command: [[{ environment: { name: "BIN", default: [exe] } }]] }), "schema", "/entries/1/command/0/0/environment/default/0/executable"],
    [withConnector({ environment: { BIN: [exe] } }), "schema", "/entries/1/environment/BIN/0/executable"],
    [withConnector({ cwd: [exe] }), "schema", "/entries/1/cwd/0/executable"],
    [withConnector({ command: [[{ executable: "other" }]] }), "schema", "/entries/1/command/0/0/executable"],
    [{ ...value, entries: [{ ...skill, instruction: [exe] }, connector] }, "schema", "/entries/0/instruction/0/executable"],
    [{ ...value, entries: [skill, connector, { id: "hook", sourceName: "hook", sourcePath: skill.sourcePath, kind: "hook", hook: { ...hook, command: [exe] } }] }, "schema", "/entries/2/hook/command/0/executable"],
    [{ ...value, entries: [skill, { id: "remote", sourceName: "remote", sourcePath: skill.sourcePath, kind: "mcp", transport: "http", url: [exe], headers: {} }] }, "schema", "/entries/1/url/0/executable"],
    [withConnector({ command: [[{ executable: "dbtool", extra: true }]] }), "unknown-field", "/entries/1/command/0/0/extra"],
    [withConnector({ command: [[{ executable: 7 }]] }), "schema", "/entries/1"],
  ]
  for (const [variant, code, path] of cases) {
    const result = decodePluginPackageV2(variant)
    expect(result.ok, path).toBe(false)
    if (!result.ok) expect(result.errors.map(error => error.code + " " + error.path), path).toContain(code + " " + path)
  }
  // Without platformTrees the fragment names nothing, still needs KR 5, and still needs first-party ownership.
  const { platformTrees: _, ...plain } = value
  const unbound = { ...plain, requires: { kernelRevision: 4 }, ownership: manifest().ownership }
  const result = decodePluginPackageV2(unbound)
  expect(result.ok ? [] : result.errors.map(error => error.code + " " + error.path)).toEqual([
    "schema /requires/kernelRevision", "schema /entries/1/command/0/0/executable", "schema /entries/1/command/0/0/executable"])
  expect(requiredKernelRevision(plain as CopiedPluginPackage)).toBeLessThan(5)
})


// KR8 is our additive IR contract; reuse the recorded package tree, never synthetic upstream bytes.
test("component metadata and connector declarations require revision 8 only when populated", () => {
  const value = manifest()
  const sourcePath = value.entries[0]!.sourcePath
  const entry = { kind: "mcp" as const, id: "mcp:data", sourcePath, sourceName: "data", transport: "http" as const, url: ["https://example.test/mcp"], headers: {}, oauth: false as const,
    display: { displayName: "行情", shortDescription: "读取行情" }, defaultEnabled: false,
    declaredTools: [{ name: "quote", title: "行情查询", description: "读取最新报价", readOnlyHint: true, destructiveHint: false }],
  }
  const enriched = { ...value, requires: { kernelRevision: 8 }, entries: [entry], secrets: [{ id: "token", componentId: entry.id, label: "API 令牌", description: "行情服务令牌", helpUrl: "https://example.test/token", optional: true, targets: [] }] }
  expect(decodePluginPackageV2(enriched)).toMatchObject({ ok: true })
  expect(requiredKernelRevision(enriched)).toBe(8)
  expect(requiredKernelRevision({ ...value, requires: { kernelRevision: 8 } })).toBeLessThanOrEqual(7)
  expect(decodePluginPackageV2({ ...enriched, requires: { kernelRevision: 7 } }).ok).toBe(false)
  expect(decodePluginPackageV2({ ...enriched, entries: [{ ...entry, declaredTools: [{ name: "quote", destructiveHint: "yes" }] }] }).ok).toBe(false)
  for (const kernelRevision of [1, 2, 3, 4, 5, 6, 7]) expect(decodePluginPackageV2({ ...value, requires: { kernelRevision } }).ok).toBe(true)
})

// KR 9 (DESIGN-computer-use §4.1): a bundled package needs the revision whose app ships its locator; the four existing preinstalled
// locators keep the revision their seed manifests declare (packages/ui-mac/resources/catalog-v2/preinstall-seed.json), so
// codepuppy-plugins' requires === requiredKernelRevision gate and older apps' catalogs see them unchanged.
test("bundled locator table: cua-mcp needs 9, the shipped locators keep 4, an unnamed locator needs this kernel", () => {
  const localized = { ...manifest(), requires: { kernelRevision: 4 }, presentation: { locales: { en: { displayName: "Docs", description: "Read documents" } } } }
  expect(requiredKernelRevision(localized)).toBe(4)
  const bundled = (locator: string) => ({ ...localized, provider: "bundled" as const, source: { kind: "bundled" as const, locator } })
  expect(requiredKernelRevision(bundled("cua-mcp"))).toBe(9)
  for (const locator of ["core-skills", "dev-kit", "office-mcp", "video-mcp"]) expect(requiredKernelRevision(bundled(locator))).toBe(4)
  expect(requiredKernelRevision(bundled("plugins/unknown"))).toBe(KERNEL_REVISION)
  // The table can only raise a requirement: features above the locator's revision still decide.
  expect(requiredKernelRevision({ ...bundled("office-mcp"), materialization: "copy", tree: [], treeDigest: pluginTreeDigest([]), platformTrees: {} } as CopiedPluginPackage)).toBe(5)
  expect(Object.keys(BUNDLED_LOCATOR_KERNEL_REVISION).sort()).toEqual(["core-skills", "cua-mcp", "dev-kit", "office-mcp", "video-mcp"])
  expect(requiredKernelRevision({ ...localized, provider: "bundled" as const, source: { kind: "folder", locator: "cua-mcp" } } as never)).toBe(4)
})
