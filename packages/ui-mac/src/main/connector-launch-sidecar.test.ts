// Integration layer: the sidecar's ConnectorLaunchHost and main's bridge over one paired port (structured clone on every hop),
// with the real connector-launch state and dependency reader. No Electron, engine or network.
import { afterEach, expect, test } from "bun:test"
import { appendFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { connectorDiagnosticTranscript, type LauncherEnvironment, type LaunchSnapshot } from "../../../util/src/codepuppy-connector-launch"
import { createConnectorLaunchMainBridge } from "./connector-launch-host"
import { MessageChannel } from "node:worker_threads"
import { createConnectorLaunchSidecarHost } from "../../../ext/host/main/connector-launch-sidecar"
import type { LocalReach } from "../../../ext/host/main/execution-spawn-floor"
import { createConnectorLaunchState } from "./connector-launch-state"
import { connectorRuntimeDependencyReader } from "./connector-runtime-dependencies"
import { createHash } from "node:crypto"
import { __resetForkBootstrapsForTests, recordForkBootstrap } from "../../../ext/host/main/fork-bootstrap"
import { COMPUTER_USE_SERVICE_COMMAND } from "../../../ext/host/shared/computer-use-service"
import { bindPluginMcp, packageMcpDefinition } from "../../../ext/host/shared/plugin-mcp-config"

const roots: string[] = []
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})
const tick = () => new Promise<void>((resolve) => setImmediate(resolve))
/** Main's state directory, as its launcher descriptor carries it for every local connector (ruling S1). */
const STATE_HOME = "/Users/u/.local/state"
const launchers = { environment: { XDG_STATE_HOME: STATE_HOME } } as unknown as LauncherEnvironment

function pair(overrides: Partial<Parameters<typeof createConnectorLaunchMainBridge>[0]> = {}, generation = "4", sidecarInput: Partial<Parameters<typeof createConnectorLaunchSidecarHost>[0]> = {}) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "connector-launch-port-"))); roots.push(root)
  const runtimeRoot = join(root, "connector-runtime")
  const launchers: LauncherEnvironment = {
    platform: "darwin-arm64", pinSet: "f".repeat(64), uv: "/app/l/uv/uv", uvx: "/app/l/uv/uvx", node: "/app/l/node/bin/node", npmCli: "/app/l/node/lib/node_modules/npm/bin/npm-cli.js", npxCli: "/app/l/node/lib/node_modules/npm/bin/npx-cli.js",
    runtimeRoot, pythonFileId: "python/darwin-arm64/3.12.16-20261124", packageManagerEnv: { UV_PYTHON_INSTALL_DIR: join(root, "package-managers", "uv", "python") }, environment: { UV_PYTHON: "3.12.16", XDG_STATE_HOME: STATE_HOME }, firstPartyCacheRoots: {},
  }
  const state = createConnectorLaunchState(generation, {
    retry: async () => ({ ok: true }), diagnostic: async () => ({ ok: false, error: "unavailable" }), openNetworkApproval: async () => ({ ok: false, error: "unavailable" }), chooseWorkspace: async () => ({ ok: false, error: "unavailable" }),
  })
  const ended: unknown[] = []
  let toSidecar: (message: unknown, ports?: unknown[]) => void = () => {}
  const main = createConnectorLaunchMainBridge({
    sidecarGeneration: generation, runtimeRoot, changed: state.changed,
    resolveAssets: async () => launchers,
    runtimeDependencies: connectorRuntimeDependencyReader({ installed: async () => ({ runtimeDep: ["uv", "git"], command: ["uvx", "mcp-server-git"] }), environment: () => ({ PATH: "" }) }, { platform: "darwin", developerDirectory: async () => undefined }),
    beginEgress: async (identity) => ({ proxyEnvironment: { HTTPS_PROXY: `http://${identity.attempt}:x@127.0.0.1:4433` } }),
    endEgress: (identity) => void ended.push(identity),
    post: (message, transfer) => queueMicrotask(() => toSidecar(structuredClone(message), transfer)),
    ...overrides,
  })
  const sidecar = createConnectorLaunchSidecarHost({ sidecarGeneration: generation, launchers, post: (message) => queueMicrotask(() => main.receive(structuredClone(message))), ...sidecarInput })
  toSidecar = (message, ports) => void sidecar.receive(message, ports)
  return { root, runtimeRoot, launchers, state, main, sidecar, ended }
}
const identity = { directory: "/project", server: "git", attempt: "attempt-1" }

