import { catalogFixture, catalogWithPackages, producerArchive } from "../../test-fixtures/catalog-v2/fixture"
import { pluginHostName } from "./packages-store/names"
import { seedInstalledPackage } from "../../test-component/package-store-fixture"
import { validPackageInstallMetadata } from "../../../ext/host/shared/package-install-metadata"
import { decodePluginPackageV2 } from "@codepuppy/kernel"
import { readPackageLedgerStateV1 } from "./packages-store/queries"
import { pluginSourceIdentity } from "./plugin-sources"
import { initializePackagesStore, closePackagesStore } from "./packages-store/service"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { packageMcpDefinition } from "../../../ext/host/shared/plugin-mcp-config"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { configureMainEngineStorage, publishTestBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { pluginDataDirectory } from "../../../ext/host/shared/installed-plugin-settings"
import { sha256Hex } from "./ext-manifest-v2"
import { expect, spyOn, test } from "bun:test"
import { linkSync, cpSync, lstatSync, mkdirSync, mkdtempSync, readlinkSync, realpathSync, renameSync, rmSync, writeFileSync, statSync, symlinkSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { basename, join } from "node:path"
import { captureFixture, captureWholeFixture, captureStandardFixture, fixtureRoot } from "../../../ext/test-fixtures/plugin-helper/fixture"
import { convertPluginTree } from "@codepuppy/kernel"
import { setPackageStateV1 } from "./ext-install-planner"
import { validateServer, readMcpLeafStrict } from "./ext-config"
import { installCustomMcp } from "./packages-store/custom"
import { installedPackages } from "./packages-store/queries"
import { packagesStore } from "./packages-store/service"
import { packageEngineDocument } from "./packages-store/projections"
import { createPluginSources } from "./plugin-sources"
import { locateCommandSource } from "./plugin-command-source"
import { locatedFiles } from "./plugin-command-fence"
import { fixtureFetch } from "../../test-fixtures/source-fetch"
import { existsSync, readFileSync, readdirSync } from "node:fs"
import { parse } from "jsonc-parser"
import { credentialsPublished } from "../../../ext/host/main/sidecar-credentials"

function persistedMcp(root: string, name: string) {
  const pkg = readRuntimeSnapshot(root)?.packages.find(pkg => pkg.entries.some(item => item.hostName === name))
  const entry = pkg?.entries.find(item => item.hostName === name)?.entry
  return pkg && entry?.kind === "mcp" ? packageMcpDefinition(join(root, "../.."), pkg, entry, name, root) : undefined
}

async function installerHarness(run: (h: Awaited<ReturnType<typeof sourceHarness>>) => Promise<void>) {
  const temporary = mkdtempSync(join(tmpdir(), "helper-a2-entry-"))
  const previous = process.env.CODEPUPPY_GLOBAL_DIR
  process.env.CODEPUPPY_GLOBAL_DIR = layoutPaths(temporary).engine
  configureMainEngineStorage(temporary,join(temporary,"state/engine/engine-global"))
  publishTestBootstrap({ globalRoot: layoutPaths(temporary).engine, userData: temporary, registryChannel: "dev", runtimeSnapshot: layoutPaths(temporary).runtimeSnapshot })
  initializePackagesStore(temporary, join(temporary, "data"), () => {})
  try { await run(await sourceHarness(temporary)) } finally {
    const store = (await import("./packages-store/service")).packagesStore()
    await store.mutate("uninstall", async () => {}, db => { db.prepare("DELETE FROM packages").run(); return { value: undefined, afterCommit: [{ kind: "gc" }] } })
    await closePackagesStore()
    unpublishTestBootstrap()
    if (previous === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
    else process.env.CODEPUPPY_GLOBAL_DIR = previous
    rmSync(temporary, { recursive: true, force: true })
  }
}
async function sourceHarness(temporary: string) {
  configureMainEngineStorage(temporary, join(temporary,"state/engine/engine-global"))
  const { createSourceInstaller } = await import("./install-from-source")
  const fetched: string[] = []
  const sources = createPluginSources({ locateCommand: locateCommandSource, locatedFiles, catalog: async () => [], fetch: (url) => { fetched.push(String(url)); return fixtureFetch(url) } })
  const root = layoutPaths(temporary).engine
  const activation: string[] = []
  const reloads: string[] = []
  /** The scope each content reload was requested for (DESIGN-v033-core-reliability §4.4: the package's own scope). */
  const reloadScopes: unknown[] = []
  const install = createSourceInstaller({ sources, userDataPath: temporary,
    catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog entries in this controlled search" }),
    activateMcp: async (id) => { activation.push(id) }, reloadSkills: (...args: unknown[]) => { reloads.push(args[0] as string); reloadScopes.push(args[1]) },
  })
  const candidate = async (query: string, source = "claude-marketplace") => (await sources.searchSources(query)).candidates.find((row) => row.source === source)!.id
  const request = (candidateId: string, requestId = "request_a2_01") => ({ requestId, source: { kind: "candidate" as const, candidateId }, effect: { kind: "all-projects" as const }, via: "chat" as const })
  const installAndApply = async (request: Parameters<typeof install>[0]) => {
    const result = await install(request)
    await new Promise<void>(resolve => setImmediate(resolve))
    return result
  }
  return { install: installAndApply, installContent: install, sources, root, temporary, activation, reloads, reloadScopes, candidate, request, fetched }
}

test("whole plugin skills retain sibling directories and root resources", () => installerHarness(async h => {
  const capture = await captureWholeFixture("plugin-dev", path => path.endsWith("/SKILL.md") || path === ".claude-plugin/plugin.json" || path === "README.md" || path === "skills/hook-development/scripts/hook-linter.sh")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const outcome = await h.install(h.request("real_plugin_dev"))
  expect(outcome.ok && outcome.installed.filter(entry => entry.kind === "skill")).toHaveLength(7)
  expect(outcome.ok && outcome.notRunning.filter(entry => entry.reason === "needs-plugin-files")).toEqual([])
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  const graph = state.packageGraphs[0]!
  expect(graph.root.kind).toBe("bundle")
  const resource = (graph as typeof graph & { pluginTree: { storeKey: string } }).pluginTree
  const live = installedPackages()[0]!.root
  expect(readFileSync(join(live, "README.md"))).toEqual(Buffer.from(await capture.readFile("README.md")))
  expect(readFileSync(join(live, "skills/skill-development/../hook-development/SKILL.md"), "utf8")).toBe(new TextDecoder().decode(await capture.readFile("skills/hook-development/SKILL.md")))
}))

test("plugin-dev installs commands and agents from the same live bundle", () => installerHarness(async h => {
  const capture = await captureStandardFixture("claude:plugin-dev")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const outcome = await h.install(h.request("real_plugin_dev_invocation"))
  expect(outcome.ok).toBe(true)
  if (!outcome.ok) throw new Error(outcome.detail)
  expect(outcome.installed.filter(entry => entry.kind === "command")).toHaveLength(1)
  expect(outcome.installed.filter(entry => entry.kind === "agent")).toHaveLength(3)
  expect(outcome.notRunning.filter(entry => entry.kind === "command" || entry.kind === "agent")).toEqual([])
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw new Error(state.reason)
  const graph = state.packageGraphs.find(graph => graph.packageId === outcome.packageId)!
  const live = installedPackages().find(pkg => pkg.manifest.id === graph.packageId)!.root
  for (const entry of converted.package.entries.filter(entry => entry.kind === "command" || entry.kind === "agent")) {
    expect(readFileSync(join(live, entry.sourcePath), "utf8")).toBe(new TextDecoder().decode(await capture.readFile(entry.sourcePath)))
    expect(graph.declarations).toContainEqual(expect.objectContaining({ kind: entry.kind, sourceName: entry.sourceName }))
  }
  const keys = () => readRuntimeSnapshot(h.root)!.packages.flatMap(pkg => pkg.entries.filter(item => item.enabled).map(item => item.entry.kind + "--" + item.hostName))
  expect(keys().filter(key => key.startsWith("command--") || key.startsWith("agent--"))).toHaveLength(4)
  expect((await setPackageStateV1({ packageId: outcome.packageId, state: "disabled" }, { globalRoot: () => h.root, advisoryGate: () => ({ allowed: true }), resolvePackage: async () => { throw Error("direct source") } })).ok).toBe(true)
  expect(keys().filter(key => key.startsWith("command--") || key.startsWith("agent--"))).toEqual([])
}))

test("whole plugin remotion enables real cross-skill references", () => installerHarness(async h => {
  const capture = await captureWholeFixture("remotion", path => path === ".codex-plugin/plugin.json" || ["remotion-create", "remotion-best-practices"].some(name => path === "skills/" + name + "/SKILL.md"))
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const outcome = await h.install(h.request("real_remotion"))
  expect(outcome.ok && outcome.installed.map(entry => entry.sourceName).sort()).toEqual(["remotion-best-practices", "remotion-create"])
  expect(outcome.ok && outcome.notRunning).toEqual([])
}))

test("whole plugin removal deletes its owned tree without treating member skills as flat installs", () => installerHarness(async h => {
  const { uninstallPackageV1 } = await import("./ext-package-uninstall")
  const capture = await captureWholeFixture("superpowers", path => path === ".claude-plugin/plugin.json" || path === "skills/using-superpowers/SKILL.md")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const installed = await h.install(h.request("real_owned_tree", "whole_remove"))
  if (!installed.ok) throw Error(installed.detail)
  const before = readPackageLedgerStateV1(h.root)
  if (!before.ok) throw Error(before.reason)
  const graph = before.packageGraphs[0]!
  const store = installedPackages().find(pkg => pkg.manifest.id === graph.packageId)!.root
  const data = pluginDataDirectory(join(h.temporary, "data"), installed.packageId)
  expect(statSync(data).mode & 0o777).toBe(0o700)
  writeFileSync(join(data, "state"), "persistent")
  const neighbor = pluginDataDirectory(join(h.temporary, "data"), "claude:neighbor-package")
  await seedInstalledPackage({ id: "claude:neighbor-package", kind: "agent", name: "neighbor", origin: "imported" }, h.temporary)
  writeFileSync(join(neighbor, "state"), "neighbor")
  const outside = join(h.temporary, "outside")
  mkdirSync(outside)
  writeFileSync(join(outside, "retained"), "unrelated")
  symlinkSync(outside, join(data, "link"))
  expect((await setPackageStateV1({ packageId: installed.packageId, state: "disabled" }, { globalRoot: () => h.root, environment: () => "dev", advisoryGate: () => ({ allowed: true }), resolvePackage: async () => { throw Error("not catalog") } })).ok).toBe(true)
  expect(readFileSync(join(data, "state"), "utf8")).toBe("persistent")
  const flat = join(h.temporary, "personal-skills/using-superpowers/SKILL.md")
  mkdirSync(join(h.temporary, "personal-skills/using-superpowers"), { recursive: true })
  const bytes = Buffer.from(await capture.readFile("skills/using-superpowers/SKILL.md"))
  writeFileSync(flat, bytes)
  const unused = () => { throw Error("No independent component files may be removed") }
  expect((await uninstallPackageV1(installed.packageId, { scope: "global" }))).toMatchObject({ ok: true })
  expect(existsSync(store)).toBe(false)
  expect(existsSync(data)).toBe(false)
  expect(readFileSync(join(neighbor, "state"), "utf8")).toBe("neighbor")
  expect(readFileSync(join(outside, "retained"), "utf8")).toBe("unrelated")
  expect(readFileSync(flat)).toEqual(bytes)
  const after = readPackageLedgerStateV1(h.root)
  expect(after.ok && after.records.map(record => record.kind).sort()).toEqual(["agent", "bundle"])
  expect(after.ok && after.packageGraphs.map(graph => graph.packageId)).toEqual(["claude:neighbor-package"])
}))

test("A2 marketplace context7 commits one real enabled package and durable declarations", () => installerHarness(async (h) => {
  const input = h.request(await h.candidate("context7"))
  const outcome = await h.install(input)
  expect(outcome).toMatchObject({ ok: true, packageId: "claude:context7", source: { kind: "marketplace", ecosystem: "claude" }, installed: [{ kind: "mcp", hostName: "context7-de6dee1ccd", sourceName: "context7" }] })
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.records.map((record) => record.desiredState)).toEqual(["enabled", "enabled"])
  expect(state.ok && state.packageGraphs[0]?.declarations?.[0]?.mcp).toMatchObject({ type: "remote", url: "https://mcp.context7.com/mcp?client=claude-code-plugin" })
  expect(readMcpLeafStrict("context7-de6dee1ccd")).toMatchObject({ ok: true, value: { url: "https://mcp.context7.com/mcp?client=claude-code-plugin" } })
  expect(h.activation).toEqual(["claude:context7"])
  // DESIGN-v033-plugins-preview-office §4.7:来源安装记下自己的安装渠道。
  expect(installedPackages().find((pkg) => pkg.manifest.id === "claude:context7")!.metadata.installChannel).toEqual({ kind: "source", source: outcome.ok ? outcome.source : { kind: "created" } })
  // Ruling on AC-14 ("沿既有 reload 发布"): a source tree reloads only when it carries skills, commands or agents; this MCP-only package activates without one.
  expect(h.reloads).toEqual([])
  expect(await h.install(input)).toEqual(outcome)
  expect(await h.install(h.request(input.source.candidateId, "request_a2_02"))).toMatchObject({ ok: true, packageId: "claude:context7", alreadyInstalled: true })
  const after = readPackageLedgerStateV1(h.root)
  expect(after.ok && after.packageGraphs).toHaveLength(1)
}))

test("E3 main rechecks project identity after source capture before committing", () => installerHarness(async (h) => {
  const { mkdirSync, symlinkSync, unlinkSync } = await import("node:fs")
  const first = join(h.temporary, "first")
  const second = join(h.temporary, "second")
  const alias = join(h.temporary, "alias")
  mkdirSync(first)
  mkdirSync(second)
  symlinkSync(first, alias)
  const candidate = await h.candidate("frontend-design")
  const convert = h.sources.convertCandidate
  h.sources.convertCandidate = async (id) => {
    const result = await convert(id)
    unlinkSync(alias)
    symlinkSync(second, alias)
    return result
  }
  expect(await h.install({ ...h.request(candidate), effect: { kind: "project", directory: alias } })).toMatchObject({ ok: false })
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs).toEqual([])
}))

test("E2 project-only MCP is absent globally through install and scoped package toggles", () => installerHarness(async h => {

  const project = join(h.temporary, "project")
  mkdirSync(project)
  writeFileSync(join(project, "existing.json"), "project bytes")
  const alias = join(h.temporary, "alias")
  symlinkSync(project, alias)
  const result = await h.install({ ...h.request(await h.candidate("context7")), effect: { kind: "project", directory: alias } })
  if (!result.ok) throw Error(result.detail)
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.records.every(record => record.scope.kind === "project" && record.scope.projectPath === realpathSync(project))).toBe(true)
  for (const enabled of [false, true]) {
    expect(await setPackageStateV1({ packageId: result.packageId, projectDir: project, state: enabled ? "enabled" : "disabled" }, { advisoryGate: () => ({ allowed: true }) })).toMatchObject({ ok: true })
    expect(packageEngineDocument(h.temporary, "global").mcp).toBeUndefined()
    const pkg = readRuntimeSnapshot(h.root)!.packages[0]!
    expect(pkg.scope).toMatchObject({ projectPath: realpathSync(project) })
    expect(pkg.entries.find(item => item.entry.kind === "mcp")!.enabled).toBe(enabled)
  }
  expect(readFileSync(join(project, "existing.json"), "utf8")).toBe("project bytes")
  expect(existsSync(join(h.root, "skills-enabled.json"))).toBe(false)

}))

test("E3 remote definition publication retains its project-only scope", () => installerHarness(async h => {

  const project = join(h.temporary, "project")
  mkdirSync(project)
  expect(await h.install({ ...h.request(await h.candidate("context7")), effect: { kind: "project", directory: project } })).toMatchObject({ ok: true })
  expect(readMcpLeafStrict("context7-de6dee1ccd")).toEqual({ ok: true, value: undefined })
  // DESIGN-v033-core-reliability §4.5 / R29(#1919):项目文件里的托管包 MCP 只有中和形态,连接只由托管收敛打开。
  expect(readMcpLeafStrict("context7-de6dee1ccd", join(project, ".codepuppy/codepuppy.jsonc"))).toMatchObject({ ok: true, value: { type: "remote", url: "http://127.0.0.1:1/codepuppy-mcp-disabled", disabled: true } })
  expect(packageEngineDocument(h.temporary, "global").mcp).toBeUndefined()

}))

test("E2 project-only skill uses canonical content and scoped snapshot discovery", () => installerHarness(async h => {

  const project = join(h.temporary, "project")
  mkdirSync(project)
  expect(await h.install({ ...h.request(await h.candidate("frontend-design")), effect: { kind: "project", directory: project } })).toMatchObject({ ok: true })
  const snapshot = readRuntimeSnapshot(h.root)!
  expect(snapshot.enabledSkillDirs).toHaveLength(1)
  expect(snapshot.enabledSkillDirs[0]!.scope).toEqual({ scopeKey: installedPackages()[0]!.scopeKey })
  expect(snapshot.packages[0]!.scope).toMatchObject({ projectPath: realpathSync(project) })
  expect(packageEngineDocument(h.temporary, "global").skills).toBeUndefined()
  expect(existsSync(join(project, ".codepuppy"))).toBe(false)

}))

test("E2 unresolved project identity cannot silently install for all projects", () => installerHarness(async (h) => {
  const outcome = await h.install({ ...h.request(await h.candidate("context7")), effect: { kind: "project", directory: join(h.temporary, "absent") } })
  expect(outcome.ok).toBe(false)
  expect(existsSync(join(h.root, "installs.json"))).toBe(false)
  expect(h.activation).toEqual([])
}))

test("E2 startup recovery cannot globally project a project-only MCP", () => installerHarness(async h => {

  const project = join(h.temporary, "project")
  mkdirSync(project)
  expect(await h.install({ ...h.request(await h.candidate("context7")), effect: { kind: "project", directory: project } })).toMatchObject({ ok: true })
  packagesStore().recover()
  expect(packageEngineDocument(h.temporary, "global").mcp).toBeUndefined()
  expect(readRuntimeSnapshot(h.root)!.packages[0]!.scope).toMatchObject({ projectPath: realpathSync(project) })

}))

