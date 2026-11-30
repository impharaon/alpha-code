import { layoutPaths } from "./user-data-layout"
import { configureMainEngineStorage } from "../../test-component/codepuppy-bootstrap-fixture"
import { pluginDataDirectory } from "../shared/installed-plugin-settings"
import corpus from "../shared/host-extension-package-contract/testvectors/decoder-corpus.v1.json"
import { captureWholeFixture } from "../../test-fixtures/plugin-helper/fixture"
import { canonicalArtifactJsonBytesV1 } from "../shared/host-extension-package-contract/generate-artifact"
import { resolveLiveGenerationDir } from "./ext-transaction"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve, sep } from "node:path"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import type {
  CodePuppyPackageEnvelopeV1,
  PackageProfilePayloadV1,
  PackageSupportedComponentV1,
} from "../shared/host-extension-package-contract/decoder"
import {
  packageEffectiveInstallGraphV1,
  type PackageAdmissionBindingV1,
} from "../shared/package-admission"
import { createPackageAdmissionCoordinator } from "./package-admission"
import { canonicalJson, sha256Hex } from "./ext-manifest-v2"
import { runExtensionTransaction } from "./ext-transaction"
import { hubPackageFixture } from "../../test-component/hub-package.fixture"
import { readPackageLedgerStateV1, skillsEnabledPath } from "./ext-receipt-v2"
import { resolveVerifiedPackageV1 } from "./package-installability"

const artifact = resolve(
  import.meta.dir,
  "../../../codepuppy-contracts-consumer/vendor/alpha-web-extension-package/expected.mcp-remote.compiled.json",
)
const snapshotDigest = "7".repeat(64)
const secretCanary = "REQ128_ADMISSION_SECRET_8d38a2"
let tmp = ""
let root = ""
let userData = ""
const previousRoot = process.env.CODEPUPPY_GLOBAL_DIR

function desktopDeps() {
  root = join(tmp, "codepuppy-state", "env", "dev")
  mkdirSync(root, { recursive: true })
  process.env.CODEPUPPY_GLOBAL_DIR = root
  configureMainEngineStorage(tmp, join(tmp,"state/engine/engine-global"))
  const sample = hubPackageFixture()
  return {
    loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog: sample.catalog, snapshotDigest }),
    root: () => root,
    globalRoot: () => root,
    userDataPath: userData,
    dataHome: () => join(userData, "data"),
    casBaseRoot: () => userData,
    environment: () => "dev" as const,
    installability: { fetchPayload: sample.fetchBytes },
    fetchAsset: sample.fetchBytes,
    advisoryGate: () => ({ allowed: true as const }),
    resolvePackage: async (id: string, version: string) => ({ ...resolveVerifiedPackageV1(sample.catalog, id, version), channel: "cache" as const }),
  }
}

test("whole plugin profile installs its signed tree and registered skills through catalog admission", async () => {
  const { installDesktopPackageV1 } = await import("./package-admission")
  const { setPackageStateV1 } = await import("./ext-install-planner")
  const sample = corpus.cases.find(sample => sample.name === "plugin-package-real-superpowers-v1")!
  const payload = sample.components[0]!.payload
  const bytes = canonicalArtifactJsonBytesV1(payload)
  const capture = await captureWholeFixture("superpowers")
  const fetchBytes = async (ref: { sha256: string }) => {
    if (ref.sha256 === sample.envelope.components[0]!.payloadRef.sha256) return bytes
    const node = capture.nodes.find(node => node.kind === "file" && node.digest === "sha256:" + ref.sha256)
    if (!node) throw Error("Unknown signed sample blob")
    return capture.readFile(node.path)
  }
  const catalog = { version: "1", entries: [], packages: [sample.envelope] }
  const deps = { ...desktopDeps(), loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog, snapshotDigest }), installability: { fetchPayload: fetchBytes }, fetchAsset: fetchBytes, resolvePackage: async (id: string, version: string) => ({ ...resolveVerifiedPackageV1(catalog, id, version), channel: "cache" as const }) }
  const result = await installDesktopPackageV1(sample.envelope.prelude.packageId, deps)
  expect(result).toMatchObject({ ok: true, kind: "bundle" })
  const state = readPackageLedgerStateV1(root)
  if (!state.ok) throw Error(state.reason)
  expect(state.packageGraphs[0]?.children.map(node => node.kind)).toEqual(["skill"])
  expect(state.records.map(record => record.kind)).toEqual(["bundle", "skill"])
  expect(existsSync(pluginDataDirectory(deps.dataHome(), sample.envelope.prelude.packageId))).toBe(true)
  const live = resolveLiveGenerationDir(root, state.packageGraphs[0]!.pluginTree!.storeKey)!
  expect(readFileSync(join(live, "tree/skills/using-superpowers/SKILL.md"), "utf8")).toContain("superpowers")
  expect(JSON.parse(readFileSync(skillsEnabledPath(root), "utf8")).keys).not.toContain("skill--using-superpowers-63fb5846cb")
  expect(await setPackageStateV1({ packageId: sample.envelope.prelude.packageId, state: "enabled" }, deps)).toMatchObject({ ok: true })
  expect(JSON.parse(readFileSync(skillsEnabledPath(root), "utf8")).keys).toContain("skill--using-superpowers-63fb5846cb")
  expect(await setPackageStateV1({ packageId: sample.envelope.prelude.packageId, state: "disabled" }, deps)).toMatchObject({ ok: true })
  expect(JSON.parse(readFileSync(skillsEnabledPath(root), "utf8")).keys).not.toContain("skill--using-superpowers-63fb5846cb")
})