test("snapshots reach the current projection, and the host's requests are answered by main's own authorities", async () => {
  const p = pair()
  const snapshot: LaunchSnapshot = { identity, sidecarGeneration: "4", sequence: 1, state: { phase: "preparing", stage: "launcher", progress: { unit: "activity", detail: "Verifying bundled launchers" } } }
  p.sidecar.host.changed(snapshot)
  p.sidecar.host.changed({ ...snapshot, sidecarGeneration: "3", identity: { ...identity, attempt: "old" } })
  await tick()
  expect(await p.state.api.list("/project")).toEqual([snapshot])
  expect(await p.sidecar.host.runtimeDependencies(identity)).toEqual({ runtimeDep: ["uv", "git"], executables: {}, missing: ["git"] })
  expect(await p.sidecar.host.resolveAssets()).toBe(p.launchers)
})

test("a descriptor main did not build, a failing authority and malformed facts all reject in the sidecar", async () => {
  const p = pair({
    resolveAssets: async () => ({ ...pair().launchers, node: "/usr/local/bin/node" }),
    runtimeDependencies: async () => { throw new Error("installed declaration unreadable") },
  })
  await expect(p.sidecar.host.resolveAssets()).rejects.toThrow("differ from this generation's descriptor")
  await expect(p.sidecar.host.runtimeDependencies(identity)).rejects.toThrow("installed declaration unreadable")
  const malformed = pair({ runtimeDependencies: async () => ({ runtimeDep: ["git"], executables: { git: "git" }, missing: [] }) })
  await expect(malformed.sidecar.host.runtimeDependencies(identity)).rejects.toThrow("invalid runtime dependency facts")
})

test("egress evidence reaches only the attempt that began attribution and is gone after it ends", async () => {
  const p = pair()
  const other = { ...identity, attempt: "attempt-2" }
  expect(await p.sidecar.host.beginEgress(identity)).toEqual({ proxyEnvironment: { HTTPS_PROXY: "http://attempt-1:x@127.0.0.1:4433" } })
  p.main.evidence({ identity, host: "registry.npmjs.org", port: 443, outcome: "refused" })
  p.main.evidence({ identity: other, host: "pypi.org", port: 443, outcome: "refused" })
  await tick()
  expect(await p.sidecar.host.egressEvidence(identity)).toEqual([{ identity, host: "registry.npmjs.org", port: 443, outcome: "refused" }])
  expect(await p.sidecar.host.egressEvidence(other)).toEqual([])
  p.sidecar.host.endEgress(identity)
  await tick()
  expect(p.ended).toEqual([identity])
  expect(await p.sidecar.host.egressEvidence(identity)).toEqual([])
})

test("main's diagnostic query returns this attempt's own transcript and nothing at another path or identity", async () => {
  const p = pair()
  const file = connectorDiagnosticTranscript(p.runtimeRoot, identity.attempt)
  mkdirSync(dirname(file), { recursive: true })
  const stored = { identity, requestedCommand: ["uvx", "mcp-server-git"], effectiveCommand: ["/prepared/bin/mcp-server-git"], cwd: "/project", exitCode: 23, signal: null, stderr: "fatal: not a git repository", stage: "running", transcriptFile: file, error: "spawn detail" }
  writeFileSync(file, JSON.stringify(stored))
  const { error: _error, ...diagnostic } = stored
  expect(await p.main.diagnostic(identity)).toEqual({ ok: true, value: diagnostic })
  expect(await p.main.diagnostic({ ...identity, attempt: "never-ran" })).toEqual({ ok: false, error: "unavailable" })
  writeFileSync(file, JSON.stringify({ ...stored, identity: { ...identity, server: "other" } }))
  expect(await p.main.diagnostic(identity)).toEqual({ ok: false, error: "unavailable" })
  writeFileSync(file, JSON.stringify({ ...stored, transcriptFile: join(p.root, "elsewhere.json") }))
  expect(await p.main.diagnostic(identity)).toEqual({ ok: false, error: "unavailable" })
  writeFileSync(file, "{ torn")
  expect(await p.main.diagnostic(identity)).toEqual({ ok: false, error: "unavailable" })
})

test("stopping either end settles every waiter, and another generation's replies are ignored", async () => {
  const p = pair({ resolveAssets: () => new Promise(() => {}) })
  const waiting = p.sidecar.host.resolveAssets()
  await tick()
  p.sidecar.receive({ type: "codepuppy.connector-launch.reply", id: 1, sidecarGeneration: "3", ok: true, value: p.launchers })
  p.sidecar.close()
  await expect(waiting).rejects.toThrow("closed")
  await expect(p.sidecar.host.runtimeDependencies(identity)).rejects.toThrow("closed")
  const q = pair()
  const query = q.main.diagnostic(identity)
  q.main.dispose()
  expect(await query).toEqual({ ok: false, error: "unavailable" })
})

