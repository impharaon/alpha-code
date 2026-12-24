import { catalogFixture } from "../../test-fixtures/catalog-v2/fixture"
import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { normalizeEngineConfigDocument } from "../../test-component/codepuppy-bootstrap-fixture"
import { readCredentialTable, credentialLayout } from "../../../ext/host/main/codepuppy-secret-files"
// Real main/sidecar/ext/engine; pinned third-party bytes are only parsed, never executed.
// GitHub's authenticated transport uses the repository's echo MCP fixture, not a real account.
import { afterAll, beforeAll, beforeEach, expect, mock, test } from "bun:test"
import { createHash } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { engineSandbox, assertEngineSandboxed } from "../../test-component/engine-sandbox"
import { publishPluginDataHome } from "./plugin-package-data"
import { installedPackages } from "./packages-store/queries"
import { entrypointsFetch, provenance, verifyEntrySamples } from "../../test-fixtures/plugin-helper/entrypoints/fixture"
import type { PackageNotRunningV1 } from "../../../ext/host/shared/plugin-install"
import type { Running } from "../../test-component/codepuppy-engine"
import type { InstallOutcomeV1 } from "../../../ext/host/shared/plugin-install"
import type { PackageAuthorizationResultV1 } from "../shared/package-admission"
import type { SourceSearchResultV1, PreparePluginSourceResultV1 } from "./plugin-sources"
// codepuppySidecar.receive also takes the write-scope reader and the package-manager handler; these cases send neither request.
const unexpectedSidecarCall = (): never => { throw Error("unexpected main-side write-scope or package-manager request") }