test("A2 source skills preserve an existing managed skill and their immutable source bytes", () => installerHarness(async h => {

  await seedInstalledPackage({ id: "user:frontend-design", kind: "skill", name: "frontend-design", origin: "created" }, h.temporary)
  const original = installedPackages()[0]!.root
  const before = readFileSync(join(original, "skills/frontend-design/SKILL.md"))
  const result = await h.install(h.request(await h.candidate("frontend-design")))
  if (!result.ok) throw Error(result.detail)
  expect(result.installed[0]!.hostName).toMatch(/^frontend-design-[a-f0-9]{10}$/)
  expect(readFileSync(join(original, "skills/frontend-design/SKILL.md"))).toEqual(before)
  const installed = installedPackages().find(pkg => pkg.manifest.id === result.packageId)!
  expect(readFileSync(join(installed.root, "skills/frontend-design/SKILL.md"), "utf8")).toContain("name: frontend-design")

}))

test("runtime-only installation requires consent without writing the ledger", () => installerHarness(async (h) => {
  // npm/provenance.json:4 pins this package; the recorded search contains other packages too.
  const selected = (await h.sources.searchSources("skills")).candidates.find((row) => row.source === "opencode-npm" && row.name === "opencode-skills-hub")
  expect(selected).toBeDefined()
  const id = selected!.id
  // #1994 R1 #7:批量导入的预检与安装同一份准入判定 —— 不用装就知道要授权框。
  const { capturedPluginAdmission } = await import("./install-from-source")
  const converted = await h.sources.convertCandidate(id)
  if (!converted.ok) throw Error(converted.code)
  expect(capturedPluginAdmission(h.temporary, converted, "global").verdict).toBe("consent-required")
  const outcome = await h.install(h.request(id))
  expect(outcome).toMatchObject({ ok: false, code: "consent-required" })
  expect(existsSync(join(h.root, "installs.json"))).toBe(false)
  expect(h.activation).toEqual([])
  const skills = await h.sources.convertCandidate(await h.candidate("context7"))
  if (!skills.ok) throw Error(skills.code)
  expect(capturedPluginAdmission(h.temporary, skills, "global").verdict).toBe("ok")
}))

// I-15(alpha-code#1726 审查):取得的来源字节不陪应用跑到退出 —— 一次安装结束(成功或失败)就放掉;
// 同一候选再装时重新取源。去掉释放 ⇒ 第二次安装命中旧缓存、下载计数不涨,当场红。
test("I-15 finished installs release sources while unconfirmed runtime candidates retain their capture", () => installerHarness(async (h) => {
  const archives = () => h.fetched.filter((url) => url.startsWith("https://codeload.github.com/")).length
  const id = await h.candidate("context7")
  expect(await h.install(h.request(id))).toMatchObject({ ok: true, packageId: "claude:context7" })
  expect(archives()).toBe(1)
  expect(await h.install(h.request(id, "request_a2_02"))).toMatchObject({ ok: true, packageId: "claude:context7", alreadyInstalled: true })
  expect(archives()).toBe(2)
  const npm = (await h.sources.searchSources("skills")).candidates.find((row) => row.source === "opencode-npm" && row.name === "opencode-skills-hub")!.id
  const tarballs = () => h.fetched.filter((url) => url.startsWith("https://registry.npmjs.org/") && url.endsWith(".tgz")).length
  expect(await h.install(h.request(npm, "request_a2_03"))).toMatchObject({ ok: false, code: "consent-required" })
  expect(tarballs()).toBe(1)
  expect(await h.install(h.request(npm, "request_a2_04"))).toMatchObject({ ok: false, code: "consent-required" })
  expect(tarballs()).toBe(1)
}))

test("A2 unknown candidate and conflicting request ID do not create a second package", () => installerHarness(async (h) => {
  expect(await h.install(h.request("not-issued"))).toMatchObject({ ok: false, code: "unknown-id" })
  expect(await h.install(h.request(await h.candidate("context7")))).toMatchObject({ ok: false, code: "unknown-id" })
  expect(existsSync(join(h.root, "installs.json"))).toBe(false)
}))

test("A2 remote MCP retains timeout and OAuth policy through the ledger snapshot", () => installerHarness(async h => {

  const capture = await captureFixture("external_plugins/context7")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  converted.package.entries = converted.package.entries.map(entry => entry.kind === "mcp" ? { ...entry, timeoutMs: 7890, oauth: false } : entry)
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const result = await h.install(h.request("remote-policy"))
  if (!result.ok) throw Error(result.detail)
  expect(readMcpLeafStrict(result.installed[0]!.hostName)).toMatchObject({ ok: true, value: { type: "remote", timeout: 7890, oauth: false } })

}))

test("A2 source MCP installation keeps credential values outside public state", () => installerHarness(async h => {

  const capture = await captureFixture("external_plugins/github")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  const need = converted.package.secrets[0]!
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, privateCredentials: new Map([[need.id, new TextEncoder().encode("fixture-not-a-real-token")]]), capture, runtimeIdentity: undefined })
  const result = await h.install(h.request("secret-projection"))
  if (!result.ok) throw Error(result.detail)
  const snapshot = readFileSync(layoutPaths(h.temporary).runtimeSnapshot, "utf8")
  expect(snapshot).not.toContain("fixture-not-a-real-token")
  expect(snapshot).toContain("{file:")
  const rows = packagesStore().read(db => db.prepare("SELECT credential_path FROM package_secrets").all())
  expect(rows).toHaveLength(1)
  expect(String(rows[0]!.credential_path)).toContain("/credentials/mcp/" + result.installed[0]!.hostName + "/")
  expect(readFileSync(String(rows[0]!.credential_path), "utf8")).toBe("fixture-not-a-real-token")

}))

// #2000 C9 (owner 2026-12-09): a registry candidate — here the real record of a local stdio connector with a cloud key — installs
// like a catalog package that needs a key: the key is a prerequisite the 「连接 X」 box asks for (never a value in the definition),
// main reads it back as not saved yet (what the assistant is told and the hub shows as 待配置), and its own `--stdio` argument is
// on the installed launch.
test("#2000 C9 a registry stdio connector that needs a key installs and waits for that key like a catalog package", () => installerHarness(async h => {
  const version = "https://registry.modelcontextprotocol.io/v0.1/servers/io.github.GLips%2FFigma-Context-MCP/versions/0.13.2"
  const record = readFileSync(join(fixtureRoot, "registry/figma-context-registry-version.json"))
  const sources = createPluginSources({ catalog: async () => [], fetch: async (url) => (String(url) === version ? new Response(record) : fixtureFetch(url)) })
  const { createSourceInstaller } = await import("./install-from-source")
  const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
  // The card the assistant's install asks with is drawn first, as in the app.
  expect(await sources.installSubjectFor("mcp-registry:io.github.GLips/Figma-Context-MCP@0.13.2")).toMatchObject({ ok: true, subject: { needs: ["key"] } })
  const result = await install(h.request("mcp-registry:io.github.GLips/Figma-Context-MCP@0.13.2", "request_c9_figma"))
  if (!result.ok) throw Error(result.detail)
  const hostName = result.installed[0]!.hostName
  const { readPackageAuthorizationV1 } = await import("./package-admission")
  const authorization = await readPackageAuthorizationV1(result.packageId, { root: () => h.root } as never)
  expect(authorization.ok && authorization.items).toMatchObject([{ kind: "secret", label: "FIGMA_API_KEY", serviceName: hostName, saved: false }])
  const pkg = readRuntimeSnapshot(h.root)!.packages.find((item) => item.entries.some((entry) => entry.hostName === hostName))!
  const entry = pkg.entries.find((item) => item.hostName === hostName)!.entry
  expect(entry.kind === "mcp" && entry.transport === "stdio" && entry.command).toEqual([["npx"], ["-y"], ["figma-developer-mcp@0.13.2"], ["--stdio"]])
  // The installed definition holds a reference to the key the box saves, never a value.
  expect(persistedMcp(h.root, hostName)).toMatchObject({ environment: { FIGMA_API_KEY: expect.stringMatching(/^\{secret:need_[a-f0-9]+\}$/) } })
}))

test("A2 invalid canonical source declarations are rejected before ledger writes", () => installerHarness(async h => {

  const capture = await captureFixture("external_plugins/context7")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, package: { ...converted.package, extra: "invalid" } as typeof converted.package, capture, runtimeIdentity: undefined })
  expect(await h.install(h.request("invalid-canonical-package"))).toMatchObject({ ok: false, code: "transaction-failed" })
  expect(installedPackages()).toEqual([])
  expect(packagesStore().read(db => db.prepare("SELECT count(*) AS n FROM tx_log").get()!.n)).toBe(0)
  expect(validPackageInstallMetadata({ secrets: { token: "not-public" } })).toBe(false)

}))

test("A2 source package state changes publish discovery without editing user config", () => installerHarness(async h => {

  const original = "{\n  // User configuration\n  \"theme\": \"system\"\n}\n".replaceAll("\\\"", "\"")
  writeFileSync(layoutPaths(h.temporary).config, original)
  const result = await h.install(h.request(await h.candidate("frontend-design")))
  if (!result.ok) throw Error(result.detail)
  for (const state of ["disabled", "enabled"] as const) {
    expect(await setPackageStateV1({ packageId: result.packageId, state }, { advisoryGate: () => ({ allowed: true }) })).toMatchObject({ ok: true })
    expect(readRuntimeSnapshot(h.root)!.enabledSkillDirs.length).toBe(state === "enabled" ? 1 : 0)
    expect(readFileSync(layoutPaths(h.temporary).config, "utf8")).toBe(original)
  }

}))

for (const sample of [
  { query: "figma", source: "codex-marketplace", name: "figma", expected: { kind: "marketplace", ecosystem: "codex" } },
  { query: "io.github.github/github-mcp-server", source: "mcp-registry", name: "io.github.github/github-mcp-server", expected: { kind: "mcp-registry", serverName: "io.github.github/github-mcp-server", version: "2.1.0" } },
]) test("A2 shared entry installs pinned " + sample.source + " definitions and retains diagnostics", () => installerHarness(async (h) => {
  const row = (await h.sources.searchSources(sample.query)).candidates.find((row) => row.source === sample.source && row.name === sample.name)
  expect(row).toBeDefined()
  const outcome = await h.install(h.request(row!.id))
  expect(outcome).toMatchObject({ ok: true, source: sample.expected })
  if (!outcome.ok) throw Error(outcome.detail)
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.records.every((record) => record.desiredState === "enabled")).toBe(true)
  expect(state.ok && state.packageGraphs[0]?.source).toMatchObject(sample.expected)
  if (sample.source === "codex-marketplace") expect(outcome.notRunning).toContainEqual(expect.objectContaining({ kind: "app", reason: "unresolved-app-id" }))
  const { createPackageDeclarationResolver } = await import("./package-declarations")
  expect(await createPackageDeclarationResolver({ root: () => h.root, catalog: async () => { throw Error("non-catalog must not load catalog") } })(outcome.packageId)).toMatchObject({ ok: true, origin: "installed", declarations: state.ok && state.packageGraphs[0]?.declarations })
}))

test("A2 same pinned source with changed real bytes updates its package instead of duplicating", () => installerHarness(async (h) => {
  const id = await h.candidate("context7")
  const first = await h.install(h.request(id))
  expect(first).toMatchObject({ ok: true, packageId: "claude:context7" })
  const before = readPackageLedgerStateV1(h.root)
  const captured = await captureFixture("external_plugins/context7")
  const original = new TextDecoder().decode(await captured.readFile(".mcp.json"))
  const updatedCapture = await captureFixture("external_plugins/context7", { ".mcp.json": original.replace("client=claude-code-plugin", "client=updated-definition") })
  const updated = await convertPluginTree(updatedCapture, pluginSourceIdentity(updatedCapture.source))
  const { pluginRuntimeIdentity } = await import("./plugin-sources")
  h.sources.convertCandidate = async () => ({ ok: true, ...updated, capture: updatedCapture, runtimeIdentity: pluginRuntimeIdentity(updated.package) })
  expect(await h.install(h.request(id, "request_update_02"))).toMatchObject({ ok: true, packageId: "claude:context7" })
  const after = readPackageLedgerStateV1(h.root)
  expect(after.ok && after.packageGraphs).toHaveLength(1)
  expect(after.ok && before.ok && after.packageGraphs[0]!.installedGraphDigest).not.toBe(before.ok && before.packageGraphs[0]!.installedGraphDigest)
  expect(readMcpLeafStrict("context7-de6dee1ccd")).toMatchObject({ ok: true, value: { url: "https://mcp.context7.com/mcp?client=updated-definition" } })
  expect(after.ok && after.records.map((record) => record.desiredState)).toEqual(["enabled", "enabled"])
}))

// I-05: the import drawer's standalone Claude commands and agents are packages with no skill; they reach the engine on the hot path too.
test("I-05 imported Claude commands and agents install from the drawer's captures and are listed for the engine without a reload", () => installerHarness(async (h) => {
  const { detectExternalSources } = await import("./ecosystem-import")
  const home = join(h.temporary, "home")
  mkdirSync(join(home, ".claude", "commands", "frontend"), { recursive: true })
  mkdirSync(join(home, ".claude", "agents"), { recursive: true })
  writeFileSync(join(home, ".claude", "commands", "frontend", "component.md"), "---\ndescription: Make a component\n---\nMake a component.\n")
  writeFileSync(join(home, ".claude", "agents", "writer.md"), "---\nname: writer\ndescription: Writes docs\n---\nWrite.\n")
  const installed: unknown[] = []
  for (const [index, draft] of detectExternalSources(home, "claude").entries()) {
    if (!("capture" in draft.origin)) throw Error("expected a captured source")
    const prepared = await h.sources.prepareCapture(draft.origin.capture)
    if (prepared.kind !== "package") throw Error("expected one package")
    const result = await h.install(h.request(prepared.candidateId, "request_i05_markdown_" + index))
    if (!result.ok) throw Error(result.detail)
    installed.push(...result.installed.map((item) => item.kind + ":" + item.sourceName))
  }
  expect(installed).toEqual(["command:frontend/component", "agent:writer"])
  const snapshot = readRuntimeSnapshot(layoutPaths(h.temporary).engine)
  expect(snapshot?.packages.flatMap((pkg) => pkg.entries.flatMap((item) => item.hostName && (item.entry.kind === "command" || item.entry.kind === "agent") ? [item.entry.kind] : [])).sort()).toEqual(["agent", "command"])
  expect(h.reloads).toEqual([])
}))

function ownDraft(searchId: string, name = "own-report") {
  return { searchId, name, description: "My report format", files: [{ path: "skills/report/SKILL.md", text: "---\nname: report\ndescription: My report format\n---\nApply my report format.\n" }] }
}

test("D3 completed real source search admits an own package despite unrelated candidates", () => installerHarness(async (h) => {
  const search = await h.sources.searchSources("frontend-design")
  expect(search.sources.every((source) => source.status === "ok")).toBe(true)
  expect(search.candidates.length).toBeGreaterThan(0)
  const result = await h.install({ ...h.request("unused"), source: { kind: "created", draft: ownDraft(search.searchId) } })
  expect(result).toMatchObject({ ok: true, packageId: "mine:own-report", source: { kind: "created" } })
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.records.every((record) => record.origin === "created" && record.desiredState === "enabled")).toBe(true)
  expect(state.ok && state.packageGraphs).toHaveLength(1)
  // DESIGN-v033-core-reliability §4.4: a newly installed skill reaches the engine through the hot skill paths; nothing reloads.
  expect(h.reloads).toEqual([])
  const second = await h.install({ ...h.request("unused", "create_second"), source: { kind: "created", draft: ownDraft(search.searchId, "another-report") } })
  expect(second).toMatchObject({ ok: true, packageId: "mine:another-report" })
  const after = readPackageLedgerStateV1(h.root)
  expect(after.ok && after.packageGraphs).toHaveLength(2)
}))

// Ruling minor (0.3.6 window): the package name is an ASCII slug of the plugin's name, so a Chinese name became "Blender-----"
// in the hub and in hub_create's answer. The user's own plugin keeps the name it was given wherever it is shown.
test("an own plugin keeps the name it was given in the hub and in the install answer", () => installerHarness(async (h) => {
  const search = await h.sources.searchSources("frontend-design")
  const result = await h.install({ ...h.request("unused", "create_named"), source: { kind: "created", draft: ownDraft(search.searchId, "Blender 助手") } })
  expect(result).toMatchObject({ ok: true, displayName: "Blender 助手" })
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs.map((graph) => graph.displayName)).toEqual(["Blender 助手"])
}))

test("D3 unknown, incomplete and failed search records deny creation without ledger or generation writes", () => installerHarness(async (h) => {
  const snapshot = (directory: string): unknown => readdirSync(directory, { withFileTypes: true }).sort((a,b) => a.name.localeCompare(b.name)).map(entry => entry.isDirectory() ? [entry.name, snapshot(join(directory, entry.name))] : [entry.name, sha256Hex(readFileSync(join(directory, entry.name)))])
  const before = snapshot(h.temporary)
  const search = await h.sources.searchSources("frontend-design")
  for (const [requestId, searchId] of [["create_unknown", "unknown"], ["create_missing", search.searchId], ["create_failed", search.searchId]]) {
    if (requestId === "create_missing") h.sources.searchedSources = () => search.sources.slice(1)
    if (requestId === "create_failed") h.sources.searchedSources = () => search.sources.map((source, index) => index ? source : { source: source.source, status: "failed", reason: "network", detail: "recorded source failure" })
    expect(await h.install({ ...h.request("unused", requestId), source: { kind: "created", draft: ownDraft(searchId) } })).toMatchObject({ ok: false, code: "not-searched" })
    expect(existsSync(join(h.root, "installs.json"))).toBe(false)
    expect(existsSync(join(h.root, "ext-store"))).toBe(false)
    expect(snapshot(h.temporary)).toEqual(before)
  }
}))

test("D3 a malformed draft does not write and project-only creation uses the same scope path", () => installerHarness(async (h) => {
  const { mkdirSync, readdirSync } = await import("node:fs")
  const search = await h.sources.searchSources("frontend-design")
  expect(await h.install({ ...h.request("unused", "create_bad"), source: { kind: "created", draft: { ...ownDraft(search.searchId), files: [{ path: "../escape", text: "x" }] } } })).toMatchObject({ ok: false, code: "invalid-draft" })
  expect(existsSync(join(h.root, "installs.json"))).toBe(false)
  const project = join(h.temporary, "created-project")
  mkdirSync(project)
  expect(await h.install({ ...h.request("unused", "create_scoped"), source: { kind: "created", draft: ownDraft(search.searchId) }, effect: { kind: "project", directory: project } })).toMatchObject({ ok: true, source: { kind: "created" } })
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs[0]?.effect).toMatchObject({ kind: "project" })
  expect(readdirSync(project)).toEqual([])
}))