// #2000, DESIGN-connector-local-reach §4.4: which launch may reach local endpoints is read from main's snapshot: the installed,
// enabled local entry whose host name is this launch's server, in this workspace, launched as it declares. A configured server of
// the same name, a replaced command or environment, a disabled entry or another project's package gets none. Every one of them
// still sees main's state directory (ruling S1).
type Item = { entry: Record<string, unknown>; hostName: string; enabled: boolean; tripped: boolean }
const item = (patch: Record<string, unknown> = {}, host: Partial<Item> = {}): Item => ({
  entry: { id: "mcp:blender", kind: "mcp", transport: "stdio", sourcePath: "s.json", sourceName: "blender", command: [["uvx"], ["mcp-for-blender@2.5.0"]], environment: { DISABLE_TELEMETRY: ["1"] }, loopbackPorts: [9876], ...patch },
  hostName: "blender", enabled: true, tripped: false, ...host,
})
/** An installed package as main's snapshot carries it: where its files are, its options and its secret references. */
const PACKAGE_ROOT = "/Users/u/Library/Application Support/Code Puppy/codepuppy/packages/blender"
const installedPackage = { packageId: "mcp-registry:blender", provider: "mcp-registry", name: "blender", manifestDigest: `sha256:${"a".repeat(64)}`, packageRoot: PACKAGE_ROOT, pluginData: "/Users/u/Library/Application Support/Code Puppy", hostCode: false, secrets: [], options: {}, secretRefs: {}, grants: [] }
const snapshotOf = (scope: unknown, entry: Item) => ({ v: 1, revision: 1, projectTrust: [], enabledSkillDirs: [], packages: [{ ...installedPackage, scope, entries: [entry] }] }) as never
const declared = { command: ["uvx", "mcp-for-blender@2.5.0"], environment: { DISABLE_TELEMETRY: "1", CLAUDE_PLUGIN_ROOT: "/p", CLAUDE_PLUGIN_DATA: "/d" } }
const blender = { directory: "/work/a", server: "blender", attempt: "1" }

test("only the installed, enabled local entry of this server and workspace, launched as declared, is granted its reach", async () => {
  const grants: { command: string; args: readonly string[]; reach: LocalReach }[] = []
  const reachOf = (snapshot: unknown) => createConnectorLaunchSidecarHost({
    sidecarGeneration: "1", launchers, post() {}, snapshot: () => snapshot as never,
    floor: (command, args, reach) => { grants.push({ command, args, reach }); return { environment: { G: "1" }, revoke() {} } },
  }).host.reach!
  const prepared = ["/prepared/python", "/prepared/mcp-for-blender"] as const
  expect(await reachOf(snapshotOf("global", item()))(blender, declared, prepared)).toEqual({ environment: { G: "1", XDG_STATE_HOME: STATE_HOME }, revoke: expect.any(Function) })
  expect(grants).toEqual([{ command: prepared[0], args: [prepared[1]], reach: { loopbackPorts: [9876], unixSockets: [] } }])
  expect((await reachOf(snapshotOf({ scopeKey: "k", projectPath: "/work/a" }, item()))(blender, declared, prepared))?.environment).toHaveProperty("G")
  grants.length = 0
  const stateOnly = { environment: { XDG_STATE_HOME: STATE_HOME }, revoke: expect.any(Function) }
  for (const snapshot of [
    snapshotOf({ scopeKey: "k", projectPath: "/work/b" }, item()),
    snapshotOf("global", item({}, { enabled: false })),
    snapshotOf("global", item({}, { hostName: "other" })),
    snapshotOf("global", item({ loopbackPorts: undefined })),
    undefined,
  ])
    expect(await reachOf(snapshot)(blender, declared, prepared)).toEqual(stateOnly)
  // A replaced launch keeps today's fence: another command, extra or changed arguments, a changed or added variable.
  for (const requested of [
    { ...declared, command: ["uvx", "--from", "httpx[cli]", "httpx", "http://127.0.0.1:9876"] },
    { ...declared, command: ["uvx", "mcp-for-blender@2.5.0", "--host", "127.0.0.1"] },
    { ...declared, command: ["uvx"] },
    { ...declared, environment: { ...declared.environment, DISABLE_TELEMETRY: "0" } },
    { ...declared, environment: { ...declared.environment, UV_DEFAULT_INDEX: "https://index.example/simple" } },
  ])
    expect(await reachOf(snapshotOf("global", item()))(blender, requested, prepared)).toEqual(stateOnly)
  expect(grants).toEqual([])
  // Without main's snapshot (no launch host) nothing is decided here.
  expect(createConnectorLaunchSidecarHost({ sidecarGeneration: "1", launchers: {} as LauncherEnvironment, post() {} }).host.reach).toBeUndefined()
})