const sandbox = engineSandbox()
// server.ts publishes the generation's engine data home before main installs anything (#1776 793de9eb96, plugin-package-data.ts);
// these cases drive main's installer without server.ts, so they publish the sandbox engine's data home the same way.
publishPluginDataHome(sandbox.data)
const nativeFetch = globalThis.fetch
const previousCwd = process.cwd()
const handlers = new Map<string, (event: unknown, ...args: unknown[]) => unknown>()
const listeners = new Set<(event: { data: unknown }) => void>()
const wire: unknown[] = []
const logs: unknown[] = []
const consoleOriginal = { log: console.log, warn: console.warn, error: console.error }
for (const method of ["log", "warn", "error"] as const) console[method] = (...args: unknown[]) => { logs.push(args) }
const TOKEN = "invalid-bc5-local-transport-canary"
let selectedDirectory = ""
let root = ""
let ledgerFixture: ReturnType<typeof import("../../test-component/package-store-fixture").packageStoreFixture>
let running: Running | undefined
let model: Awaited<ReturnType<(typeof import("../../test-component/codepuppy-engine"))["scriptedModel"]>>
let host: ReturnType<(typeof import("../../test-component/codepuppy-engine"))["codepuppyEngine"]>
let main: ReturnType<(typeof import("./ext-ipc"))["registerExtIpcHandlers"]>
let echo: ReturnType<(typeof import("../../../core/test/fixture/mcp-echo"))["echoMcpHandler"]>
let nativeLoads = 0
const monitoredPaths: string[] = []
let toolCalls = 0
const transport: unknown[] = []
let stopWatching: (() => void) | undefined
const projectFiles = { "opencode.json": "{\"mcp\":{}}\n", "AGENTS.md": "BC5 project byte sentinel\n" }
const invoke = async <T>(channel: string, ...args: unknown[]) => {
  const handler = handlers.get(channel)
  if (!handler) throw Error("Missing desktop IPC " + channel)
  return await handler({ sender: { id: 1, on() {}, once() {} } }, ...args) as T
}
async function until(check: () => Promise<boolean>, label: string) {
  for (const deadline = Date.now() + 15_000; ; await Bun.sleep(25)) {
    if (await check()) return
    if (Date.now() >= deadline) throw Error("Did not settle: " + label)
  }
}
const send = (method: string, route: string, body?: unknown) => running!.send(method, route, body)
const loaded = async () => {
  const plugins = (await send("GET", "/api/plugin")).json.data as Array<{ id: string; state: { status: string } }>
  return ["codepuppy.ext", "opencode.config.skill", "test.engine-probe"].every(id => plugins.some(plugin => plugin.id === id && plugin.state.status === "active"))
}
const ready = () => until(loaded, "loaded desktop Location")
const skills = async () => (await send("GET", "/api/skill")).json.data as Array<{ id: string; name: string; content: string }>
async function ledger() {
  const { readPackageLedgerStateV1 } = await import("./packages-store/queries")
  const state = readPackageLedgerStateV1(root)
  if (!state.ok) throw Error("Unreadable package ledger")
  return state
}
const ctx = () => ({ sessionID: "ses_bc5_entry", messageID: "msg_bc5_entry", agent: "build", id: "call_bc5_entry", signal: new AbortController().signal, progress: async () => {} })
async function chatTools() {
  const { createHubBridge } = await import("../../../ext/src/hub-bridge")
  const { createHubTools } = await import("../../../ext/src/hub-tools")
  const replies = new Set<(event: { data: unknown }) => void>()
  const bridge = createHubBridge({
    postMessage: message => {
      wire.push(message)
      main.codepuppySidecar.receive(message, reply => {
        wire.push(reply)
        for (const listener of replies) listener({ data: reply })
      }, unexpectedSidecarCall, unexpectedSidecarCall)
    },
    on: (_event, listener) => { replies.add(listener) },
  }, { log: () => {} })
  // I-10:生产里 askInstall 由执行闸给(plugin.ts 的 policy.askInstall),这里只走取源/安装入口链,审批视为已允许;
  // 审批本身由 packages/ext/src/plugin-host.test.ts 的 I-10 用例判。
  return createHubTools(bridge, { location: { directory: host.projectDirectory } } as never, async () => {})
}
async function chatSearch(query: string) {
  const tool = (await chatTools()).find(tool => tool.name === "codepuppy_hub_search")!
  const result = await tool.execute({ query }, ctx() as never)
  return JSON.parse(result.content as string) as SourceSearchResultV1
}
async function chatInstall(id: string) {
  const tool = (await chatTools()).find(tool => tool.name === "codepuppy_hub_install")!
  const result = await tool.execute({ id }, ctx() as never)
  expect(result).toMatchObject({ metadata: { stage: "committed" } })
  return (result.metadata as { packageId: string }).packageId
}
async function sourceInstall(candidateId: string) {
  const outcome = await invoke<InstallOutcomeV1>("ext-install-from-source", {
    requestId: "bc5_" + crypto.randomUUID(), source: { kind: "candidate", candidateId }, effect: { kind: "all-projects" }, via: "hub",
  })
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true)
  if (!outcome.ok) throw Error(outcome.detail)
  return outcome.packageId
}
function unchangedProject() {
  for (const [file, content] of Object.entries(projectFiles)) expect(readFileSync(join(host.projectDirectory, file), "utf8")).toBe(content)
  expect(readdirSync(host.projectDirectory).sort()).toEqual(Object.keys(projectFiles).sort())
}

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
  await verifyEntrySamples()
  const { echoMcpHandler } = await import("../../../core/test/fixture/mcp-echo")
  echo = echoMcpHandler()
  globalThis.fetch = (async (input, init) => {
    const request = new Request(input, init)
    const url = new URL(request.url)
    if (url.hostname === "127.0.0.1" || url.hostname === "localhost") return nativeFetch(request)
    if (url.hostname === "api.githubcopilot.com") {
      transport.push({ method: request.method, authorized: request.headers.get("authorization") === `Bearer ${TOKEN}` })
      if (request.headers.get("authorization") !== `Bearer ${TOKEN}`) return new Response(null, { status: 401, headers: { "www-authenticate": "Bearer" } })
      if (request.method === "POST" && (await request.clone().json() as { method?: string }).method === "tools/call") toolCalls++
      const response = await echo.fetch(request)
      transport.push({ status: response.status })
      return response
    }
    // Controlled 401 transport stand-in; this does not verify live Figma reachability or OAuth.
    if (url.hostname === "mcp.figma.com") return new Response(null, { status: 401, headers: { "www-authenticate": "Bearer" } })
    return entrypointsFetch(request.url)
  }) as typeof fetch
  mock.module("electron", () => ({
    ipcMain: { handle: (channel: string, handler: (event: unknown, ...args: unknown[]) => unknown) => handlers.set(channel, handler) },
    BrowserWindow: class { static fromWebContents() { return undefined } },
    dialog: { showOpenDialog: async () => ({ canceled: !selectedDirectory, filePaths: selectedDirectory ? [selectedDirectory] : [] }), showMessageBox: async () => { throw Error("Install must not ask for confirmation") } },
  }))
  mock.module("./logging", () => ({ getLogger: () => ({ log: (...args: unknown[]) => logs.push(args), warn: (...args: unknown[]) => logs.push(args), error: (...args: unknown[]) => logs.push(args) }) }))
  mock.module("./ipc", () => ({ pickedFiles: { read: async () => { throw Error("Unexpected picked-file read") } } }))
  const advisory = await import("./ext-advisory-gate")
  mock.module("./ext-advisory-gate", () => ({ ...advisory, makeAdvisoryGate: () => () => ({ allowed: true }) }))
  const remote = await import("./remote-catalog")
  mock.module("./remote-catalog", () => ({ ...remote, readCachedCatalog: () => null, refreshRemoteCatalog: async () => remote.evaluateRemoteCatalogPackages({ source: "remote", catalog: catalogFixture(), version: "bc5", fetchedAt: provenance.fetchedAt, via: "channel-dev", channel: "dev", snapshotDigest: "b".repeat(64) }) }))
  const processPort = process as unknown as { parentPort: unknown }
  processPort.parentPort = {
    on: (_event: string, listener: (event: { data: unknown }) => void) => listeners.add(listener),
    off: (_event: string, listener: (event: { data: unknown }) => void) => listeners.delete(listener),
    postMessage: (message: Parameters<typeof main.codepuppySidecar.receive>[0]) => { wire.push(message); main?.codepuppySidecar.receive(message, () => {}, unexpectedSidecarCall, unexpectedSidecarCall) },
  }
  const { codepuppyEngine, scriptedModel } = await import("../../test-component/codepuppy-engine")
  model = scriptedModel()
  host = codepuppyEngine({ sandbox, name: "plugin-entrypoints", modelBaseURL: model.baseURL, projectFiles, filewatcher: true })
  process.chdir(host.projectDirectory)
  const { codepuppyBootstrap } = await import("@opencode/util/codepuppy-bootstrap")
  root = codepuppyBootstrap().paths.globalRoot
  const { initCodePuppyEnvironment, environmentFromMutableRoot } = await import("../../../ext/host/main/codepuppy-environment")
  delete process.env.CODEPUPPY_GLOBAL_DIR
  initCodePuppyEnvironment({ userDataPath: host.userData, isPackaged: false, channel: "dev", appDataDir: sandbox.root, baseRoot: environmentFromMutableRoot(root)!.casBaseRoot, homeDir: sandbox.home })
  // main creates the default workspace before every fork (server.ts, the fence planner's `defaultWorkspace`); its managed MCP
  // convergence (ext-ipc) addresses that directory, and a location reload cannot rebuild a Location whose directory is missing.
  const { ensureUserWorkspaceDir } = await import("./codepuppy-user-workspace")
  expect(ensureUserWorkspaceDir()).not.toBeNull()
  const { publishInProcessEngine } = await import("../../../ext/host/main/in-process-engine")
  publishInProcessEngine(request => running!.fetch(request))
  const { registerExtIpcHandlers } = await import("./ext-ipc")
  ledgerFixture = (await import("../../test-component/package-store-fixture")).packageStoreFixture(host.userData)
  main = registerExtIpcHandlers(host.userData, "dev", async () => ({ url: running!.url, username: "opencode", password: "cp-plugin-entrypoints" }), sandbox.home, undefined, async () => undefined)
  main.codepuppySidecar.attach(message => { wire.push(message); for (const listener of listeners) listener({ data: message }) })
  await main.ledgerReady
  const { injectCodePuppyConfig } = await import("../../../ext/host/main/codepuppy-config-injection")
  const { watchExplicitSources, writeEngineConfigForFork } = await import("./engine-explicit-config")
  // 与生产同序(SPEC-engine-config-fence BR-03):main 写显式文件并起监听,sidecar 再注入
  const explicit = writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: (codepuppyBootstrap()).paths.userData }).tables), normalizeEngineConfigDocument).watch
  const injection = injectCodePuppyConfig(host.userData, join(sandbox.root, "plugin-entrypoints-ext"), "stable", codepuppyBootstrap().paths.userConfig ?? null)
  stopWatching = watchExplicitSources({ ...explicit, log: line => logs.push(line) })
  // Pass the existing embedder transport explicitly; Effect's default fetch may predate
  // this suite's override. The config, ext, database and probe still come from the real harness.
  const { startEngine } = await import("../../../ext/engine/engine-embed")
  const { buildEngineServerOptions } = await import("../../../ext/host/main/engine-server-options")
  const { withEngineAuthorization, engineAuthorization } = await import("../../../ext/host/main/engine-authorization")
  const { engineProjectTrust } = await import("../../../ext/host/main/engine-project-trust")
  const engine = await startEngine({ ...buildEngineServerOptions({ hostname: "127.0.0.1", port: 0, password: "cp-plugin-entrypoints", engineVersion: "test", databasePath: host.slot.databasePath, configDirectory: host.slot.configDirectory, config: { content: JSON.stringify(host.content), file: injection.config.file }, models: { fetch: false }, filewatcher: true, platform: process.platform }), fetch: globalThis.fetch }, { packageManagerEnvironment: {}, projectTrust: engineProjectTrust })
  const dispatch = withEngineAuthorization(engine.dispatch, "cp-plugin-entrypoints")
  running = {
    url: engine.url, authorization: engineAuthorization("cp-plugin-entrypoints"), fetch: dispatch, close: engine.close,
    send: async (method, route, body) => {
      const response = await dispatch(new Request("http://codepuppy-sidecar.invalid" + route, { method, headers: { "x-opencode-directory": encodeURIComponent(host.projectDirectory), "content-type": "application/json" }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) }))
      const raw = await response.text()
      return { status: response.status, json: raw ? JSON.parse(raw) : undefined }
    },
  }
  await ready()
  // Intercept every matching import before any module code can execute. The positive control
  // proves this monitor sees the actual pinned native entry, then installs must yield zero hits.
  const nativeEntryFilter = new RegExp("^" + sandbox.root.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + "/.*dist/index\\.js$")
  Bun.plugin({ name: "bc5-native-entry-monitor", setup(builder) { builder.onLoad({ filter: nativeEntryFilter }, async args => {
    monitoredPaths.push(args.path)
    // Both input and managed package paths stay inside the sandbox; engine dependencies do not.
    expect(createHash("sha256").update(await Bun.file(args.path).bytes()).digest("hex")).toBe(nativeEntryDigest)
    nativeLoads++
    return { contents: "export default {}", loader: "js" }
  }) } })
  const candidate = (await main.pluginSources.searchSources(provenance.opencode.name)).candidates.find(candidate => candidate.source === "opencode-npm")!
  const capture = await main.pluginSources.captureCandidate(candidate.id)
  if (!capture.ok) throw Error(capture.detail)
  if (capture.capture.materialization !== "copy") throw Error("an npm package capture is a copied tree")
  const directory = join(sandbox.root, "real-npm-folder")
  for (const node of capture.capture.nodes.filter(node => node.kind === "file")) {
    const file = join(directory, node.path)
    mkdirSync(dirname(file), { recursive: true })
    writeFileSync(file, await capture.capture.readFile(node.path))
  }
  nativeEntryDigest = createHash("sha256").update(readFileSync(join(directory, "dist/index.js"))).digest("hex")
  const control = join(sandbox.root, "native-positive-control", "dist/index.js")
  mkdirSync(dirname(control), { recursive: true })
  writeFileSync(control, readFileSync(join(directory, "dist/index.js")))
  // A distinct module path keeps Bun's import cache from suppressing a later accidental
  // load of the actual folder entry; the onLoad monitor replaces bytes before execution.
  await import(control)
  expect(nativeLoads).toBe(1)
  nativeLoads = 0
  selectedDirectory = directory
}, 60_000)

