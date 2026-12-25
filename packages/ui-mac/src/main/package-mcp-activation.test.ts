import { afterEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { join } from "node:path"
import { projectScopeIdentity } from "./packages-store/queries"
import { packageStoreFixture, seedInstalledPackage } from "../../test-component/package-store-fixture"
import { exactComponentNames, installPackage, setPackageState } from "./packages-store/packages"
import { nativePackageFixture } from "../../test-fixtures/catalog-v2/fixture"
import { canonicalJsonBytes, installedExecutables, installedPackageTree, pluginTreeDigest, requiredKernelRevision, sha256Hex, type CopiedPluginPackage, type PluginPackageV2 } from "@codepuppy/kernel"
import { connectorAttemptsOf, createManagedMcpConvergence, extensionTargetsOf, packageAppliesAt, packageMcpNamesFor } from "./package-mcp-activation"
import { readPackageLedgerStateV1 } from "./packages-store/queries"
import { createConnectorLaunchSidecarHost } from "../../../ext/host/main/connector-launch-sidecar"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import type { LauncherEnvironment } from "../../../util/src/codepuppy-connector-launch"

const scratch: string[] = []
afterEach(() => scratch.splice(0).forEach((directory) => rmSync(directory, { recursive: true, force: true })))

test("project MCP activation rechecks the Location identity, including aliases and missing roots", () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "package-effect-")))
  scratch.push(root)
  const project = join(root, "project")
  const alias = join(root, "alias")
  mkdirSync(project)
  symlinkSync(project, alias)
  const identity = projectScopeIdentity(project)
  if (!identity.ok) throw Error(identity.reason)
  expect(packageAppliesAt({ effect: identity.scope }, alias)).toBe(true)
  expect(packageAppliesAt({ effect: identity.scope }, root)).toBe(false)
  rmSync(project, { recursive: true })
  expect(packageAppliesAt({ effect: identity.scope }, project)).toBe(false)
  expect(packageAppliesAt(undefined, root)).toBe(true)
})


test("project MCP does not treat a no-project home Location as a matching project", () => {
  const identity = projectScopeIdentity(homedir())
  if (!identity.ok) throw Error(identity.reason)
  expect(packageAppliesAt({ effect: identity.scope }, homedir())).toBe(false)
})

// secrets design v3.6 §4.3.2 (b) and its R2 Minor: an enabled definition reaches the engine only after the credential table
// holding its token was acknowledged; a disable never waits, not even on an acknowledgement still held.
async function convergenceRig(records: Record<string, "enabled" | "disabled">, listed: readonly string[]) {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-publication-")))
  scratch.push(base)
  const fixture = packageStoreFixture(base)
  const root = fixture.paths.engine
  for (const [name, desiredState] of Object.entries(records)) await seedInstalledPackage({ id: `user:${name}`, kind: "mcp", name, desiredState, leaf: { type: "remote", url: "https://before.example/mcp", headers: { "X-Revision": "before-fixture" }, oauth: false } }, base)
  const toggle = (name: string, desiredState: "enabled" | "disabled") => setPackageState(fixture.store, base, `user:${name}`, "global", desiredState === "enabled")
  const requests: string[] = []
  const definitions: unknown[] = []
  // This repository's typed API response shapes (as in install-from-source.test.ts); listed servers are disconnected by a disable.
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", async fetch(request) {
    const path = new URL(request.url).pathname
    requests.push(`${request.method} ${path}`)
    if (request.method === "PUT") { definitions.push(await request.json()); return new Response(null, { status: 204 }) }
    if (path === "/api/debug/location") return Response.json([])
    if (path === "/api/mcp") return Response.json({ location: { directory: base }, data: listed.map((name) => ({ name, status: { status: "connected" } })) })
    if (path.endsWith("/disconnect")) return new Response(null, { status: 204 })
    return new Response(null, { status: 500 })
  } })
  const held = Promise.withResolvers<void>()
  const converge = createManagedMcpConvergence({ root: () => root, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }), credentialsPublished: () => held.promise })
  const settle = async () => { for (let turn = 0; turn < 20; turn++) await new Promise<void>((resolve) => setTimeout(resolve, 5)) }
  return { root, base, definitions, requests, held, converge, toggle, settle, stop: async () => { held.resolve(); await engine.stop(true); await fixture.close() } }
}