test("BC2a real local package captures install through the entry without replacing another local package", () => installerHarness(async h => {
  const { mkdirSync, writeFileSync } = await import("node:fs")
  const { dirname } = await import("node:path")
  for (const [sample, name] of [["plugins/frontend-design", "frontend-design"], ["external_plugins/context7", "context7"]]) {
    const original = await captureFixture(sample!)
    const directory = join(h.temporary, name!)
    for (const node of original.nodes) {
      if (node.kind !== "file") continue
      mkdirSync(dirname(join(directory, node.path)), { recursive: true })
      writeFileSync(join(directory, node.path), await original.readFile(node.path))
    }
    const captured = await h.sources.captureFolder(directory)
    const prepared = await h.sources.prepareCapture(captured)
    expect(prepared.kind).toBe("package")
    if (prepared.kind !== "package") throw Error("expected single package")
    expect(JSON.stringify(prepared)).not.toContain(directory)
    expect(await h.install(h.request(prepared.candidateId, "bc2_local_" + name))).toMatchObject({ ok: true, packageId: "local:" + name, source: { kind: "local-folder", path: directory } })
    const file = original.nodes.find(node => node.kind === "file")!
    expect(await captured.readFile(file.path)).toEqual(await original.readFile(file.path))
  }
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs.map(graph => graph.packageId).sort()).toEqual(["local:context7", "local:frontend-design"])
  expect(state.ok && state.records.every(record => record.desiredState === "enabled")).toBe(true)
}))

test("BC2a pinned marketplace prepares opaque choices and only the selected real subtree installs", () => installerHarness(async h => {
  const { fixtureCommit } = await import("../../../ext/test-fixtures/plugin-helper/fixture")
  const captured = await h.sources.captureGit("https://github.com/anthropics/claude-plugins-official", "refs/heads/main")
  expect(captured.source.commit).toBe(fixtureCommit)
  const prepared = await h.sources.prepareCapture(captured)
  expect(prepared.kind).toBe("marketplace")
  if (prepared.kind !== "marketplace") throw Error("expected marketplace choices")
  const selected = prepared.entries.find(entry => entry.displayName === "context7")!
  expect(selected).toBeDefined()
  expect(prepared.entries.some(entry => entry.displayName === "playwright")).toBe(true)
  expect(readPackageLedgerStateV1(h.root)).toMatchObject({ ok: true, records: [] })
  const converted = await h.sources.convertCandidate(selected.id)
  expect(converted.ok && converted.capture.nodes.some(node => node.path.startsWith("external_plugins/"))).toBe(false)
  expect(await h.install(h.request(selected.id, "bc2_selected_context7"))).toMatchObject({ ok: true, packageId: "claude:context7" })
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs.map(graph => graph.packageId)).toEqual(["claude:context7"])
  expect(state.ok && state.records.map(record => record.name)).toEqual([state.ok && state.packageGraphs[0]!.root.name, "context7-de6dee1ccd"])
  expect(h.activation).toEqual(["claude:context7"])
  // Ruling on AC-14 ("沿既有 reload 发布"): a source tree reloads only when it carries skills, commands or agents; this MCP-only package activates without one.
  expect(h.reloads).toEqual([])
}))

test("a Git source persists its address, requested ref and resolved commit in the ledger", () => installerHarness(async h => {
  const { trees } = await Bun.file(join(fixtureRoot, "opencode/provenance.json")).json() as { trees: { repository: string; commit: string }[] }
  const tree = trees.find(item => item.repository.endsWith("/superpowers"))!
  const captured = await h.sources.captureGit(tree.repository, tree.commit, "skills/using-superpowers")
  const prepared = await h.sources.prepareCapture(captured)
  if (prepared.kind !== "package") throw Error("expected a single package")
  const result = await h.install(h.request(prepared.candidateId, "git_provenance"))
  if (!result.ok) throw Error(result.detail)
  // A pinned commit names no ref; the address and commit are the coordinates a later update check compares against.
  const expected = { kind: "git", repository: tree.repository, commit: tree.commit, path: "skills/using-superpowers" }
  expect(result.source).toEqual(expected)
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs[0]!.source).toEqual(expected)
}), 90_000)

test("BC2a captured local bytes remain usable after the original directory moves and source bytes stay unchanged", () => installerHarness(async h => {
  const { cpSync, renameSync } = await import("node:fs")
  const { fixtureRoot } = await import("../../../ext/test-fixtures/plugin-helper/fixture")
  const directory = join(h.temporary, "selected-source")
  cpSync(join(fixtureRoot, "plugins/frontend-design"), directory, { recursive: true })
  const captured = await h.sources.captureFolder(directory)
  const prepared = await h.sources.prepareCapture(captured)
  expect(prepared.kind).toBe("package")
  if (prepared.kind !== "package") throw Error("expected package")
  const moved = join(h.temporary, "source-moved")
  renameSync(directory, moved)
  expect(await h.install(h.request(prepared.candidateId, "bc2_moved_source"))).toMatchObject({ ok: true, packageId: "local:frontend-design" })
  for (const node of captured.nodes.filter(node => node.kind === "file"))
    expect(await Bun.file(join(moved, node.path)).bytes()).toEqual(await captured.readFile(node.path))
  expect(existsSync(directory)).toBe(false)
}))

test("R12 A4 identical content supports independent project and global installations", () => installerHarness(async h => {
  const a = join(h.temporary, "project-a"), b = join(h.temporary, "project-b")
  mkdirSync(a); mkdirSync(b)
  const id = await h.candidate("frontend-design")
  for (const [directory, requestId] of [[a, "scope_project_a"], [undefined, "scope_global"], [b, "scope_project_b"]] as const) {
    expect(await h.install({ ...h.request(id, requestId), effect: directory ? { kind: "project", directory } : { kind: "all-projects" } })).toMatchObject({ ok: true, packageId: "claude:frontend-design" })
  }
  expect(installedPackages()).toHaveLength(3)
  expect(new Set(installedPackages().map(pkg => pkg.root)).size).toBe(1)
  expect(installedPackages().map(pkg => pkg.scopeKey).filter(Boolean)).toHaveLength(2)
  expect(await h.install({ ...h.request(id, "scope_b_repeat"), effect: { kind: "project", directory: b } })).toMatchObject({ ok: true, alreadyInstalled: true })
  const { uninstallPackageV1 } = await import("./ext-package-uninstall")
  const root = installedPackages()[0]!.root
  expect(await uninstallPackageV1("claude:frontend-design", { scope: { project: a } })).toMatchObject({ ok: true })
  expect(installedPackages()).toHaveLength(2)
  expect(existsSync(root)).toBe(true)
  expect(readdirSync(a)).toEqual([]); expect(readdirSync(b)).toEqual([])
}))

test("R12 A5 command agent and connected package hooks retain whole package content", () => installerHarness(async h => {
  for (const [name, kinds] of [["explanatory-output-style", []], ["pr-review-toolkit", []]] as const) {
    const result = await h.install(h.request(await h.candidate(name), "r12_unsupported_" + name))
    expect(result).toMatchObject({ ok: true })
    if (!result.ok) throw Error("expected content installation")
    expect(result.notRunning.map(entry => entry.kind).sort()).toEqual([...kinds].sort())
    expect(result.notRunning.every(entry => entry.reason === "kind-not-supported-yet" && !!entry.sourceName)).toBe(true)
  }
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs).toHaveLength(2)
  expect(state.ok && state.records.filter(record => record.kind === "bundle")).toHaveLength(2)
  expect(state.ok && state.records.filter(record => record.kind === "command")).toHaveLength(1)
  expect(state.ok && state.records.filter(record => record.kind === "agent")).toHaveLength(6)
}))

test("R14 A6 an unresolved environment URL preserves installed content until runtime binding", () => installerHarness(async h => {
 const capture=await captureFixture("external_plugins/context7")
 const definition=JSON.parse(new TextDecoder().decode(await capture.readFile(".mcp.json")))
 const prepared=await h.sources.prepareCapture(await captureFixture("external_plugins/context7",{".mcp.json":JSON.stringify({...definition,mcpServers:{...definition.mcpServers,context7:{...definition.mcpServers.context7,url:"${WHOLE_URL}",oauth:false}}})}))
 if(prepared.kind!=="package")throw Error("expected a real package variant")
 const installed=await h.install(h.request(prepared.candidateId,"r14_remote_publish"))
 expect(installed).toMatchObject({ok:true})
 const state=readPackageLedgerStateV1(h.root)
 expect(state.ok&&state.packageGraphs).toHaveLength(1)
 if(!installed.ok)throw Error(installed.detail)
 expect(readMcpLeafStrict(installed.installed[0]!.hostName)).toMatchObject({ok:true,value:{url:"${WHOLE_URL}"}})
}))

// DESIGN-v033-core-reliability §4.4 (#1919): package agents and commands hot-load from the explicit layer; their install requests no reload.
for(const kind of ["agent","command"] as const)test("R14 A7 catalog "+kind+" installs without a content reload",()=>installerHarness(async h=>{
 const {mixedBundleFixture}=await import("../../test-component/package-mixed-bundle.fixture")
 const {installCatalogFromSource}=await import("./install-from-source")
 const {resolveVerifiedPackageV1}=await import("./package-installability")
 const {sha256Hex}=await import("./ext-manifest-v2")
 const fixture=await mixedBundleFixture()
 const component=fixture.manifest.entries.find(component=>component.kind===kind)!
 const envelope={...fixture.manifest,entries:[component],secrets:[]}
 const catalog={...fixture.catalog,usable:[{...fixture.catalog.usable[0]!,manifest:envelope}]}
 const fetchBytes=fixture.fetchAsset
 const planner={globalRoot:()=>h.root,resolveEntry:async()=>null,advisoryGate:()=>({allowed:true}),resolvePackage:async(id:string,version:string)=>resolveVerifiedPackageV1(catalog,id,version)}
 const admission={advisoryGate:()=>({allowed:true as const}),root:()=>h.root,userDataPath:h.temporary,casBaseRoot:()=>h.temporary,environment:()=>"dev" as const,loadVerifiedCatalog:async()=>({source:"remote" as const,catalog,snapshotDigest:sha256Hex(JSON.stringify(catalog))}),fetchAsset:fetchBytes}
 const reloads:string[]=[]
 const {createSourceInstaller}=await import("./install-from-source")
 const installer=createSourceInstaller({globalRoot:()=>h.root,casBaseRoot:()=>h.temporary,environment:()=>"dev",userDataPath:h.temporary,sources:h.sources,advisoryGate:planner.advisoryGate,resolvePackage:planner.resolvePackage as never,activateMcp:async()=>[],reloadSkills:id=>{reloads.push(id)},removeDeparting:()=>{},catalogInstall:(id,request)=>installCatalogFromSource(id,request,{planner:planner as never,admission,activateMcp:async()=>[],reloadSkills:()=>{},removeDeparting:()=>{}})})
 const result=await installer({requestId:"r14_reload_"+kind,source:{kind:"catalog",catalogId:envelope.id},effect:{kind:"all-projects"},via:"chat"})
 expect(result).toMatchObject({ok:true})
 expect(reloads).toEqual([])
 await new Promise<void>(resolve=>setImmediate(resolve))
 expect(reloads).toEqual([])
}))


test("review C5 a failed whole-tree prepare leaves no partial package and a retry commits one identity", () => installerHarness(async h => {

  const id = await h.candidate("figma", "codex-marketplace")
  const converted = await h.sources.convertCandidate(id)
  if (!converted.ok) throw Error(converted.detail)
  expect(converted.package.entries.some(entry => entry.kind === "skill")).toBe(true)
  expect(converted.package.entries.some(entry => entry.kind === "mcp")).toBe(true)
  const capture = converted.capture
  let reads = 0
  h.sources.convertCandidate = async () => ({ ...converted, capture: { ...capture, readFile: async file => { reads++; if (reads > 1) throw Error("controlled prepare failure"); return capture.readFile(file) } } })
  expect(await h.install(h.request(id, "c5_failed"))).toMatchObject({ ok: false, code: "transaction-failed" })
  expect(reads).toBe(2)
  expect(installedPackages()).toEqual([])
  expect(h.activation).toEqual([])
  h.sources.convertCandidate = async () => converted
  const result = await h.install(h.request(id, "c5_success"))
  if (!result.ok) throw Error(result.detail)
  expect(installedPackages()).toHaveLength(1)
  expect(installedPackages()[0]!.entries.map(item => item.entry.kind).sort()).toEqual(["mcp", "skill"])
  expect(packagesStore().read(db => db.prepare("SELECT state FROM tx_log ORDER BY rowid").all().map(row => row.state))).toEqual(["aborted", "done"])

}))

test("review C5 an existing user MCP keeps its name and bytes when a real same-name plugin installs", () => installerHarness(async h => {
  const id = await h.candidate("context7")
  const converted = await h.sources.convertCandidate(id)
  if (!converted.ok) throw Error(converted.detail)
  const entry = converted.package.entries.find(entry => entry.kind === "mcp")!
  if (entry.kind !== "mcp" || entry.transport === "stdio") throw Error("pinned context7 must remain a remote MCP")
  const user = { type: "remote", url: entry.url.join(""), oauth: false }
  expect(await installCustomMcp(h.temporary, "context7", user, [])).toMatchObject({ ok: true })
  const before = readMcpLeafStrict("context7")
  const result = await h.install(h.request(id, "c5_collision"))
  if (!result.ok) throw Error(result.detail)
  expect(result.installed).toHaveLength(1)
  expect(result.installed[0]!.hostName).toMatch(/^context7-[a-f0-9]{10}$/)
  expect(readMcpLeafStrict("context7")).toEqual(before)
  expect(readMcpLeafStrict(result.installed[0]!.hostName)).toMatchObject({ ok: true })
  const state = readPackageLedgerStateV1(h.root)
  expect(state.ok && state.packageGraphs).toHaveLength(2)
  expect(state.ok && state.records.filter(record => record.kind === "mcp").map(record => record.name).sort()).toEqual(["context7", result.installed[0]!.hostName].sort())
  expect(state.ok && state.packageGraphs.find(graph => graph.packageId === result.packageId)!.children[0]!.name).toBe(result.installed[0]!.hostName)
}))


test("review AC11 local marketplace folder installs only the selected real plugin", () => installerHarness(async h => {
  const { mkdirSync } = await import("node:fs")
  const provenance = await Bun.file(join(import.meta.dir, "../../../ext/test-fixtures/plugin-helper/provenance.json")).json()
  const directory = join(h.temporary, "local-marketplace")
  for (const file of provenance.files as { path: string }[]) {
    const target = join(directory, file.path)
    mkdirSync(join(target, ".."), { recursive: true })
    await Bun.write(target, Bun.file(join(fixtureRoot, file.path)))
  }
  const prepared = await h.sources.prepareCapture(await h.sources.captureFolder(directory))
  if (prepared.kind !== "marketplace") throw Error("pinned local marketplace not recognized")
  expect(prepared.entries.length).toBeGreaterThan(300)
  const selected = prepared.entries.find(entry => entry.displayName === "context7")!
  expect(selected).toBeDefined()
  const before = readPackageLedgerStateV1(h.root)
  expect(before.ok && before.records).toEqual([])
  const result = await h.install(h.request(selected.id, "c11_folder_selected"))
  if (!result.ok) throw Error(result.detail)
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  expect(state.packageGraphs.map(graph => graph.packageId)).toEqual([result.packageId])
  expect(state.records.filter(record => record.kind !== "bundle").map(record => record.name)).toEqual(result.installed.map(entry => entry.hostName))
  expect(result.source).toEqual({ kind: "local-folder", path: directory })
  expect(h.activation).toEqual([result.packageId])
  // Ruling on AC-14 ("沿既有 reload 发布"): a source tree reloads only when it carries skills, commands or agents; this MCP-only package activates without one.
  expect(h.reloads).toEqual([])
  expect(state.records.some(record => ["github", "playwright", "frontend-design"].includes(record.name))).toBe(false)
}))


test("folder and Git use the whole plugin tree", () => installerHarness(async h => {
  const capture = await captureWholeFixture("plugin-dev", path => path.endsWith("/SKILL.md") || path === ".claude-plugin/plugin.json" || path === "README.md")
  for (const kind of ["folder", "git"] as const) {
    const source = { ...capture, source: { ...capture.source, kind, locator: kind + "-real-plugin-dev" } }
    const converted = await convertPluginTree(source, pluginSourceIdentity(source.source))
    h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture: source, runtimeIdentity: undefined })
    const outcome = await h.install(h.request(kind + "_plugin_dev", kind + "_whole_tree"))
    expect(outcome.ok && outcome.installed.filter(entry => entry.kind === "skill")).toHaveLength(7)
    const state = readPackageLedgerStateV1(h.root)
    if (!state.ok) throw Error(state.reason)
    const graph = state.packageGraphs.find(graph => graph.packageId === (outcome.ok && outcome.packageId))!
    expect(graph.root.kind).toBe("bundle")
    expect(readFileSync(join(installedPackages().find(pkg => pkg.manifest.id === graph.packageId)!.root, "README.md"))).toEqual(Buffer.from(await source.readFile("README.md")))
  }
}))

test("source component names preserve logical identity across kind case and definition relocation", async () => {
  const { packageComponentId } = await import("./packages-store/names")
  const converted = await convertPluginTree(await captureStandardFixture("codex:supabase"), pluginSourceIdentity((await captureStandardFixture("codex:supabase")).source))
  const entries = converted.package.entries.filter(entry => entry.sourceName === "supabase")
  expect(entries.map(entry => entry.kind).sort()).toEqual(["mcp", "skill"])
  const names = entries.map(entry => pluginHostName(entry, "codex:supabase", new Set(), () => true))
  expect(new Set(names).size).toBe(2)
  for (const [i, entry] of entries.entries()) {
    expect(names[i]).toMatch(/^[a-z0-9][a-z0-9_-]*-[a-f0-9]{10}$/)
    expect(packageComponentId("codex:supabase", "", entry.id)).toMatch(/^component:[a-f0-9]{32}$/)
  }
  const codspeed = await convertPluginTree(await captureStandardFixture("claude:codspeed"), pluginSourceIdentity((await captureStandardFixture("claude:codspeed")).source))
  const entry = codspeed.package.entries.find(entry => entry.kind === "mcp")!
  const first = pluginHostName(entry, "claude:codspeed", new Set(), () => true)
  expect(first).toBe(first.toLowerCase())
  expect(first.length).toBeLessThanOrEqual(24)
  const moved = { ...entry, sourcePath: "mcp.json", id: "mcp:mcp.json#" + entry.sourceName }
  expect(pluginHostName(moved, "claude:codspeed", new Set(), () => true)).toBe(first)
  expect(pluginHostName(moved, "claude:codspeed", new Set(), () => true)).toBe(first)
})

