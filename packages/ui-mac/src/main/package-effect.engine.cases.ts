import { catalogFixture } from "../../test-fixtures/catalog-v2/fixture"
import { normalizeEngineConfigDocument, publishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { registerRuntimePluginFixture } from "../../../plugin/test/runtime-plugin-fixture"
import { parse } from "jsonc-parser"
import { existsSync } from "node:fs"
import { EXTENSIONS_CONSENT_VERSION } from "../../../ext/host/main/codepuppy-ext-trust"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { expect, test } from "bun:test"
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { engineSandbox, assertEngineSandboxed, engineSlot } from "../../test-component/engine-sandbox"

import { fixtureFetch } from "../../test-fixtures/plugin-helper/source-fetch"
import { skillGenerationLiveDirs } from "../../../ext/src/gen-skill-paths"
import { createPluginSources } from "./plugin-sources"
import { createSourceInstaller, installCatalogFromSource } from "./install-from-source"
import { buildEngineServerOptions } from "../../../ext/host/main/engine-server-options"
import type { JsonValue } from "@opencode/client"
import { engineClient } from "./engine-client"


import { installCatalog, type PlannerDeps } from "./ext-install-planner"
import type { CatalogEntry } from "../renderer/extensions/catalog-types"
import { setPackageStateV1 } from "./ext-install-planner"
import { projectScopeIdentity, readPackageLedgerStateV1, installedPackages } from "./packages-store/queries"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { packageAfterCommit, packageScope } from "./packages-store/packages"

import { createManagedMcpConvergence, managedMcpNamesOf } from "./package-mcp-activation"
import { uninstallPackageV1 } from "./ext-package-uninstall"
import { NEUTRALIZED_MCP_SERVER } from "../../../ext/host/main/mcp-default-deny"
import { resolveVerifiedPackageV1 } from "./package-installability"
import type { EngineConnection } from "../../../ext/host/main/engine-authorization"
import { writeFactoryConfig, writeUserEngineConfig, watchExplicitSources } from "./engine-explicit-config"
import { credentialsPublished } from "../../../ext/host/main/sidecar-credentials"

const sandbox = engineSandbox()
const repo = join(import.meta.dir, "../../../..")
const password = "package-effect-test"

async function until<T>(read: () => Promise<T>, done: (value: T) => boolean) {
  for (const end = Date.now() + 15000;; await Bun.sleep(20)) {
    const value = await read()
    if (done(value)) return value
    if (Date.now() > end) throw Error("Runtime did not reach expected state: " + JSON.stringify(value))
  }
}
function snapshot(directory: string): unknown[] {
  return readdirSync(directory, { withFileTypes: true }).map((entry) => [entry.name, entry.isDirectory() ? snapshot(join(directory, entry.name)) : readFileSync(join(directory, entry.name), "hex")])
}
// ADR-030 permits only the managed MCP projection to change in a project. Keep every other file/key.
function userProjectSnapshot(directory: string, relative = ""): unknown[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap(entry => {
    const path = join(directory, entry.name), rel = relative ? relative + "/" + entry.name : entry.name
    if (entry.isDirectory()) {
      const children = userProjectSnapshot(path, rel)
      return rel === ".codepuppy" && !children.length ? [] : [[entry.name, children]]
    }
    if (rel !== ".codepuppy/codepuppy.jsonc") return [[entry.name, readFileSync(path, "hex")]]
    const text = readFileSync(path, "utf8"), document = parse(text)
    const marker = text.match(/^\/\/ codepuppy-packages:([^\r\n]*)/m)
    const owned = marker ? JSON.parse(marker[1]!) as string[] : []
    expect(owned.every(name => name === "playwright" || /^playwright-[a-f0-9]+$/.test(name))).toBe(true)
    for (const name of owned) delete document.mcp?.servers?.[name]
    if (document.mcp?.servers && !Object.keys(document.mcp.servers).length) delete document.mcp.servers
    if (document.mcp && !Object.keys(document.mcp).length) delete document.mcp
    return Object.keys(document).length ? [[entry.name, JSON.stringify(document)]] : []
  })
}
async function harness(name: string, scoped: boolean) {
  await assertEngineSandboxed(sandbox)
  const slot = engineSlot(sandbox, name)
  const userData = join(sandbox.root, name)
  const ledger = packageStoreFixture(userData)
  const root = ledger.paths.engine
  const other = join(sandbox.root, name, "other")
  mkdirSync(root, { recursive: true })
  mkdirSync(other, { recursive: true })
  await ledger.store.mutate("set-state", async () => {}, db => {
    for (const directory of [slot.projectDirectory, other]) {
      const scope = packageScope({ project: directory })
      db.prepare("INSERT INTO project_trust VALUES (?,?,?,?,?)").run(scope.scopeKey, directory, "trusted", new Date().toISOString(), EXTENSIONS_CONSENT_VERSION)
    }
    return { value: undefined, afterCommit: [{ kind: "runtime-snapshot" }] }
  })

  const snapshots = [snapshot(slot.projectDirectory), snapshot(other)]
  const sources = createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
  const planner = { globalRoot: () => root, advisoryGate: () => ({ allowed: true as const }), resolveEntry: async () => null, resolvePackage: async () => { throw Error("noncatalog fixture") } }
  let connection: EngineConnection | undefined
  const awaitServer = async () => { if (!connection) throw Error("engine not started"); return connection }
  const converge = createManagedMcpConvergence({ credentialsPublished,  root: () => root, awaitServer, directory: () => slot.projectDirectory, userDataPath: () => join(sandbox.root, name) })
  const apply = (packageId: string) => converge(managedMcpNamesOf(root, packageId))
  const install = createSourceInstaller({ ...planner,   userDataPath: join(sandbox.root, name), sources, catalogInstall: async () => { throw Error("empty catalog") }, activateMcp: (packageId) => apply(packageId), reloadSkills: () => {} })
  const candidate = (await sources.searchSources("frontend-design")).candidates.find((row) => row.source === "claude-marketplace")!
  const installed = await install({ requestId: "effect_" + name, source: { kind: "candidate", candidateId: candidate.id }, effect: scoped ? { kind: "project", directory: slot.projectDirectory } : { kind: "all-projects" }, via: "chat" })
  expect(installed.ok).toBe(true)
  if (!installed.ok) throw Error(installed.detail)
  const ext = join(sandbox.root, name, "ext")
  const observer = join(sandbox.root, name, "observer")
  mkdirSync(ext)
  mkdirSync(observer)
  writeFileSync(join(ext, "server.js"), `export {default} from ${JSON.stringify(join(repo, "packages/ext/src/plugin.ts"))}`)
  writeFileSync(join(observer, "server.js"), `
import {Schema} from ${JSON.stringify(Bun.resolveSync("effect", join(repo, "packages/ui-mac")))}
export default {id:"test.package-effect",setup:async(ctx)=>{
 await ctx.rpc.register({id:"package-effect", methods:{skills:{input:Schema.Undefined,output:Schema.Unknown},rebuild:{input:Schema.Undefined,output:Schema.Unknown},tools:{input:Schema.Undefined,output:Schema.Unknown},close:{input:Schema.String,output:Schema.Unknown},use:{input:Schema.Struct({sessionID:Schema.String,id:Schema.String}),output:Schema.Unknown}},events:{}},{
 skills:async()=>(await ctx.skill.list()).data,
 tools:async()=>(await ctx.tool.list()).map(t=>t.name),
 close:async(sessionID)=>await (await ctx.tool.list()).find(t=>t.name==="browser_close").execute({},{sessionID,agent:"build",messageID:"msg_effect",id:"call_effect",signal:new AbortController().signal,progress:async()=>{}}),
 rebuild:async()=>{await ctx.skill.reload();return (await ctx.skill.list()).data},
 use:async({sessionID,id})=>{try{return await (await ctx.tool.list()).find(t=>t.name==="skill").execute({id},{sessionID,agent:"build",messageID:"msg_effect",id:"call_effect",signal:new AbortController().signal,progress:async()=>{}})}catch{return {denied:true}}}
 })
}}`)
  // #1880: the engine loads only the first-party ext and local plugins main granted; any other fails closed without a log line.
  // As main does, the bootstrap names the ext; the test plays main and grants its observer.
  publishTestBootstrap({ userData, userConfig: ledger.paths.config, globalRoot: root, runtimeSnapshot: ledger.paths.runtimeSnapshot, registryChannel: "dev", extPlugin: ext, extBundledManifest: join(ext, "bundled-tools.json") })
  registerRuntimePluginFixture(observer)
  const file = join(ledger.paths.engine, "user-last-good.jsonc")
  const user = ledger.paths.config
  writeFileSync(user, JSON.stringify({ plugins: [ext, observer] }))
  const layer = { policies: [], commands: {}, skills: skillGenerationLiveDirs(root) }
  writeFactoryConfig(join(slot.configDirectory, "opencode.jsonc"), layer, root)
  writeUserEngineConfig(file, user, normalizeEngineConfigDocument, root)
  const previous = process.cwd()
  process.chdir(slot.projectDirectory)
  const { startEngine } = await import("../../../ext/engine/engine-embed")
  const engine = await startEngine(buildEngineServerOptions({ hostname: "127.0.0.1", port: 0, password, engineVersion: "test", databasePath: slot.databasePath, configDirectory: slot.configDirectory, config: { file, content: "{}" }, models: { fetch: false }, filewatcher: false, platform: process.platform }), { packageManagerEnvironment: {}, projectTrust: () => true })
  connection = { url: engine.url, username: "opencode", password }
  const client = engineClient(connection)
  const session = await client.session.create({ permissions: [{ action: "*", resource: "*", effect: "allow" }] })
  await client.session.create({ location: { directory: other } })
  const loaded = (directory: string) => until(() => client.plugin.list({ location: { directory } }), (result) => ["codepuppy.ext", "opencode.config.policy", "test.package-effect"].every((id) => result.data.some((plugin) => plugin.id === id && plugin.state.status === "active")))
  for (const directory of [slot.projectDirectory, other]) await loaded(directory)
  const rpc = async <M extends keyof FixtureRpc>(method: M, directory = slot.projectDirectory, input?: JsonValue): Promise<FixtureRpc[M]> => (await client.rpc.call({ rpcID: "package-effect", method, input, location: { directory } })).output
  let refreshes = 0
  const watch = () => watchExplicitSources({ file: join(slot.configDirectory, "opencode.jsonc"), userFile: file, normalize: normalizeEngineConfigDocument, userConfig: user, root, layer, skills: () => { refreshes++; return skillGenerationLiveDirs(root) }, log: (line) => { throw Error(line) } })
  let stop = watch()
  const pauseWatcher = () => stop()
  const resumeWatcher = () => {
    stop = watch()
    // The stopped watcher deliberately missed the package change. A real input event after
    // resuming makes it reread that state, without editing any project file or package state.
    writeFileSync(user, readFileSync(user))
  }
  const move = (packageId: string, directory?: string) => {
    const scope = packageScope(directory ? { project: directory } : "global")
    return ledger.store.mutate("set-state", async () => {}, db => {
      db.prepare("UPDATE components SET scope = ?, scope_key = ? WHERE pkg IN (SELECT pkg FROM packages WHERE package_id = ?)").run(scope.scope, scope.scopeKey, packageId)
      db.prepare("UPDATE packages SET scope = ?, scope_key = ?, project_path = ? WHERE package_id = ?").run(scope.scope, scope.scopeKey, scope.projectPath ?? null, packageId)
      return { value: undefined, afterCommit: packageAfterCommit(scope) }
    })
  }
  const skillName = installedPackages().find(pkg => pkg.manifest.id === installed.packageId)!.entries.find(item => item.entry.kind === "skill")!.hostName
  return { loaded, skillName, move, userData, root, other, slot, planner, installed, apply, converge, rpc, session, file, snapshots, sources, install, awaitServer, client, pauseWatcher, resumeWatcher, refreshes: () => refreshes, close: async () => { stop(); await engine.close(); await ledger.close(); process.chdir(previous) } }
}

// The observer plugin's RPC results (server.js in harness()); the engine's RPC output is untyped.
type FixtureRpc = {
  skills: Array<{ id: string; name: string }>
  rebuild: Array<{ id: string; name: string }>
  tools: string[]
  close: { content: Array<{ type: string; text: string }> }
  use: { content?: string; denied?: true }
}

for (const initial of ["global", "project"] as const) test(`disabled managed skill stays absent with stale explicit config (${initial})`, async () => {
  const h = await harness("scope-off-" + initial, initial === "project")
  try {
    const skills = await until(() => h.rpc("skills"), (items) => items.some((skill) => skill.name === h.skillName))
    const skill = skills.find((skill) => skill.name === h.skillName)!
    expect((await h.rpc("use", undefined, { sessionID: h.session.id, id: skill.id })).content).toContain("Frontend Design")
    expect((await h.rpc("skills", h.other)).some((skill) => skill.name === h.skillName)).toBe(initial === "global")
    h.pauseWatcher()
    const refreshes = h.refreshes()
    const stale = readFileSync(h.file, "utf8")
    expect(await setPackageStateV1({ packageId: h.installed.packageId, state: "disabled", ...(initial === "project" ? { projectDir: h.slot.projectDirectory } : {}) }, h.planner)).toMatchObject({ ok: true })
    await Bun.sleep(150) // Model an RPC round trip slower than the 100 ms watcher debounce.
    expect(readRuntimeSnapshot(h.root)?.enabledSkillDirs).toEqual([])
    expect(existsSync(join(h.root, "skills-enabled.json"))).toBe(false)
    expect(readFileSync(h.file, "utf8")).toBe(stale)
    expect((await h.rpc("rebuild")).some((skill) => skill.name === h.skillName)).toBe(false)
    // Watcher is paused: prove tail/evaluate exclusion with the stale explicit paths,
    // even when RPCs exceed the production debounce.
    expect(readFileSync(h.file, "utf8")).toBe(stale)
    expect(await h.rpc("use", undefined, { sessionID: h.session.id, id: skill.id })).toEqual({ denied: true })
    expect(h.refreshes()).toBe(refreshes)
    h.resumeWatcher()
    await until(async () => h.refreshes(), (count) => count > refreshes)
    expect([snapshot(h.slot.projectDirectory), snapshot(h.other)]).toEqual(h.snapshots)
  } finally { await h.close() }
}, 90000)

test("scope change cannot revive a parsed skill in another project", async () => {
  const h = await harness("scope-change", false)
  try {
    await until(() => h.rpc("skills", h.other), (items) => items.some((skill) => skill.name === h.skillName))
    const state = readPackageLedgerStateV1(h.root)
    if (!state.ok) throw Error(state.reason)
    const before = state.packageGraphs.find((graph) => graph.packageId === h.installed.packageId)!
    const identity = projectScopeIdentity(h.slot.projectDirectory)
    if (!identity.ok) throw Error(identity.reason)
    const graph = { ...before, effect: identity.scope }

    h.pauseWatcher()
    const refreshes = h.refreshes()
    const stale = readFileSync(h.file, "utf8")
    await h.move(before.packageId, h.slot.projectDirectory)
    await Bun.sleep(150) // The stale-config control must survive a slow RPC window.
    expect(readFileSync(h.file, "utf8")).toBe(stale)
    expect((await h.rpc("rebuild", h.other)).some((skill) => skill.name === h.skillName)).toBe(false)
    expect(readFileSync(h.file, "utf8")).toBe(stale)
    expect((await h.rpc("rebuild")).some((skill) => skill.name === h.skillName)).toBe(true)
    expect(h.refreshes()).toBe(refreshes)
    h.resumeWatcher()
    await until(async () => h.refreshes(), (count) => count > refreshes)
  } finally { await h.close() }
}, 90000)


test("project MCP activates only in matching Locations and scope narrowing revokes old runtime tools", async () => {
  const h = await harness("scope-mcp", false)
  const sockets = (await import("node:fs")).mkdtempSync("/tmp/scope-pw-")
  process.env.PWTEST_SOCKETS_DIR = sockets
  try {
    const candidate = (await h.sources.searchSources("playwright")).candidates.find((row) => row.source === "claude-marketplace")!
    const result = await h.install({ requestId: "scope_mcp_install", source: { kind: "candidate", candidateId: candidate.id }, effect: { kind: "project", directory: h.slot.projectDirectory }, via: "chat" })
    expect(result).toMatchObject({ ok: true, packageId: "claude:playwright" })
    const mcpName = installedPackages().find(pkg => pkg.manifest.id === "claude:playwright")!.entries.find(item => item.entry.kind === "mcp")!.hostName
    await until(() => h.rpc("tools"), (items) => items.includes("browser_close"))
    expect(await h.rpc("tools", h.other)).not.toContain("browser_close")
    // Same captured bytes: ordinary re-install widens effect, then a project re-install narrows it.
    expect(await h.install({ requestId: "r12_effect_widen", source: { kind: "candidate", candidateId: candidate.id }, effect: { kind: "all-projects" }, via: "chat" })).toMatchObject({ ok: true, packageId: "claude:playwright" })
    await until(() => h.rpc("tools", h.other), items => items.includes("browser_close"))
    expect(await uninstallPackageV1("claude:playwright", {})).toMatchObject({ ok: true })
    expect(await h.install({ requestId: "r12_effect_narrow", source: { kind: "candidate", candidateId: candidate.id }, effect: { kind: "project", directory: h.slot.projectDirectory }, via: "chat" })).toMatchObject({ ok: true, packageId: "claude:playwright" })
    await until(() => h.rpc("tools", h.other), items => !items.includes("browser_close"))
    await until(() => h.rpc("tools"), items => items.includes("browser_close"))
    expect((await h.rpc("close", undefined, h.session.id)).content.some((part) => part.type === "text" && part.text.length > 0)).toBe(true)
    expect(await setPackageStateV1({ packageId: "claude:playwright", state: "disabled", projectDir: h.slot.projectDirectory }, h.planner)).toMatchObject({ ok: true })
    await h.apply("claude:playwright")
    await until(() => h.rpc("tools"), (items) => !items.includes("browser_close"))
    expect(await setPackageStateV1({ packageId: "claude:playwright", state: "enabled", projectDir: h.slot.projectDirectory }, h.planner)).toMatchObject({ ok: true })
    await h.apply("claude:playwright")
    await until(() => h.rpc("tools"), (items) => items.includes("browser_close"))
    // Later/rebuilt Locations must consume the globally disabled leaf through ext's own scope transform.
    // DESIGN-v033-core-reliability R29: the project file holds only the neutral entry; the definition reaches the engine solely
    // through managed convergence (the tool above is live).
    expect(JSON.parse(readFileSync(h.file, "utf8")).mcp?.servers?.[mcpName]).toBeUndefined()
    expect(parse(readFileSync(join(h.slot.projectDirectory, ".codepuppy", "codepuppy.jsonc"), "utf8")).mcp.servers[mcpName]).toEqual(NEUTRALIZED_MCP_SERVER)
    await h.client.location.reload()
    await h.apply("claude:playwright")
    // OpenCode 2.6.7 answers a plugin's RPC before the rebuilt folder has loaded its plugins; the caller waits (root AGENTS.md).
    for (const directory of [h.slot.projectDirectory, h.other]) await h.loaded(directory)
    await until(() => h.rpc("tools"), (items) => items.includes("browser_close"))
    expect(await h.rpc("tools", h.other)).not.toContain("browser_close")
    const later = join(h.root, "later-project")
    mkdirSync(later)
    await h.client.session.create({ location: { directory: later } })
    await until(() => h.client.plugin.list({ location: { directory: later } }), (result) => result.data.some((plugin) => plugin.id === "test.package-effect" && plugin.state.status === "active"))
    expect(await h.rpc("tools", later)).not.toContain("browser_close")
    expect(snapshot(later).length).toBe(0)
    const state = readPackageLedgerStateV1(h.root)
    if (!state.ok) throw Error(state.reason)
    let before = state.packageGraphs.find((graph) => graph.packageId === "claude:playwright")!
    const move = async (directory?: string) => {
      const identity = directory ? projectScopeIdentity(directory) : undefined
      if (identity && !identity.ok) throw Error(identity.reason)
      const { effect, ...base } = before
      const graph = { ...base, ...(identity?.ok ? { effect: identity.scope } : {}) }

      await h.move(before.packageId, directory)
      before = graph
      await h.apply(graph.packageId)
    }
    await move()
    await until(() => h.rpc("tools", h.other), (items) => items.includes("browser_close"))
    await move(h.other)
    await until(() => h.rpc("tools"), (items) => !items.includes("browser_close"))
    await until(() => h.rpc("tools", h.other), (items) => items.includes("browser_close"))
    expect(await h.rpc("tools", h.other)).toContain("browser_close")
    expect(await setPackageStateV1({ packageId: before.packageId, state: "disabled", projectDir: h.other }, h.planner)).toMatchObject({ ok: true })
    await h.apply(before.packageId)
    await until(() => h.rpc("tools", h.other), (items) => !items.includes("browser_close"))
    // Removal = the package leaves the ledger, then convergence removes the name everywhere (ext-ipc's order).
    const kept = { ok: true as const }
    expect(await uninstallPackageV1(before.packageId, { scope: { project: h.other } })).toMatchObject({ ok: true })
    await h.converge([mcpName])
    expect((await h.client.mcp.list()).data.some((server) => server.name === mcpName)).toBe(false)
    expect((await h.client.mcp.list({ location: { directory: h.other } })).data.some((server) => server.name === mcpName)).toBe(false)
    expect([userProjectSnapshot(h.slot.projectDirectory), userProjectSnapshot(h.other)]).toEqual(h.snapshots)
  } finally { await h.close(); (await import("node:fs")).rmSync(sockets, { recursive: true, force: true }); delete process.env.PWTEST_SOCKETS_DIR }
}, 180000)


test("catalog item is usable only in project A and leaves both projects' config bytes unchanged", async () => {
  const h = await harness("scope-native-catalog", false)
  const sockets = (await import("node:fs")).mkdtempSync("/tmp/catalog-pw-")
  process.env.PWTEST_SOCKETS_DIR = sockets
  const unexpected = (): never => { throw Error("unexpected adapter: the real pinned catalog fixture needs neither credentials nor non-MCP installers") }
  const entry = await Bun.file(join(import.meta.dir, "../../test-fixtures/plugin-helper/catalog-scope/playwright.json")).json() as CatalogEntry
  const native: PlannerDeps = {
    ...h.planner,
    resolveEntry: async (id) => id === entry.id ? { entry, channel: "bundled", catalogVersion: entry.version! } : null,
    // Re-enabling a catalog package re-verifies it against the same verified catalog (ext-ipc resolvePackage).
    resolvePackage: async (id, version) => ({ ...resolveVerifiedPackageV1(catalogFixture(), id, version), channel: "bundled" as const }),
    root: () => h.root, userDataPath: h.userData, loadVerifiedCatalog: async () => ({ source: "bundled", catalog: catalogFixture(), snapshotDigest: "a".repeat(64) }),

  }
  const apply = h.apply
  const install = createSourceInstaller({
    ...native, userDataPath: h.userData, sources: h.sources, activateMcp: apply, reloadSkills: unexpected,
    catalogInstall: (id, request) => installCatalogFromSource(id, request, {
      admission: native, catalogInstall: input => installCatalog(input, native),
    }),
  })
  try {
    for (const directory of [h.slot.projectDirectory, h.other]) {
      mkdirSync(join(directory, ".codepuppy"))
      writeFileSync(join(directory, ".codepuppy", "codepuppy.jsonc"), "// existing project config\n" + JSON.stringify({ mcp: {} }, null, 2) + "\n")
    }
    const before = [userProjectSnapshot(h.slot.projectDirectory), userProjectSnapshot(h.other)]
    expect(await install({ requestId: "native_catalog_scope", source: { kind: "catalog", catalogId: entry.id }, effect: { kind: "project", directory: h.slot.projectDirectory }, via: "chat" })).toMatchObject({ ok: true, packageId: entry.id, source: { kind: "catalog" } })
    await until(() => h.rpc("tools"), (items) => items.includes("browser_close"))
    expect(await h.rpc("tools", h.other)).not.toContain("browser_close")
    expect((await h.rpc("close", undefined, h.session.id)).content.some((part) => part.type === "text" && part.text.length > 0)).toBe(true)
    const state = readPackageLedgerStateV1(h.root)
    expect(state.ok && state.packageGraphs.find((graph) => graph.packageId === entry.id)?.effect).toMatchObject({ kind: "project", projectPath: h.slot.projectDirectory })
    expect(state.ok && state.records.find((record) => record.id === entry.id)).toMatchObject({ scope: { kind: "project", projectPath: h.slot.projectDirectory }, desiredState: "enabled" })
    expect(await setPackageStateV1({ packageId: entry.id, state: "disabled", projectDir: h.slot.projectDirectory }, native)).toMatchObject({ ok: true })
    await apply(entry.id)
    await until(() => h.rpc("tools"), (items) => !items.includes("browser_close"))
    expect(await setPackageStateV1({ packageId: entry.id, state: "enabled", projectDir: h.slot.projectDirectory }, native)).toMatchObject({ ok: true })
    await apply(entry.id)
    await until(() => h.rpc("tools"), (items) => items.includes("browser_close"))
    expect(await h.rpc("tools", h.other)).not.toContain("browser_close")
    expect([userProjectSnapshot(h.slot.projectDirectory), userProjectSnapshot(h.other)]).toEqual(before)
  } finally { await h.close(); (await import("node:fs")).rmSync(sockets, { recursive: true, force: true }); delete process.env.PWTEST_SOCKETS_DIR }
}, 180000)
