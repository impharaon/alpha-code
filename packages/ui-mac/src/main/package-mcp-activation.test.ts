import { afterEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { join } from "node:path"
import { projectScopeIdentity } from "./packages-store/queries"
import { packageStoreFixture, seedInstalledPackage } from "../../test-component/package-store-fixture"
import { exactComponentNames, installPackage, setPackageState } from "./packages-store/packages"
import { nativePackageFixture } from "../../test-fixtures/catalog-v2/fixture"
import { installedExecutables, installedPackageTree, pluginTreeDigest, type CopiedPluginPackage } from "@codepuppy/kernel"
import { createManagedMcpConvergence, extensionTargetsOf, packageAppliesAt, packageMcpNamesFor } from "./package-mcp-activation"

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
    expect(await Promise.race([disabling.then(() => "disconnected"), Bun.sleep(1000).then(() => "still waiting")])).toBe("disconnected")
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

// #2000 integration gate: red on 5cdd1f50e8 — 重连 ran the passive convergence, which leaves a connected (or connecting, or waiting)
// connector alone, so the user's explicit reconnect restarted nothing. A 重连 round restarts every enabled connector it reaches; a
// passive round still does not, and a passive request arriving meanwhile does not take the 重连 round's place.
test("#2000 重连 restarts a connected connector; passive convergence does not, nor does it take over a running 重连", async () => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-restart-")))
  scratch.push(base)
  const fixture = packageStoreFixture(base)
  await seedInstalledPackage({ id: "user:eps", kind: "mcp", name: "eps", desiredState: "enabled", leaf: { type: "remote", url: "https://eps.example/mcp", oauth: false } }, base)
  const requests: string[] = []
  const gate = { open: Promise.resolve() as Promise<void> }
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", async fetch(request) {
    const url = new URL(request.url)
    if (url.pathname === "/api/debug/location") return Response.json([])
    requests.push(`${request.method} ${url.pathname}`)
    if (request.method === "PUT") await gate.open
    if (url.pathname === "/api/mcp") return Response.json({ location: { directory: base }, data: [{ name: "eps", status: { status: "connected" } }] })
    return new Response(null, { status: 204 })
  } })
  try {
    const converge = createManagedMcpConvergence({ root: () => fixture.paths.engine, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }), credentialsPublished: async () => {} })
    const connects = () => requests.filter((request) => request === "POST /api/experimental/mcp/eps/connect").length

    await converge(["eps"])
    expect(connects()).toBe(0)
    await converge(["eps"], undefined, { restart: true })
    expect(connects()).toBe(1)

    // A passive request while the 重连 round is applying runs after it; the restart still happens.
    const held = Promise.withResolvers<void>()
    gate.open = held.promise
    const restarting = converge(["eps"], undefined, { restart: true })
    for (let turn = 0; turn < 50 && !requests.includes("PUT /api/experimental/mcp/eps"); turn++) await Bun.sleep(5)
    requests.length = 0
    const passive = converge(["eps"])
    held.resolve()
    await Promise.all([restarting, passive])
    expect(connects()).toBe(1)
  } finally {
    await engine.stop(true)
    await fixture.close()
  }
})