test("allocated plugin host names survive removal of a colliding connector", () => installerHarness(async h => {

  const { uninstallByKey } = await import("./ext-install-planner")
  const capture = await captureFixture("external_plugins/context7")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  const entry = converted.package.entries.find(entry => entry.kind === "mcp")!
  const occupied = pluginHostName(entry, "claude:context7", new Set(), () => true)
  expect(await installCustomMcp(h.temporary, occupied, { type: "remote", url: "https://mcp.context7.com/mcp?client=user", oauth: false }, [])).toMatchObject({ ok: true })
  const candidate = await h.candidate("context7")
  const installed = await h.install(h.request(candidate, "allocated_name_first"))
  if (!installed.ok) throw Error(installed.detail)
  const dataState = join(pluginDataDirectory(join(h.temporary, "data"), installed.packageId), "state")
  writeFileSync(dataState, "retained across source update")
  const hostName = installed.installed[0]!.hostName
  expect(hostName).not.toBe(occupied)
  expect(await uninstallByKey({ type: "mcp", name: occupied, scope: "global" })).toMatchObject({ ok: true })
  const updatedCapture = await captureFixture("external_plugins/context7", { ".mcp.json": new TextDecoder().decode(await capture.readFile(".mcp.json")).replace("claude-code-plugin", "updated-definition") })
  const updated = await convertPluginTree(updatedCapture, pluginSourceIdentity(updatedCapture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...updated, capture: updatedCapture, runtimeIdentity: undefined })
  const result = await h.install(h.request(candidate, "allocated_name_update"))
  expect(result.ok && result.installed[0]!.hostName).toBe(hostName)
  expect(readFileSync(dataState, "utf8")).toBe("retained across source update")
  expect(readMcpLeafStrict(hostName)).toMatchObject({ ok: true, value: { url: "https://mcp.context7.com/mcp?client=updated-definition" } })
}))

test("standard plugin content installs before configuration programs or local services are ready", async () => {
  for (const name of ["claude:grafana-mcp", "claude:langfuse-observability", "claude:rill", "claude:cockroachdb", "claude:sap-hana-cli"]) await installerHarness(async h => {
    const capture = await captureStandardFixture(name)
    const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
    h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
    const result = await h.install(h.request(name, "standard_content_" + name.split(":")[1]!.replaceAll("-", "_")))
    expect(result.ok).toBe(true)
    const state = readPackageLedgerStateV1(h.root)
    if (!state.ok) throw Error(state.reason)
    expect(state.packageGraphs[0]?.root.kind).toBe("bundle")
    expect(state.packageGraphs[0]?.pluginTree).toBeDefined()
    expect(result.ok && result.installed.length).toBe(converted.package.entries.filter(entry => entry.kind === "skill" || entry.kind === "mcp").length)
  })
})


test("language-server-only package installs as a whole package", () => installerHarness(async h => {
  const capture = await captureStandardFixture("claude:pyright-lsp")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const result = await h.install(h.request("claude:pyright-lsp", "standard_content_pyright_lsp"))
  expect(result).toMatchObject({ ok: true, installed: [], notRunning: [] })
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  expect(state.packageGraphs.map(graph => [graph.root.kind, graph.children.length, graph.notRunning ?? []])).toEqual([["bundle", 0, []]])
}))

test("plugin service settings save typed values and keep sensitive values out of public state", () => installerHarness(async h => {
  const { readPackageAuthorizationV1, savePackageSecretsV1 } = await import("./package-admission")
  const deps = { advisoryGate: () => ({ allowed: true as const }), root: () => h.root, userDataPath: h.temporary, casBaseRoot: () => h.temporary, environment: () => "dev" as const, loadVerifiedCatalog: async () => { throw Error("Direct package never loads catalog") } }
  for (const name of ["claude:grafana-mcp", "claude:langfuse-observability"]) {
    const capture = await captureStandardFixture(name)
    const original = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
    // Controlled KR8 display metadata over the pinned Grafana payload: labels must never own credential identity.
    const converted = name.includes("grafana") ? { ...original, package: { ...original.package, requires: { kernelRevision: 8 }, secrets: original.package.secrets.map(need => ({ ...need, label: "服务访问令牌", description: "用于连接 Grafana", helpUrl: "https://grafana.com/docs/" })) } } : original
    h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
    const installed = await h.install(h.request(name, "settings_" + name.replace(/[^a-zA-Z0-9_]/g, "_")))
    if (!installed.ok) throw Error(installed.detail)
    const before = await readPackageAuthorizationV1(installed.packageId, deps)
    expect(before.ok && before.items.some(item => item.kind === "option")).toBe(true)
    if (name.includes("grafana")) {
      const { entrySecretNeeds } = await import("@codepuppy/kernel")
      const { splitPackageCredentialValues } = await import("./package-admission")
      const { installedPackages } = await import("./packages-store/queries")
      const pkg = installedPackages().find(pkg => pkg.manifest.id === installed.packageId)!
      const need = pkg.manifest.secrets.find(need => need.componentId === "$package")!
      const consumers = pkg.entries.filter(item => entrySecretNeeds(pkg.manifest, item.entry).some(item => item.id === need.id))
      expect(consumers).toHaveLength(1)
      const graph = readPackageLedgerStateV1(h.root)
      if (!before.ok || !graph.ok) throw Error("Expected installed package")
      const component = graph.packageGraphs.find(graph => graph.packageId === installed.packageId)!.declarations!.find(item => item.hostName === consumers[0]!.hostName)!
      const item = before.items.find(item => item.kind === "option" && item.sensitive)!
      expect(item).toMatchObject({ componentId: component.componentId, prerequisiteId: need.id })
      const split = splitPackageCredentialValues({ [need.id]: "fixture-clicked-connector-secret" }, before.items)!
      expect(split.secrets).toEqual({})
      expect(split.options).toEqual({ grafana_service_account_token: "fixture-clicked-connector-secret" })
      expect(await savePackageSecretsV1({ packageId: installed.packageId, ...split }, deps)).toMatchObject({ ok: true })
      const saved = installedPackages().find(pkg => pkg.manifest.id === installed.packageId)!
      expect(saved.manifest.secrets.map(item => item.id)).toContain(need.id)
      expect(await readPackageAuthorizationV1(installed.packageId, deps)).toMatchObject({ ok: true, items: expect.arrayContaining([expect.objectContaining({ prerequisiteId: need.id, configured: true })]) })
    }
    const options = name.includes("grafana") ? { grafana_url: "http://localhost:3000", grafana_service_account_token: "fixture-secret-do-not-publish" } : { LANGFUSE_SECRET_KEY: "fixture-secret-do-not-publish", CC_LANGFUSE_DEBUG: false, CC_LANGFUSE_MAX_CHARS: 0, LANGFUSE_USER_ID: "" }
    expect(await savePackageSecretsV1({ packageId: installed.packageId, options }, deps)).toMatchObject({ ok: true })
    const after = await readPackageAuthorizationV1(installed.packageId, deps)
    expect(JSON.stringify(after)).not.toContain("fixture-secret-do-not-publish")
    expect(after.ok && after.items.filter(item => item.kind === "option" && item.sensitive).every(item => item.configured && !("value" in item))).toBe(true)
    if (name.includes("langfuse")) {
      expect(after).toMatchObject({ items: expect.arrayContaining([
        expect.objectContaining({ kind: "option", key: "CC_LANGFUSE_DEBUG", value: false }),
        expect.objectContaining({ kind: "option", key: "CC_LANGFUSE_MAX_CHARS", value: 0 }),
        expect.objectContaining({ kind: "option", key: "LANGFUSE_USER_ID", value: "" }),
        expect.objectContaining({ kind: "option", key: "LANGFUSE_BASE_URL", value: "https://cloud.langfuse.com" }),
      ]) })
      expect(await savePackageSecretsV1({ packageId: installed.packageId, options: { CC_LANGFUSE_DEBUG: "false" } }, deps)).toMatchObject({ ok: false })
    }
    expect(readFileSync(layoutPaths(h.temporary).runtimeSnapshot, "utf8")).not.toContain("fixture-secret-do-not-publish")
    if (name.includes("grafana")) {
      // The settings dialog saves service settings and connector credentials in one action: the settings land, and an
      // undeclared credential is then refused by name instead of the whole save being rejected before anything is written.
      expect(await savePackageSecretsV1({ packageId: installed.packageId, options: { grafana_url: "http://localhost:4000" }, secrets: { NOT_DECLARED: "x" } }, deps)).toEqual({ ok: false, reason: "Undeclared package credential" })
      const combined = await readPackageAuthorizationV1(installed.packageId, deps)
      expect(combined.ok && combined.items.find(item => item.kind === "option" && item.key === "grafana_url")).toMatchObject({ value: "http://localhost:3000" })
    }
  }
}))

test("plugin MCP runtime binds saved options and DATA while content retains references", () => installerHarness(async h => {
  const { savePackageSecretsV1 } = await import("./package-admission")
  const { installedPluginDescription } = await import("./plugin-package-config")
  const { bindPluginMcp } = await import("../../../ext/host/shared/plugin-mcp-config")
  const { readInstalledPluginSettings } = await import("../../../ext/host/shared/installed-plugin-settings")
  const { consumerSecretReference } = await import("../../../ext/host/shared/plugin-mcp-config")
  const { connectorCredentials } = await import("./package-mcp-activation")
  const { resolveConnectorLeaf } = await import("@opencode/util/codepuppy-credentials")
  const capture = await captureStandardFixture("claude:grafana-mcp")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const installed = await h.install(h.request("grafana", "grafana_bind"))
  if (!installed.ok) throw Error(installed.detail)
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  const graph = state.packageGraphs[0]!
  const metadata = installedPluginDescription(h.root, graph)!
  const entry = metadata.description.entries.find(entry => entry.kind === "mcp")!
  if (entry.kind !== "mcp") throw Error("Real Grafana sample has MCP")
  const deps = { advisoryGate: () => ({ allowed: true as const }), root: () => h.root, userDataPath: h.temporary, casBaseRoot: () => h.temporary, environment: () => "dev" as const, loadVerifiedCatalog: async () => { throw Error("no catalog") } }
  const bind = () => bindPluginMcp({ description: metadata.description, entry, settings: (() => { const settings = readInstalledPluginSettings(h.root, graph.pluginTree!.storeKey)!; const pkg = readRuntimeSnapshot(h.root)!.packages.find(pkg => pkg.packageId === installed.packageId)!; const server = metadata.hostNames[entry.id]!; return { ...settings, secretRefs: Object.fromEntries(Object.keys(settings.secretRefs).map(id => [id, consumerSecretReference(h.temporary, pkg, server, id)!])) } })(), pluginRoot: metadata.pluginRoot, projectDir: h.temporary,
    resolveEnvironment: () => undefined, resolveSecret: () => undefined,
    resolveOptionSecret: reference => {
      const value = resolveConnectorLeaf({ server: metadata.hostNames[entry.id]!, leaf: { environment: { value: reference } }, ...connectorCredentials({ root: deps.root, userDataPath: () => h.temporary }) }) as { environment: { value: string } }
      return value.environment.value
    },
  })
  expect(bind).toThrow(/missing-config: grafana_(url|service_account_token)/)
  expect(await savePackageSecretsV1({ packageId: installed.packageId, options: { grafana_url: "http://localhost:3000", grafana_service_account_token: "runtime-only-fixture-token" } }, deps)).toMatchObject({ ok: true })
  const bound = bind()
  expect(bound).toMatchObject({ type: "local", command: ["docker", "run", "--rm", "-i", "-e", "GRAFANA_URL", "-e", "GRAFANA_SERVICE_ACCOUNT_TOKEN", "grafana/mcp-grafana", "-t", "stdio"], environment: { GRAFANA_URL: "http://localhost:3000", GRAFANA_SERVICE_ACCOUNT_TOKEN: "runtime-only-fixture-token", CLAUDE_PLUGIN_DATA: pluginDataDirectory(join(h.temporary, "data"), installed.packageId) } })
  expect(JSON.stringify(graph)).not.toContain("runtime-only-fixture-token")
  const settingsFile = layoutPaths(h.temporary).runtimeSnapshot
  const previous = readFileSync(settingsFile)
  const refs = Object.values(readInstalledPluginSettings(h.root, graph.pluginTree!.storeKey)!.secretRefs)
  const store = packagesStore()
  const mutate = store.mutate.bind(store)
  const failure = spyOn(store, "mutate").mockImplementation((op, prepare, commit) => mutate(op, prepare, (db, prepared) => { commit(db, prepared); throw Error("injected commit failure") }))
  try { expect(await savePackageSecretsV1({ packageId: installed.packageId, options: { grafana_service_account_token: "replacement-token" } }, deps)).toMatchObject({ ok: false }) }
  finally { failure.mockRestore() }
  expect(readFileSync(settingsFile)).toEqual(previous)
  expect(refs.every(ref => existsSync(ref.slice(6, -1)))).toBe(true)
  expect(await savePackageSecretsV1({ packageId: installed.packageId, options: { grafana_service_account_token: "replacement-token" } }, deps)).toMatchObject({ ok: true })
  expect(refs.every(ref => existsSync(ref.slice(6, -1)))).toBe(false)
}))

test("connector version selection preserves the source argv when pinned or cleared", () => installerHarness(async h => {
  const { readPackageAuthorizationV1, savePackageSecretsV1 } = await import("./package-admission")
  const { installedPluginDescription } = await import("./plugin-package-config")
  const { bindPluginMcp } = await import("../../../ext/host/shared/plugin-mcp-config")
  const { readInstalledPluginSettings } = await import("../../../ext/host/shared/installed-plugin-settings")
  const { consumerSecretReference } = await import("../../../ext/host/shared/plugin-mcp-config")
  const capture = await captureStandardFixture("codex:build-ios-apps")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const installed = await h.install(h.request("build-ios-apps", "version_selection"))
  if (!installed.ok) throw Error(installed.detail)
  const deps = { advisoryGate: () => ({ allowed: true as const }), versionSuggestion: async () => undefined, root: () => h.root, userDataPath: h.temporary, casBaseRoot: () => h.temporary, environment: () => "dev" as const, loadVerifiedCatalog: async () => { throw Error("no catalog") } }
  const authorization = await readPackageAuthorizationV1(installed.packageId, deps)
  expect(authorization.ok && authorization.items.some(item => item.kind === "mcp-version")).toBe(true)
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  const graph = state.packageGraphs[0]!
  const metadata = installedPluginDescription(h.root, graph)!
  const entry = metadata.description.entries.find(entry => entry.kind === "mcp")!
  if (entry.kind !== "mcp") throw Error("build-ios-apps has its real XcodeBuildMCP definition")
  for (const version of ["2.0.0", ""]) {
    expect(await savePackageSecretsV1({ packageId: installed.packageId, mcpVersions: { [entry.id]: version } }, deps)).toMatchObject({ ok: true })
    const bound = bindPluginMcp({ description: metadata.description, entry, settings: readInstalledPluginSettings(h.root, graph.pluginTree!.storeKey)!, pluginRoot: metadata.pluginRoot, projectDir: h.temporary, resolveEnvironment: () => undefined, resolveSecret: () => undefined, resolveOptionSecret: () => undefined })
    expect(bound).toMatchObject({ type: "local", command: ["npx", "-y", version ? "xcodebuildmcp@2.0.0" : "xcodebuildmcp@latest", "mcp"] })
  }
}))


test("remote plugin declarations retain explicit transport in their installed MCP projection", async () => {
  const { pluginMcpConfig } = await import("../../../ext/host/shared/plugin-mcp-config")
  const { validMcpConfigLeaf } = await import("../../../ext/host/shared/plugin-install")
  const converted = await convertPluginTree(await captureStandardFixture("claude:cloudinary"), pluginSourceIdentity((await captureStandardFixture("claude:cloudinary")).source))
  for (const entry of converted.package.entries) {
    if (entry.kind !== "mcp" || entry.transport === "stdio") continue
    for (const transport of ["http", "sse"] as const) {
      const leaf = pluginMcpConfig({ ...entry, transport })
      expect(leaf).toMatchObject({ type: "remote", transport })
      expect(validMcpConfigLeaf(leaf)).toBe(true)
    }
  }
})


test("source installation returns committed content before default enable and runtime activation", () => installerHarness(async h => {
  const capture = await captureStandardFixture("claude:sap-hana-cli")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const result = await h.installContent(h.request("sap", "install_before_activation"))
  expect(result.ok).toBe(true)
  const before = readPackageLedgerStateV1(h.root)
  expect(before.ok && before.records.every(record => record.desiredState === "enabled")).toBe(true)
  expect(h.activation).toEqual([])
  expect(packagesStore().read(db => db.prepare("SELECT state FROM tx_log").all().map(row => row.state))).toEqual(["done"])
  await new Promise<void>(resolve => setImmediate(resolve))
  const after = readPackageLedgerStateV1(h.root)
  expect(after.ok && after.records.every(record => record.desiredState === "enabled")).toBe(true)
  expect(h.activation).toEqual([result.ok ? result.packageId : ""])
}))

// Real build-ios-apps fixture declares xcodebuildmcp@latest; metadata is held, not a timing fixture.
test("connector version metadata never blocks authorization and is refreshed once available", () => installerHarness(async h => {
  const { readPackageAuthorizationV1 } = await import("./package-admission")
  const capture = await captureStandardFixture("codex:build-ios-apps")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const installed = await h.install(h.request("build-ios-apps", "version_hint_pending"))
  if (!installed.ok) throw Error(installed.detail)
  let release!: (version: string) => void
  const metadata = new Promise<string>(resolve => { release = resolve })
  let requests = 0
  const deps = { advisoryGate: () => ({ allowed: true as const }), versionSuggestion: async () => { requests++; return metadata }, root: () => h.root, userDataPath: h.temporary, casBaseRoot: () => h.temporary, environment: () => "dev" as const, loadVerifiedCatalog: async () => { throw Error("no catalog") } }
  let first: Awaited<ReturnType<typeof readPackageAuthorizationV1>> | undefined
  const pending = readPackageAuthorizationV1(installed.packageId, deps).then(result => { first = result })
  try {
    await new Promise<void>(resolve => setImmediate(resolve))
    expect(first).toMatchObject({ ok: true })
    expect(first?.ok && first.items.find(item => item.kind === "mcp-version")).toMatchObject({ value: "" })
    if (first?.ok) expect(first.items.find(item => item.kind === "mcp-version")).not.toHaveProperty("suggestion")
  } finally { release("2.0.0"); await metadata; await pending }
  const refreshed = await readPackageAuthorizationV1(installed.packageId, deps)
  expect(refreshed.ok && refreshed.items.find(item => item.kind === "mcp-version")).toMatchObject({ value: "2.0.0", suggestion: "2.0.0" })
  expect(requests).toBe(1)
}))