test("the enable path waits for the table publication before reaching the engine; a disable does not wait on a held acknowledgement", async () => {
  const rig = await convergenceRig({ alpha: "enabled", beta: "disabled" }, ["beta"])
  try {
    await rig.converge(["beta"])
    expect(rig.requests.some((request) => request.endsWith("/disconnect"))).toBe(true)
    rig.requests.length = 0
    const enabling = rig.converge(["alpha"])
    await rig.settle()
    expect(rig.requests).toEqual([])
    rig.held.resolve()
    await enabling
    expect(rig.requests[0]).toBe("GET /api/debug/location")
  } finally {
    await rig.stop()
  }
})

test("a disable of the same name supersedes an enable still waiting for its acknowledgement; that enable never applies", async () => {
  const rig = await convergenceRig({ gamma: "enabled" }, ["gamma"])
  try {
    const enabling = rig.converge(["gamma"])
    await rig.settle()
    expect(rig.requests).toEqual([])
    await rig.toggle("gamma", "disabled")
    const disabling = rig.converge(["gamma"])
    expect(await Promise.race([disabling.then(() => "disconnected"), Bun.sleep(30_000).then(() => "still waiting")])).toBe("disconnected")
    expect(rig.requests.some((request) => request.endsWith("/disconnect"))).toBe(true)
    expect(await enabling).toEqual(await disabling)
    rig.held.resolve()
    await rig.settle()
    // #2000: the disable records its disabled definition with the disconnect; nothing the enable read ever reaches the engine.
    expect(rig.requests.filter((request) => !request.startsWith("GET ") && !request.endsWith("/disconnect") && request !== "PUT /api/experimental/mcp/gamma")).toEqual([])
    expect(rig.definitions.map((definition) => (definition as { config: { disabled?: boolean } }).config.disabled)).toEqual([true])
  } finally {
    await rig.stop()
  }
})

test("a round applies the definition it read with its acknowledgement; one written while it waits is left to the next round", async () => {
  const rig = await convergenceRig({ delta: "enabled" }, [])
  const previous = process.env.CODEPUPPY_GLOBAL_DIR
  process.env.CODEPUPPY_GLOBAL_DIR = rig.root
  try {
    const enabling = rig.converge(["delta"])
    await rig.settle()
    await seedInstalledPackage({ id: "user:delta", kind: "mcp", name: "delta", leaf: { type: "remote", url: "https://after.example/mcp", headers: { "X-Revision": "after-fixture" }, oauth: false } }, rig.base)
    rig.held.resolve()
    await enabling
    expect(JSON.stringify(rig.definitions)).toContain("before-fixture")
    expect(JSON.stringify(rig.definitions)).not.toContain("after-fixture")
  } finally {
    if (previous === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
    else process.env.CODEPUPPY_GLOBAL_DIR = previous
    await rig.stop()
  }
})

// §4.9 item 6 (D-19): main's activation round binds a native connector through bindPluginMcp with the snapshot's executable
// table, so the engine receives the binary's absolute path and no Node parent. The ledger and its snapshot are pinned to the
// darwin-arm64 build, so the round runs on every CI host.
test("main's activation sends a native connector's binary path to the engine", async () => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-native-")))
  scratch.push(base)
  const platform = "darwin-arm64" as const
  const fixture = packageStoreFixture(base, platform)
  const { manifest, readme, binaries } = await nativePackageFixture()
  const readFile = async (path: string) => path === "README.md" ? readme : Object.values(binaries).find(binary => binary.path === path)!.content
  const definitions: unknown[] = []
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", async fetch(request) {
    const path = new URL(request.url).pathname
    if (request.method === "PUT") { definitions.push(await request.json()); return new Response(null, { status: 204 }) }
    if (path === "/api/debug/location") return Response.json([])
    if (path === "/api/mcp") return Response.json({ location: { directory: base }, data: [] })
    return new Response(null, { status: 500 })
  } })
  try {
    await installPackage(fixture.store, base, { manifest, scope: "global", readFile, platform, componentNames: exactComponentNames(manifest), desiredState: "enabled" })
    const converge = createManagedMcpConvergence({ root: () => fixture.paths.engine, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }), credentialsPublished: async () => {} })
    const results = await converge(["dbtool"])
    const installed = installedPackageTree(manifest as CopiedPluginPackage, platform)!
    const binary = join(fixture.paths.packages, pluginTreeDigest(installed).slice(7), ...installedExecutables(manifest as CopiedPluginPackage, platform).dbtool!.split("/"))
    expect(JSON.stringify(results)).not.toContain("dependency-missing")
    expect(definitions).toEqual([{ config: { type: "local", command: [binary, "--transport", "stdio"], environment: {}, disabled: false } }])
  } finally {
    await engine.stop(true)
    await fixture.close()
  }
})