test("whole plugin profile retains package MCP paths for runtime binding", async () => {
  const { installDesktopPackageV1 } = await import("./package-admission")
  const { convertPluginTree } = await import("../shared/host-extension-package-contract/plugin-conversion.mjs")
  const { derivePayloadCapabilitiesV1 } = await import("../shared/host-extension-package-contract/decoder")
  const { parse } = await import("jsonc-parser")
  const captured = await captureWholeFixture("plugin-dev")
  // Exact database server definition from S1's pinned stdio example, exposed as the root declaration.
  const example = JSON.parse(new TextDecoder().decode(await captured.readFile("skills/mcp-integration/examples/stdio-server.json")))
  const declaration = new TextEncoder().encode(JSON.stringify({ database: example.database }))
  const capture = { ...captured, nodes: [...captured.nodes, { kind: "file" as const, path: ".mcp.json", mode: 0o644, bytes: declaration.length, digest: `sha256:${sha256Hex(declaration)}` as const }], readFile: async (path: string) => path === ".mcp.json" ? declaration : captured.readFile(path) }
  const converted = await convertPluginTree(capture)
  const blobs = new Map<string, { sha256: string; bytes: number; mediaType: string; url: string }>()
  const assets = new Map<string, Uint8Array>()
  for (const node of converted.package.tree) if (node.kind === "file" && node.bytes > 0) {
    const digest = node.digest.slice(7)
    blobs.set(digest, { sha256: digest, bytes: node.bytes, mediaType: "application/octet-stream", url: "https://example.invalid/blobs/" + digest })
    assets.set(digest, converted.replacements.get(node.path) ?? await capture.readFile(node.path))
  }
  const payload = { schema: "codepuppy.host-extension-package.payload.plugin-package.v1" as const, description: converted.package, blobs: [...blobs.values()] }
  const envelope = structuredClone(corpus.cases.find(sample => sample.name === "plugin-package-real-superpowers-v1")!.envelope) as CodePuppyPackageEnvelopeV1
  const component = envelope.components[0]!
  const bytes = canonicalArtifactJsonBytesV1(payload)
  component.payloadRef = { ...component.payloadRef, bytes: bytes.length, sha256: sha256Hex(bytes) }
  component.capabilities = derivePayloadCapabilitiesV1(payload)
  envelope.capabilities = [...component.capabilities]
  const catalog = { version: "1", entries: [], packages: [envelope] }
  const fetchBytes = async (ref: { sha256: string }) => {
    const value = ref.sha256 === component.payloadRef.sha256 ? bytes : assets.get(ref.sha256)
    if (!value) throw Error("Unknown signed source blob")
    return value
  }
  const deps = { ...desktopDeps(), loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog, snapshotDigest }), installability: { fetchPayload: fetchBytes }, fetchAsset: fetchBytes, resolvePackage: async (id: string, version: string) => ({ ...resolveVerifiedPackageV1(catalog, id, version), channel: "cache" as const }) }
  expect(await installDesktopPackageV1(envelope.prelude.packageId, deps)).toMatchObject({ ok: true, kind: "bundle" })
  const state = readPackageLedgerStateV1(root)
  if (!state.ok) throw Error(state.reason)
  const graph = state.packageGraphs[0]!
  expect(graph.notRunning?.some(entry => entry.kind === "mcp")).toBe(false)
  expect(state.records.some(record => record.kind === "mcp")).toBe(true)
  expect(graph.children.filter(node => node.kind === "skill")).toHaveLength(7)
  expect(graph.children.filter(node => node.kind === "command")).toHaveLength(1)
  expect(graph.children.filter(node => node.kind === "agent")).toHaveLength(3)
  expect(state.records.filter(record => record.kind === "command")).toHaveLength(1)
  expect(state.records.filter(record => record.kind === "agent")).toHaveLength(3)
  expect(graph.children.some(node => node.kind === "mcp")).toBe(true)
  const mcp = state.records.find(record => record.kind === "mcp")!
  expect(parse(readFileSync(join(root, "codepuppy.jsonc"), "utf8")).mcp[mcp.name].command).toContain("${CLAUDE_PLUGIN_ROOT}/servers/db-server.js")
  const live = resolveLiveGenerationDir(root, graph.pluginTree!.storeKey)!
  expect(readFileSync(join(live, "tree/.mcp.json"), "utf8")).toContain("${CLAUDE_PLUGIN_ROOT}/servers/db-server.js")
  const { setPackageStateV1 } = await import("./ext-install-planner")
  const instructions = graph.children.filter(node => node.kind === "command" || node.kind === "agent")
  expect(await setPackageStateV1({ packageId: envelope.prelude.packageId, state: "enabled" }, deps)).toMatchObject({ ok: true })
  const enabled = JSON.parse(readFileSync(skillsEnabledPath(root), "utf8"))
  expect(instructions.every(node => enabled.keys.includes(node.kind + "--" + node.name))).toBe(true)
  expect(await setPackageStateV1({ packageId: envelope.prelude.packageId, state: "disabled" }, deps)).toMatchObject({ ok: true })
  const disabled = JSON.parse(readFileSync(skillsEnabledPath(root), "utf8"))
  expect(instructions.some(node => disabled.keys.includes(node.kind + "--" + node.name))).toBe(false)
})

test("project-only catalog admission commits effect with the graph and keeps persistent MCP disabled", async () => {
  const { installDesktopPackageV1 } = await import("./package-admission")
  const { projectScopeIdentity } = await import("./ext-receipt-v2")
  const { parse } = await import("jsonc-parser")
  const deps = desktopDeps()
  const project = join(tmp, "scope-project")
  mkdirSync(project)
  const identity = projectScopeIdentity(project)
  if (!identity.ok) throw Error(identity.reason)
  expect(await installDesktopPackageV1("package:supabase", { ...deps, effect: identity.scope })).toMatchObject({ ok: true })
  const { setPackageStateV1 } = await import("./ext-install-planner")
  expect(await setPackageStateV1({ packageId: "package:supabase", state: "enabled" }, deps)).toMatchObject({ ok: true })
  const state = readPackageLedgerStateV1(root)
  expect(state.ok && state.packageGraphs[0]?.effect).toEqual(identity.scope)
  expect(state.ok && state.records.every((record) => record.scope.kind === "global" && record.desiredState === "enabled")).toBe(true)
  expect(parse(readFileSync(join(root, "codepuppy.jsonc"), "utf8")).mcp.supabase.enabled).toBe(false)
  expect(JSON.parse(readFileSync(skillsEnabledPath(root), "utf8")).scoped).toContainEqual({ kind: "mcp", name: "supabase", projectPath: identity.scope.projectPath })
  expect(readdirSync(project)).toEqual([])
})

test("project-only catalog token updates preserve effect and the disabled global MCP projection", async () => {
  const { installDesktopPackageV1, savePackageSecretsV1 } = await import("./package-admission")
  const { projectScopeIdentity } = await import("./ext-receipt-v2")
  const { parse } = await import("jsonc-parser")
  const deps = desktopDeps()
  const identity = projectScopeIdentity(tmp)
  if (!identity.ok) throw Error(identity.reason)
  expect(await installDesktopPackageV1("package:github", { ...deps, effect: identity.scope })).toMatchObject({ ok: true })
  const before = readPackageLedgerStateV1(root)
  expect(await savePackageSecretsV1({ packageId: "package:github", secrets: { "mcp:github#GITHUB_PERSONAL_ACCESS_TOKEN": "scope-test-token" } }, deps)).toMatchObject({ ok: true })
  expect(parse(readFileSync(join(root, "codepuppy.jsonc"), "utf8")).mcp.github.enabled).toBe(false)
  const after = readPackageLedgerStateV1(root)
  expect(after.ok && after.packageGraphs).toEqual(before.ok && before.packageGraphs)
})

test("desktop plus commits content before automatic package enable without login or token", async () => {
  const { installDesktopPackageV1 } = await import("./package-admission")
  const deps = desktopDeps()
  await hubPackageFixture().verify()
  const commits: string[][] = []
  const result = await installDesktopPackageV1("package:supabase", {
    ...deps,
    transaction: async (...args: Parameters<typeof runExtensionTransaction>) => {
      const result = await runExtensionTransaction(...args)
      const state = readPackageLedgerStateV1(root)
      expect(state.ok).toBe(true)
      if (state.ok) commits.push(state.records.map((record) => record.desiredState))
      return result
    },
    mcpOauthEngine: { add: async () => { throw new Error("content installation must not probe OAuth") } },
  })
  expect(result.ok).toBe(true)
  expect(commits).toEqual([["disabled", "disabled", "disabled"]])
  const content = readPackageLedgerStateV1(root)
  expect(content.ok && content.records.map(record => record.desiredState)).toEqual(["disabled", "disabled", "disabled"])
  const { setPackageStateV1 } = await import("./ext-install-planner")
  expect(await setPackageStateV1({ packageId: "package:supabase", state: "enabled" }, deps)).toMatchObject({ ok: true })
  const state = readPackageLedgerStateV1(root)
  expect(state.ok).toBe(true)
  if (!state.ok) return
  expect(state.records).toHaveLength(3)
  expect(state.records.map((record) => record.desiredState)).toEqual(["enabled", "enabled", "enabled"])
  expect(await Bun.file(skillsEnabledPath(root)).text()).toContain("supabase")
})