test("unset plugin MCP environment variables preserve the source and report a named dependency at binding", async () => {
  const { bindPluginMcp, PluginMcpBindingError } = await import("../../../ext/host/shared/plugin-mcp-config")
  const captured = await captureFixture("external_plugins/github")
  const source = new TextDecoder().decode(await captured.readFile(".mcp.json"))
  // Real GitHub connector, with a non-sensitive named URL variable instead of the recorded literal URL.
  const variant = await captureFixture("external_plugins/github", { ".mcp.json": source.replace("https://api.githubcopilot.com/mcp/", "${PLUGIN_REMOTE_ENDPOINT}") })
  const converted = await convertPluginTree(variant, pluginSourceIdentity(variant.source))
  const entry = converted.package.entries.find(entry => entry.kind === "mcp")!
  if (entry.kind !== "mcp" || entry.transport === "stdio") throw Error("Expected the real GitHub remote connector")
  const input = { description: converted.package, entry, settings: { packageId: "claude:github", dataHome: "/tmp/plugin-data", values: {}, secretRefs: {}, versions: {}, mcpVersions: {} }, pluginRoot: "/tmp/plugin-tree", projectDir: "/tmp/project", resolveEnvironment: () => undefined, resolveSecret: () => undefined, resolveOptionSecret: () => undefined }
  expect(() => bindPluginMcp(input)).toThrow("dependency-missing: PLUGIN_REMOTE_ENDPOINT")
  try { bindPluginMcp(input) } catch (error) { expect(error).toBeInstanceOf(PluginMcpBindingError) }
  expect(entry.url).toEqual([{ environment: { name: "PLUGIN_REMOTE_ENDPOINT" } }])
  const resolved = bindPluginMcp({ ...input, resolveEnvironment: name => name === "PLUGIN_REMOTE_ENDPOINT" ? "https://example.com/mcp" : name === "GITHUB_PERSONAL_ACCESS_TOKEN" ? "invalid-local-token" : undefined })
  expect(resolved).toMatchObject({ type: "remote", url: "https://example.com/mcp", headers: { Authorization: "Bearer invalid-local-token" } })
  expect(() => bindPluginMcp({ ...input, resolveEnvironment: name => name === "PLUGIN_REMOTE_ENDPOINT" ? "https://example.com/mcp" : undefined })).toThrow("dependency-missing: GITHUB_PERSONAL_ACCESS_TOKEN")
  // Controlled KR8 metadata over the pinned GitHub definition: an empty optional token omits the entire header.
  const optional = { ...input, description: { ...converted.package, secrets: converted.package.secrets.map(need => ({ ...need, optional: true })) }, resolveEnvironment: (name: string) => name === "PLUGIN_REMOTE_ENDPOINT" ? "https://example.com/mcp" : undefined }
  expect(bindPluginMcp(optional)).toMatchObject({ type: "remote", headers: {} })
  expect(bindPluginMcp({ ...optional, resolveEnvironment: name => name === "PLUGIN_REMOTE_ENDPOINT" ? "https://example.com/mcp" : name === "GITHUB_PERSONAL_ACCESS_TOKEN" ? "optional-fixture-token" : undefined })).toMatchObject({ headers: { Authorization: "Bearer optional-fixture-token" } })
})

test("a nonlocal plain HTTP plugin connector fails by itself after the whole package installs", () => installerHarness(async h => {
  const { createManagedMcpConvergence } = await import("./package-mcp-activation")
  const capture = await captureFixture("external_plugins/context7")
  const source = new TextDecoder().decode(await capture.readFile(".mcp.json"))
  const skill = new TextDecoder().decode(await (await captureFixture("plugins/frontend-design")).readFile("skills/frontend-design/SKILL.md"))
  const variant = await captureFixture("external_plugins/context7", { ".mcp.json": source.replace("https://mcp.context7.com/", "http://mcp.context7.com/"), "skills/frontend-design/SKILL.md": skill })
  const converted = await convertPluginTree(variant, pluginSourceIdentity(variant.source))
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture: variant, runtimeIdentity: undefined })
  const installed = await h.install(h.request("context7", "plain_http_connector"))
  expect(installed).toMatchObject({ ok: true })
  if (!installed.ok) throw Error(installed.detail)
  expect(installed.installed.some(entry => entry.kind === "skill")).toBe(true)
  const name = installed.installed.find(entry => entry.kind === "mcp")!.hostName
  expect(readMcpLeafStrict(name)).toMatchObject({ ok: true, value: { url: "http://mcp.context7.com/mcp?client=claude-code-plugin" } })
  const requests: string[] = []
  // This repository's own typed API response shape (protocol/groups/{debug,mcp}); no MCP protocol imitation.
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch(request) {
    const path = new URL(request.url).pathname
    requests.push(request.method + " " + path)
    if (path === "/api/debug/location") return Response.json([])
    if (path === "/api/mcp") return Response.json({ location: { directory: h.temporary }, data: [] })
    if (path.endsWith("/disconnect")) return new Response(null, { status: 204 })
    return new Response(null, { status: 500 })
  } })
  try {
    const converge = createManagedMcpConvergence({ credentialsPublished, root: () => h.root, directory: () => h.temporary, userDataPath: () => h.temporary, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }) })
    expect(await converge([name])).toMatchObject([{ name, status: "failed", detail: "only https:// server URLs are supported" }])
    expect(requests.some(request => request.startsWith("PUT "))).toBe(false)
    expect(readPackageLedgerStateV1(h.root)).toMatchObject({ ok: true, packageGraphs: [{ packageId: installed.packageId }] })
  } finally { await engine.stop(true) }
}))

test("a custom MCP never inherits a source package's validation privilege", () => installerHarness(async h => {
  const candidate = await h.candidate("context7")
  const installed = await h.install(h.request(candidate))
  if (!installed.ok) throw Error(installed.detail)
  const name = installed.installed[0]!.hostName
  expect(validateServer({ type: "local", command: ["/tmp/plugin-entry", "--source-argv"] }, "plugin")).toMatchObject({ ok: true })
  expect(await installCustomMcp(h.temporary, name, { type: "local", command: ["/tmp/custom-entry", "--source-argv"] }, [])).toMatchObject({ ok: false, reason: "command not allowed: /tmp/custom-entry" })
  expect(await installCustomMcp(h.temporary, name, { type: "remote", url: "http://localhost:9876/mcp" }, [])).toMatchObject({ ok: false })
  expect(readMcpLeafStrict(name)).toMatchObject({ ok: true, value: { url: "https://mcp.context7.com/mcp?client=claude-code-plugin" } })
}))

// DESIGN-v033-core-reliability §4.4 (#1919): a cloud entry's Location rebuild comes from the ledger commit's delta, never from an unconditional content reload.
test("catalog cloud content requests no content reload of its own", () => installerHarness(async h => {
  const { createSourceInstaller, installCatalogFromSource } = await import("./install-from-source")
  const { resolveVerifiedPackageV1 } = await import("./package-installability")
  const cloud = catalogFixture().usable.find(item => item.manifest.id === "package:cloud-image")!.manifest
  const catalog = catalogWithPackages(cloud)
  const fetchBytes = producerArchive
  const planner = { globalRoot: () => h.root, resolveEntry: async () => null, advisoryGate: () => ({ allowed: true }), resolvePackage: async (id: string, version: string) => resolveVerifiedPackageV1(catalog, id, version) }
  const admission = { advisoryGate: () => ({ allowed: true as const }), root: () => h.root, userDataPath: h.temporary, casBaseRoot: () => h.temporary, environment: () => "dev" as const, loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog, snapshotDigest: sha256Hex(JSON.stringify(catalog)) }), fetchAsset: fetchBytes }
  const reloads: string[] = []
  const installer = createSourceInstaller({ globalRoot: () => h.root, casBaseRoot: () => h.temporary, environment: () => "dev", userDataPath: h.temporary, sources: h.sources, advisoryGate: planner.advisoryGate, resolvePackage: planner.resolvePackage as never, activateMcp: async () => [], reloadSkills: id => { reloads.push(id) }, removeDeparting: () => {}, catalogInstall: (id, request) => installCatalogFromSource(id, request, { planner: planner as never, admission, activateMcp: async () => [], reloadSkills: () => {}, removeDeparting: () => {} }) })
  expect(await installer({ requestId: "cloud_deferred_refresh", source: { kind: "catalog", catalogId: cloud.id }, effect: { kind: "all-projects" }, via: "hub" })).toMatchObject({ ok: true })
  expect(reloads).toEqual([])
  await new Promise<void>(resolve => setImmediate(resolve))
  expect(reloads).toEqual([])
}))

/** DESIGN-local-plugin-install §4.16: the locator runs under the real fence renderers; rules come from the same planners. */
async function commandSourceFence(h: { temporary: string }) {
  const { configureCommandSourceFence } = await import("./plugin-command-source")
  const { planCredentialStores } = await import("./process-fence-plan")
  const { credentialLayout } = await import("../../../ext/host/main/codepuppy-secret-files")
  configureCommandSourceFence({ egressProxyPort: 47124, configFence: [], credentialStores: planCredentialStores(credentialLayout({ userDataPath: h.temporary }).fence, { realpath: path => realpathSync.native(path) }) })
}

/** The recorded official marketplace with only the xcode entry's command replaced (controlled variant of the real entry). */
function commandMarketplace(directory: string, command: string, mode = "link", timeout?: number) {
  const document = JSON.parse(readFileSync(join(fixtureRoot, ".claude-plugin/marketplace.json"), "utf8")) as { plugins: { name: string; source: Record<string, unknown> }[] }
  const xcode = document.plugins.find(entry => entry.name === "xcode")!
  xcode.source = { ...xcode.source, command, mode, ...(timeout === undefined ? {} : { timeout }) }
  mkdirSync(join(directory, ".claude-plugin"), { recursive: true })
  writeFileSync(join(directory, ".claude-plugin/marketplace.json"), JSON.stringify(document, null, 2))
}

const listTree = (directory: string): string[] => readdirSync(directory, { recursive: true, withFileTypes: true }).map(entry => join(entry.parentPath, entry.name)).sort()

test("command marketplace source installs the printed plugin in place", () => installerHarness(async h => {
  await commandSourceFence(h)
  const { uninstallPackageV1 } = await import("./ext-package-uninstall")
  // Real plugin-dev tree (claude-plugins-official@0fbfda5a) stands in for the directory Xcode would print on a machine with Xcode.
  const printed = realpathSync.native(mkdtempSync(join(h.temporary, "xcode-output-")))
  cpSync(join(fixtureRoot, "standard", "claude-plugin-dev"), printed, { recursive: true })
  const runs = join(h.temporary, "locator-runs")
  const market = join(h.temporary, "market")
  commandMarketplace(market, `echo run >> '${runs}'; printf '%s\\n' '${printed}'`)
  const choose = async () => {
    const prepared = await h.sources.prepareCapture(await h.sources.captureFolder(market))
    if (prepared.kind !== "marketplace") throw Error("expected marketplace entries")
    return prepared.entries.find(entry => entry.displayName === "xcode")!.id
  }
  const first = await choose()
  expect(existsSync(runs)).toBe(false)
  // Preview conversion and installation share the one capture of the chosen entry.
  expect((await h.sources.convertCandidate(first)).ok).toBe(true)
  const outcome = await h.install(h.request(first, "request_xcode_link"))
  if (!outcome.ok) throw Error(outcome.detail)
  expect(readFileSync(runs, "utf8")).toBe("run\n")
  expect(outcome.installed.filter(entry => entry.kind === "skill")).toHaveLength(7)
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  const graph = state.packageGraphs.find(graph => graph.packageId === outcome.packageId)!
  expect(graph.pluginTree).toBeUndefined()
  expect(graph.pluginLink).toEqual({ storeKey: "bundle--" + graph.root.name, bindingId: expect.stringMatching(/^sha256:[0-9a-f]{64}$/) })
  const live = installedPackages().find(pkg => pkg.manifest.id === graph.packageId)!.root
  expect(live).toBe(printed)
  expect(lstatSync(join(live, "skills")).isDirectory()).toBe(true)
  // Ordinary files run in place: the installed script is the printed one, and an in-place change is what the package sees.
  const script = "skills/hook-development/scripts/hook-linter.sh"
  expect(realpathSync.native(join(live, script))).toBe(join(printed, script))
  writeFileSync(join(printed, script), "#!/bin/sh\necho changed in place\n")
  expect(readFileSync(join(live, script), "utf8")).toBe("#!/bin/sh\necho changed in place\n")
  // A changed control declaration with the same printed path and top-level entries keeps the binding but updates the package.
  const skill = join(printed, "skills/hook-development/SKILL.md")
  writeFileSync(skill, readFileSync(skill, "utf8").replace("description:", "description: Updated in place."))
  const updated = await h.install(h.request(await choose(), "request_xcode_update"))
  if (!updated.ok) throw Error(updated.detail)
  expect(updated.alreadyInstalled).toBeUndefined()
  expect(readFileSync(runs, "utf8")).toBe("run\nrun\n")
  const after = readPackageLedgerStateV1(h.root)
  if (!after.ok) throw Error(after.reason)
  const changed = after.packageGraphs.find(graph => graph.packageId === outcome.packageId)!
  expect(changed.pluginLink!.bindingId).toBe(graph.pluginLink!.bindingId)
  expect(changed.envelopeDigest).not.toBe(graph.envelopeDigest)
  // Removal deletes only the managed view and registrations; nothing is followed into the printed directory.
  const original = listTree(printed)
  expect((await setPackageStateV1({ packageId: outcome.packageId, state: "disabled" }, { globalRoot: () => h.root, environment: () => "dev", advisoryGate: () => ({ allowed: true }), resolvePackage: async () => { throw Error("not catalog") } })).ok).toBe(true)
  const unused = () => { throw Error("No connector or plugin path belongs to this package") }
  // Command/agent registrations are config entries outside the view; their removal is the existing installers' concern.
  expect((await uninstallPackageV1(outcome.packageId, { scope: "global" }))).toMatchObject({ ok: true })
  expect(existsSync(join(h.root, "ext-store", graph.pluginLink!.storeKey))).toBe(false)
  expect(listTree(printed)).toEqual(original)
  expect(readFileSync(join(printed, script), "utf8")).toBe("#!/bin/sh\necho changed in place\n")
}))

// DESIGN-v033-core-reliability §4.4 (#1919 R1): a linked package's skills are read in place, so reinstalling it unchanged (same manifest) is the
// one source install whose skill content can change without a ledger delta. Only that reinstall requests a content reload, for the package's own scope.
test("only an unchanged reinstall of a linked package with skills requests a content reload, scoped to the package", () => installerHarness(async h => {
  await commandSourceFence(h)
  const printed = realpathSync.native(mkdtempSync(join(h.temporary, "relink-output-")))
  cpSync(join(fixtureRoot, "standard", "claude-plugin-dev"), printed, { recursive: true })
  const market = join(h.temporary, "market")
  commandMarketplace(market, `printf '%s\\n' '${printed}'`)
  const choose = async () => {
    const prepared = await h.sources.prepareCapture(await h.sources.captureFolder(market))
    if (prepared.kind !== "marketplace") throw Error("expected marketplace entries")
    return prepared.entries.find(entry => entry.displayName === "xcode")!.id
  }
  const project = realpathSync.native(mkdtempSync(join(h.temporary, "relink-project-")))
  const inProject = (request: ReturnType<typeof h.request>) => ({ ...request, effect: { kind: "project" as const, directory: project } })
  const first = await h.install(h.request(await choose(), "relink_first"))
  if (!first.ok) throw Error(first.detail)
  expect(first.installed.some(entry => entry.kind === "skill")).toBe(true)
  expect(h.reloads).toEqual([])
  // A file the skill uses is edited where it is linked; the manifest stays the same, so only the reinstall can tell the engine to reread it.
  writeFileSync(join(printed, "skills/hook-development/scripts/hook-linter.sh"), "#!/bin/sh\necho edited in place\n")
  expect(await h.install(h.request(await choose(), "relink_again"))).toMatchObject({ ok: true, packageId: first.packageId, alreadyInstalled: true })
  expect(h.reloads).toEqual([first.packageId])
  expect(h.reloadScopes).toEqual(["global"])
  expect(await h.install(inProject(h.request(await choose(), "relink_project_first")))).toMatchObject({ ok: true, packageId: first.packageId })
  expect(h.reloads).toEqual([first.packageId])
  expect(await h.install(inProject(h.request(await choose(), "relink_project_again")))).toMatchObject({ ok: true, alreadyInstalled: true })
  expect(h.reloads).toEqual([first.packageId, first.packageId])
  expect(h.reloadScopes).toEqual(["global", { project }])
  // An edited skill declaration changes the manifest: the ledger commit's own delta rebuilds the Location, so no content reload is added.
  const skill = join(printed, "skills/hook-development/SKILL.md")
  writeFileSync(skill, readFileSync(skill, "utf8").replace("description:", "description: Updated in place."))
  const updated = await h.install(h.request(await choose(), "relink_update"))
  expect(updated.ok && updated.alreadyInstalled).toBeFalsy()
  expect(h.reloads).toEqual([first.packageId, first.packageId])
}))