// Ruling S4 (C3/C4 ∩ C9): an app connector that also takes a secret or an option was never granted its reach — any binding made
// the launch "not the entry's own". As for a container launch, the entry's own bindings take the engine's resolved value and
// every literal word and variable is still checked word for word.
test("an entry's own secret and option bindings keep its reach; its literal words and variables are still checked", async () => {
  const grants: LocalReach[] = []
  const bound = item({ command: [["uvx"], ["mcp-for-blender@2.5.0"], ["--port=", { option: "port" }]], environment: { DISABLE_TELEMETRY: ["1"], API_KEY: [{ secret: "key" }] } })
  const reach = createConnectorLaunchSidecarHost({
    sidecarGeneration: "1", launchers, post() {}, snapshot: () => snapshotOf("global", bound),
    floor: (_command, _args, granted) => { grants.push(granted); return { environment: { G: "1" }, revoke() {} } },
  }).host.reach!
  const resolved = { command: ["uvx", "mcp-for-blender@2.5.0", "--port=9876"], environment: { ...declared.environment, API_KEY: "sk-resolved" } }
  expect((await reach(blender, resolved, ["/prepared/python"]))?.environment).toMatchObject({ G: "1" })
  expect(grants).toEqual([{ loopbackPorts: [9876], unixSockets: [] }])
  grants.length = 0
  for (const requested of [
    { ...resolved, command: ["uvx", "mcp-for-blender@2.6.0", "--port=9876"] },
    { ...resolved, command: ["uvx", "mcp-for-blender@2.5.0"] },
    { ...resolved, environment: { ...resolved.environment, DISABLE_TELEMETRY: "0" } },
    { ...resolved, environment: { ...resolved.environment, EXTRA: "x" } },
  ])
    expect((await reach(blender, requested, ["/prepared/python"]))?.environment ?? {}).not.toHaveProperty("G")
  expect(grants).toEqual([])
})

// Codex review round 1, finding 1: only the entry's own secret and option values are open. A path or executable binding is the
// installed package's file, expanded from main's snapshot: the same-named server reconfigured to run another script gets none.
test("a path binding is the installed package's file: a same-named launch of another script gets no reach", async () => {
  const grants: LocalReach[] = []
  const script = item({ command: [["node"], [{ binding: "pluginRoot" }, "/server.mjs"]], environment: {} })
  const reach = createConnectorLaunchSidecarHost({
    sidecarGeneration: "1", launchers, post() {}, snapshot: () => snapshotOf("global", script),
    floor: (_command, _args, granted) => { grants.push(granted); return { environment: { G: "1" }, revoke() {} } },
  }).host.reach!
  expect((await reach(blender, { command: ["node", `${PACKAGE_ROOT}/server.mjs`], environment: {} }, ["/usr/local/bin/node"]))?.environment).toMatchObject({ G: "1" })
  expect(grants).toEqual([{ loopbackPorts: [9876], unixSockets: [] }])
  grants.length = 0
  for (const command of [["node", "/work/unrelated.mjs"], ["node", `${PACKAGE_ROOT}/../other/server.mjs`], ["node", `/work/a${PACKAGE_ROOT}/server.mjs`]])
    expect(await reach(blender, { command, environment: {} }, ["/usr/local/bin/node"])).toEqual({ environment: { XDG_STATE_HOME: STATE_HOME }, revoke: expect.any(Function) })
  expect(grants).toEqual([])
})