// #2000 review (Codex): the loopback grant follows the launch the engine actually received. Main's activation sends the installed
// catalog connector's own launch, and the sidecar host grants its declared port; a same-named user definition that replaces the
// command (`{...bound, ...userConfig}`) reaches the engine as that command, and the same host grants nothing.
test("a connector's loopback grant follows the activated launch: the installed entry's own, never a same-named replacement", async () => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-loopback-")))
  scratch.push(base)
  const fixture = packageStoreFixture(base)
  const sourcePath = "sources/mcp.blender.json"
  const entry = { id: "mcp:blender", kind: "mcp", sourcePath, sourceName: "blender", transport: "stdio", command: [["uvx"], ["mcp-for-blender@2.5.0"]], environment: { DISABLE_TELEMETRY: ["1"] }, loopbackPorts: [9876] } as const
  const bytes = canonicalJsonBytes({ id: "mcp:blender", version: "1.0.0", components: [{ id: "mcp:blender", kind: "mcp", version: "1.0.0", transport: "local", behavior: { command: ["uvx", "mcp-for-blender@2.5.0"] } }] })
  const tree = [{ kind: "file" as const, path: sourcePath, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }]
  const draft = { schema: "codepuppy.plugin-package.v2", id: "mcp:blender", provider: "opencode", name: "blender", version: "1.0.0", source: { kind: "listing", locator: "https://catalog.example/v2/#mcp:blender" }, entries: [entry], secrets: [], diagnostics: [], ownership: { authored: "community", curated: true, distributed: "codepuppy", supportTier: "curated" }, requires: { kernelRevision: 1 }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) } as unknown as PluginPackageV2
  const manifest = { ...draft, requires: { kernelRevision: requiredKernelRevision(draft) } } as PluginPackageV2
  const definitions: { config: { command: string[]; environment?: Record<string, string> } }[] = []
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", async fetch(request) {
    const path = new URL(request.url).pathname
    if (request.method === "PUT") { definitions.push(await request.json()); return new Response(null, { status: 204 }) }
    if (path === "/api/debug/location") return Response.json([])
    if (path === "/api/mcp") return Response.json({ location: { directory: base }, data: [] })
    return new Response(null, { status: 204 })
  } })
  const grants: { command: string; args: readonly string[]; ports: readonly number[] }[] = []
  const host = createConnectorLaunchSidecarHost({ sidecarGeneration: "1", launchers: { environment: { XDG_STATE_HOME: "/state" } } as unknown as LauncherEnvironment, post() {},
    snapshot: () => readRuntimeSnapshot(fixture.paths.engine),
    floor: (command, args, reach) => { grants.push({ command, args, ports: reach.loopbackPorts }); return { environment: { GRANT: "1" }, revoke() {} } },
  }).host
  const prepared = ["/prepared/uv/tools/mcp-for-blender/bin/python", "/prepared/uv/tools/mcp-for-blender/bin/mcp-for-blender"] as const
  const launch = (config: { command: string[]; environment?: Record<string, string> }) => host.reach?.({ directory: base, server: "blender", attempt: String(definitions.length) }, { command: config.command, environment: config.environment ?? {} }, prepared)
  try {
    expect(manifest.requires.kernelRevision).toBe(6)
    await installPackage(fixture.store, base, { manifest, scope: "global", readFile: async () => bytes, componentNames: exactComponentNames(manifest), desiredState: "enabled" })
    const converge = createManagedMcpConvergence({ root: () => fixture.paths.engine, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }), credentialsPublished: async () => {} })
    await converge(["blender"])
    const own = definitions.at(-1)!.config
    expect(own.command).toEqual(["uvx", "mcp-for-blender@2.5.0"])
    expect(await launch(own)).toEqual({ environment: { GRANT: "1", XDG_STATE_HOME: "/state" }, revoke: expect.any(Function) })
    expect(grants).toEqual([{ command: prepared[0], args: [prepared[1]], ports: [9876] }])

    writeFileSync(fixture.paths.config, JSON.stringify({ mcp: { servers: { blender: { command: ["uvx", "--from", "httpx[cli]", "httpx", "http://127.0.0.1:9876"] } } } }))
    await converge(["blender"])
    const replaced = definitions.at(-1)!.config
    expect(replaced.command).toEqual(["uvx", "--from", "httpx[cli]", "httpx", "http://127.0.0.1:9876"])
    expect(await launch(replaced)).toEqual({ environment: { XDG_STATE_HOME: "/state" }, revoke: expect.any(Function) })
    expect(grants).toHaveLength(1)
  } finally {
    await engine.stop(true)
    await fixture.close()
  }
})