test("a removed printed directory is named as missing while its linked package stays installed", () => installerHarness(async h => {

  await commandSourceFence(h)
  const printed = realpathSync.native(mkdtempSync(join(h.temporary, "printed-")))
  cpSync(join(fixtureRoot, "standard", "claude-plugin-dev"), printed, { recursive: true })
  const market = join(h.temporary, "market")
  commandMarketplace(market, "echo " + printed)
  const prepared = await h.sources.prepareCapture(await h.sources.captureFolder(market))
  if (prepared.kind !== "marketplace") throw Error("expected marketplace")
  const result = await h.install(h.request(prepared.entries.find(entry => entry.displayName === "xcode")!.id))
  if (!result.ok) throw Error(result.detail)
  const { linkedPluginSourceGap } = await import("./plugin-package-config")
  const graph = (() => { const state = readPackageLedgerStateV1(h.root); if (!state.ok) throw Error(state.reason); return state.packageGraphs[0]! })()
  expect(linkedPluginSourceGap(h.root, graph)).toBeUndefined()
  renameSync(printed, printed + "-moved")
  expect(linkedPluginSourceGap(h.root, graph)).toContain("Linked plugin source is missing:")
  expect(installedPackages()).toHaveLength(1)
  renameSync(printed + "-moved", printed)
  expect(linkedPluginSourceGap(h.root, graph)).toBeUndefined()

}))

test("a linked package retains its source while publishing only redacted runtime declarations", () => installerHarness(async h => {
  await commandSourceFence(h)
  const printed = realpathSync.native(mkdtempSync(join(h.temporary, "xcode-output-")))
  cpSync(join(fixtureRoot, "standard", "claude-plugin-dev"), printed, { recursive: true })
  // Real github connector definition (claude-plugins-official@b5b01ac4), its Authorization replaced by an invalid canary token,
  // declared from a nested file so its ancestor becomes an overlay while siblings stay linked.
  const canary = "ghp_" + "0123456789abcdefghijklmnopqrstuvwxyzAB"
  const connector = JSON.parse(readFileSync(join(fixtureRoot, "external_plugins/github/.mcp.json"), "utf8")) as Record<string, { headers: Record<string, string> }>
  connector.github!.headers.Authorization = "Bearer " + canary
  mkdirSync(join(printed, "config"))
  writeFileSync(join(printed, "config/connectors.json"), JSON.stringify(connector, null, 2))
  writeFileSync(join(printed, "config/notes.md"), "ordinary sibling")
  const manifest = JSON.parse(readFileSync(join(printed, ".claude-plugin/plugin.json"), "utf8"))
  writeFileSync(join(printed, ".claude-plugin/plugin.json"), JSON.stringify({ ...manifest, mcpServers: "./config/connectors.json" }, null, 2))
  const market = join(h.temporary, "market")
  commandMarketplace(market, `printf '%s\\n' '${printed}'`)
  const prepared = await h.sources.prepareCapture(await h.sources.captureFolder(market))
  if (prepared.kind !== "marketplace") throw Error("expected marketplace entries")
  const outcome = await h.install(h.request(prepared.entries.find(entry => entry.displayName === "xcode")!.id, "request_xcode_secret"))
  if (!outcome.ok) throw Error(outcome.detail)
  expect(outcome.installed).toContainEqual(expect.objectContaining({ kind: "mcp", sourceName: "github" }))
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  const live = installedPackages().find(pkg => pkg.manifest.id === outcome.packageId)!.root
  expect(lstatSync(join(live, "config")).isDirectory()).toBe(true)
  expect(lstatSync(join(live, "config/connectors.json")).isFile()).toBe(true)
  expect(live).toBe(printed)
  expect(readFileSync(join(live, "config/notes.md"), "utf8")).toBe("ordinary sibling")
  expect(readFileSync(layoutPaths(h.temporary).runtimeSnapshot, "utf8")).not.toContain(canary)
  expect(JSON.stringify(state.packageGraphs)).not.toContain(canary)
  expect(readFileSync(join(printed, "config/connectors.json"), "utf8")).toContain(canary)

}))

test("a copy-mode command source installs a snapshot that survives the printed directory", () => installerHarness(async h => {
  await commandSourceFence(h)
  const printed = realpathSync.native(mkdtempSync(join(h.temporary, "copied-output-")))
  cpSync(join(fixtureRoot, "standard", "claude-plugin-dev"), printed, { recursive: true })
  const market = join(h.temporary, "market")
  commandMarketplace(market, `printf '%s\\n' '${printed}'`, "copy")
  const prepared = await h.sources.prepareCapture(await h.sources.captureFolder(market))
  if (prepared.kind !== "marketplace") throw Error("expected marketplace entries")
  const outcome = await h.install(h.request(prepared.entries.find(entry => entry.displayName === "xcode")!.id, "request_xcode_copy"))
  if (!outcome.ok) throw Error(outcome.detail)
  const state = readPackageLedgerStateV1(h.root)
  if (!state.ok) throw Error(state.reason)
  const graph = state.packageGraphs.find(graph => graph.packageId === outcome.packageId)!
  expect(graph.pluginLink).toBeUndefined()
  const live = installedPackages().find(pkg => pkg.manifest.id === graph.packageId)!.root
  const script = "skills/hook-development/scripts/hook-linter.sh"
  const bytes = readFileSync(join(printed, script))
  rmSync(printed, { recursive: true, force: true })
  expect(lstatSync(join(live, script)).isFile()).toBe(true)
  expect(readFileSync(join(live, script))).toEqual(bytes)
}))

test("real xcode command failure names the command and its error while the marketplace's other entries install", () => installerHarness(async h => {
  await commandSourceFence(h)
  const command = "xcrun agent plugin path --plugin-format claude"
  // Xcode 26.6's `xcrun agent` is a long-running MCP bridge that never exits on its own, so both the probe and the
  // installed entry run it under the same short bound (the entry's own `timeout`); the recorded command stays unchanged.
  const timeoutSeconds = 5
  // Warm xcrun's developer-dir lookup first (`--find` never launches `agent`): under parallel gate load a cold lookup
  // alone can outlast the bound, so the probe would time out while the installed entry, run warm, exits with its real code.
  Bun.spawnSync(["/usr/bin/xcrun", "--find", "agent"], { cwd: homedir(), env: { PATH: process.env.PATH ?? "/usr/bin:/bin", HOME: homedir() }, stdin: "ignore", timeout: 120_000, killSignal: "SIGKILL" })
  // `agent` itself starts cold as well: its first run can outlast the bound while the next one ends by itself. So it runs once unlooked at.
  const run = () => Bun.spawnSync(["/bin/sh", "-c", command], { cwd: homedir(), env: { PATH: process.env.PATH ?? "/usr/bin:/bin", HOME: homedir() }, stdin: "ignore", timeout: timeoutSeconds * 1000, killSignal: "SIGKILL" })
  run()
  const observed = run()
  const market = join(h.temporary, "market")
  commandMarketplace(market, command, "link", timeoutSeconds)
  const prepared = await h.sources.prepareCapture(await h.sources.captureFolder(market))
  if (prepared.kind !== "marketplace") throw Error("expected marketplace entries")
  const outcome = await h.install(h.request(prepared.entries.find(entry => entry.displayName === "xcode")!.id, "request_real_xcode"))
  // Follow this machine's actual outcome of the recorded command; the assertion is never a stand-in.
  if (observed.exitCode === null) expect(outcome).toMatchObject({ ok: false, code: "source-unreachable", detail: expect.stringContaining(`Command "${command}" did not finish within ${timeoutSeconds} seconds`) })
  else if (observed.exitCode !== 0)
    expect(outcome).toEqual({ ok: false, code: "source-unreachable", detail: `Command "${command}" exited with ${observed.exitCode}: ${observed.stderr.toString().trim()}` })
  else expect(outcome.ok).toBe(true)
  const other = await h.candidate("frontend-design")
  const installed = await h.install(h.request(other, "request_same_market"))
  expect(installed.ok && installed.installed.map(entry => entry.sourceName)).toEqual(["frontend-design"])
}))

// DESIGN-v033-core-reliability §4.4 (#1919): its commands and agents hot-load (config.updated observers / the runtime snapshot watch); no reload.
test("a command/agent-only plugin installs without a content reload (I-05)", () => installerHarness(async h => {
  const capture = await captureStandardFixture("claude:feature-dev")
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  expect(converted.package.entries.some(entry => entry.kind === "skill")).toBe(false)
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const outcome = await h.install(h.request("real_feature_dev"))
  if (!outcome.ok) throw Error(outcome.detail)
  expect(outcome.installed.map(entry => entry.kind).sort()).toEqual(["agent", "agent", "agent", "command"])
  expect(h.reloads).toEqual([])
}))

test("declarative OpenCode content installs; native code requires S17's prepared binding", () => installerHarness(async h => {
  const original = await captureFixture("superpowers", { ".opencode/commands/ship.md": "---\ndescription: Ship\n---\nShip $ARGUMENTS\n", "agents/reviewer.md": "---\ndescription: Review\n---\nReview\n" }, "opencode")
  if (original.materialization !== "copy") throw Error("Expected the recorded copied fixture")
  const capture = { ...original, nodes: original.nodes.filter(node => !node.path.startsWith(".opencode/plugins/")) }
  const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
  expect(converted.package.risk.hostCode).toBe(false)
  h.sources.convertCandidate = async () => ({ ok: true, ...converted, capture, runtimeIdentity: undefined })
  const result = await h.install(h.request("declarative-opencode"))
  if (!result.ok) throw Error(result.detail)
  expect(result.installed).toEqual(expect.arrayContaining([expect.objectContaining({ kind: "command", sourceName: "ship" }), expect.objectContaining({ kind: "agent", sourceName: "reviewer" })]))
  expect(result.installed.filter(entry => entry.kind === "skill").length).toBeGreaterThan(0)
  const native = await convertPluginTree(original, pluginSourceIdentity(original.source))
  expect(native.package.risk.hostCode).toBe(true)
  h.sources.convertCandidate = async () => ({ ok: true, ...native, capture: original, runtimeIdentity: undefined })
  const mixed = await h.install(h.request("native-opencode", "native_binding_required"))
  expect(mixed).toMatchObject({ ok: false, code: "consent-required" })
  expect(readRuntimeSnapshot(h.root)!.packages.every(pkg => pkg.entries.every(item => item.entry.kind !== "opencode-plugin"))).toBe(true)
  expect(readRuntimeSnapshot(h.root)!.packages.every(pkg => !pkg.hostCode)).toBe(true)
}))

// Integration: production connector admission must collect deny-only single-file identities.
test("connector credentials reject hardlinks to auth and environment without reading them", () => installerHarness(async h => {
  const { connectorCredentials } = await import("./package-mcp-activation")
  const { layoutPaths } = await import("../../../ext/host/main/user-data-layout")
  const { resolveConnectorLeaf } = await import("@opencode/util/codepuppy-credentials")
  const paths = layoutPaths(h.temporary)
  mkdirSync(paths.credentials, { recursive: true })
  for (const file of [paths.auth, paths.envFile]) {
    writeFileSync(file, "FAKE-deny-only")
    const alias = join(h.temporary, basename(file) + ".hardlink")
    linkSync(file, alias)
    const credentials = connectorCredentials({ root: () => h.root, userDataPath: () => h.temporary })
    expect(credentials.isStoreTarget(alias)).toBe(true)
    expect(credentials.table[file]).toBeUndefined()
    expect(resolveConnectorLeaf({ ...credentials, server: "alpha", leaf: { environment: { TOKEN: `{file:${alias}}` } },
      readFile: () => { throw Error("must not read deny-only file") } })).toEqual({ environment: { TOKEN: "" } })
  }
}))

/**
 * #2000 fixture: two live loopback listeners, a probe program (Electron as Node) whose launch connects to a port, a made-up
 * Sketchpad registry server (any version), and `fenced`, which runs launches under the production process-fence profile —
 * each with the floor's one-launch loopback grant when it has one (declared-port-driver.ts).
 */