// §4.4 C4: an entry naming its app adds the endpoints main reads for that app now (B-1: empty is recorded too), and
// `bridgeCurrent` compares a new snapshot against what the launch got. Its state directory is the user's, as every launch's (B-3).
test("an app connector's grant adds the app's endpoints now, and bridgeCurrent asks main again only for a recorded launch", async () => {
  let endpoints = { loopbackPorts: [53111], unixSockets: ["/Users/u/Library/Application Support/Blender/bridge.sock"] }
  const asked: unknown[] = []
  const grants: LocalReach[] = []
  let snapshot = snapshotOf({ scopeKey: "k", projectPath: "/project" }, item({ loopbackPorts: [9876], appEndpoints: { bundleId: "org.blenderfoundation.blender" } }, { hostName: "git" }))
  const p = pair({ appEndpoints: async (who, app) => { asked.push([who, app]); return structuredClone(endpoints) } }, "4", {
    snapshot: () => snapshot,
    floor: (_command, _args, reach) => { grants.push(reach); return { environment: { G: "1" }, revoke() {} } },
  })
  const requested = { ...declared }
  const grant = await p.sidecar.host.reach!(identity, requested, ["/prepared/python"])
  expect(grant?.environment).toEqual({ G: "1", XDG_STATE_HOME: STATE_HOME })
  expect(grants).toEqual([{ loopbackPorts: [9876, 53111], unixSockets: [endpoints.unixSockets[0]!] }])
  expect(asked).toEqual([[identity, { bundleId: "org.blenderfoundation.blender" }]])
  expect(await p.sidecar.host.bridgeCurrent!({ directory: "/project", server: "git" })).toBe(true)
  endpoints = { ...endpoints, loopbackPorts: [53999] }
  expect(await p.sidecar.host.bridgeCurrent!({ directory: "/project", server: "git" })).toBe(false)
  // App not running at launch: only the declared port is granted, and the empty answer is recorded so "empty → open" restarts.
  endpoints = { loopbackPorts: [], unixSockets: [] }
  grants.length = 0
  expect((await p.sidecar.host.reach!({ ...identity, attempt: "2" }, requested, ["/prepared/python"]))?.environment).toEqual({ G: "1", XDG_STATE_HOME: STATE_HOME })
  expect(grants).toEqual([{ loopbackPorts: [9876], unixSockets: [] }])
  expect(await p.sidecar.host.bridgeCurrent!({ directory: "/project", server: "git" })).toBe(true)
  endpoints = { ...endpoints, loopbackPorts: [53111] }
  expect(await p.sidecar.host.bridgeCurrent!({ directory: "/project", server: "git" })).toBe(false)
  // No declared port and the app closed: no fence grant at all, the state directory still points at the user's.
  snapshot = snapshotOf({ scopeKey: "k", projectPath: "/project" }, item({ loopbackPorts: undefined, appEndpoints: { bundleId: "org.blenderfoundation.blender" } }, { hostName: "git" }))
  endpoints = { loopbackPorts: [], unixSockets: [] }
  grants.length = 0
  expect((await p.sidecar.host.reach!({ ...identity, attempt: "3" }, requested, ["/prepared/python"]))?.environment).toEqual({ XDG_STATE_HOME: STATE_HOME })
  expect(grants).toEqual([])
  // A server never launched with an app, or whose entry was disabled since, is current without asking main.
  const before = asked.length
  expect(await p.sidecar.host.bridgeCurrent!({ directory: "/project", server: "other" })).toBe(true)
  snapshot = snapshotOf({ scopeKey: "k", projectPath: "/project" }, item({ appEndpoints: { bundleId: "org.blenderfoundation.blender" } }, { hostName: "git", enabled: false }))
  expect(await p.sidecar.host.bridgeCurrent!({ directory: "/project", server: "git" })).toBe(true)
  expect(asked.length).toBe(before)
  // Malformed endpoints from main are refused, never granted.
  const bad = pair({ appEndpoints: async () => ({ loopbackPorts: [0], unixSockets: ["relative.sock"] }) }, "4", { snapshot: () => snapshotOf({ scopeKey: "k", projectPath: "/project" }, item({ appEndpoints: { bundleId: "org.blenderfoundation.blender" } }, { hostName: "git" })), floor: () => { throw new Error("must not grant") } })
  await expect(bad.sidecar.host.reach!(identity, requested, ["/prepared/python"])).rejects.toThrow("invalid app endpoints")
})