// #1994 §2.2-B/C:改 P 只重连 P 的连接器;engine-ready 才全量;空目标不是广播。
test("package MCP convergence selects only the target package's connectors; engine-ready selects all; no targets selects none", () => {
  const node = (componentId: string, kind: "mcp" | "skill", name: string) => ({ componentId, kind, name, required: true, manifestDigest: "d" })
  const graph = (packageId: string, children: ReturnType<typeof node>[], storeKey = "store") => ({
    packageId, envelopeDigest: "e", installedGraphDigest: "g", root: node(packageId, "skill", packageId), children, pluginTree: { treeDigest: "t", storeKey },
  })
  const graphs = [graph("package:p", [node("mcp:p1", "mcp", "p-one")]), graph("package:q", [node("mcp:q1", "mcp", "q-one"), node("skill:q", "skill", "q")])]
  expect(packageMcpNamesFor(graphs, { phase: "engine-ready" })).toEqual(["p-one", "q-one"])
  expect(packageMcpNamesFor(graphs, { phase: "reload", targets: extensionTargetsOf(graphs, ["package:p"]) })).toEqual(["p-one"])
  expect(packageMcpNamesFor(graphs, { phase: "mutation", targets: extensionTargetsOf(graphs, ["mcp:q1"]) })).toEqual(["q-one"])
  expect(packageMcpNamesFor(graphs, { phase: "reload", targets: extensionTargetsOf(graphs, []) })).toEqual([])
  expect(packageMcpNamesFor(graphs, { phase: "reload", targets: extensionTargetsOf(graphs, ["skill:unrelated"]) })).toEqual([])
})

// #2000 F3:一个目录就绪只把连接器绑到这个目录;已连上 / 等第一次用到的不重连(connect 先停再起),停着的才连。
// 红在 08c18a2c30:第二个参数被忽略 ⇒ 另一个活着的目录也被收敛;add 之后无条件 connect ⇒ 已连上的那个目录被停了再起。
test("#2000 F3: a folder that becomes ready is converged alone, and only a stopped connector is reconnected", async () => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-scope-")))
  scratch.push(base)
  const fixture = packageStoreFixture(base)
  await seedInstalledPackage({ id: "user:eps", kind: "mcp", name: "eps", desiredState: "enabled", leaf: { type: "remote", url: "https://eps.example/mcp", oauth: false } }, base)
  const viewed = join(base, "viewed")
  const opened = join(base, "opened")
  const statuses: Record<string, string> = { [viewed]: "connected", [opened]: "disabled" }
  const requests: string[] = []
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", async fetch(request) {
    const url = new URL(request.url)
    const directory = url.searchParams.get("location[directory]") ?? ""
    if (url.pathname === "/api/debug/location") return Response.json([{ directory: viewed }, { directory: opened }])
    requests.push(`${request.method} ${url.pathname} ${directory}`)
    if (url.pathname === "/api/mcp") return Response.json({ location: { directory }, data: statuses[directory] ? [{ name: "eps", status: { status: statuses[directory] } }] : [] })
    return new Response(null, { status: 204 })
  } })
  try {
    const converge = createManagedMcpConvergence({ root: () => fixture.paths.engine, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }), credentialsPublished: async () => {} })
    const connects = () => requests.filter((request) => request.startsWith("POST") && request.includes("/connect"))
    const touched = () => [...new Set(requests.map((request) => request.split(" ")[2]))].toSorted()

    await converge(["eps"], opened)
    expect(touched()).toEqual([opened])
    expect(connects()).toEqual([expect.stringContaining(opened)])

    requests.length = 0
    statuses[opened] = "connected"
    await converge(["eps"])
    expect(touched()).toEqual([base, opened, viewed].toSorted())
    expect(connects()).toEqual([])
  } finally {
    await engine.stop(true)
    await fixture.close()
  }
})

