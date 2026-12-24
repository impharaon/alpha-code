import cloudSamples from "../../codepuppy-kernel/test/official-cloud-samples.json"
import { initCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests, tryGetCodePuppyEnvironment } from "../../ext/host/main/codepuppy-environment"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { canonicalJsonBytes, KERNEL_REVISION, pluginText, pluginTreeDigest, sha256Hex, type EntryV2, type PluginPackageV2, type TargetPlatform } from "@codepuppy/kernel"
import { existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { basename, dirname, join } from "node:path"
import { initializePackagesStore, packagesStore, closePackagesStore } from "../src/main/packages-store/service"
import { installPackage, type PackageScope } from "../src/main/packages-store/packages"
import { layoutPaths } from "../../ext/host/main/user-data-layout"
import { configureMainEngineStorage, publishTestBootstrap, unpublishTestBootstrap } from "./codepuppy-bootstrap-fixture"
import type { McpConfigLeafV1 } from "../../ext/host/shared/plugin-install"

/** Own canonical ledger fixtures. Foreign source conversion tests use the pinned plugin-helper corpus instead. */
export function packageStoreFixture(userData: string, platform?: TargetPlatform) {
  const paths = layoutPaths(userData)
  if (tryGetCodePuppyEnvironment()?.userDataPath !== userData) {
    __resetCodePuppyEnvironmentForTests()
    delete process.env.CODEPUPPY_GLOBAL_DIR
    initCodePuppyEnvironment({ userDataPath: userData, isPackaged: false, channel: "dev", appDataDir: userData })
  }
  if (tryCodePuppyBootstrap()?.paths.userData !== userData) {
    configureMainEngineStorage(userData, join(paths.engine, "engine-global"))
    publishTestBootstrap({ userData, userConfig: paths.config, globalRoot: paths.engine, runtimeSnapshot: paths.runtimeSnapshot, registryChannel: "dev" })
  }
  const store = initializePackagesStore(userData, join(userData, "data"), () => {}, platform)
  return { store, paths, async close() {
    await store.mutate("uninstall", async () => {}, db => { db.prepare("DELETE FROM packages").run(); return { value: undefined, afterCommit: [{ kind: "gc" }] } })
    await closePackagesStore()
    unpublishTestBootstrap()
  } }
}
export async function seedInstalledPackage(input: { id: string; kind: "mcp" | "agent" | "command" | "skill" | "cloud"; name: string; version?: string; presentation?: PluginPackageV2["presentation"]; origin?: string; scope?: PackageScope; desiredState?: "enabled" | "disabled"; leaf?: McpConfigLeafV1; catalogEntry?: import("../src/renderer/extensions/catalog-types").CatalogEntry }, userData: string) {
  const id = input.id.startsWith(input.kind + ":") ? input.id : input.kind + ":" + input.name
  const sourcePath = input.kind === "skill" ? "skills/" + input.name + "/SKILL.md" : "definition.json"
  const invocation = { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal" as const, paths: [], preloadSkills: [] }
  const leaf = input.leaf ?? { type: "remote", url: "https://fixture.example/mcp", oauth: false }
  const entry: EntryV2 = input.kind === "mcp" ? leaf.type === "local" ? { id, kind: "mcp", sourceName: input.name, sourcePath, transport: "stdio", command: leaf.command.map(value => pluginText(value)), environment: Object.fromEntries(Object.entries(leaf.environment ?? {}).map(([key, value]) => [key, pluginText(value)])), ...(leaf.cwd ? { cwd: pluginText(leaf.cwd) } : {}) } : { id, kind: "mcp", sourceName: input.name, sourcePath, transport: leaf.transport ?? "http", url: pluginText(leaf.url), headers: Object.fromEntries(Object.entries(leaf.headers ?? {}).map(([key, value]) => [key, pluginText(value)])), ...(leaf.oauth === false ? { oauth: false as const } : leaf.oauth ? { oauth: { id: "login:" + id, componentId: id, kind: "mcp-oauth" as const, required: true, serviceId: input.name, serverUrl: leaf.url, oauth: { ...(leaf.oauth.clientId ? { clientId: leaf.oauth.clientId } : {}), ...(leaf.oauth.clientSecret ? { clientSecret: pluginText(leaf.oauth.clientSecret) } : {}), ...(leaf.oauth.scope ? { scopes: leaf.oauth.scope.split(" ") } : {}), ...(leaf.oauth.redirectUri ? { redirectUri: leaf.oauth.redirectUri } : {}) } } } : {}) }
    : input.kind === "cloud" ? { id, kind: "cloud", sourceName: input.name, sourcePath, behavior: cloudSamples.image as Extract<EntryV2, { kind: "cloud" }>["behavior"] }
    : input.kind === "skill" ? { id, kind: "skill", sourceName: input.name, sourcePath, directory: "skills/" + input.name, instruction: pluginText("A canonical ledger test skill.", "instruction"), invocation, display: {}, dependencies: [], mcpDependencies: [] }
    : { id, kind: input.kind, sourceName: input.name, sourcePath, instruction: pluginText("Canonical ledger test instruction.", "instruction"), invocation }
  const bytes = input.kind === "skill" ? new TextEncoder().encode(`---\nname: ${input.name}\ndescription: Canonical ledger fixture skill\n---\nA canonical ledger test skill.\n`) : canonicalJsonBytes(entry)
  const tree = [{ kind: "file" as const, path: sourcePath, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }]
  const manifest: PluginPackageV2 = { ...(input.presentation ? { presentation: input.presentation } : {}), schema: "codepuppy.plugin-package.v2", id: input.id, provider: "bundled", name: input.name, ...(input.version === undefined ? {} : { version: input.version }), source: { kind: input.origin === "catalog" ? "listing" : input.origin === "imported" ? "folder" : "created", locator: input.id, ...(input.catalogEntry ? { integrity: `sha256:${sha256Hex(canonicalJsonBytes([input.catalogEntry]))}` as const } : {}) }, entries: [entry], secrets: [], diagnostics: [], ownership: { authored: input.origin === "catalog" ? "test fixture" : "user", curated: input.origin === "catalog", distributed: "codepuppy", supportTier: input.origin === "catalog" ? "curated" : "community" }, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) }
  // Credential fence fixtures supply literal, app-owned references. Keep these fixture files live
  // in the same ledger as their definitions; installer/secret placement cases use real SecretNeed conversion instead.
  const credentialRoot = layoutPaths(userData).mcpSecrets
  const credentials = (existsSync(credentialRoot) ? readdirSync(credentialRoot, { recursive: true }) : []).map(file => join(credentialRoot, String(file))).filter(file => lstatSync(file).isFile() && !lstatSync(file).isSymbolicLink()).map(file => ({ file, bytes: readFileSync(file) }))
  const result = await installPackage(packagesStore(), userData, { manifest, scope: input.scope ?? "global", desiredState: input.desiredState, readFile: async () => bytes, componentNames: new Map([[id, input.name]]) })
  if (credentials.length) await packagesStore().mutate("save-config", async () => {
    for (const { file, bytes } of credentials) { mkdirSync(dirname(file), { recursive: true, mode: 0o700 }); writeFileSync(file, bytes, { mode: 0o600 }) }
  }, db => {
    for (const { file } of credentials) db.prepare("INSERT OR IGNORE INTO package_secrets VALUES (?,?,?,?)").run(result.pkg, "fixture:" + sha256Hex(new TextEncoder().encode(file)), file, basename(dirname(file)))
    return { value: undefined, afterCommit: [{ kind: "credential-push" }, { kind: "runtime-snapshot" }, { kind: "engine-projection" }] }
  })
  return result
}

/** Real main-owned loopback capability and its in-memory handoff to the embedded sidecar. */
export async function fixturePluginMcpProxy() {
  const { startEgressPolicyProxy } = await import("../src/main/network-egress-proxy")
  const { configurePluginMcpProxy, attachPluginMcpProxyPublisher } = await import("../src/main/plugin-mcp-proxy")
  const { publishPluginMcpProxies } = await import("@opencode/util/codepuppy-plugin-mcp")
  const proxy = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }], log: () => {} })
  configurePluginMcpProxy(proxy)
  const detach = attachPluginMcpProxyPublisher(async bindings => publishPluginMcpProxies(bindings))
  return async () => { detach(); await proxy.close() }
}