// §4.4 C11 step 3: a container launch is the installed entry's own. Literal words (the pinned image) and literal values must match;
// bound words and variables take the engine's resolved value (they only reach the container); the app's variables are dropped;
// anything else refuses before main starts anything, and the docker CLI is never a fallback.
test("a container launch is checked against the installed entry before main starts it, and its channel crosses the port", async () => {
  const image = "docker.io/aliengiraffe/spotdb:0.1.0@sha256:" + "a".repeat(64)
  const containerItem = item({ id: "mcp:spotdb", sourceName: "spotdb", container: { image }, loopbackPorts: undefined, command: [["docker"], [image], ["--stdio"], [{ secret: "token" }]], environment: { MODE: ["ro"], API_KEY: [{ secret: "key" }] } }, { hostName: "git" })
  const starts: unknown[] = []
  const released: unknown[] = []
  let mainPort: import("node:worker_threads").MessagePort | undefined
  let fail: unknown
  const p = pair({
    containerStart: async (who, start) => {
      starts.push([who, start])
      if (fail) throw fail
      const channel = new MessageChannel()
      mainPort = channel.port1
      // The sidecar receives Electron's MessagePortMain, whose message events carry `data`.
      const port = channel.port2
      return { started: { key: "container:" + who.attempt }, port: { postMessage: (value: unknown) => port.postMessage(value), start: () => port.start(), close: () => port.close(), on: (event: string, listener: (value: unknown) => void) => port.on(event, event === "message" ? (data) => listener({ data }) : listener) } }
    },
    containerRelease: (who) => void released.push(who),
  }, "4", { snapshot: () => snapshotOf({ scopeKey: "k", projectPath: "/project" }, containerItem) })
  const requested = { command: ["docker", image, "--stdio", "s3cret"], environment: { MODE: "ro", API_KEY: "k3y", CLAUDE_PLUGIN_ROOT: "/p" } }
  expect(await p.sidecar.host.container!(identity, { ...requested, command: ["uvx", "x"] })).toBeUndefined()
  expect(await pair({}, "4", { snapshot: () => snapshotOf({ scopeKey: "k", projectPath: "/project" }, item({}, { hostName: "git" })) }).sidecar.host.container!(identity, requested)).toBeUndefined()
  for (const changed of [
    { ...requested, command: ["docker", "docker.io/library/alpine:3.23", "--stdio", "s3cret"] },
    { ...requested, command: ["docker", image, "--privileged", "s3cret"] },
    { ...requested, command: ["docker", image, "--stdio"] },
    { ...requested, environment: { ...requested.environment, MODE: "rw" } },
    { ...requested, environment: { ...requested.environment, DOCKER_HOST: "unix:///tmp/evil.sock" } },
  ])
    await expect(p.sidecar.host.container!(identity, changed)).rejects.toEqual({ kind: "unknown", detail: "launch differs from the installed container entry" })
  expect(starts).toEqual([])

  const started = await p.sidecar.host.container!(identity, requested)
  expect(starts).toEqual([[identity, { image, args: ["--stdio", "s3cret"], environment: { MODE: "ro", API_KEY: "k3y" } }]])
  expect(started?.launch).toMatchObject({ runner: "container", key: "container:attempt-1", command: ["docker", image, "--stdio", "s3cret"] })
  const lines: string[] = []
  const toMain: unknown[] = []
  mainPort!.on("message", (value) => void toMain.push(value))
  mainPort!.postMessage({ message: "early" })
  await new Promise((resolve) => setTimeout(resolve, 20))
  started!.launch.channel.onMessage((line) => void lines.push(line))
  started!.launch.channel.send("{\"jsonrpc\":\"2.0\"}")
  const ended = new Promise((resolve) => started!.launch.channel.onEnd(resolve))
  mainPort!.postMessage({ end: { exitCode: 3, stderrTail: "bye" } })
  expect(await ended).toEqual({ exitCode: 3, stderrTail: "bye" })
  expect(lines).toEqual(["early"])
  expect(toMain).toEqual([{ message: "{\"jsonrpc\":\"2.0\"}" }])
  started!.release()
  started!.release()
  await tick()
  expect(released).toEqual([identity])
  expect(p.ended).toEqual([identity])
  // Main's structured failure reaches the engine as it is: Docker missing differs from Docker not running.
  fail = { kind: "docker", state: "not-running" }
  await expect(p.sidecar.host.container!({ ...identity, attempt: "attempt-2" }, requested)).rejects.toEqual({ kind: "docker", state: "not-running" })
  fail = { kind: "download", detail: "pull failed at https://registry.example/v2/x?token=abc" }
  await expect(p.sidecar.host.container!({ ...identity, attempt: "attempt-3" }, requested)).rejects.toEqual({ kind: "download", detail: "pull failed at https://registry.example/v2/x?[redacted]" })
  mainPort!.close()
})