test("installed GitHub package saves and changes its token while off and on without reinstalling", async () => {
  const { installDesktopPackageV1, readPackageAuthorizationV1, savePackageSecretsV1 } = await import("./package-admission")
  const { setPackageStateV1 } = await import("./ext-install-planner")
  const deps = desktopDeps()
  expect((await installDesktopPackageV1("package:github", deps)).ok).toBe(true)
  const before = readPackageLedgerStateV1(root)
  expect(before.ok).toBe(true)
  const pending = await readPackageAuthorizationV1("package:github", deps)
  expect(pending.ok).toBe(true)
  if (!pending.ok) return
  expect(pending.items).toMatchObject([{ kind: "secret", saved: false }])
  const id = pending.items[0]!.prerequisiteId
  for (const desiredState of ["disabled", "enabled"] as const) {
    expect((await setPackageStateV1({ packageId: "package:github", state: desiredState }, deps)).ok).toBe(true)
    const value = `invalid-hub-token-${desiredState}`
    expect((await savePackageSecretsV1({ packageId: "package:github", secrets: { [id]: value } }, deps)).ok).toBe(true)
    const current = readPackageLedgerStateV1(root)
    expect(current.ok).toBe(true)
    if (!current.ok || !before.ok) return
    expect(current.packageGraphs).toEqual(before.packageGraphs)
    expect(current.records[0]!.desiredState).toBe(desiredState)
    const view = await readPackageAuthorizationV1("package:github", deps)
    expect(view).toMatchObject({ ok: true, items: [{ kind: "secret", saved: true }] })
    expect(JSON.stringify(view)).not.toContain(value)
    expect(await Bun.file(join(root, "codepuppy.jsonc")).text()).not.toContain(value)
    const versions = join(layoutPaths(userData).mcpSecrets, "github")
    expect(readdirSync(versions).some((version) => readFileSync(join(versions, version, "GITHUB_PERSONAL_ACCESS_TOKEN"), "utf8") === value)).toBe(true)
  }
  const previous = await Bun.file(join(root, "codepuppy.jsonc")).text()
  const collision = readdirSync(join(layoutPaths(userData).mcpSecrets, "github"))[0]!
  expect((await savePackageSecretsV1({ packageId: "package:github", secrets: { [id]: "invalid-hub-token-failed-write" } }, { ...deps, secretVersionId: () => collision })).ok).toBe(false)
  expect(await Bun.file(join(root, "codepuppy.jsonc")).text()).toBe(previous)
})

test("one package switch projects every skill and connector from the package graph", async () => {
  const { installDesktopPackageV1 } = await import("./package-admission")
  const { setPackageStateV1 } = await import("./ext-install-planner")
  const deps = desktopDeps()
  expect((await installDesktopPackageV1("package:supabase", deps)).ok).toBe(true)
  for (const desiredState of ["disabled", "enabled"] as const) {
    expect((await setPackageStateV1({ packageId: "package:supabase", state: desiredState }, deps)).ok).toBe(true)
    const ledger = readPackageLedgerStateV1(root)
    expect(ledger.ok).toBe(true)
    if (!ledger.ok) return
    expect(ledger.records.map((record) => record.desiredState)).toEqual([desiredState, desiredState, desiredState])
    const allowed = await Bun.file(skillsEnabledPath(root)).json()
    expect(allowed.keys).toHaveLength(desiredState === "enabled" ? 2 : 0)
  }
  const config = join(root, "codepuppy.jsonc")
  rmSync(config)
  mkdirSync(config)
  expect((await setPackageStateV1({ packageId: "package:supabase", state: "disabled" }, deps)).ok).toBe(false)
  const ledger = readPackageLedgerStateV1(root)
  if (ledger.ok) expect(ledger.records.map((record) => record.desiredState)).toEqual(["enabled", "enabled", "enabled"])
})

test("package credential replacement preserves graph and claims, retires old versions, and keeps the old value on failed commit", async () => {
  const { installDesktopPackageV1, savePackageSecretsV1 } = await import("./package-admission")
  const { readMcpLeafStrict } = await import("./ext-config")
  const { collectMcpFileRefPaths } = await import("./codepuppy-mcp-secrets")
  const { commitTransactionLedger } = await import("./ext-package-ledger-commit")
  const deps = desktopDeps()
  expect((await installDesktopPackageV1("package:github", deps)).ok).toBe(true)
  const before = readPackageLedgerStateV1(root)
  if (!before.ok) throw new Error(before.reason)
  const id = "mcp:github#GITHUB_PERSONAL_ACCESS_TOKEN"
  const liveFile = () => { const leaf = readMcpLeafStrict("github"); if (!leaf.ok) throw new Error(leaf.reason); return collectMcpFileRefPaths(leaf.value)[0]! }
  expect((await savePackageSecretsV1({ packageId: "package:github", secrets: { [id]: "invalid-first-token-r4" } }, deps)).ok).toBe(true)
  const first = liveFile()
  expect(readFileSync(first, "utf8")).toBe("invalid-first-token-r4")
  let committed: Parameters<typeof commitTransactionLedger>[1] = []
  expect((await savePackageSecretsV1({ packageId: "package:github", secrets: { [id]: "invalid-second-token-r4" } }, {
    ...deps,
    transaction: (target, plan, hooks) => runExtensionTransaction(target, plan, { ...hooks, commitReceipt: (records) => { committed = records; return hooks.commitReceipt?.(records) } }),
  })).ok).toBe(true)
  const current = readPackageLedgerStateV1(root)
  expect(current.ok && current.packageGraphs).toEqual(before.packageGraphs)
  expect(current.ok && current.claims).toEqual(before.claims)
  expect(existsSync(first)).toBe(false)
  const second = liveFile()
  expect(readFileSync(second, "utf8")).toBe("invalid-second-token-r4")
  const durable = readFileSync(join(root, "installs.json"), "utf8")
  commitTransactionLedger(root, committed)
  expect(readFileSync(join(root, "installs.json"), "utf8")).toBe(durable)
  expect((await savePackageSecretsV1({ packageId: "package:github", secrets: { [id]: "invalid-refused-token-r4" } }, {
    ...deps,
    transaction: (target, plan, hooks) => runExtensionTransaction(target, plan, { ...hooks, commitReceipt: () => { throw new Error("injected ledger write failure") } }),
  })).ok).toBe(false)
  expect(liveFile()).toBe(second)
  expect(readFileSync(second, "utf8")).toBe("invalid-second-token-r4")
  expect(readFileSync(join(root, "installs.json"), "utf8")).toBe(durable)
})

test("package activation and switch work when main-owned remote definitions require no JSONC edits", async () => {
  const { readMcpServerRecords } = await import("./mcp-server-records")
  const { initCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } = await import("./codepuppy-environment")
  const { installDesktopPackageV1 } = await import("./package-admission")
  const { setPackageStateV1 } = await import("./ext-install-planner")
  const deps = desktopDeps()
  delete process.env.CODEPUPPY_GLOBAL_DIR
  const environment = initCodePuppyEnvironment({ userDataPath: userData, isPackaged: false, channel: "dev", appDataDir: tmp, homeDir: join(tmp, "home") })
  root = environment.mutableRoot
  mkdirSync(root, { recursive: true })
  try {
    expect((await installDesktopPackageV1("package:supabase", deps)).ok).toBe(true)
    expect(readMcpServerRecords(() => {}).map((record) => record.name)).toContain("supabase")
    const { setPackageStateV1 } = await import("./ext-install-planner")
    expect(await setPackageStateV1({ packageId: "package:supabase", state: "enabled" }, deps)).toMatchObject({ ok: true })
    const installed = readPackageLedgerStateV1(root)
    expect(installed.ok && installed.records.map((record) => record.desiredState)).toEqual(["enabled", "enabled", "enabled"])
    const config = readFileSync(join(root, "codepuppy.jsonc"), "utf8")
    for (const state of ["disabled", "enabled"] as const) {
      expect(await setPackageStateV1({ packageId: "package:supabase", state }, deps)).toMatchObject({ ok: true })
      const ledger = readPackageLedgerStateV1(root)
      expect(ledger.ok && ledger.records.map((record) => record.desiredState)).toEqual([state, state, state])
      expect(readFileSync(join(root, "codepuppy.jsonc"), "utf8")).toBe(config)
    }
  } finally { __resetCodePuppyEnvironmentForTests() }
})

beforeEach(() => {
  tmp = mkdtempSync(join(tmpdir(), "package-admission-"))
  root = join(tmp, "root")
  userData = join(tmp, "user-data")
  mkdirSync(root, { recursive: true })
  process.env.CODEPUPPY_GLOBAL_DIR = root
  configureMainEngineStorage(tmp, join(tmp,"state/engine/engine-global"))
})