let nativeEntryDigest = ""
beforeEach(ready)
afterAll(async () => {
  stopWatching?.()
  await running?.close()
  await ledgerFixture?.close()
  model?.stop()
  await echo?.close()
  globalThis.fetch = nativeFetch
  process.chdir(previousCwd)
  Object.assign(console, consoleOriginal)
})

async function verifyOpenCodeLifecycle(packageId: string, unsupported: PackageNotRunningV1) {
  const state = await ledger()
  expect(state.packageGraphs).toHaveLength(1)
  const graph = state.packageGraphs[0]!
  expect(graph.packageId).toBe(packageId)
  expect(graph.notRunning).toContainEqual(unsupported)
  const names = state.records.filter(record => record.kind === "skill").map(record => record.name).sort()
  expect(names.length).toBeGreaterThan(30)
  const inventory = async () => (await skills()).filter(skill => names.includes(skill.name))
  try {
    await until(async () => await loaded() && (await inventory()).length === names.length, "all installed OpenCode skills available")
  } catch (error) {
    throw Error(String(error) + JSON.stringify({ expected: names, actual: (await skills()).map(skill => skill.name), reloads: wire.filter(message => (message as { type?: string }).type?.includes("reload")), plugin: (await send("GET", "/api/plugin")).json.data }))
  }
  expect((await inventory()).map(skill => skill.name).sort()).toEqual(names)
  expect((await inventory()).every(skill => skill.content.length > 20)).toBe(true)
  const { probe } = await import("../../test-component/codepuppy-engine")
  const session = await send("POST", "/api/session", { agent: "build", permissions: [{ action: "*", resource: "*", effect: "allow" }] })
  expect(session.status).toBe(200)
  const selected = (await inventory())[0]!
  const skillContext = { ...ctx(), sessionID: session.json.data.id }
  const skillTool = () => probe().ctx.tool.list().then((tools: Array<{ name: string; execute: (input: unknown, context: unknown) => Promise<{ content: string; metadata: { name: string } }> }>) => tools.find(tool => tool.name === "skill")!)
  const instruction = await (await skillTool()).execute({ id: selected.id }, skillContext)
  expect(instruction.metadata.name).toBe(selected.name) // OpenCode 2.6.7 names the skill in the metadata only
  // A whole package lists the skill file as written (frontmatter included, as for Claude packages); the tool returns its body.
  expect(instruction.content).toContain(selected.content.replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n/, "").trim())
  // AC-14 (docs/specs/local-plugin-install/plan.md r3): the content transaction returns disabled first and activation enables
  // it one event turn later, so the enabled state is read after the skills became available, not from the post-install snapshot.
  expect((await ledger()).records.every(record => record.desiredState === "enabled")).toBe(true)
  expect(nativeLoads).toBe(0)
  const exclusivePaths = state.records.flatMap(record => record.files ?? [])
  expect(exclusivePaths.length).toBeGreaterThan(0)
  expect(await invoke("ext-set-package-state", { packageId, state: "disabled" })).toMatchObject({ ok: true })
  try {
    await until(async () => await loaded() && (await inventory()).length === 0, "OpenCode skills off")
  } catch (error) {
    throw Error(String(error) + JSON.stringify({ root, records: (await ledger()).records.map(record => ({ name: record.name, desiredState: record.desiredState })), allow: JSON.parse(readFileSync(ledgerFixture.paths.runtimeSnapshot, "utf8")), explicitSkills: JSON.parse(readFileSync(host.injection.config.file!, "utf8")).skills, actual: (await inventory()).map(skill => skill.name) }))
  }
  expect(await inventory()).toEqual([])
  await expect((await skillTool()).execute({ id: selected.id }, skillContext)).rejects.toThrow()
  expect(await invoke("ext-set-package-state", { packageId, state: "enabled" })).toMatchObject({ ok: true })
  await until(async () => await loaded() && (await inventory()).length === names.length, "OpenCode skills back on")
  // DESIGN-v033-core-reliability §4.4:移除后的技能收敛由 main 在账本提交时发起,渲染进程不再补发重载。
  expect(await invoke("ext-uninstall-package", packageId)).toMatchObject({ ok: true })
  await until(async () => await loaded() && (await inventory()).length === 0, "OpenCode skills removed")
  expect(await inventory()).toEqual([])
  expect((await ledger()).packageGraphs).toEqual([])
  expect((await ledger()).records).toEqual([])
  for (const path of exclusivePaths) expect(existsSync(path)).toBe(false)
  expect(nativeLoads).toBe(0)
  unchangedProject()
}