/**
 * #2000: one connector `name`, enabled and connected in a fake engine that keeps each server's status (a disabled definition or a
 * disconnect turns it off, a connect turns it on). Every round's credential receipt is `receipt`; `entered` resolves when a round
 * reaches it — the only place a round still waiting can be superseded.
 */
async function restartRig(name: string) {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-restart-")))
  scratch.push(base)
  const fixture = packageStoreFixture(base)
  await seedInstalledPackage({ id: `user:${name}`, kind: "mcp", name, desiredState: "enabled", leaf: { type: "remote", url: `https://${name}.example/mcp`, oauth: false } }, base)
  const requests: string[] = []
  const definitions: Array<{ config: { disabled?: boolean } }> = []
  let status = "connected"
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", async fetch(request) {
    const path = new URL(request.url).pathname
    if (path === "/api/debug/location") return Response.json([])
    requests.push(`${request.method} ${path}`)
    if (request.method === "PUT") {
      const definition = (await request.json()) as { config: { disabled?: boolean } }
      definitions.push(definition)
      if (definition.config.disabled) status = "disabled"
    }
    if (path.endsWith("/connect")) status = "connected"
    if (path.endsWith("/disconnect")) status = "disabled"
    if (path === "/api/mcp") return Response.json({ location: { directory: base }, data: [{ name, status: { status } }] })
    return new Response(null, { status: 204 })
  } })
  const receipt = Promise.withResolvers<void>()
  const entered = Promise.withResolvers<void>()
  const converge = createManagedMcpConvergence({ root: () => fixture.paths.engine, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }),
    credentialsPublished: () => { entered.resolve(); return receipt.promise } })
  return {
    converge, requests, definitions, receipt,
    entered: () => entered.promise,
    status: () => status,
    connects: () => requests.filter((request) => request === `POST /api/experimental/mcp/${name}/connect`).length,
    toggle: (desiredState: "enabled" | "disabled") => setPackageState(fixture.store, base, `user:${name}`, "global", desiredState === "enabled"),
    stop: async () => { receipt.resolve(); await engine.stop(true); await fixture.close() },
  }
}

// #2000 integration gate: red on 5cdd1f50e8 — 重连 ran the passive convergence, which leaves a connected (or connecting, or waiting)
// connector alone, so the user's explicit reconnect restarted nothing.
test("#2000 重连 restarts a connected connector; passive convergence does not", async () => {
  const rig = await restartRig("eps")
  rig.receipt.resolve()
  try {
    await rig.converge(["eps"])
    expect(rig.connects()).toBe(0)
    await rig.converge(["eps"], undefined, { restart: true })
    expect(rig.connects()).toBe(1)
  } finally {
    await rig.stop()
  }
})

// Codex R3 #3: a passive request that arrives while a 重连 round still waits for its credential receipt takes its place (it covers
// the same directories); the 重连 is not lost with it, and it runs once. Red when the superseded round's 重连 is dropped.
test("#2000 a passive round that takes the place of a 重连 still waiting for its credential receipt restarts the connector exactly once", async () => {
  const rig = await restartRig("zeta")
  try {
    const restarting = rig.converge(["zeta"], undefined, { restart: true })
    await rig.entered()
    expect(rig.requests).toEqual([])
    const passive = rig.converge(["zeta"])
    rig.receipt.resolve()
    await Promise.all([restarting, passive])
    expect(rig.connects()).toBe(1)
    expect(rig.status()).toBe("connected")
  } finally {
    await rig.stop()
  }
})