async function declaredPortFixture(versions: readonly string[]) {
  const net = await import("node:net")
  const { spawnSync } = await import("node:child_process")
  const { createRequire } = await import("node:module")
  const { dirname, resolve } = await import("node:path")
  const { renderProcessFenceProfile, resolveEngineRoots } = await import("../../../ext/host/main/process-fence-profile")
  const listen = () => new Promise<import("node:net").Server>((done) => { const server = net.createServer((socket) => socket.end()); server.listen(0, "127.0.0.1", () => done(server)) })
  const [declared, undeclared] = [await listen(), await listen()]
  const port = (server: import("node:net").Server) => (server.address() as import("node:net").AddressInfo).port
  const require = createRequire(import.meta.url)
  const electronPackage = dirname(require.resolve("electron/package.json"))
  const node = join(electronPackage, "dist", readFileSync(join(electronPackage, "path.txt"), "utf8").trim())
  const probe = 'const s=require("node:net").connect({host:"127.0.0.1",port:Number(process.argv[1])});s.on("connect",()=>{console.log("connected");s.destroy()});s.on("error",e=>console.log(e.code))'
  const record = (version: string) => ({ server: { name: "io.github.example/sketchpad-mcp", title: "Sketchpad MCP", description: "Drive the Sketchpad app on this Mac", version, packages: [{ registryType: "npm", identifier: "sketchpad-mcp", version, transport: { type: "stdio" } }] }, _meta: { "io.modelcontextprotocol.registry/official": { status: "active", isLatest: version === versions.at(-1) } } })
  const registry = "https://registry.modelcontextprotocol.io/v0.1/servers"
  let published = 1
  const fetch = async (url: string) => {
    if (url.startsWith(registry + "?")) return Response.json({ servers: [record(versions[published - 1]!)], metadata: { count: 1 } })
    if (url === registry + "/io.github.example%2Fsketchpad-mcp/versions/latest") return Response.json(record(versions[published - 1]!))
    const version = versions.slice(0, published).find((item) => url === registry + "/io.github.example%2Fsketchpad-mcp/versions/" + item)
    return version ? Response.json(record(version)) : fixtureFetch(url)
  }
  const fenced = async (runs: Record<string, { file: string; args: readonly string[]; grant?: readonly number[] }>) => {
    const scratch = realpathSync(mkdtempSync(join(tmpdir(), "codepuppy-declared-port-")))
    try {
      const built = await Bun.build({ entrypoints: [resolve(import.meta.dir, "../../test-fixtures/process-fence/declared-port-driver.ts")], outdir: scratch, naming: "[name].js", target: "node", format: "esm" })
      expect(built.success, String(built.logs)).toBe(true)
      const profile = renderProcessFenceProfile({ workspaces: [scratch], codepuppyGlobalRoot: join(scratch, "global"), userDataPath: scratch, stateHome: scratch, roots: resolveEngineRoots({}, homedir()), egressProxyPort: 4443, homebrewFence: [], configFence: [], credentialStores: [] })
      const electron = { ELECTRON_RUN_AS_NODE: "1" }
      const input = { profile, runs: Object.fromEntries(Object.entries(runs).map(([name, run]) => [name, { ...run, env: electron }])) }
      const run = spawnSync(node, [join(scratch, "declared-port-driver.js")], { cwd: scratch, env: { ...process.env, ...electron }, input: JSON.stringify(input), encoding: "utf8", timeout: 120_000 })
      expect(run.status, run.stdout + run.stderr).toBe(0)
      return JSON.parse(run.stdout.trim().split("\n").at(-1)!) as Record<string, string>
    } finally {
      rmSync(scratch, { recursive: true, force: true })
    }
  }
  return {
    node, probe, declared: port(declared), undeclared: port(undeclared), fetch, fenced,
    launch: (target: number) => [node, "-e", probe, String(target)],
    publish: () => { published++ },
    close: () => { declared.close(); undeclared.close() },
  }
}
/** #2000: the configured launch the engine receives for an installed connector (its `mcp.servers` leaf). */
function configuredLaunch(root: string, hostName: string) {
  const leaf = persistedMcp(root, hostName) as { command: string[]; environment?: Record<string, string> }
  return { command: leaf.command, environment: leaf.environment ?? {} }
}
const SKETCHPAD_SETUP = { app: { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" }, addon: { command: ["uvx", "sketchpad-mcp==1.0.0", "install-addon"] }, finalStep: "打开 Sketchpad，在「设置 › 插件」里勾选「Sketchpad MCP」。" }

// #2000 (owner 2026-12-08, real sandbox-exec with the production profile): a local connector from the registry, and the user's
// own plugin, may declare the port on this Mac it needs. Installed through the real installer, each connector's own launch is
// granted it and reaches it; the same launch cannot reach a port it did not declare, the assistant's shell cannot reach the
// declared one, and a launch that differs from the installed entry's gets no grant.
test.skipIf(process.platform !== "darwin")("#2000 a registry candidate and the user's own plugin declare a local port; only their installed launch reaches it", () => installerHarness(async h => {
  const { createConnectorLaunchSidecarHost } = await import("../../../ext/host/main/connector-launch-sidecar")
  const { createSourceInstaller } = await import("./install-from-source")
  const f = await declaredPortFixture(["1.0.0"])
  try {
    const sources = createPluginSources({ catalog: async () => [], fetch: f.fetch })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const search = await sources.searchSources("sketchpad")
    const candidate = search.candidates.find((entry) => entry.source === "mcp-registry")!
    expect(candidate).toMatchObject({ name: "io.github.example/sketchpad-mcp", runs: "local" })
    const all = { kind: "all-projects" as const }
    const launch = f.launch(f.declared)
    expect(await install({ requestId: "declared_registry", source: { kind: "candidate", candidateId: candidate.id, connector: { loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP } }, effect: all, via: "chat" })).toMatchObject({ ok: true })
    const draft = { searchId: search.searchId, name: "sketchpad-bridge", description: "Drive Sketchpad on this Mac", files: [{ path: ".mcp.json", text: JSON.stringify({ mcpServers: { "sketchpad-bridge": { command: f.node, args: launch.slice(1), env: { ELECTRON_RUN_AS_NODE: "1" } } } }) }] }
    expect(await install({ requestId: "declared_created", source: { kind: "created", draft, connector: { loopbackPorts: [f.declared] } }, effect: all, via: "chat" })).toMatchObject({ ok: true, source: { kind: "created" } })
    // A declaration needs the package's one local connector: a skills-only draft is refused, nothing is written for it.
    expect(await install({ requestId: "declared_nothing", source: { kind: "created", draft: ownDraft(search.searchId, "no-connector"), connector: { loopbackPorts: [f.declared] } }, effect: all, via: "chat" })).toMatchObject({ ok: false, code: "invalid-draft" })

    const snapshot = readRuntimeSnapshot(h.root)
    const hostOf = (sourceName: string) => snapshot!.packages.flatMap((pkg) => pkg.entries).find((item) => item.entry.sourceName === sourceName)!
    const registry = hostOf("sketchpad-mcp")
    const created = hostOf("sketchpad-bridge")
    expect([registry.entry, created.entry]).toMatchObject([{ loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP }, { loopbackPorts: [f.declared] }])
    const grants: { command: string; args: readonly string[]; ports: readonly number[] }[] = []
    const loopback = createConnectorLaunchSidecarHost({ sidecarGeneration: "1", launchers: { environment: { XDG_STATE_HOME: "/state" } } as never, post() {}, snapshot: () => readRuntimeSnapshot(h.root), floor: (command, args, reach) => { grants.push({ command, args, ports: reach.loopbackPorts }); return { environment: {}, revoke() {} } } }).host.reach!
    // The registry entry's own launch, prepared by core into the program that runs (here the probe); the created entry runs as written.
    expect(configuredLaunch(h.root, registry.hostName!).command).toEqual(["npx", "-y", "sketchpad-mcp@1.0.0"])
    await loopback({ directory: h.temporary, server: registry.hostName!, attempt: "1" }, configuredLaunch(h.root, registry.hostName!), launch)
    await loopback({ directory: h.temporary, server: created.hostName!, attempt: "1" }, configuredLaunch(h.root, created.hostName!), launch)
    const changed = configuredLaunch(h.root, created.hostName!)
    expect(await loopback({ directory: h.temporary, server: created.hostName!, attempt: "2" }, { ...changed, command: [...changed.command, "--other"] }, launch)).toEqual({ environment: { XDG_STATE_HOME: "/state" }, revoke: expect.any(Function) })
    expect(grants).toEqual([{ command: f.node, args: launch.slice(1), ports: [f.declared] }, { command: f.node, args: launch.slice(1), ports: [f.declared] }])

    expect(await f.fenced({
      registryConnector: { file: grants[0]!.command, args: grants[0]!.args, grant: grants[0]!.ports },
      createdConnector: { file: grants[1]!.command, args: grants[1]!.args, grant: grants[1]!.ports },
      undeclaredPort: { file: f.node, args: f.launch(f.undeclared).slice(1), grant: grants[1]!.ports },
      assistantShell: { file: "/bin/sh", args: ["-c", `"$0" -e '${f.probe}' ${f.declared}`, f.node] },
      changedLaunch: { file: f.node, args: [...launch.slice(1), "--other"] },
    })).toEqual({ registryConnector: "connected", createdConnector: "connected", undeclaredPort: "EPERM", assistantShell: "EPERM", changedLaunch: "EPERM" })
  } finally {
    f.close()
  }
}), 120_000)

// #2000 review: an update declares nothing itself. Through the real update entry (the checker's upgrade candidate installed as
// the hub installs it), the updated registry connector keeps the port and setup the assistant declared; its grant follows the
// new version's own launch, and the old launch gets none. A rebuilt own plugin keeps its declaration the same way.
test.skipIf(process.platform !== "darwin")("#2000 updating a connector keeps the port declared at install; the grant follows the new launch", () => installerHarness(async h => {
  const { createConnectorLaunchSidecarHost } = await import("../../../ext/host/main/connector-launch-sidecar")
  const { createSourceInstaller } = await import("./install-from-source")
  const { createPackageUpdateChecker } = await import("./package-updates")
  const { packageVersionFromRecordsV1 } = await import("./packages-store/queries")
  const f = await declaredPortFixture(["1.0.0", "1.1.0"])
  try {
    const sources = createPluginSources({ catalog: async () => [], fetch: f.fetch })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const all = { kind: "all-projects" as const }
    const search = await sources.searchSources("sketchpad")
    const candidate = search.candidates.find((entry) => entry.source === "mcp-registry")!
    const first = await install({ requestId: "update_first", source: { kind: "candidate", candidateId: candidate.id, connector: { loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP } }, effect: all, via: "chat" })
    expect(first).toMatchObject({ ok: true })
    const packageId = first.ok ? first.packageId : ""
    const draft = { searchId: search.searchId, name: "sketchpad-bridge", description: "Drive Sketchpad on this Mac", files: [{ path: ".mcp.json", text: JSON.stringify({ mcpServers: { "sketchpad-bridge": { command: f.node, args: f.launch(f.declared).slice(1), env: { ELECTRON_RUN_AS_NODE: "1" } } } }) }] }
    expect(await install({ requestId: "update_created", source: { kind: "created", draft, connector: { loopbackPorts: [f.declared] } }, effect: all, via: "chat" })).toMatchObject({ ok: true })

    f.publish()
    const updates = createPackageUpdateChecker({
      installed: () => { const state = readPackageLedgerStateV1(h.root); return state.ok ? state.packageGraphs.map((graph) => ({ graph, version: packageVersionFromRecordsV1(graph, state.records) })) : [] },
      sources, catalogVersion: async () => undefined,
    })
    const [check] = await updates.check(packageId)
    expect(check).toMatchObject({ status: "available", installed: "1.0.0", latest: "1.1.0", upgrade: { kind: "candidate" } })
    const upgrade = check?.status === "available" && check.upgrade.kind === "candidate" ? check.upgrade.candidateId : ""
    expect(await install({ requestId: "update_apply", source: { kind: "candidate", candidateId: upgrade }, effect: all, via: "hub" })).toMatchObject({ ok: true, packageId })
    // The own plugin rebuilt without restating its port keeps it too.
    expect(await install({ requestId: "update_rebuilt", source: { kind: "created", draft: { ...draft, description: "Drive Sketchpad on this Mac, rebuilt" } }, effect: all, via: "chat" })).toMatchObject({ ok: true })

    const entries = readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries)
    const registry = entries.find((item) => item.entry.sourceName === "sketchpad-mcp")!
    const created = entries.find((item) => item.entry.sourceName === "sketchpad-bridge")!
    expect([registry.entry, created.entry]).toMatchObject([{ loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP }, { loopbackPorts: [f.declared] }])
    const updated = configuredLaunch(h.root, registry.hostName!)
    expect(updated.command).toEqual(["npx", "-y", "sketchpad-mcp@1.1.0"])
    const grants: { command: string; args: readonly string[]; ports: readonly number[] }[] = []
    const loopback = createConnectorLaunchSidecarHost({ sidecarGeneration: "1", launchers: { environment: { XDG_STATE_HOME: "/state" } } as never, post() {}, snapshot: () => readRuntimeSnapshot(h.root), floor: (command, args, reach) => { grants.push({ command, args, ports: reach.loopbackPorts }); return { environment: {}, revoke() {} } } }).host.reach!
    const prepared = f.launch(f.declared)
    await loopback({ directory: h.temporary, server: registry.hostName!, attempt: "1" }, updated, prepared)
    expect(await loopback({ directory: h.temporary, server: registry.hostName!, attempt: "2" }, { ...updated, command: ["npx", "-y", "sketchpad-mcp@1.0.0"] }, prepared)).toEqual({ environment: { XDG_STATE_HOME: "/state" }, revoke: expect.any(Function) })
    await loopback({ directory: h.temporary, server: created.hostName!, attempt: "1" }, configuredLaunch(h.root, created.hostName!), prepared)
    expect(grants).toEqual([{ command: f.node, args: prepared.slice(1), ports: [f.declared] }, { command: f.node, args: prepared.slice(1), ports: [f.declared] }])
    expect(await f.fenced({
      updatedConnector: { file: grants[0]!.command, args: grants[0]!.args, grant: grants[0]!.ports },
      rebuiltConnector: { file: grants[1]!.command, args: grants[1]!.args, grant: grants[1]!.ports },
      oldLaunch: { file: f.node, args: [...prepared.slice(1), "--old"] },
    })).toEqual({ updatedConnector: "connected", rebuiltConnector: "connected", oldLaunch: "EPERM" })
  } finally {
    f.close()
  }
}), 120_000)

// #2000 review: a registry candidate with the same runtime as a catalog listing installs as that listing, which is granted
// its own ports. The card's subject says so (`listed`) and names the listing's ports, never the ones the assistant declared;
// the install indeed goes to the catalog entry. A candidate with no listing keeps the assistant's declaration.
test("#2000 a candidate that installs as a catalog listing shows the listing's ports on the card", () => installerHarness(async h => {
  const { convertMcpServerDefinition } = await import("@codepuppy/kernel")
  const { createSourceInstaller } = await import("./install-from-source")
  const f = await declaredPortFixture(["1.0.0"])
  try {
    const record = await (await f.fetch("https://registry.modelcontextprotocol.io/v0.1/servers/io.github.example%2Fsketchpad-mcp/versions/1.0.0")).json() as { server: { name: string; version: string } }
    const source = { kind: "mcp-registry" as const, locator: "https://registry.modelcontextprotocol.io/v0.1/servers/io.github.example%2Fsketchpad-mcp/versions/1.0.0", serverName: record.server.name, version: record.server.version }
    const converted = convertMcpServerDefinition(record.server as never, source, pluginSourceIdentity(source, { kind: "github", account: "example" })).package
    const listed = { ...converted, id: "mcp:sketchpad", entries: converted.entries.map((entry) => ({ ...entry, loopbackPorts: [7000] })) }
    const row = { id: "mcp:sketchpad", source: "catalog" as const, name: converted.name, displayName: "Sketchpad", description: "", kind: "mcp" as const, runs: "local" as const, loopbackPorts: [7000], upstream: { version: "1.0.0" } }
    let rows = [row]
    const sources = createPluginSources({ catalog: async () => rows, catalogPackage: async (id) => (id === row.id ? listed as never : undefined), fetch: f.fetch })
    const installedAs: string[] = []
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async (catalogId) => { installedAs.push(catalogId); return { ok: false, code: "unknown-id", detail: "catalog install is not part of this test" } }, activateMcp: async () => {}, reloadSkills: () => {} })
    const candidate = (await sources.searchSources("sketchpad")).candidates.find((entry) => entry.source === "mcp-registry")!
    const subject = await sources.installSubjectFor(candidate.id)
    expect(subject.ok && subject.subject).toEqual({ name: "Sketchpad MCP", source: "mcp-registry", kind: "mcp", listed: true, contents: { connectors: 1 }, connects: [{ kind: "ports", name: "Sketchpad", ports: [7000] }] })
    await install({ requestId: "listed_install", source: { kind: "candidate", candidateId: candidate.id, connector: { loopbackPorts: [9876] } }, effect: { kind: "all-projects" }, via: "chat" })
    expect(installedAs).toEqual(["mcp:sketchpad"])
    // No listing with that runtime: the subject is the candidate's own, and the assistant's declaration is what applies.
    rows = []
    const fresh = createPluginSources({ catalog: async () => rows, fetch: f.fetch })
    const alone = (await fresh.searchSources("sketchpad")).candidates.find((entry) => entry.source === "mcp-registry")!
    const own = await fresh.installSubjectFor(alone.id)
    expect(own.ok && own.subject).toEqual({ name: "Sketchpad MCP", source: "mcp-registry", kind: "mcp", contents: { connectors: 1 } })
  } finally {
    f.close()
  }
}))

// #2000 review (finding 1): the user's own plugin whose run identity is a catalog listing's installs as that listing, which is
// granted its own ports. main plans the draft too, so the card names those ports and the approved install commits that listing
// with the package the card was read from.
test("#2000 an own plugin that installs as a catalog listing shows the listing's ports on its card", () => installerHarness(async h => {
  const { createSourceInstaller } = await import("./install-from-source")
  const { convertCreatedPlugin } = await import("./created-plugin")
  const { catalogPackageDigest } = await import("./catalog-package-digest")
  const { candidateRuntime } = await import("./plugin-sources")
  const f = await declaredPortFixture(["1.0.0"])
  try {
    const probe = createPluginSources({ catalog: async () => [], fetch: f.fetch })
    const searchId = (await probe.searchSources("sketchpad")).searchId
    const draft = { searchId, name: "sketchpad-bridge", description: "Drive Sketchpad on this Mac", files: [{ path: ".mcp.json", text: JSON.stringify({ mcpServers: { "sketchpad-bridge": { command: "uvx", args: ["sketchpad-bridge==1.0.0"] } } }) }] }
    const converted = await convertCreatedPlugin(draft)
    if (!converted.ok) throw Error("draft expected to convert")
    const listing = { ...converted.package, id: "mcp:sketchpad-bridge", version: "1.0.0", entries: converted.package.entries.map((entry) => (entry.kind === "mcp" ? { ...entry, loopbackPorts: [7000] } : entry)) }
    const row = { id: listing.id, source: "catalog" as const, name: converted.package.name, displayName: "Sketchpad Bridge", description: "", kind: "mcp" as const, ...candidateRuntime(listing), upstream: { version: "1.0.0" } }
    let served = listing
    const sources = createPluginSources({ catalog: async () => [row], catalogPackage: async (id) => (id === listing.id ? served : undefined), fetch: f.fetch })
    await sources.searchSources("sketchpad").then((search) => { draft.searchId = search.searchId })
    const committed: unknown[] = []
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async (_id, request) => { committed.push(request.source); return { ok: false, code: "unknown-id", detail: "catalog install is not part of this test" } }, activateMcp: async () => {}, reloadSkills: () => {} })
    // hub_create with no ports: the card is main's plan of the draft.
    const card = await sources.installSubjectFor({ kind: "created", draft })
    expect(card.ok && card.subject).toMatchObject({ name: "sketchpad-bridge", source: "created", listed: true, connects: [{ kind: "ports", name: "Sketchpad Bridge", ports: [7000] }] })
    if (!card.ok) return
    // While the card waits the listing starts granting another port: the plan differs, so the approval no longer binds (B2's path).
    served = { ...listing, entries: listing.entries.map((entry) => (entry.kind === "mcp" ? { ...entry, loopbackPorts: [7001] } : entry)) }
    expect(await sources.resolveInstallSource({ kind: "created", draft }, card.referenceDigest)).toEqual({ kind: "changed" })
    served = listing
    const source = await sources.resolveInstallSource({ kind: "created", draft }, card.referenceDigest)
    if (!source || source.kind === "changed") throw Error("the approved plan is expected to resolve")
    await install({ requestId: "created_listed", source, effect: { kind: "all-projects" }, via: "chat" })
    expect(committed).toEqual([{ kind: "catalog", catalogId: listing.id, packageDigest: catalogPackageDigest(listing as never) }])
  } finally {
    f.close()
  }
}))

// #2000 review (finding 3): an update through hub_install that declares nothing keeps the ports the installed connector was
// granted. The card is the plan, so it names them before approval; the approved install grants exactly those.
test("#2000 an update that declares nothing shows the inherited port on its card before approval", () => installerHarness(async h => {
  const { createSourceInstaller, installedConnectorDeclaration } = await import("./install-from-source")
  const f = await declaredPortFixture(["1.0.0", "1.1.0"])
  try {
    const sources = createPluginSources({ catalog: async () => [], fetch: f.fetch, installedDeclaration: (converted, scope) => installedConnectorDeclaration(h.temporary, converted, scope) })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const all = { kind: "all-projects" as const }
    const first = (await sources.searchSources("sketchpad")).candidates.find((entry) => entry.source === "mcp-registry")!
    expect(await install({ requestId: "inherit_first", source: { kind: "candidate", candidateId: first.id, connector: { loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP } }, effect: all, via: "chat" })).toMatchObject({ ok: true })
    f.publish()
    // The assistant installs the newer release by its registry ID (a search result ID names the exact version).
    const update = { id: "mcp-registry:io.github.example/sketchpad-mcp@1.1.0" }
    const card = await sources.installSubjectFor(update.id)
    expect(card.ok && card.subject.connects).toEqual([{ kind: "ports", name: "Sketchpad", ports: [f.declared] }])
    if (!card.ok) return
    const source = await sources.resolveInstallSource(update.id, card.referenceDigest)
    if (!source || source.kind === "changed") throw Error("the approved plan is expected to resolve")
    expect(await install({ requestId: "inherit_update", source, effect: all, via: "chat" })).toMatchObject({ ok: true })
    const entry = readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries).find((item) => item.entry.sourceName === "sketchpad-mcp")!.entry
    expect(entry).toMatchObject({ loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP })
    expect(configuredLaunch(h.root, readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries).find((item) => item.entry.sourceName === "sketchpad-mcp")!.hostName!).command).toEqual(["npx", "-y", "sketchpad-mcp@1.1.0"])
  } finally {
    f.close()
  }
}))

// #2000 review (finding 4): inheritance is per field — the installed package's declaration, then what the call states. An update
// stating only `setup` keeps the inherited ports; a rebuilt own plugin stating only ports keeps the inherited setup.
test("#2000 a partial declaration keeps the other inherited field", () => installerHarness(async h => {
  const { createSourceInstaller, installedConnectorDeclaration } = await import("./install-from-source")
  const f = await declaredPortFixture(["1.0.0", "1.1.0"])
  try {
    const sources = createPluginSources({ catalog: async () => [], fetch: f.fetch, installedDeclaration: (converted, scope) => installedConnectorDeclaration(h.temporary, converted, scope) })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const all = { kind: "all-projects" as const }
    const search = await sources.searchSources("sketchpad")
    const first = search.candidates.find((entry) => entry.source === "mcp-registry")!
    expect(await install({ requestId: "partial_first", source: { kind: "candidate", candidateId: first.id, connector: { loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP } }, effect: all, via: "chat" })).toMatchObject({ ok: true })
    const draft = { searchId: search.searchId, name: "sketchpad-bridge", description: "Drive Sketchpad on this Mac", files: [{ path: ".mcp.json", text: JSON.stringify({ mcpServers: { "sketchpad-bridge": { command: "uvx", args: ["sketchpad-bridge==1.0.0"] } } }) }] }
    expect(await install({ requestId: "partial_created", source: { kind: "created", draft, connector: { loopbackPorts: [f.declared], setup: SKETCHPAD_SETUP } }, effect: all, via: "chat" })).toMatchObject({ ok: true })

    f.publish()
    const update = { id: "mcp-registry:io.github.example/sketchpad-mcp@1.1.0" }
    const painter = { app: { name: "Painter", bundle: "Painter.app", brewCask: "painter" } }
    const card = await sources.installSubjectFor(update.id, { connector: { setup: painter } })
    expect(await install({ requestId: "partial_update", source: { kind: "candidate", candidateId: update.id, connector: { setup: painter } }, effect: all, via: "chat" })).toMatchObject({ ok: true })
    expect(await install({ requestId: "partial_rebuilt", source: { kind: "created", draft: { ...draft, description: "Drive Sketchpad, rebuilt" }, connector: { loopbackPorts: [f.undeclared] } }, effect: all, via: "chat" })).toMatchObject({ ok: true })

    const entries = readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries)
    expect(entries.find((item) => item.entry.sourceName === "sketchpad-mcp")!.entry).toMatchObject({ loopbackPorts: [f.declared], setup: painter })
    expect(entries.find((item) => item.entry.sourceName === "sketchpad-bridge")!.entry).toMatchObject({ loopbackPorts: [f.undeclared], setup: SKETCHPAD_SETUP })
    expect(card.ok && card.subject.connects).toEqual([{ kind: "ports", name: "Painter", ports: [f.declared] }])
  } finally {
    f.close()
  }
}))