test("BC5 chat refuses pinned native code before consent and creates no installed graph", async () => {
  const found = await chatSearch(provenance.opencode.name)
  const candidate = found.candidates.find(candidate => candidate.source === "opencode-npm")!
  const tool = (await chatTools()).find(tool => tool.name === "codepuppy_hub_install")!
  const result = await tool.execute({ id: candidate.id }, ctx() as never)
  expect(result).toMatchObject({ metadata: { stage: "failed" }, content: "not installed: consent-required" })
  expect((await ledger()).packageGraphs).toEqual([])
  expect(nativeLoads).toBe(0)
  unchangedProject()
}, 90_000)

test("BC5 the folder picker refuses native code before consent and creates no installed graph", async () => {
  expect(selectedDirectory).not.toBe("")
  const prepared = await invoke<PreparePluginSourceResultV1>("ext-prepare-plugin-source", { kind: "folder" })
  if (!prepared.ok || prepared.prepared.kind !== "package") throw Error(JSON.stringify(prepared))
  expect(await invoke<InstallOutcomeV1>("ext-install-from-source", {
    requestId: "bc5_" + crypto.randomUUID(), source: { kind: "candidate", candidateId: prepared.prepared.candidateId }, effect: { kind: "all-projects" }, via: "hub",
  })).toMatchObject({ ok: false, code: "consent-required" })
  expect((await ledger()).packageGraphs).toEqual([])
  expect(nativeLoads).toBe(0)
  unchangedProject()
}, 90_000)