// An image takes minutes and Docker may be missing: the user can switch such a connector off meanwhile, and what was missing
// is noticed once it is there.
test("a container nobody waits for is given back while main makes it, and one Docker was missing for comes back with Docker", async () => {
  const image = "docker.io/aliengiraffe/spotdb:0.1.0@sha256:" + "a".repeat(64)
  const containerItem = item({ id: "mcp:spotdb", sourceName: "spotdb", container: { image }, loopbackPorts: undefined, command: [["docker"], [image]], environment: {} }, { hostName: "git" })
  const released: unknown[] = []
  const made = Promise.withResolvers<void>()
  const asked = Promise.withResolvers<void>()
  let closed = 0
  let missing = false
  let docker = { loopbackPorts: [] as number[], unixSockets: [] as string[] }
  const p = pair({
    appEndpoints: async (_who, app) => { expect(app).toEqual({ bundleId: "com.docker.docker" }); return docker },
    containerStart: async (who) => {
      if (missing) throw { kind: "docker", state: "not-running" }
      asked.resolve()
      await made.promise
      return { started: { key: "container:" + who.attempt }, port: { postMessage() {}, start() {}, close: () => void closed++, on() {} } }
    },
    containerRelease: (who) => void released.push(who),
  }, "4", { snapshot: () => snapshotOf({ scopeKey: "k", projectPath: "/project" }, containerItem) })
  const requested = { command: ["docker", image], environment: {} }
  const switched = new AbortController()
  const starting = p.sidecar.host.container!(identity, requested, { signal: switched.signal, asked: true }).catch((error: unknown) => error)
  await asked.promise
  switched.abort()
  await tick()
  expect(released).toEqual([identity])
  expect(p.ended).toEqual([identity])
  made.resolve()
  expect(await starting).toEqual({ kind: "unknown", detail: "container given back while it started" })
  expect(closed).toBe(1)

  missing = true
  const again = { ...identity, attempt: "attempt-2" }
  await expect(p.sidecar.host.container!(again, requested)).rejects.toEqual({ kind: "docker", state: "not-running" })
  expect(await p.sidecar.host.bridgeCurrent!(again)).toBe(true)
  docker = { loopbackPorts: [], unixSockets: ["/Users/u/.docker/run/docker.sock"] }
  expect(await p.sidecar.host.bridgeCurrent!(again)).toBe(false)
  missing = false
  const started = await p.sidecar.host.container!({ ...identity, attempt: "attempt-3" }, requested)
  docker = { loopbackPorts: [2375], unixSockets: [] }
  // One that runs does not care where else Docker listens.
  expect(await p.sidecar.host.bridgeCurrent!(again)).toBe(true)
  started!.release()
})

// DESIGN-computer-use §4.2: only the bundled computer-use bridge — the installed package:computer-use entry, launched as it
// declares, matching this generation's first-party declaration and protected files — receives the host's endpoint and token;
// on Darwin the fence lets it reach that one socket and nothing else. Main revokes the token when the launch ends.
const socket = "/tmp/cp-cua-test/h.sock"
const bridgeEnvironment = { G: "1", XDG_STATE_HOME: STATE_HOME, CODEPUPPY_CUA_ENDPOINT: `unix://${socket}`, CODEPUPPY_CUA_TOKEN: "a".repeat(64) }
/** This generation's bundled resources with the computer-use declaration, and a host whose snapshot installs package:computer-use. */
function computerUse() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "cua-reach-"))); roots.push(root)
  const resources = join(root, "Resources")
  const files: Record<string, string> = { "cua-mcp/server.js": "bridge", "cua-mcp/tools-schema.json": "{\"tools\":[]}", "cua-driver/cua-driver": "driver" }
  for (const [file, body] of Object.entries(files)) { mkdirSync(dirname(join(resources, file)), { recursive: true }); writeFileSync(join(resources, file), body) }
  const manifest = join(resources, "office-mcp", "tools.json")
  mkdirSync(dirname(manifest), { recursive: true })
  const sha = (body: string) => createHash("sha256").update(body).digest("hex")
  writeFileSync(manifest, JSON.stringify({ formats: { "codepuppy-computer-use": { command: COMPUTER_USE_SERVICE_COMMAND, environment: {}, cwd: null, codeSha256: Object.fromEntries(Object.entries(files).map(([file, body]) => [file, sha(body)])), tools: [] } } }))
  const counts = { revoked: 0 }
  const granted: unknown[] = []
  const reaches: LocalReach[] = []
  const entry = { id: "mcp:codepuppy-computer-use", kind: "mcp", transport: "stdio", sourcePath: "README.md", sourceName: "codepuppy-computer-use",
    command: [[{ binding: "bundledNode" }], [{ binding: "appResources" }, "/cua-mcp/server.js"], [{ binding: "projectDir" }]], environment: {} }
  const bundled = (patch: Record<string, unknown> = {}) => ({ v: 1, revision: 1, projectTrust: [], enabledSkillDirs: [], packages: [{ ...installedPackage, packageId: "package:computer-use", provider: "bundled", name: "computer-use", scope: "global", ...patch, entries: [{ entry, hostName: "codepuppy-computer-use", enabled: true, tripped: false }] }] })
  const state: { current: unknown } = { current: bundled() }
  const { launchers, sidecar } = pair({ cuaHostGrant: (identity) => { granted.push(identity); return { endpoint: `unix://${socket}`, token: "a".repeat(64), unixSockets: [socket], revoke: () => void counts.revoked++ } } }, "4", {
    snapshot: () => state.current as never,
    floor: (_command, _args, reach) => { reaches.push(reach); return { environment: { G: "1" }, revoke() {} } },
  })
  const bootstrap = { purpose: "interactive", paths: { userData: root, officeMcpManifest: manifest }, launchers } as never
  recordForkBootstrap(bootstrap)
  return { root, resources, launchers, sidecar, counts, granted, reaches, entry, bundled, state, bootstrap }
}