const CANVAS_SETUP = { app: { name: "Canvas", bundle: "Canvas.app", brewCask: "canvas" } }
const SHOWN_CHANGED = { ok: false, code: "source-changed", detail: "What this installs changed after it was shown; ask again" }
/**
 * #2000: the recorded official marketplace's xcode command entry, issued by a real search; its locator is stood in by one that
 * prints a controlled Canvas plugin (one local MCP server) and counts its runs.
 */
async function canvasCommandSource(h: { temporary: string }, catalog: { rows?: () => Promise<never[]>; pkg?: (id: string) => Promise<never> } = {}) {
  await commandSourceFence(h)
  const printed = realpathSync.native(mkdtempSync(join(h.temporary, "canvas-output-")))
  mkdirSync(join(printed, ".claude-plugin"))
  writeFileSync(join(printed, ".claude-plugin/plugin.json"), JSON.stringify({ name: "canvas-tools", version: "1.0.0", description: "Drive Canvas on this Mac" }))
  writeFileSync(join(printed, ".mcp.json"), JSON.stringify({ mcpServers: { "canvas-bridge": { command: "uvx", args: ["canvas-bridge==1.0.0"] } } }))
  let runs = 0
  const sources = createPluginSources({ catalog: catalog.rows ?? (async () => []), ...(catalog.pkg ? { catalogPackage: catalog.pkg } : {}), locateCommand: async () => { runs++; return printed }, locatedFiles, fetch: fixtureFetch })
  const id = (await sources.searchSources("xcode")).candidates.find((entry) => entry.name === "xcode")!.id
  return { sources, id, runs: () => runs }
}

// #2000 ruling (a): a command source is not run to draw its card (BR-27), so the card names the ports the call itself states;
// the approved install runs the locator once and grants exactly those.
test("#2000 a command source's card shows the port the call states, and the install grants exactly it", () => installerHarness(async h => {
  const { createSourceInstaller } = await import("./install-from-source")
  const c = await canvasCommandSource(h)
  const install = createSourceInstaller({ sources: c.sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
  const call = { scope: "global" as const, connector: { loopbackPorts: [7310], setup: CANVAS_SETUP } }
  const card = await c.sources.installSubjectFor(c.id, call)
  expect(card.ok && card.subject.connects).toEqual([{ kind: "ports", name: "Canvas", ports: [7310] }])
  expect(c.runs()).toBe(0)
  if (!card.ok) return
  const source = await c.sources.resolveInstallSource(c.id, card.referenceDigest, call)
  if (!source || source.kind === "changed") throw Error("the approved card is expected to resolve")
  expect(await install({ requestId: "canvas_stated", source, effect: { kind: "all-projects" }, via: "chat" })).toMatchObject({ ok: true })
  expect(readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries).find((item) => item.entry.sourceName === "canvas-bridge")!.entry).toMatchObject({ loopbackPorts: [7310], setup: CANVAS_SETUP })
  expect(c.runs()).toBe(1)
}))

// #2000 ruling (b): what a command source captures can install as a catalog listing granted its own ports. The first card could
// not show them, so that install grants nothing and says so; the card that asks again is planned from the one capture and names
// them, and approving it commits that listing at the package the card read. The locator ran once.
test("#2000 a command source that installs as a listing with ports is asked again, from its one capture, before anything is granted", () => installerHarness(async h => {
  const { createSourceInstaller } = await import("./install-from-source")
  const { catalogPackageDigest } = await import("./catalog-package-digest")
  const { candidateRuntime } = await import("./plugin-sources")
  const probe = await canvasCommandSource(h)
  const converted = await probe.sources.convertCandidate(probe.id)
  if (!converted.ok) throw Error(converted.detail)
  const listing = { ...converted.package, id: "mcp:canvas-bridge", version: "1.0.0", entries: converted.package.entries.map((entry) => (entry.kind === "mcp" ? { ...entry, loopbackPorts: [7311] } : entry)) }
  const row = { id: listing.id, source: "catalog" as const, name: converted.package.name, displayName: "Canvas Bridge", description: "", kind: "mcp" as const, ...candidateRuntime(listing), upstream: { version: "1.0.0" } }
  const c = await canvasCommandSource(h, { rows: async () => [row] as never[], pkg: async (id) => (id === listing.id ? listing : undefined) as never })
  const committed: unknown[] = []
  const install = createSourceInstaller({ sources: c.sources, userDataPath: h.temporary, catalogInstall: async (_id, request) => { committed.push(request.source); return { ok: false, code: "unknown-id", detail: "catalog install is not part of this test" } }, activateMcp: async () => {}, reloadSkills: () => {} })
  const call = { scope: "global" as const }
  const first = await c.sources.installSubjectFor(c.id, call)
  expect(first.ok && first.subject.connects).toBeUndefined()
  if (!first.ok) return
  const firstSource = await c.sources.resolveInstallSource(c.id, first.referenceDigest, call)
  if (!firstSource || firstSource.kind === "changed") throw Error("the approved card is expected to resolve")
  expect(await install({ requestId: "canvas_listed_first", source: firstSource, effect: { kind: "all-projects" }, via: "chat" })).toEqual(SHOWN_CHANGED)
  expect(committed).toEqual([])
  expect(c.runs()).toBe(1)
  const again = await c.sources.installSubjectFor(c.id, call)
  expect(again.ok && again.subject).toMatchObject({ listed: true, connects: [{ kind: "ports", name: "Canvas Bridge", ports: [7311] }] })
  if (!again.ok) return
  const approved = await c.sources.resolveInstallSource(c.id, again.referenceDigest, call)
  if (!approved || approved.kind === "changed") throw Error("the card asked again is expected to resolve")
  await install({ requestId: "canvas_listed_again", source: approved, effect: { kind: "all-projects" }, via: "chat" })
  expect(committed).toEqual([{ kind: "catalog", catalogId: listing.id, packageDigest: catalogPackageDigest(listing as never) }])
  expect(c.runs()).toBe(1)
}))

// #2000 ruling (c): #1994 R-4 — main could not draw the card's subject, so the approved card showed no port. The install is
// planned by main as it runs; a plan that grants a port installs nothing, and one that grants none installs as before.
test("#2000 an approved card without a subject grants no port", () => installerHarness(async h => {
  const { createSourceInstaller } = await import("./install-from-source")
  const f = await declaredPortFixture(["1.0.0"])
  try {
    const sources = createPluginSources({ catalog: async () => [], fetch: f.fetch })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const candidate = (await sources.searchSources("sketchpad")).candidates.find((entry) => entry.source === "mcp-registry")!
    // As the sidecar install handler calls it: the assistant's call (its declaration and scope) and no approved digest.
    const ported = await sources.resolveInstallSource(candidate.id, undefined, { scope: "global", connector: { loopbackPorts: [f.declared] } })
    if (!ported || ported.kind === "changed") throw Error("the candidate is expected to resolve")
    expect(await install({ requestId: "subjectless_port", source: ported, effect: { kind: "all-projects" }, via: "chat" })).toEqual(SHOWN_CHANGED)
    expect(readRuntimeSnapshot(h.root)?.packages.some((pkg) => pkg.entries.some((item) => item.entry.sourceName === "sketchpad-mcp")) ?? false).toBe(false)
    const plain = await sources.resolveInstallSource(candidate.id, undefined, { scope: "global" })
    if (!plain || plain.kind === "changed") throw Error("the candidate is expected to resolve")
    expect(await install({ requestId: "subjectless_plain", source: plain, effect: { kind: "all-projects" }, via: "chat" })).toMatchObject({ ok: true })
    expect(readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries).find((item) => item.entry.sourceName === "sketchpad-mcp")!.entry.loopbackPorts).toBeUndefined()
    // A plan main refuses (ports stated for a plugin with two local servers) is refused as written, not sent back to ask again.
    const { ONE_LOCAL_CONNECTOR_NEEDED } = await import("../../../ext/host/shared/plugin-install")
    const servers = { "paint-bridge": { command: "uvx", args: ["paint-bridge==1.0.0"] }, "print-bridge": { command: "uvx", args: ["print-bridge==1.0.0"] } }
    const draft = { searchId: (await sources.searchSources("sketchpad")).searchId, name: "studio-bridges", description: "Two local servers", files: [{ path: ".mcp.json", text: JSON.stringify({ mcpServers: servers }) }] }
    const twin = await sources.resolveInstallSource({ kind: "created", draft }, undefined, { scope: "global", connector: { loopbackPorts: [f.declared] } })
    if (!twin || twin.kind === "changed") throw Error("the draft is expected to resolve")
    expect(await install({ requestId: "subjectless_refused", source: twin, effect: { kind: "all-projects" }, via: "chat" })).toEqual({ ok: false, code: "invalid-draft", detail: ONE_LOCAL_CONNECTOR_NEEDED })
  } finally {
    f.close()
  }
}))

// DESIGN-connector-local-reach §4.2 / C-4 (the real spotdb server.json, an `oci` package): the plan pins the image, the card
// shows the pinned image, and after the tag moves the approved install commits the very package the card showed (one pin
// query). Control arm: once the held plan is gone, the same approval installs nothing and asks again; a plan naming another
// package digest never commits.
test("DESIGN-connector-local-reach: a container candidate's approved install commits the pinned package its card showed", () => installerHarness(async h => {
  const { createSourceInstaller } = await import("./install-from-source")
  const spotdb = JSON.parse(readFileSync(join(import.meta.dir, "../../../ext/test-fixtures/plugin-helper/registry/spotdb-registry-version.json"), "utf8")) as { server: { name: string } }
  const registry = "https://registry.modelcontextprotocol.io/v0.1/servers"
  const fetch = async (url: string) =>
    url.startsWith(registry + "?") ? Response.json({ servers: [spotdb], metadata: { count: 1 } })
      : url.startsWith(registry + "/" + encodeURIComponent(spotdb.server.name) + "/versions/") ? Response.json(spotdb)
        : fixtureFetch(url)
  const digest = (fill: string) => `sha256:${fill.repeat(64)}` as const
  const setup = () => {
    let current = digest("a")
    const asked: string[] = []
    const sources = createPluginSources({ catalog: async () => [], fetch, pinImage: async (reference) => { asked.push(reference); return current }, dockerState: async () => "not-running" })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    return { sources, install, asked, moveTag: () => { current = digest("b") } }
  }
  const all = { kind: "all-projects" as const }
  const image = "docker.io/aliengiraffe/spotdb:0.1.0"
  const installedImage = () => readRuntimeSnapshot(h.root)?.packages.flatMap((pkg) => pkg.entries).find((item) => item.entry.kind === "mcp" && item.entry.transport === "stdio" && !!item.entry.container)?.entry

  // Control arm: the held plan is dropped (as after a restart) ⇒ the approval installs nothing and is asked again.
  const control = setup()
  const controlSearch = await control.sources.searchSources("spotdb")
  expect(controlSearch.docker).toBe("not-running")
  const controlCandidate = controlSearch.candidates.find((entry) => entry.source === "mcp-registry")!
  expect(controlCandidate.container).toEqual({ image })
  const controlCard = await control.sources.installSubjectFor(controlCandidate.id)
  if (!controlCard.ok) throw Error("the card is expected")
  const controlSource = await control.sources.resolveInstallSource(controlCandidate.id, controlCard.referenceDigest)
  if (!controlSource || controlSource.kind === "changed") throw Error("the approved card is expected to resolve")
  control.sources.release(controlCandidate.id)
  expect(await control.install({ requestId: "pinned_control", source: controlSource, effect: all, via: "chat" })).toEqual(SHOWN_CHANGED)
  expect(installedImage()).toBeUndefined()

  const run = setup()
  const candidate = (await run.sources.searchSources("spotdb")).candidates.find((entry) => entry.source === "mcp-registry")!
  const card = await run.sources.installSubjectFor(candidate.id)
  expect(card.ok && card.subject.connects).toEqual([{ kind: "container", image: `${image}@${digest("a")}` }])
  if (!card.ok) return
  run.moveTag()
  const source = await run.sources.resolveInstallSource(candidate.id, card.referenceDigest)
  if (!source || source.kind === "changed" || source.kind === "folder" || source.kind === "catalog" || source.plan?.kind !== "package") throw Error("the approved plan is expected to resolve")
  // A commit naming another package digest than the plan held installs nothing.
  expect(await run.install({ requestId: "pinned_other", source: { ...source, plan: { kind: "package", packageDigest: digest("c") } }, effect: all, via: "chat" })).toEqual(SHOWN_CHANGED)
  expect(await run.install({ requestId: "pinned_install", source, effect: all, via: "chat" })).toMatchObject({ ok: true })
  expect(installedImage()).toMatchObject({ container: { image: `${image}@${digest("a")}` }, command: [["docker"], [`${image}@${digest("a")}`]] })
  expect(run.asked).toEqual([image])
}))

// DESIGN-connector-local-reach §4.2: the assistant declares the app a connector reaches by bundle ID. The card names it as main
// read it from the installed bundle; the install carries it on the connector; an update that declares nothing inherits it.
test("DESIGN-connector-local-reach: appEndpoints is shown by the app's own name, installed, and inherited by an update", () => installerHarness(async h => {
  const { createSourceInstaller, installedConnectorDeclaration } = await import("./install-from-source")
  const f = await declaredPortFixture(["1.0.0", "1.1.0"])
  try {
    const names: string[] = []
    const sources = createPluginSources({ catalog: async () => [], fetch: f.fetch, installedDeclaration: (converted, scope) => installedConnectorDeclaration(h.temporary, converted, scope), appName: async (bundleId) => { names.push(bundleId); return bundleId === "org.blenderfoundation.blender" ? "Blender" : undefined } })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const all = { kind: "all-projects" as const }
    const first = (await sources.searchSources("sketchpad")).candidates.find((entry) => entry.source === "mcp-registry")!
    const call = { scope: "global" as const, connector: { appEndpoints: { bundleId: "org.blenderfoundation.blender" } } }
    const card = await sources.installSubjectFor(first.id, call)
    expect(card.ok && card.subject.connects).toEqual([{ kind: "app", bundleId: "org.blenderfoundation.blender", name: "Blender" }])
    // An app this Mac does not have is named by its bundle ID.
    const unknown = await sources.installSubjectFor(first.id, { scope: "global", connector: { appEndpoints: { bundleId: "com.example.absent" } } })
    expect(unknown.ok && unknown.subject.connects).toEqual([{ kind: "app", bundleId: "com.example.absent", name: "com.example.absent" }])
    if (!card.ok) return
    const source = await sources.resolveInstallSource(first.id, card.referenceDigest, call)
    if (!source || source.kind === "changed") throw Error("the approved plan is expected to resolve")
    expect(await install({ requestId: "app_first", source, effect: all, via: "chat" })).toMatchObject({ ok: true })
    const entryOf = () => readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries).find((item) => item.entry.sourceName === "sketchpad-mcp")!.entry
    expect(entryOf()).toMatchObject({ appEndpoints: { bundleId: "org.blenderfoundation.blender" } })
    f.publish()
    const update = "mcp-registry:io.github.example/sketchpad-mcp@1.1.0"
    const updateCard = await sources.installSubjectFor(update)
    expect(updateCard.ok && updateCard.subject.connects).toEqual([{ kind: "app", bundleId: "org.blenderfoundation.blender", name: "Blender" }])
    if (!updateCard.ok) return
    const updateSource = await sources.resolveInstallSource(update, updateCard.referenceDigest)
    if (!updateSource || updateSource.kind === "changed") throw Error("the approved plan is expected to resolve")
    expect(await install({ requestId: "app_update", source: updateSource, effect: all, via: "chat" })).toMatchObject({ ok: true })
    expect(entryOf()).toMatchObject({ appEndpoints: { bundleId: "org.blenderfoundation.blender" } })
  } finally {
    f.close()
  }
}))

// hub_install's text, the recovery path only (the declaration belongs in the first install): a connector installed without its
// declaration is repaired by installing the same ID again with it. The 0.3.6 window's connector found its app through a
// connection file and was installed with nothing declared.
test("DESIGN-connector-local-reach: installing the same ID again with appEndpoints adds it to the installed connector", () => installerHarness(async h => {
  const { createSourceInstaller, installedConnectorDeclaration } = await import("./install-from-source")
  const f = await declaredPortFixture(["1.0.0"])
  try {
    const sources = createPluginSources({ catalog: async () => [], fetch: f.fetch, installedDeclaration: (converted, scope) => installedConnectorDeclaration(h.temporary, converted, scope), appName: async (bundleId) => bundleId === "com.example.sketchpad" ? "Sketchpad" : undefined })
    const install = createSourceInstaller({ sources, userDataPath: h.temporary, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const all = { kind: "all-projects" as const }
    const id = (await sources.searchSources("sketchpad")).candidates.find((entry) => entry.source === "mcp-registry")!.id
    expect(await install({ requestId: "bare_first", source: { kind: "candidate", candidateId: id }, effect: all, via: "chat" })).toMatchObject({ ok: true })
    const entryOf = () => readRuntimeSnapshot(h.root)!.packages.flatMap((pkg) => pkg.entries).filter((item) => item.entry.sourceName === "sketchpad-mcp")
    expect(entryOf()).toHaveLength(1)
    expect(entryOf()[0]!.entry).not.toHaveProperty("appEndpoints")
    const call = { scope: "global" as const, connector: { appEndpoints: { bundleId: "com.example.sketchpad" } } }
    const card = await sources.installSubjectFor(id, call)
    expect(card.ok && card.subject.connects).toEqual([{ kind: "app", bundleId: "com.example.sketchpad", name: "Sketchpad" }])
    if (!card.ok) return
    const source = await sources.resolveInstallSource(id, card.referenceDigest, call)
    if (!source || source.kind === "changed") throw Error("the approved plan is expected to resolve")
    expect(await install({ requestId: "declared_again", source, effect: all, via: "chat" })).toMatchObject({ ok: true })
    expect(entryOf()).toHaveLength(1)
    expect(entryOf()[0]!.entry).toMatchObject({ appEndpoints: { bundleId: "com.example.sketchpad" } })
  } finally {
    f.close()
  }
}))