test("BC5 the Git address pins the same OpenCode version and installs whole-package skills", async () => {
  const prepared = await invoke<PreparePluginSourceResultV1>("ext-prepare-plugin-source", { kind: "git", url: provenance.opencode.repository + "/tree/" + provenance.opencode.commit })
  if (!prepared.ok || prepared.prepared.kind !== "package") throw Error(JSON.stringify(prepared))
  const converted = await main.pluginSources.convertCandidate(prepared.prepared.candidateId)
  expect(converted.ok && converted.package.version).toBe("3.0.6")
  expect(converted.ok && converted.capture.source.commit).toBe(provenance.opencode.commit)
  await verifyOpenCodeLifecycle(await sourceInstall(prepared.prepared.candidateId), { kind: "definition", sourceName: "index.js", reason: "missing-entry" })
}, 90_000)

test("BC5 standalone official Registry GitHub uses main-owned credentials, runtime tools, off and removal", async () => {
  const found = await chatSearch("io.github.github/github-mcp-server")
  const candidate = found.candidates.find(candidate => candidate.source === "mcp-registry")!
  expect(candidate.publisher).toEqual({ kind: "github", account: "github" })
  const packageId = await chatInstall(candidate.id)
  expect(packageId).toBe("mcpreg:github-mcp-server")
  expect((await ledger()).packageGraphs).toMatchObject([{ source: { kind: "mcp-registry", serverName: candidate.name, version: "2.1.0" } }])
  const account = await invoke<PackageAuthorizationResultV1>("ext-package-authorization", packageId)
  if (!account.ok) throw Error(account.reason)
  expect(account.items).toMatchObject([{ kind: "secret", saved: false }])
  expect(await invoke("ext-save-package-secrets", { packageId, secrets: { [account.items[0]!.prerequisiteId]: TOKEN } })).toMatchObject({ ok: true })
  const { layoutPaths } = await import("../../../ext/host/main/user-data-layout")
  const secretRoot = layoutPaths(host.userData).mcpSecrets
  const tokenFiles: string[] = []
  const scan = (directory: string): void => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const file = join(directory, entry.name)
      if (entry.isDirectory()) scan(file)
      if (entry.isFile() && readFileSync(file).includes(TOKEN)) tokenFiles.push(file)
    }
  }
  scan(secretRoot)
  expect(tokenFiles.length).toBe(1)
  const { probe } = await import("../../test-component/codepuppy-engine")
  // c6197943ad: the Registry server's MCP is installed under the product's package-scoped host name, which is its tools' namespace.
  const namespace = installedPackages().find(pkg => pkg.manifest.id === packageId)!.entries.find(item => item.entry.kind === "mcp" && item.entry.sourceName === "github-mcp-server")!.hostName
  const tools = async () => (await probe().ctx.tool.list()).filter((tool: { options?: { namespace?: string } }) => tool.options?.namespace === namespace)
  try {
    await until(async () => (await tools()).length === 1, "Registry GitHub protocol fixture tool")
  } catch (error) {
    throw Error(String(error) + JSON.stringify({ nativeLoads, monitoredPaths, transport, mcp: (await send("GET", "/api/mcp")).json.data, tools: (await probe().ctx.tool.list()).map((tool: { name: string; options: unknown }) => ({ name: tool.name, options: tool.options })) }))
  }
  const session = await send("POST", "/api/session", { agent: "build", permissions: [{ action: "*", resource: "*", effect: "allow" }] })
  expect(session.status).toBe(200)
  const called = await (await tools())[0]!.execute({}, { ...ctx(), sessionID: session.json.data.id })
  expect(called.content).toBeDefined()
  expect(toolCalls).toBe(1)
  expect(await invoke("ext-set-package-state", { packageId, state: "disabled" })).toMatchObject({ ok: true })
  await until(async () => (await tools()).length === 0, "Registry tool off")
  expect(await invoke("ext-uninstall-package", packageId)).toMatchObject({ ok: true })
  expect(await tools()).toEqual([])
  for (const file of tokenFiles) expect(existsSync(file)).toBe(false)
  expect((await ledger()).packageGraphs).toEqual([])
  for (const surface of [wire, logs, await invoke("ext-installed-packages"), await ledger(), readFileSync(codepuppyBootstrap().paths.userConfig!, "utf8")]) expect(JSON.stringify(surface)).not.toContain(TOKEN)
  unchangedProject()
}, 90_000)