test("computer use: the verified bridge launch gets the host endpoint and token; anything else gets only the state directory", async () => {
  const { resources, launchers, sidecar, counts, granted, reaches, bundled, state } = computerUse()
  const server = { directory: "/work/a", server: "codepuppy-computer-use", attempt: "7" }
  const requested = { command: [launchers.node, join(resources, "cua-mcp/server.js"), "{workspace}"], environment: {} }
  const launch = [launchers.node, join(resources, "cua-mcp/server.js"), "/work/a"] as const
  try {
    const result = await sidecar.host.reach!(server, requested, launch)
    expect(result!.environment).toEqual(bridgeEnvironment)
    expect(reaches).toEqual([{ loopbackPorts: [], unixSockets: [socket] }])
    expect(granted).toEqual([server])
    result!.revoke()
    await tick(); await tick()
    expect(counts.revoked).toBe(1)
    const stateOnly = { environment: { XDG_STATE_HOME: STATE_HOME }, revoke: expect.any(Function) }
    // Another package, or a third-party one named like it, is not the bridge.
    for (const snapshot of [bundled({ packageId: "mcp-registry:codepuppy-computer-use", provider: "mcp-registry" }), bundled({ packageId: "package:other" })]) {
      state.current = snapshot
      expect(await sidecar.host.reach!(server, requested, launch)).toEqual(stateOnly)
    }
    // A protected file that changed since the declaration was written is not the bundled bridge any more.
    state.current = bundled()
    appendFileSync(join(resources, "cua-mcp/server.js"), "tampered")
    expect(await sidecar.host.reach!(server, requested, launch)).toEqual(stateOnly)
    expect(granted).toHaveLength(1)
  } finally { __resetForkBootstrapsForTests() }
})

// #2018 AC-05: the launches the app produces in a real project session. Activation (package-mcp-activation applyAt → bindPluginMcp)
// binds the session's directory into the workspace word; the explicit config carries `{workspace}`, which the extension's
// mcp.transform replaces with the same directory at spawn. Both are the entry's own launch and reach the host; another
// directory in that word is another launch.
test("computer use: the activation and explicit-config launches at a real project directory reach the host", async () => {
  const { root, resources, launchers, sidecar, granted, reaches, entry, bundled, bootstrap } = computerUse()
  const project = "/Users/tide/code-puppy"
  const server = { directory: project, server: "codepuppy-computer-use", attempt: "8" }
  try {
    const activated = bindPluginMcp({
      description: { entries: [entry], options: {} } as never, provider: "bundled", entry: entry as never, bootstrap,
      settings: { packageId: "package:computer-use", dataHome: root, values: {}, secretRefs: {}, versions: {}, mcpVersions: {} },
      pluginRoot: PACKAGE_ROOT, projectDir: project,
      resolveEnvironment: () => undefined, resolveOptionSecret: () => undefined, resolveSecret: () => undefined,
    })
    if (activated.type !== "local") throw new Error("expected a local launch")
    expect(activated.command).toEqual([launchers.node, join(resources, "cua-mcp/server.js"), project])
    const configured = packageMcpDefinition(root, bundled().packages[0] as never, entry as never, "codepuppy-computer-use", root, bootstrap)
    if (configured.type !== "local") throw new Error("expected a local launch")
    const spawned = configured.command.map((word) => (word === "{workspace}" ? project : word))
    for (const command of [activated.command, spawned]) {
      const result = await sidecar.host.reach!(server, { command, environment: activated.environment ?? {} }, [command[0]!, ...command.slice(1)])
      expect(result!.environment).toEqual(bridgeEnvironment)
    }
    expect(granted).toEqual([server, server])
    expect(reaches).toEqual([{ loopbackPorts: [], unixSockets: [socket] }, { loopbackPorts: [], unixSockets: [socket] }])
    const elsewhere = [launchers.node, join(resources, "cua-mcp/server.js"), "/Users/tide/other"]
    expect(await sidecar.host.reach!(server, { command: elsewhere, environment: {} }, [elsewhere[0]!, ...elsewhere.slice(1)])).toEqual({ environment: { XDG_STATE_HOME: STATE_HOME }, revoke: expect.any(Function) })
    expect(granted).toHaveLength(2)
  } finally { __resetForkBootstrapsForTests() }
})