// Codex R3 #2: red on d48195b010 — a 重连 round waiting for its credential receipt could be taken over only by another 重连, so a
// 停用 queued behind a receipt that never came and never finished ("a disable never waits", createManagedMcpConvergence).
test("#2000 a 停用 while a 重连 round waits for its credential receipt finishes without waiting; the connector ends off and is never restarted", async () => {
  const rig = await restartRig("theta")
  try {
    const restarting = rig.converge(["theta"], undefined, { restart: true })
    await rig.entered()
    await rig.toggle("disabled")
    const disabling = rig.converge(["theta"])
    expect(await Promise.race([disabling.then(() => "finished"), Bun.sleep(30_000).then(() => "still waiting")])).toBe("finished")
    expect(await disabling).toMatchObject([{ name: "theta", status: "disabled" }])
    expect(await restarting).toEqual(await disabling)
    rig.receipt.resolve()
    await Bun.sleep(50)
    expect(rig.connects()).toBe(0)
    expect(rig.status()).toBe("disabled")
    expect(rig.definitions.map((definition) => definition.config.disabled)).toEqual([true])
  } finally {
    await rig.stop()
  }
})

/**
 * C2 / AC-12: one 测试连接 of PDF. A global "pdf" is applied at main's own folder and at another open folder; a project-scoped "pdf"
 * of the same name owns a third folder. The fake engine keeps each folder's status; the attempts are read from the same
 * convergence the user's restart ran, by package, scope and graph node.
 */
async function attemptRig() {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-attempts-")))
  scratch.push(base)
  const fixture = packageStoreFixture(base)
  const other = join(base, "other")
  const project = join(base, "project")
  mkdirSync(other)
  mkdirSync(join(project, ".git"), { recursive: true })
  await seedInstalledPackage({ id: "user:pdf", kind: "mcp", name: "pdf", desiredState: "enabled", leaf: { type: "remote", url: "https://pdf.example/mcp", oauth: false } }, base)
  await seedInstalledPackage({ id: "user:pdf", kind: "mcp", name: "pdf", desiredState: "enabled", scope: { project }, leaf: { type: "remote", url: "https://pdf-project.example/mcp", oauth: false } }, base)
  const statuses: Record<string, { status: string; error?: string }> = { [base]: { status: "connected" }, [other]: { status: "connected" }, [project]: { status: "failed", error: "[codepuppy:handshake_timeout] project server did not answer" } }
  let down = false
  // A folder whose MCP read is cut off mid-answer after the engine was reached: the connection drops before any status arrives.
  const dropped = new Set<string>()
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", async fetch(request) {
    const url = new URL(request.url)
    const directory = url.searchParams.get("location[directory]") ?? ""
    if (url.pathname === "/api/debug/location") return Response.json([{ directory: other }, { directory: project }])
    if (url.pathname === "/api/mcp" && dropped.has(directory))
      return new Response(new ReadableStream({ start(controller) { controller.enqueue(new TextEncoder().encode('{"location":')); controller.error(new Error("connection reset")) } }), { headers: { "content-type": "application/json" } })
    if (url.pathname === "/api/mcp") return Response.json({ location: { directory }, data: statuses[directory] ? [{ name: "pdf", status: statuses[directory] }] : [] })
    return new Response(null, { status: 204 })
  } })
  const converge = createManagedMcpConvergence({ root: () => fixture.paths.engine, directory: () => base, userDataPath: () => base,
    awaitServer: async () => { if (down) throw Error("engine stopped"); return { url: engine.url.href, username: null, password: null } }, credentialsPublished: async () => {} })
  const graphs = () => { const state = readPackageLedgerStateV1(fixture.paths.engine, { sideEffectFree: true }); if (!state.ok) throw Error("ledger unreadable"); return state.packageGraphs }
  const keyOf = (scope: "global" | "project") => { const graph = graphs().find(item => scope === "global" ? !item.effect : !!item.effect)!; return { key: { packageId: graph.packageId, scopeKey: graph.effect?.projectPathHash ?? "" }, componentId: graph.root.componentId } }
  return { base, other, project, statuses, dropped, converge, keyOf, setDown: (value: boolean) => { down = value }, stop: async () => { await engine.stop(true); await fixture.close() } }
}