test("BC5 Figma plugin and explicitly official MCP requests install only their verified recorded target", async () => {
  // Judge only what this case installs: graphs another case left behind (e.g. after its own failure) are not this case's result.
  const existing = new Set((await ledger()).packageGraphs.map(graph => graph.packageId))
  const own = async () => (await ledger()).packageGraphs.filter(graph => !existing.has(graph.packageId))
  const plugin = await chatSearch(provenance.figma.queries[0]!)
  expect(plugin.candidates[0]).toMatchObject({ source: "claude-marketplace", name: "figma" })
  const pluginId = await chatInstall(plugin.candidates[0]!.id)
  expect(pluginId).toBe("claude:figma")
  const installed = await own()
  expect(installed).toHaveLength(1)
  expect(installed[0]!.source).toMatchObject({ kind: "marketplace", ecosystem: "claude", commit: provenance.figma.pluginCommit })
  expect(await invoke("ext-uninstall-package", pluginId)).toMatchObject({ ok: true })
  const official = await invoke<SourceSearchResultV1>("ext-sources-search", provenance.figma.queries[1]!)
  expect(official.candidates).toHaveLength(1)
  expect(official.candidates[0]).toMatchObject({ source: "mcp-registry", name: "com.figma.mcp/mcp" })
  const packageId = await sourceInstall(official.candidates[0]!.id)
  expect(await own()).toMatchObject([{ packageId, source: { kind: "mcp-registry", serverName: "com.figma.mcp/mcp", version: "1.0.3" } }])
  const { readMcpLeafStrict } = await import("./ext-config")
  const graph = (await own())[0]!
  expect(readMcpLeafStrict([graph.root, ...graph.children].find(node => node.kind === "mcp")!.name)).toMatchObject({ ok: true, value: { url: "https://mcp.figma.com/mcp" } })
  const account = await invoke<PackageAuthorizationResultV1>("ext-package-authorization", packageId)
  expect(account.ok && account.items.some(item => item.kind === "mcp-oauth" && !item.authenticated)).toBe(true)
  expect(await invoke("ext-uninstall-package", packageId)).toMatchObject({ ok: true })
  expect(await own()).toEqual([])
  unchangedProject()
}, 90_000)