afterEach(() => {
  if (previousRoot === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
  else process.env.CODEPUPPY_GLOBAL_DIR = previousRoot
  rmSync(tmp, { recursive: true, force: true })
})

/**
 * The **vendored producer output**, unpatched (`#759`). `#749` had to replace this with an inline
 * envelope literal because the then-pinned artifact predated the v2 contract and was refused by
 * design; a hand-built stand-in drifts with the contract and never goes red when it does, which is
 * exactly the `#737` class and is the last thing this — the admission chain — should carry.
 *
 * Nothing is patched. The payload bytes are re-serialised from the corpus's own `payloads` map and
 * must reproduce the digest the *signed envelope* declares; corrupt the artifact file and this
 * throws (or, further down the chain, the host's own integrity gate refuses the package) instead
 * of quietly passing.
 */
async function fixture() {
  const compiled = (await Bun.file(artifact).json()) as {
    envelope: CodePuppyPackageEnvelopeV1
    payloads: Record<string, PackageProfilePayloadV1>
  }
  const envelope = structuredClone(compiled.envelope)
  const rootComponent = envelope.components.find((component) => component.id === envelope.root)
  if (!rootComponent) throw new Error("producer corpus has no component matching its own root")
  const payload = structuredClone(compiled.payloads[rootComponent.id])
  if (payload?.schema !== "codepuppy.host-extension-package.payload.mcp-remote.v1")
    throw new Error("producer corpus profile drifted")
  const bytes = new TextEncoder().encode(`${JSON.stringify(payload, null, 2)}\n`)
  if (
    bytes.byteLength !== rootComponent.payloadRef.bytes ||
    createHash("sha256").update(bytes).digest("hex") !== rootComponent.payloadRef.sha256
  )
    throw new Error("producer corpus payload bytes do not reproduce their own signed payloadRef")
  return { envelope, bytes, payload }
}

/**
 * 授权集从**产物自己声明的** `requiredSecrets` 推出来,不是手打一个常量列表 —— 上游改密钥集时
 * 这些用例跟着走,而不是各自漂。前缀 `<componentId>#<NAME>` 是宿主 prerequisiteId 的构造规则。
 */
async function secretGrants(value: string, extra: Record<string, string> = {}) {
  const { envelope, payload } = await fixture()
  const behavior = payload.behavior as { requiredSecrets: string[] }
  if (behavior.requiredSecrets.length === 0) throw new Error("producer corpus declares no secrets")
  return {
    secrets: {
      ...Object.fromEntries(behavior.requiredSecrets.map((name) => [`${envelope.root}#${name}`, value])),
      ...extra,
    },
  }
}

function confirmation(preview: {
  authorization: Array<{ key: string; requested: string[] }>
  packageAuthorization: { binding: PackageAdmissionBindingV1 }
}) {
  return {
    confirmed: Object.fromEntries(preview.authorization.map((item) => [item.key, item.requested])),
    binding: preview.packageAuthorization.binding,
  }
}

describe("package admission", () => {
  test.each([
    [
      "top-level keys such as decidedAt",
      (intent: Record<string, unknown>) => ({ ...intent, decidedAt: "2026-07-31T12:00:00.000Z" }),
      "renderer-supplied key",
    ],
    [
      "attemptId with a leading space",
      (intent: Record<string, unknown>) => ({ ...intent, attemptId: " attempt-invalid" }),
      "invalid attemptId",
    ],
    [
      "grants with an extra key",
      // 违规项是 `extra`,在 grants 形状解码阶段就被拒 —— secrets 里装的是什么与本条无关,
      // 所以这里不走 `secretGrants`(mutate 是同步的,拿不到它)。
      (intent: Record<string, unknown>) => ({
        ...intent,
        grants: { secrets: { ...(intent.grants as { secrets: object }).secrets }, extra: true },
      }),
      "invalid grants",
    ],
    [
      "global scope with an extra projectDir",
      (intent: Record<string, unknown>) => ({
        ...intent,
        scope: { scope: "global", projectDir: "/tmp/not-global" },
      }),
      "invalid scope",
    ],
    [
      "uppercase catalogId",
      (intent: Record<string, unknown>) => ({ ...intent, catalogId: "package:Generic-remote-mcp" }),
      "tampered or is stale",
    ],
    [
      "non-hex authorization binding",
      (intent: Record<string, unknown>) => {
        const changed = structuredClone(intent)
        ;(
          changed.authorization as {
            binding: { snapshotDigest: string }
          }
        ).binding.snapshotDigest = "g".repeat(64)
        return changed
      },
      "invalid authorization binding",
    ],
  ])("coordinator rejects %s before the transaction", async (_name, mutate, reason) => {
    const { envelope, bytes } = await fixture()
    let transactionCalls = 0
    const admit = createPackageAdmissionCoordinator({
      loadVerifiedCatalog: async () => ({
        source: "remote",
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev",
      installability: { fetchPayload: async () => bytes },
      transaction: async (...args) => {
        transactionCalls++
        return runExtensionTransaction(...args)
      },
    })
    const intent = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" as const },
      attemptId: `attempt-decode-${_name.replaceAll(" ", "-")}`,
    }
    const preview = await admit(intent)
    if (preview.ok || preview.stage !== "authorize") throw new Error("expected package authorization preview")

    const result = await admit(
      mutate({
        ...intent,
        grants: await secretGrants(secretCanary),
        authorization: confirmation(preview),
      }),
    )

    expect(result).toMatchObject({ ok: false, reason: expect.stringContaining(reason) })
    expect(transactionCalls).toBe(0)
  })

  // 长度界消费契约的值(decoder 对 packageId 的 max 是 160)。它必须在**第一趟**就拒 ——
  // attempt 正是在第一趟被放进有界的 attempts Map 的,那里才是被攻陷 renderer 的着力点。
  test("coordinator refuses a catalogId beyond the contract bound on the first round", async () => {
    const { envelope, bytes } = await fixture()
    let transactionCalls = 0
    const admit = createPackageAdmissionCoordinator({
      loadVerifiedCatalog: async () => ({
        source: "remote",
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev",
      installability: { fetchPayload: async () => bytes },
      transaction: async (...args) => {
        transactionCalls++
        return runExtensionTransaction(...args)
      },
    })
    const result = await admit({
      catalogId: `package:${"a".repeat(200)}`,
      scope: { scope: "global" as const },
      attemptId: "attempt-catalogid-bound",
    })
    expect(result).toMatchObject({ ok: false, reason: expect.stringContaining("invalid catalogId") })
    expect(transactionCalls).toBe(0)
  })

  test("coordinator correlates a non-package namespace through decoded catalog identity", async () => {
    const { envelope, bytes } = await fixture()
    envelope.prelude.packageId = "skill:contract-package"
    const admit = createPackageAdmissionCoordinator({
      loadVerifiedCatalog: async () => ({
        source: "remote",
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev",
      installability: { fetchPayload: async () => bytes },
    })

    const preview = await admit({
      catalogId: "skill:contract-package",
      scope: { scope: "global" },
      attemptId: "attempt-contract-package",
    })
    expect(preview).toMatchObject({
      ok: false,
      stage: "authorize",
      packageAuthorization: { plan: { packageId: "skill:contract-package" } },
    })
  })

  test("actual transaction writes the signed secret prerequisite into the restricted version directory", async () => {
    const { envelope, bytes, payload } = await fixture()
    let transactionCalls = 0
    let payloadFetches = 0
    const order: string[] = []
    const admit = createPackageAdmissionCoordinator({
      loadVerifiedCatalog: async () => ({
        source: "remote",
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev",
      installability: {
        fetchPayload: async () => {
          payloadFetches++
          order.push(payloadFetches === 1 ? "preview" : "revalidate")
          expect(existsSync(layoutPaths(userData).mcpSecrets)).toBe(false)
          return bytes
        },
      },
      secretVersionId: () => "v-12345678",
      transaction: async (...args) => {
        transactionCalls++
        order.push("transaction")
        return runExtensionTransaction(args[0], args[1], {
          ...args[2],
          populatePrepared: async () => {
            order.push("populate-prepared")
            await args[2].populatePrepared?.()
          },
          probePrepared: async () => {
            order.push("probe-prepared")
            return (
              (await args[2].probePrepared?.()) ?? {
                healthy: false,
                reason: "package test expected a prepared probe",
              }
            )
          },
          commitReceipt: (records) => {
            order.push("commit-receipt")
            return args[2].commitReceipt?.(records)
          },
        })
      },
    })
    const intent = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" as const },
      attemptId: "attempt-e2e",
    }
    expect(
      await admit({
        ...intent,
        grants: await secretGrants(secretCanary),
      }),
    ).toMatchObject({
      ok: false,
      reason: expect.stringContaining("only after the authorization preview"),
    })
    expect(transactionCalls).toBe(0)
    expect(existsSync(layoutPaths(userData).mcpSecrets)).toBe(false)

    const first = await admit(intent)
    expect(first).toMatchObject({ ok: false, stage: "authorize" })
    if (first.ok || first.stage !== "authorize") throw new Error("expected package authorization preview")
    expect(transactionCalls).toBe(0)
    expect(existsSync(layoutPaths(userData).mcpSecrets)).toBe(false)

    const second = await admit({
      ...intent,
      grants: await secretGrants(secretCanary),
      authorization: confirmation(first),
    })
    expect(second).toMatchObject({
      ok: true,
      kind: "mcp",
      name: "generic-remote",
      installedDisabled: true,
    })
    expect(transactionCalls).toBe(1)
    // 语料声明了几个密钥就要落几个。只钉第一个名字的话,宿主静默丢掉第二个密钥仍然全绿 ——
    // 而用户拿到的是一个连不上的 MCP。名字来自**产物自己**,不是这里手打的常量。
    const versionDir = join(layoutPaths(userData).mcpSecrets, "generic-remote", "v-12345678")
    const declaredSecrets = (payload.behavior as { requiredSecrets: string[] }).requiredSecrets
    expect(declaredSecrets.length).toBeGreaterThan(1)
    expect(readdirSync(versionDir).sort()).toEqual([...declaredSecrets].sort())
    const config = readFileSync(join(root, "codepuppy.jsonc"), "utf8")
    for (const name of declaredSecrets) {
      const secretFile = join(versionDir, name)
      expect(readFileSync(secretFile, "utf8"), name).toBe(secretCanary)
      expect(statSync(secretFile).mode & 0o777, name).toBe(0o600)
      expect(config, name).toContain(`{file:${secretFile}}`)
    }
    expect(config).not.toContain(secretCanary)
    expect(existsSync(join(root, "installs.json"))).toBe(true)
    expect(existsSync(join(root, "ext-store", "mcp--generic-remote", "grants.json"))).toBe(true)
    expect(order).toEqual([
      "preview",
      "revalidate",
      "transaction",
      "populate-prepared",
      "probe-prepared",
      "commit-receipt",
    ])
  })

  test("cancel, binding tamper, stale revalidation, and replay have zero transaction or secret side effects", async () => {
    const { envelope, bytes } = await fixture()
    const changedEnvelope = structuredClone(envelope)
    const changedPayload = JSON.parse(new TextDecoder().decode(bytes)) as PackageProfilePayloadV1
    if (changedPayload.schema !== "codepuppy.host-extension-package.payload.mcp-remote.v1")
      throw new Error("producer corpus profile drifted")
    changedPayload.behavior.url = `${changedPayload.behavior.url}?revision=2`
    const changedBytes = new TextEncoder().encode(`${JSON.stringify(changedPayload, null, 2)}\n`)
    changedEnvelope.components[0].payloadRef.bytes = changedBytes.byteLength
    changedEnvelope.components[0].payloadRef.sha256 = createHash("sha256").update(changedBytes).digest("hex")
    let loads = 0
    let transactionCalls = 0
    let changingPackage = false
    let activeBytes = bytes
    const admit = createPackageAdmissionCoordinator({
      loadVerifiedCatalog: async () => {
        const changed = changingPackage && ++loads % 2 === 0
        activeBytes = changed ? changedBytes : bytes
        return {
          source: "remote",
          catalog: {
            version: "1",
            entries: [{}],
            packages: [changed ? changedEnvelope : envelope],
          },
          snapshotDigest,
        }
      },
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev",
      installability: { fetchPayload: async () => activeBytes },
      transaction: async (...args) => {
        transactionCalls++
        return runExtensionTransaction(...args)
      },
    })
    const preview = async (attemptId: string) => {
      const result = await admit({
        catalogId: envelope.prelude.packageId,
        scope: { scope: "global" },
        attemptId,
      })
      if (result.ok || result.stage !== "authorize") throw new Error(`expected preview: ${JSON.stringify(result)}`)
      return result
    }

    const cancelled = await preview("attempt-cancel")
    expect(
      await admit({
        catalogId: envelope.prelude.packageId,
        scope: { scope: "global" },
        attemptId: "attempt-cancel",
        authorization: confirmation(cancelled),
      }),
    ).toMatchObject({ ok: false, reason: expect.stringContaining("secret-cancelled") })

    const undeclared = await preview("attempt-secret-undeclared")
    expect(
      await admit({
        catalogId: envelope.prelude.packageId,
        scope: { scope: "global" },
        attemptId: "attempt-secret-undeclared",
        // 签名声明的全部密钥都给足,**外加**一个没人签名的 —— 违规项排在排序后的中间,
        // 「只看第一个/最后一个」的实现要能被抓住。
        grants: await secretGrants(secretCanary, { "mcp:generic-remote#B_KEY": "not-signed" }),
        authorization: confirmation(undeclared),
      }),
    ).toMatchObject({ ok: false, reason: expect.stringContaining("secret-undeclared") })

    const capabilityTamper = await preview("attempt-capability-tamper")
    expect(
      await admit({
        catalogId: envelope.prelude.packageId,
        scope: { scope: "global" },
        attemptId: "attempt-capability-tamper",
        grants: await secretGrants(secretCanary),
        authorization: {
          ...confirmation(capabilityTamper),
          confirmed: { "mcp--generic-remote": [] },
        },
      }),
    ).toMatchObject({ ok: false, reason: expect.stringContaining("does not exactly match") })

    // 枚举必须覆盖 binding 的**每一个**字段。漏掉一个 = 那个字段的绑定可以被 renderer 改写而
    // 无人发现,闸门对它就是假的。`graphDigest` 之前恰好不在这条枚举里。
    expect(Object.keys(cancelled.packageAuthorization.binding).sort()).toEqual([
      "capabilityDigest",
      "envelopeDigest",
      "graphDigest",
      "itemDigests",
      "snapshotDigest",
    ])
    for (const field of [
      "snapshotDigest",
      "envelopeDigest",
      "graphDigest",
      "itemDigests",
      "capabilityDigest",
    ] as const) {
      const attemptId = `attempt-tamper-${field}`
      const first = await preview(attemptId)
      const binding = structuredClone(first.packageAuthorization.binding)
      if (field === "itemDigests") binding.itemDigests[envelope.components[0].id] = "9".repeat(64)
      else binding[field] = "9".repeat(64)
      expect(
        await admit({
          catalogId: envelope.prelude.packageId,
          scope: { scope: "global" },
          attemptId,
          grants: await secretGrants(secretCanary),
          authorization: { ...confirmation(first), binding },
        }),
      ).toMatchObject({ ok: false, reason: expect.stringContaining("tampered") })
    }

    changingPackage = true
    loads = 0
    const stale = await preview("attempt-stale")
    expect(
      await admit({
        catalogId: envelope.prelude.packageId,
        scope: { scope: "global" },
        attemptId: "attempt-stale",
        grants: await secretGrants(secretCanary),
        authorization: confirmation(stale),
      }),
    ).toMatchObject({ ok: false, reason: expect.stringContaining("facts changed") })
    expect(loads).toBe(2)
    expect(changedEnvelope.components[0].capabilities).toEqual(envelope.components[0].capabilities)
    expect(changedEnvelope.components[0].payloadRef.sha256).not.toBe(envelope.components[0].payloadRef.sha256)

    changingPackage = false
    const replay = await preview("attempt-replay")
    const authorized = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" },
      attemptId: "attempt-replay",
      grants: await secretGrants(secretCanary),
      authorization: confirmation(replay),
    }
    expect((await admit(authorized)).ok).toBe(true)
    expect(await admit(authorized)).toMatchObject({ ok: false, reason: expect.stringContaining("replayed") })
    expect(
      await admit({
        catalogId: envelope.prelude.packageId,
        scope: { scope: "global" },
        attemptId: "attempt-replay",
      }),
    ).toMatchObject({ ok: false, reason: expect.stringContaining("replayed") })
    expect(transactionCalls).toBe(1)
    expect(
      readdirSync(join(layoutPaths(userData).mcpSecrets, "generic-remote")).filter((name) => name.startsWith("v-")),
    ).toHaveLength(1)
  })

  // #712 退出门(正面断言,不是「我们没写」):把安装成功与安装失败两条路径跑完之后,**扫描**
  // 事务根下的每一个文件 + 引擎/恢复吐出的每一条日志 + 回给 renderer 的结果对象,断言
  //   ① 密钥明文一次都不出现;② 明文的 sha256 一次都不出现(摘要同样是泄露);
  //   ③ 密钥 store 的绝对路径**只**出现在 live config 里(它是引用通道),journal / 账本 /
  //      授权收据 / 日志 / IPC 结果里一次都不出现 —— journal 里绝不留任意绝对删除路径。
  test("no secret value, value digest, or absolute secret path leaves the reference channel", async () => {
    const { envelope, bytes } = await fixture()
    const okCanary = "REQ128_712_SCAN_OK_1f4c7a"
    const failCanary = "REQ128_712_SCAN_FAIL_9b2e50"
    const digest = (v: string) => createHash("sha256").update(v).digest("hex")
    const logs: string[] = []
    const dependencies = {
      loadVerifiedCatalog: async () => ({
        source: "remote" as const,
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev" as const,
      installability: { fetchPayload: async () => bytes },
    }
    const withLogCapture =
      (extra: Record<string, unknown> = {}) =>
      (...args: Parameters<typeof runExtensionTransaction>) =>
        runExtensionTransaction(args[0], args[1], {
          ...args[2],
          log: (event, detail) => logs.push(`${event} ${JSON.stringify(detail)}`),
          ...extra,
        })

    const install = async (admit: ReturnType<typeof createPackageAdmissionCoordinator>, attemptId: string, secret: string) => {
      const intent = { catalogId: envelope.prelude.packageId, scope: { scope: "global" as const }, attemptId }
      const preview = await admit(intent)
      if (preview.ok || preview.stage !== "authorize") throw new Error("expected package authorization preview")
      return admit({ ...intent, grants: await secretGrants(secret), authorization: confirmation(preview) })
    }

    // ① 成功装一次(密钥进版本目录,config 只拿 {file:} 引用)。
    const okOutcome = await install(
      createPackageAdmissionCoordinator({ ...dependencies, secretVersionId: () => "v-1111aaaa", transaction: withLogCapture() }),
      "attempt-scan-ok",
      okCanary,
    )
    expect(okOutcome).toMatchObject({ ok: true, kind: "mcp" })

    // ② 再走一次失败路径(prepared probe 不健康 → abort + 释放),让失败面的痕迹也进扫描。
    const failOutcome = await install(
      createPackageAdmissionCoordinator({
        ...dependencies,
        secretVersionId: () => "v-2222bbbb",
        transaction: withLogCapture({ probePrepared: () => ({ healthy: false, reason: "injected for the scan gate" }) }),
      }),
      "attempt-scan-fail",
      failCanary,
    )
    expect(failOutcome).toMatchObject({ ok: false })
    expect(existsSync(join(layoutPaths(userData).mcpSecrets, "generic-remote", "v-2222bbbb"))).toBe(false)

    const secretStore = layoutPaths(userData).mcpSecrets
    const liveConfig = join(root, "codepuppy.jsonc")
    const files: string[] = []
    const walk = (dir: string) => {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name)
        if (entry.isDirectory()) walk(full)
        else if (entry.isFile()) files.push(full)
      }
    }
    walk(root)
    expect(files.length).toBeGreaterThan(2) // 扫描面非空(journal + 账本 + config 至少三件)
    const journals = files.filter((f) => f.includes(`${sep}ext-tx${sep}journal${sep}`))
    expect(journals.length).toBeGreaterThan(0) // 本用例真的产生了 journal —— 否则下面的断言是空的

    const carriesSecretPath: string[] = []
    for (const file of files) {
      const text = readFileSync(file, "utf8")
      for (const canary of [okCanary, failCanary]) {
        expect(text).not.toContain(canary)
        expect(text).not.toContain(digest(canary))
      }
      if (text.includes(secretStore)) carriesSecretPath.push(file)
    }
    // 绝对密钥路径**只**存在于 live config(引用通道);journal / installs.json / grants.json 一律没有。
    expect(carriesSecretPath).toEqual([liveConfig])
    for (const journal of journals) {
      const text = readFileSync(journal, "utf8")
      expect(text).not.toContain(secretStore)
      expect(text).toContain("mcp-secret-version") // 身份确实在 journal 里(否则上一条是空断言)
    }

    // 日志与回给 renderer 的结果对象同样干净。
    expect(logs.length).toBeGreaterThan(0)
    const wire = `${logs.join("\n")}\n${JSON.stringify(okOutcome)}\n${JSON.stringify(failOutcome)}`
    for (const canary of [okCanary, failCanary]) {
      expect(wire).not.toContain(canary)
      expect(wire).not.toContain(digest(canary))
    }
    expect(wire).not.toContain(secretStore)
  })

  test("prepared secret failures abort and remove every unreferenced version", async () => {
    const { envelope, bytes } = await fixture()
    const secretRoot = join(layoutPaths(userData).mcpSecrets, "generic-remote")
    const dependencies = {
      loadVerifiedCatalog: async () => ({
        source: "remote" as const,
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev" as const,
      installability: { fetchPayload: async () => bytes },
    }

    const populateFailure = createPackageAdmissionCoordinator({
      ...dependencies,
      secretVersionId: () => "v-deadbeef",
      transaction: (...args) =>
        runExtensionTransaction(args[0], args[1], {
          ...args[2],
          populatePrepared: async () => {
            await args[2].populatePrepared?.()
            throw new Error("injected prepared secret write failure")
          },
        }),
    })
    const populateIntent = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" as const },
      attemptId: "attempt-populate-failure",
    }
    const populatePreview = await populateFailure(populateIntent)
    if (populatePreview.ok || populatePreview.stage !== "authorize")
      throw new Error("expected package authorization preview")
    expect(
      await populateFailure({
        ...populateIntent,
        grants: await secretGrants(secretCanary),
        authorization: confirmation(populatePreview),
      }),
    ).toMatchObject({ ok: false })
    expect(readdirSync(secretRoot)).toEqual([])

    const unhealthyProbe = createPackageAdmissionCoordinator({
      ...dependencies,
      secretVersionId: () => "v-cafebabe",
      transaction: (...args) =>
        runExtensionTransaction(args[0], args[1], {
          ...args[2],
          probePrepared: () => ({ healthy: false, reason: "injected unhealthy prepared secret" }),
        }),
    })
    const probeIntent = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" as const },
      attemptId: "attempt-unhealthy-probe",
    }
    const probePreview = await unhealthyProbe(probeIntent)
    if (probePreview.ok || probePreview.stage !== "authorize") throw new Error("expected package authorization preview")
    expect(
      await unhealthyProbe({
        ...probeIntent,
        grants: await secretGrants(secretCanary),
        authorization: confirmation(probePreview),
      }),
    ).toMatchObject({ ok: false })
    expect(readdirSync(secretRoot)).toEqual([])
  })

  test("preexisting and lock-raced handwritten MCP config is never adopted or overwritten", async () => {
    const { envelope, bytes } = await fixture()
    const configPath = join(root, "codepuppy.jsonc")
    const handwritten =
      '{\n  // user-owned MCP leaf\n  "mcp": {\n    "generic-remote": { "type": "remote", "url": "https://user.example/mcp" }\n  }\n}\n'
    const dependencies = {
      loadVerifiedCatalog: async () => ({
        source: "remote" as const,
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev" as const,
      installability: { fetchPayload: async () => bytes },
    }

    writeFileSync(configPath, handwritten)
    let transactionCalls = 0
    const preexisting = createPackageAdmissionCoordinator({
      ...dependencies,
      transaction: async (...args) => {
        transactionCalls++
        return runExtensionTransaction(...args)
      },
    })
    const preexistingIntent = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" as const },
      attemptId: "attempt-preexisting-mcp",
    }
    const preexistingPreview = await preexisting(preexistingIntent)
    if (preexistingPreview.ok || preexistingPreview.stage !== "authorize")
      throw new Error("expected package authorization preview")
    expect(
      await preexisting({
        ...preexistingIntent,
        grants: await secretGrants(secretCanary),
        authorization: confirmation(preexistingPreview),
      }),
    ).toMatchObject({ ok: false })
    expect(transactionCalls).toBe(0)
    expect(readFileSync(configPath, "utf8")).toBe(handwritten)

    writeFileSync(configPath, "{}\n")
    const raced = createPackageAdmissionCoordinator({
      ...dependencies,
      secretVersionId: () => "v-feedface",
      transaction: async (...args) => {
        transactionCalls++
        writeFileSync(configPath, handwritten)
        return runExtensionTransaction(...args)
      },
    })
    const racedIntent = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" as const },
      attemptId: "attempt-raced-mcp",
    }
    const racedPreview = await raced(racedIntent)
    if (racedPreview.ok || racedPreview.stage !== "authorize") throw new Error("expected package authorization preview")
    expect(
      await raced({
        ...racedIntent,
        grants: await secretGrants(secretCanary),
        authorization: confirmation(racedPreview),
      }),
    ).toMatchObject({ ok: false })
    expect(transactionCalls).toBe(1)
    expect(readFileSync(configPath, "utf8")).toBe(handwritten)
  })

  /**
   * `graphDigest` claims to bind the effective install graph independently. A key-shape assertion
   * cannot tell that claim from a constant: replacing the production computation with
   * `"0".repeat(64)` used to leave the whole suite green. So assert the **value**, derived from the
   * signed envelope through the shared graph builder, for two packages whose graphs differ — one
   * value alone can always be hard-coded.
   */
  test("graphDigest is the canonical hash of the effective install graph, and two graphs never share one", async () => {
    const { envelope, bytes } = await fixture()
    const other = structuredClone(envelope)
    const otherPayload = JSON.parse(new TextDecoder().decode(bytes)) as PackageProfilePayloadV1
    if (otherPayload.schema !== "codepuppy.host-extension-package.payload.mcp-remote.v1")
      throw new Error("producer corpus profile drifted")
    otherPayload.behavior.url = `${otherPayload.behavior.url}other/`
    const otherBytes = new TextEncoder().encode(`${JSON.stringify(otherPayload, null, 2)}\n`)
    other.components[0].payloadRef.bytes = otherBytes.byteLength
    other.components[0].payloadRef.sha256 = createHash("sha256").update(otherBytes).digest("hex")

    const bindingOf = async (signed: CodePuppyPackageEnvelopeV1, payloadBytes: Uint8Array, attemptId: string) => {
      const admit = createPackageAdmissionCoordinator({
        loadVerifiedCatalog: async () => ({
          source: "remote",
          catalog: { version: "1", entries: [{}], packages: [signed] },
          snapshotDigest,
        }),
        root: () => root,
        userDataPath: userData,
        // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
        casBaseRoot: () => userData,
        environment: () => "dev",
        installability: { fetchPayload: async () => payloadBytes },
      })
      const preview = await admit({ catalogId: signed.prelude.packageId, scope: { scope: "global" }, attemptId })
      if (preview.ok || preview.stage !== "authorize") throw new Error(`expected preview: ${JSON.stringify(preview)}`)
      return preview.packageAuthorization.binding
    }
    // 期望值从**签名信封**独立推出来,不是从生产的 facts.graph 抄一份。
    const expected = (signed: CodePuppyPackageEnvelopeV1) =>
      sha256Hex(
        canonicalJson(
          packageEffectiveInstallGraphV1(signed, [
            signed.components[0] as unknown as PackageSupportedComponentV1,
          ]),
        ),
      )

    const first = await bindingOf(envelope, bytes, "attempt-graph-digest-1")
    const second = await bindingOf(other, otherBytes, "attempt-graph-digest-2")
    expect(first.graphDigest).toBe(expected(envelope))
    expect(second.graphDigest).toBe(expected(other))
    expect(first.graphDigest).not.toBe(second.graphDigest)
    // 不是把 envelopeDigest 换个名字放第二遍 —— 那样它绑的就不是这条闸门声称的东西。
    expect(first.graphDigest).not.toBe(first.envelopeDigest)
    expect(first.graphDigest).not.toBe(first.itemDigests[envelope.components[0].id])
  })

  /**
   * §5.1 门二在 `#697` 翻开,而它当初挡的正是这个形状:一个 optional child 不受支持的 Bundle,
   * 有效安装图长度回到 1。旧闸按**签名**组件数拒绝整包;新行为不是「换个更弱的谓词放行」,而是
   * admission 真的把整张有效图放进一次事务,并且把那个不会安装的组件在**用户按下确认之前**
   * 就如实说出来。这条用例钉住那句话:预览到达、组件逐条可见、跳过原因逐字来自安全视图。
   */
  test("an optional-unsupported Bundle reaches the preview, installs the effective graph, and names the skip", async () => {
    const { envelope, bytes } = await fixture()
    const leafPayload = {
      schema: "codepuppy.host-extension-package.payload.agent.v1",
      behavior: {
        targetDir: "codepuppy-agents",
        asset: {
          sha256: "b".repeat(64),
          bytes: 1,
          mediaType: "text/markdown",
          url: "https://example.invalid/leaf.md",
        },
      },
    }
    const leafBytes = new TextEncoder().encode(`${JSON.stringify(leafPayload, null, 2)}\n`)
    const bundle = structuredClone(envelope)
    bundle.components[0].dependencies = ["agent:bundle-leaf"]
    bundle.components.push({
      id: "agent:bundle-leaf",
      required: false,
      dependencies: [],
      profileId: "agent",
      profileVersion: 1,
      // 未知 capability ⇒ optional leaf 被 skip ⇒ 有效图长度回到 1。
      capabilities: ["codepuppy.future.v1"],
      payloadRef: {
        sha256: createHash("sha256").update(leafBytes).digest("hex"),
        bytes: leafBytes.byteLength,
        mediaType: "application/vnd.codepuppy.host-extension-package.agent.v1+json",
        url: "https://example.invalid/leaf-payload.json",
      },
    } as unknown as (typeof bundle.components)[number])
    bundle.capabilities = ["codepuppy.future.v1", "codepuppy.secret-prerequisite.v1"]

    let fetches = 0
    let transactionCalls = 0
    const admit = createPackageAdmissionCoordinator({
      loadVerifiedCatalog: async () => ({
        source: "remote",
        catalog: { version: "1", entries: [{}], packages: [bundle] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      // `#828`:skill 载荷经验证共享 CAS 落 generation。测试里 CAS 与 userData 同根即可。
      casBaseRoot: () => userData,
      environment: () => "dev",
      installability: {
        fetchPayload: async (ref) => {
          fetches++
          return ref.mediaType.includes(".agent.") ? leafBytes : bytes
        },
      },
      transaction: async (...args) => {
        transactionCalls++
        return runExtensionTransaction(...args)
      },
    })
    const preview = await admit({
      catalogId: bundle.prelude.packageId,
      scope: { scope: "global" },
      attemptId: "attempt-optional-skip-bundle",
    })
    if (preview.ok || preview.stage !== "authorize")
      throw new Error(`expected the authorization preview, got ${JSON.stringify(preview)}`)
    // 被跳过的组件**一个字节都不取**:只有 root 的 payload 被请求过。
    expect(fetches).toBe(1)
    expect(transactionCalls).toBe(0)

    const plan = preview.packageAuthorization.plan
    const skippedRow = plan.items.find((item) => !item.included)
    if (!skippedRow || skippedRow.included) throw new Error("确认屏必须带着被跳过的组件")
    expect(skippedRow.componentId).toBe("agent:bundle-leaf")
    // §4.3 闸 ③ 的前两个面:安全视图与确认屏对同一个组件给出**同一个字符串**。
    const safeLeaf = preview.package === undefined
      ? undefined
      : preview.package.components.find((entry) => entry.componentId === "agent:bundle-leaf")
    expect(skippedRow.skipReasonCode).toBe("component-capability-unsupported")
    expect(safeLeaf?.skipReasonCode ?? skippedRow.skipReasonCode).toBe(skippedRow.skipReasonCode)
    // 授权集只含会安装的组件:没人被要求为一个不会到货的东西授权。
    expect(preview.authorization.map((item) => item.key)).toEqual(["mcp--generic-remote"])
    expect(plan.items.filter((item) => item.included).map((item) => item.componentId)).toEqual([
      "mcp:generic-remote",
    ])

    const installed = await admit({
      catalogId: bundle.prelude.packageId,
      scope: { scope: "global" },
      attemptId: "attempt-optional-skip-bundle",
      grants: await secretGrants(secretCanary),
      authorization: confirmation(preview),
    })
    expect(installed).toMatchObject({ ok: true, kind: "mcp", name: "generic-remote" })
    if (!installed.ok) throw new Error("expected the effective graph to install")
    expect(installed.installed).toEqual(["mcp:generic-remote"])
    expect(installed.skipped).toEqual([
      { id: "agent:bundle-leaf", reason: "component-capability-unsupported" },
    ])
    expect(transactionCalls).toBe(1)
    // 半装包的判据不是「没红」,是**盘上没有那个 agent**:跳过的组件零文件、零配置叶。
    expect(existsSync(join(root, "agents", "bundle-leaf.md"))).toBe(false)
    expect(readFileSync(join(root, "codepuppy.jsonc"), "utf8")).not.toContain("bundle-leaf")
    const ledger = JSON.parse(readFileSync(join(root, "installs.json"), "utf8")) as {
      packageGraphs: Array<{ children: unknown[] }>
      claims: Array<{ kind: string; name: string }>
    }
    expect(ledger.packageGraphs).toHaveLength(1)
    expect(ledger.packageGraphs[0]!.children).toEqual([])
    expect(ledger.claims.map((claim) => `${claim.kind}:${claim.name}`)).toEqual(["mcp:generic-remote"])
  })
})

// 0 字节是合法条目,而空串的 sha256 是个定值 ⇒ 把 fetch 的 reject 兜成空 Uint8Array,一次传输
// 失败就正好通过「长度 + sha256」双查,被当成一份成功取回的空文件装进去。两条控制缺一不可:
// 只有失败那条时,把整条路改成恒拒也全绿。
describe("package admission distinguishes a failed asset fetch from an empty one", () => {
  const SKILL_MD = "---\nname: zero-byte\ndescription: audit fixture\n---\nbody\n"
  const MD = new TextEncoder().encode(SKILL_MD)
  const EMPTY = new Uint8Array(0)
  const EMPTY_PATH = "support/empty.txt"
  const sha = (data: Uint8Array) => createHash("sha256").update(data).digest("hex")

  function skillPackage() {
    const files = [
      { path: "SKILL.md", sha256: sha(MD), bytes: MD.byteLength, url: "https://example.invalid/s/SKILL.md" },
      { path: EMPTY_PATH, sha256: sha(EMPTY), bytes: 0, url: "https://example.invalid/s/empty.txt" },
    ]
    const payload = {
      schema: "codepuppy.host-extension-package.payload.skill.v1",
      behavior: { targetDir: "codepuppy-skills", files },
    }
    const payloadBytes = new TextEncoder().encode(`${JSON.stringify(payload, null, 2)}\n`)
    return {
      payloadBytes,
      envelope: {
        schema: "codepuppy.host-extension-package.v1",
        prelude: { packageId: "package:zero-byte-skill", version: "1.0.0" },
        root: "skill:zero-byte",
        presentation: { displayName: "zero-byte", description: "#827 audit fixture" },
        components: [
          {
            id: "skill:zero-byte",
            required: true,
            dependencies: [],
            profileId: "skill",
            profileVersion: 1,
            capabilities: [],
            payloadRef: {
              sha256: sha(payloadBytes),
              bytes: payloadBytes.byteLength,
              mediaType: "application/vnd.codepuppy.host-extension-package.skill.v1+json",
              url: "https://example.invalid/payload.json",
            },
          },
        ],
        capabilities: [],
      } as unknown as CodePuppyPackageEnvelopeV1,
    }
  }

  async function install(fetchAsset: (ref: { path?: string }) => Promise<Uint8Array>) {
    const { envelope, payloadBytes } = skillPackage()
    let transactionCalls = 0
    const admit = createPackageAdmissionCoordinator({
      loadVerifiedCatalog: async () => ({
        source: "remote",
        catalog: { version: "1", entries: [{}], packages: [envelope] },
        snapshotDigest,
      }),
      root: () => root,
      userDataPath: userData,
      casBaseRoot: () => userData,
      environment: () => "dev",
      installability: { fetchPayload: async () => payloadBytes },
      fetchAsset,
      transaction: async (...args) => {
        transactionCalls++
        return runExtensionTransaction(...args)
      },
    })
    const intent = {
      catalogId: envelope.prelude.packageId,
      scope: { scope: "global" as const },
      attemptId: "attempt-zero-byte",
    }
    const preview = await admit(intent)
    if (preview.ok) throw new Error("expected an authorization preview, not an immediate install")
    // 取回失败在**预览轮**就把整包拒掉(补丁前这一轮会把空字节当成功、照常进授权)。
    if (preview.stage !== "authorize") return { result: preview, transactionCalls }
    const result = await admit({ ...intent, authorization: confirmation(preview) })
    return { result, transactionCalls }
  }

  const filesUnder = (dir: string) => {
    const found: string[] = []
    const walk = (at: string) => {
      for (const entry of readdirSync(at, { withFileTypes: true })) {
        const full = join(at, entry.name)
        if (entry.isDirectory()) walk(full)
        else if (entry.isFile()) found.push(full)
      }
    }
    if (existsSync(dir)) walk(dir)
    return found
  }

  test("a successful zero-length fetch installs and materializes the empty file", async () => {
    const { result, transactionCalls } = await install(async (ref) =>
      ref.path === EMPTY_PATH ? EMPTY : MD,
    )
    expect(result).toMatchObject({ ok: true, kind: "skill", name: "zero-byte" })
    expect(transactionCalls).toBe(1)
    const materialized = filesUnder(root).filter((file) => file.endsWith(join("support", "empty.txt")))
    expect(materialized).toHaveLength(1)
    expect(statSync(materialized[0]!).size).toBe(0)
  })

  test("a rejected fetch for that same ref refuses the package before any transaction or CAS write", async () => {
    const { result, transactionCalls } = await install(async (ref) => {
      if (ref.path === EMPTY_PATH) throw new Error("transport failed")
      return MD
    })
    expect(result).toMatchObject({
      ok: false,
      reason: expect.stringContaining("package asset unavailable or failed integrity"),
    })
    expect(transactionCalls).toBe(0)
    expect(filesUnder(root)).toEqual([])
    expect(filesUnder(userData)).toEqual([])
  })
})