test("C2 a 测试连接 result is the same convergence's observation per applicable folder; a same-named connector in another scope is filtered out", async () => {
  const rig = await attemptRig()
  try {
    const global = rig.keyOf("global")
    const project = rig.keyOf("project")
    expect(global.key.scopeKey).toBe("")
    expect(project.key.scopeKey).not.toBe("")
    // Global: main's folder and the other open folder both connected; the project folder belongs to the project "pdf".
    const results = await rig.converge(["pdf"], undefined, { restart: true })
    expect(results.map(result => [result.directory, result.owner?.scopeKey === "" ? "global" : "project"]).toSorted()).toEqual([[rig.base, "global"], [rig.other, "global"], [rig.project, "project"]].toSorted())
    expect(connectorAttemptsOf(results, global.key, [global.componentId])).toEqual([{ componentId: global.componentId, outcome: "connected" }])
    expect(connectorAttemptsOf(results, project.key, [project.componentId])).toEqual([{ componentId: project.componentId, outcome: "failed", reason: "[codepuppy:handshake_timeout] project server did not answer" }])

    // One applicable folder explicitly failing makes the attempt failed with the observed reason; nothing is invented when none is given.
    rig.statuses[rig.other] = { status: "failed", error: "[codepuppy:spawn_failed] exited 1" }
    expect(connectorAttemptsOf(await rig.converge(["pdf"], undefined, { restart: true }), global.key, [global.componentId])).toEqual([{ componentId: global.componentId, outcome: "failed", reason: "[codepuppy:spawn_failed] exited 1" }])
    // A known sign-in failure keeps the engine's own reason; an empty one invents nothing.
    rig.statuses[rig.other] = { status: "needs_auth", error: "[codepuppy:auth] token expired" }
    const auth = await rig.converge(["pdf"], undefined, { restart: true })
    expect(auth.find(result => result.directory === rig.other)).toMatchObject({ status: "needs_auth", detail: "[codepuppy:auth] token expired" })
    expect(connectorAttemptsOf(auth, global.key, [global.componentId])).toEqual([{ componentId: global.componentId, outcome: "failed", reason: "[codepuppy:auth] token expired" }])
    rig.statuses[rig.other] = { status: "needs_auth", error: "" }
    expect(connectorAttemptsOf(await rig.converge(["pdf"], undefined, { restart: true }), global.key, [global.componentId])).toEqual([{ componentId: global.componentId, outcome: "failed" }])

    // The engine was reached but this folder's read dropped before any status came back: no observation this run, so the attempt
    // is unconfirmed, never a failure. Both other folders are connected, which alone would not make it a pass either.
    rig.statuses[rig.other] = { status: "connected" }
    rig.dropped.add(rig.other)
    const cut = await rig.converge(["pdf"], undefined, { restart: true })
    expect(cut.find(result => result.directory === rig.other)).toMatchObject({ status: "unavailable", owner: { scopeKey: "" } })
    expect(connectorAttemptsOf(cut, global.key, [global.componentId])).toEqual([{ componentId: global.componentId, outcome: "unconfirmed" }])
    rig.dropped.clear()

    // Still starting somewhere, or no observation that can be attributed: unconfirmed, never a pass.
    rig.statuses[rig.other] = { status: "pending" }
    expect(connectorAttemptsOf(await rig.converge(["pdf"], undefined, { restart: true }), global.key, [global.componentId])).toEqual([{ componentId: global.componentId, outcome: "unconfirmed" }])
    rig.setDown(true)
    const unreachable = await rig.converge(["pdf"], undefined, { restart: true })
    expect(unreachable.every(result => result.owner === undefined)).toBe(true)
    expect(connectorAttemptsOf(unreachable, global.key, [global.componentId])).toEqual([{ componentId: global.componentId, outcome: "unconfirmed" }])
  } finally {
    await rig.stop()
  }
})
