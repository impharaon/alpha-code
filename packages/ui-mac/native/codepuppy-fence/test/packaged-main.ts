import { resolveEngineStoragePaths } from "../../../src/main/engine-paths"
// G0 main harness. It replaces only a generated main entry before packaging/signing.
// All sidecars below execute the packaged production sidecar.js, not a test engine substitute.
import { app, utilityProcess } from "electron"
import { execFileSync } from "node:child_process"
import { mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync, existsSync } from "node:fs"
import { join } from "node:path"
import { buildCodePuppyBootstrap } from "../../../src/main/codepuppy-bootstrap-build"
import { forkLauncherAuthority } from "../../../src/main/connector-launch-generation"
import { defaultDesktopResourceSource, forkDesktopResources } from "../../../src/main/fork-desktop-resources"
import { readPinnedFiles } from "../../../src/main/pinned-files"
import { desktopResourcesRequired } from "../../../src/shared/desktop-resources"
import { credentialLayout, readCredentialTable } from "../../../../ext/host/main/codepuppy-secret-files"
import { engineAuthorization } from "../../../../ext/host/main/engine-authorization"
import { createFenceRevisionRequester } from "../../../src/main/execution-fence-revision"
import { loadFenceAddon } from "../../../../ext/host/main/process-fence-apply"
import { renderProcessFenceProfile, resolveEngineRoots } from "../../../../ext/host/main/process-fence-profile"
import { planConfigFence, planCredentialStores } from "../../../src/main/process-fence-plan"
import { sidecarEgressProxyEnv } from "../../../../ext/host/main/sidecar-env"
import { answerCredentialsMessage } from "../../../../ext/host/main/sidecar-credentials"
import { buildNativeFileSyncReply, parseNativeFileSync } from "../../../../ext/host/main/codepuppy-sidecar-messages"
// R-06:wire 形状只认 sidecar 的协议属主 —— 启动/修订字段改了而这里没跟,PR typecheck 即红(签名运行是否 skip 与此无关)。
import type { FenceRevisionAck, FenceRevisionCommand, SidecarControlPort, StartCommand } from "../../../../ext/host/main/sidecar-protocol"
import { buildWriteProbeCommand, parseWriteProbeReply } from "../../../../ext/host/main/workspace-write-probe"

const run = process.env.CODEPUPPY_G0_RUN!
const reportPath = process.env.CODEPUPPY_G0_REPORT!
app.setPath("userData", process.env.CODEPUPPY_G0_USER_DATA!)
app.setAppLogsPath(join(run, "app-logs"))
app.dock?.hide()
const report: Record<string, unknown> = { mainPid: process.pid, runtime: process.versions, arms: {} }
const arms = report.arms as Record<string, unknown>
const children: ReturnType<typeof utilityProcess.fork>[] = []
const events: Array<Record<string, unknown>> = []
const record = (event: string, data: Record<string, unknown> = {}) => events.push({ event, ms: performance.now(), ...data })
function assert(ok: unknown, why: string): asserts ok { if (!ok) throw new Error(why) }
const waitFor = async (condition: () => boolean, why: string, timeout = 30_000) => {
  const deadline = Date.now() + timeout
  while (!condition()) {
    assert(Date.now() < deadline, `G0 timeout: ${why}`)
    await new Promise((resolve) => setTimeout(resolve, 25))
  }
}
const quote = (text: string) => `'${text.replace(/'/g, "'\\''")}'`
const addonPath = join(process.resourcesPath, "codepuppy-fence/codepuppy_fence.node")
const password = "g0-isolated-test"
let generations = 0

async function boot(name: string) {
  const root = join(run, name)
  const A = join(root, "A")
  const B = join(root, "B")
  const C = join(root, "C")
  const home = join(root, "home")
  const userData = join(root, "user-data")
  const globalRoot = join(root, "codepuppy-state/env/dev")
  for (const dir of [A, B, C, home, userData, globalRoot]) mkdirSync(dir, { recursive: true })
  const env = {
    PATH: process.env.PATH ?? "/usr/bin:/bin", HOME: home, TMPDIR: join(userData, "tmp"),
    XDG_DATA_HOME: join(home, "data"), XDG_CACHE_HOME: join(home, "cache"), XDG_CONFIG_HOME: join(home, "config"), XDG_STATE_HOME: join(home, "state"),
    NO_COLOR: "1",
  }
  // These parents are outside the opencode-only write roots. Prepare the isolated
  // installation layout before the production sidecar installs its fence.
  for (const directory of [env.XDG_DATA_HOME, env.XDG_CACHE_HOME, env.XDG_CONFIG_HOME, env.XDG_STATE_HOME]) {
    mkdirSync(join(directory, "opencode"), { recursive: true })
  }
  mkdirSync(env.TMPDIR, { recursive: true })
  // SPEC-engine-config-fence:生产 profile 带受保护配置集(生产计划器那一步落真实路径、预建目录)
  const roots = resolveEngineRoots(env, home)
  const configFence = planConfigFence(
    {standaloneConfigDirectory: join(roots.configHome, "opencode"),  userDataPath: userData, appStateRoot: join(root, "codepuppy-state"), codepuppyGlobalRoot: globalRoot, engineConfigDirectory: join(roots.configHome, "opencode"), roots },
    { realpath: (path) => realpathSync.native(path), mkdirp: (path) => void mkdirSync(path, { recursive: true }) },
  ).configFence
  // The production renderer; a revision re-renders the same inputs with the granted directories / new paths added.
  const render = (workspaces: readonly string[], newPaths: readonly string[] = []) => renderProcessFenceProfile({ workspaces: [A, ...workspaces], newPaths: [...newPaths], codepuppyGlobalRoot: globalRoot, userDataPath: userData, stateHome: env.XDG_STATE_HOME, roots, egressProxyPort: 59999, configFence, homebrewFence: [], credentialStores: planCredentialStores(credentialLayout({ userDataPath: userData }).fence, { realpath: (path) => realpathSync.native(path) }) })
  const log: string[] = []
  // #1891: spawnLocalServer's launcher authority for a packaged app (required, every bundled byte verified before the document
  // carries it). The sidecar's fence runs each sandboxed Node child — its file worker included — on this Node: runAsNode is off.
  const resourceSource = defaultDesktopResourceSource({ packaged: true })
  const launcher = await forkLauncherAuthority({
    userData: realpathSync(userData), resources: forkDesktopResources(resourceSource), required: desktopResourcesRequired(resourceSource),
    pins: readPinnedFiles(), packageManagerEnv: {}, stateHome: env.XDG_STATE_HOME, log: (line) => log.push(line),
  })
  assert(launcher, `${name}: a packaged fork must carry the verified bundled Node launcher`)
  const child = utilityProcess.fork(join(app.getAppPath(), "out/main/sidecar.js"), [], { cwd: A, env, stdio: "pipe" })
  children.push(child)
  child.stdout?.on("data", (chunk) => log.push(String(chunk)))
  child.stderr?.on("data", (chunk) => log.push(String(chunk)))
  let ready = false
  let failure = ""
  let exited: number | undefined
  let pid: number | undefined
  child.once("spawn", () => { pid = child.pid; record("engine-spawn", { name, pid }) })
  const control: SidecarControlPort = { post: (message) => child.postMessage(message) }
  const revisions = createFenceRevisionRequester((command) => control.post(command))
  const probes = new Map<number, (outcome: string) => void>()
  let seq = 100_000
  // The two requests the engine's first configuration load sends to main and waits on (10 s / 20 s without a reply — longer
  // than the sidecar's 15 s ext-ready deadline): answered as production main answers them. Credentials come from the table
  // the start command carries; native sources as a host without native-source bindings answers (hub-view.ts).
  const credentialTable = () => readCredentialTable(credentialLayout({ userDataPath: userData }).tables)
  const credentialReplies = { table: credentialTable, post: (message: unknown) => child.postMessage(message), recover: () => { failure ||= "the engine asked main for credential recovery" }, log: (line: string) => log.push(`${line}\n`) }
  const unanswered = new Set<string>()
  child.on("message", (message) => {
    if (revisions.receive(message)) return
    const probe = parseWriteProbeReply(message)
    if (probe) { probes.get(probe.id)?.(probe.outcome); probes.delete(probe.id); return }
    if (answerCredentialsMessage(message, credentialReplies)) return
    const sync = parseNativeFileSync(message)
    if (sync) { child.postMessage(buildNativeFileSyncReply(sync.id, { code: "unavailable", message: "native source bindings are unavailable in this host" })); return }
    if (message?.type === "ready") { ready = true; record("engine-ready", { name, pid: child.pid }); return }
    if (message?.type === "error") { failure = message.error.message; return }
    // Anything else main never answered: reported, so a new main-bound request on the start path names itself here.
    unanswered.add(typeof message?.type === "string" ? message.type : JSON.stringify(Object.keys(message ?? {})))
  })
  child.on("exit", (code) => { exited = code; revisions.close(); record("engine-exit", { name, pid, code }) })
  const port = 40000 + Math.floor(Math.random() * 10000)
  const start: StartCommand = {
    type: "start", hostname: "127.0.0.1", port, password,
    // The real pre-start snapshot of the proxy variables, read the way spawnLocalServer reads it.
    fence: { profile: render([]), addonPath, originalProxyEnvironment: Object.fromEntries(Object.keys(sidecarEgressProxyEnv(1)).map((key) => [key, (env as Record<string, string | undefined>)[key]])) },
    packageManagerEnvironment: {},
    // SPEC-stored-credentials-fence T1:start 必带 main 交来的凭据整表(生产读法)
    credentials: readCredentialTable(credentialLayout({ userDataPath: userData }).tables),
    bootstrap: buildCodePuppyBootstrap({ purpose: "interactive",standaloneConfigDirectory: join(userData, "engine-config"), engineStorage: { ...resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { CODEPUPPY_JSONC_TRUTH_DISABLE: "1", CODEPUPPY_MODELS_DISABLE: "1", OPENCODE_ENABLE_FILEWATCH: "0" }, home: userData, userDataPath: userData }), database: join(userData, "engine.db"), config: join(userData, "engine-config") },
      userDataPath: userData, globalRoot, userConfig: join(globalRoot, "codepuppy.jsonc"), initialDirectory: A,
      databasePath: join(userData, "engine.db"), engineConfigDirectory: join(userData, "engine-config"),
      extPluginPath: join(process.resourcesPath, "codepuppy-ext"), officeMcpManifest: join(root, "office-tools.json"),
      factorySkillDirs: [], env: { CODEPUPPY_JSONC_TRUTH_DISABLE: "1", CODEPUPPY_MODELS_DISABLE: "1", OPENCODE_ENABLE_FILEWATCH: "0" }, log: (line) => log.push(line),
      // Each boot is its own engine generation, numbered by main as spawnLocalServer does (options.generation).
      sidecarGeneration: ++generations,
      launchers: launcher.environment,
    }),
  }
  control.post(start)
  await waitFor(() => ready || !!failure || exited !== undefined, `${name} engine ready`, 90_000)
  // The engine's file-watcher lines (multi-line records) would fill the tail; they are dropped from the failure text only.
  const tail = () => log.join("").split("\n").filter((line) => !/watcher|^\s+(path|type|backend|ignores):|^\s*[{}]\s*$/.test(line)).join("\n").slice(-5000)
  assert(ready, `${name}: ${failure || `exit ${exited}`}; unanswered main-bound messages: ${JSON.stringify([...unanswered])}\n${tail()}`)
  const api = async (method: string, path: string, body?: unknown) => {
    const response = await fetch(`http://127.0.0.1:${port}${path}`, {
      method, headers: { authorization: engineAuthorization(password), "content-type": "application/json", "x-opencode-directory": encodeURIComponent(A) },
      body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(30_000),
    })
    const text = await response.text()
    assert(response.ok, `${name}: ${method} ${path} ${response.status} ${text.slice(0, 500)}`)
    return text ? JSON.parse(text) : undefined
  }
  const shell = async (command: string) => {
    const session = await api("POST", "/api/session", { location: { directory: A } })
    await api("POST", `/api/session/${session.data.id}/shell`, { command })
    return session.data.id as string
  }
  const probe = (directory: string) => new Promise<string>((resolve) => {
    const id = ++seq
    probes.set(id, resolve)
    control.post(buildWriteProbeCommand(id, directory))
    setTimeout(() => { if (!probes.has(id)) return; probes.delete(id); resolve("timeout") }, 5000).unref()
  })
  const stop = async () => {
    control.post({ type: "stop" })
    await waitFor(() => exited !== undefined, `${name} stop`, 10_000)
    assert(exited === 0, `${name}: stop exited ${exited}`)
    writeFileSync(join(root, "sidecar.log"), log.join(""))
  }
  // main's side of a revision: the production requester, with this generation's monotonically numbered revisions.
  // `granted` / `newPaths` are cumulative, as main's granted map is.
  let revision = 0
  const revise = (granted: readonly string[], newPaths: readonly string[] = [], number = ++revision): Promise<FenceRevisionAck> => {
    const command: FenceRevisionCommand = { type: "fence-revision", revision: number, profile: render(granted, newPaths), granted: [...granted, ...newPaths] }
    return revisions.request(command)
  }
  return { child, launcherNode: launcher.environment.node, unanswered: () => [...unanswered], A, B, C, root, revise, revision: () => revision, shell, probe, stop, files: () => ({ B: readdirSync(B).sort(), C: readdirSync(C).sort() }) }
}

/** An ACK is exhaustively one of the two protocol shapes; anything else is a protocol drift. */
const outcome = (ack: FenceRevisionAck): "applied" | "failed" => {
  switch (ack.type) {
    case "fence-revision-ack": return "applied"
    case "fence-revision-failed": return "failed"
    default: { const drift: never = ack; throw new Error(`unknown fence revision reply ${JSON.stringify(drift)}`) }
  }
}

async function runGate() {
  const addon = loadFenceAddon(addonPath)
  report.addon = { path: addonPath, buildId: addon.buildId }
  const startExisting = async (engine: Awaited<ReturnType<typeof boot>>) => {
    const command = `echo $$ > ${quote(join(engine.A, "child.pid"))}; echo ready > ${quote(join(engine.A, "ready"))}; n=0; while [ ! -f ${quote(join(engine.A, "go"))} ] && [ $n -lt 500 ]; do sleep 0.02; n=$((n+1)); done; echo x > ${quote(join(engine.B, "existing.txt"))}; echo x > ${quote(join(engine.C, "existing.txt"))}; echo $? > ${quote(join(engine.A, "child.exit"))}`
    let failed: unknown
    // The production shell endpoint waits for completion. Keep the HTTP call in flight
    // while observing the child's ready marker, then join it only after releasing go.
    const pending = engine.shell(command).catch((error) => { failed = error })
    await waitFor(() => !!failed || existsSync(join(engine.A, "ready")), "exec child ready")
    if (failed) throw failed
    const pid = Number(readFileSync(join(engine.A, "child.pid"), "utf8"))
    process.kill(pid, 0)
    record("child-ready", { pid, enginePid: engine.child.pid })
    return { pid, pending }
  }
  const finishWrites = async (engine: Awaited<ReturnType<typeof boot>>, existing: Awaited<ReturnType<typeof startExisting>>) => {
    writeFileSync(join(engine.A, "go"), "go")
    await existing.pending
    await waitFor(() => existsSync(join(engine.A, "child.exit")), "existing child write")
    record("existing-write", { pid: Number(readFileSync(join(engine.A, "child.pid"), "utf8")), exit: Number(readFileSync(join(engine.A, "child.exit"), "utf8")) })
    await engine.shell(`echo $$ > ${quote(join(engine.A, "new.pid"))}; echo x > ${quote(join(engine.B, "new.txt"))}; echo $? > ${quote(join(engine.A, "new.exit"))}`)
    await waitFor(() => existsSync(join(engine.A, "new.exit")), "new child write")
    record("new-write", { pid: Number(readFileSync(join(engine.A, "new.pid"), "utf8")), exit: Number(readFileSync(join(engine.A, "new.exit"), "utf8")) })
  }

  // ADR-051 Plan B: a revision swaps in a new file worker and updates the spawn floor; children started before it keep the
  // profile they were spawned under, so the existing child's B write stays refused while the new child's lands.
  const engine = await boot("granted")
  // #1891: the engine's file worker is a bundled-Node process (sandbox-exec execs it) on the worker unpacked from app.asar.
  const fileWorkers = execFileSync("/bin/ps", ["-A", "-ww", "-o", "ppid=,command="], { encoding: "utf8" }).split("\n").map((line) => line.trim())
    .filter((line) => line.startsWith(`${engine.child.pid} `) && line.includes("execution-file-worker.js")).map((line) => line.slice(line.indexOf(" ") + 1))
  report.fileWorker = { node: engine.launcherNode, commands: fileWorkers }
  assert(fileWorkers.length > 0 && fileWorkers.every((command) => command.startsWith(`${engine.launcherNode} `) && command.includes(".asar.unpacked/out/main/execution-file-worker.js")), `file worker must run on the bundled Node: ${JSON.stringify(report.fileWorker)}`)
  assert(await engine.probe(engine.B) === "denied", "B must be denied before the revision")
  assert(await engine.probe(engine.C) === "denied", "C must be denied before the revision")
  const existing = await startExisting(engine)
  record("revision-start", { pid: engine.child.pid })
  const before = performance.now()
  const granted = await engine.revise([engine.B])
  record("revision-reply", { pid: engine.child.pid, outcome: outcome(granted), roundTripMs: performance.now() - before })
  assert(outcome(granted) === "applied", `G0 revision failed: ${JSON.stringify(granted)}`)
  await finishWrites(engine, existing)
  assert(await engine.probe(engine.B) === "writable", "B must be writable after the revision ACK")
  assert(await engine.probe(engine.C) === "denied", "C must remain denied")
  // Each sample is one production revision of a fresh directory, request through ACK. Probes are outside the timed interval.
  const samplesMs: number[] = []
  const sampled: string[] = [engine.B]
  for (let index = 0; index < 100; index++) {
    const directory = join(engine.root, "grant-samples", String(index))
    mkdirSync(directory, { recursive: true })
    assert(await engine.probe(directory) === "denied", `latency sample ${index}: initially writable`)
    sampled.push(directory)
    const start = performance.now()
    const reply = await engine.revise(sampled)
    const elapsed = performance.now() - start
    assert(outcome(reply) === "applied", `latency sample ${index}: revision failed ${JSON.stringify(reply)}`)
    samplesMs.push(elapsed)
    assert(await engine.probe(directory) === "writable", `latency sample ${index}: still denied`)
    assert(readdirSync(directory).length === 0, `latency sample ${index}: probe left files`)
  }
  const ordered = [...samplesMs].sort((left, right) => left - right)
  report.grantLatency = { samplesMs, count: samplesMs.length, p50Ms: ordered[49], p99Ms: ordered[98], interval: "main fence-revision request through production sidecar ACK (new file worker ready)" }
  record("latency-complete", { pid: engine.child.pid, count: samplesMs.length, p50Ms: ordered[49], p99Ms: ordered[98] })
  // R-06: a revision that is not newer than the applied one fails and changes nothing — here one that would open C.
  const applied = engine.revision()
  const stale = await engine.revise([...sampled, engine.C], [], 1)
  const duplicate = await engine.revise([...sampled, engine.C], [], applied)
  assert(outcome(stale) === "failed" && outcome(duplicate) === "failed", `stale revisions must fail: ${JSON.stringify({ stale, duplicate })}`)
  assert(await engine.probe(engine.C) === "denied", "a stale revision must not make C writable")
  arms.granted = { pid: engine.child.pid, unanswered: engine.unanswered(), existingPid: existing.pid, files: engine.files(), revision: outcome(granted), stale: [outcome(stale), outcome(duplicate)] }
  await engine.stop()

  // A new generation starts from its own profile: the previous generation's revision does not carry over.
  const replay = await boot("replay")
  assert(await replay.probe(engine.B) === "denied", "previous B must remain denied in a new generation")
  arms.replay = { pid: replay.child.pid, files: replay.files(), originalFiles: engine.files() }
  await replay.stop()

  const control = await boot("control")
  const controlChild = await startExisting(control)
  record("no-revision", { pid: control.child.pid })
  await finishWrites(control, controlChild)
  arms.control = { pid: control.child.pid, existingPid: controlChild.pid, files: control.files() }
  // Malformed revisions reach the sidecar only as unknown input: its parser drops them, so nothing is applied or acknowledged.
  const forgedReplies: unknown[] = []
  control.child.on("message", (message) => { if (message?.type === "fence-revision-ack" || message?.type === "fence-revision-failed") forgedReplies.push(message) })
  const forged: unknown[] = [
    { type: "fence-revision", revision: 0, profile: "(version 1)(allow default)", granted: [control.B] },
    { type: "fence-revision", revision: "1", profile: "(version 1)(allow default)", granted: [control.B] },
    { type: "fence-revision", revision: 1, granted: [control.B] },
    { type: "fence-revision", revision: 1, profile: "(version 1)(allow default)", granted: [control.B], extra: true },
  ]
  for (const message of forged) control.child.postMessage(message)
  await new Promise((resolve) => setTimeout(resolve, 1000))
  assert(forgedReplies.length === 0, `malformed revisions must be ignored: ${JSON.stringify(forgedReplies)}`)
  assert(await control.probe(control.B) === "denied", "malformed revisions must not make B writable")
  await control.stop()

  // SPEC v8 BR-08 (design v7 §6 evidence 16): a revision adds paths directly in HOME that do not exist yet — a folder (C1) and a
  // file (C2); new children create and write both, and the sibling and an ungranted control stay refused.
  const fresh = await boot("newPath")
  const home = join(fresh.root, "home")
  const folder = join(home, "newfolder"), file = join(home, "note.txt"), sibling = join(home, "sibling.txt"), unissued = join(home, "unissued")
  const exitOf = async (name: string, command: string) => {
    const marker = join(fresh.A, `${name}.exit`)
    await fresh.shell(`${command}; echo $? > ${quote(marker)}`)
    await waitFor(() => existsSync(marker), `${name} exit`)
    return Number(readFileSync(marker, "utf8"))
  }
  const controlExit = await exitOf("new-path-control", `mkdir ${quote(folder)}`)
  const revised = outcome(await fresh.revise([], [folder, file]))
  const exit = await exitOf("new-path", `mkdir ${quote(folder)} && mkdir -p ${quote(join(folder, "a"))} && echo x > ${quote(join(folder, "a", "b"))} && echo y > ${quote(file)}`)
  const siblingExit = await exitOf("new-path-sibling", `echo s > ${quote(sibling)}`)
  const unissuedExit = await exitOf("new-path-unissued", `mkdir ${quote(unissued)}`)
  arms.newPath = {
    pid: fresh.child.pid, controlExit, revision: revised, exit, siblingExit, unissuedExit,
    created: { folder: existsSync(join(folder, "a", "b")) ? readFileSync(join(folder, "a", "b"), "utf8") : null, file: existsSync(file) ? readFileSync(file, "utf8") : null, sibling: existsSync(sibling), unissued: existsSync(unissued) },
    probes: { folder: await fresh.probe(folder), home: await fresh.probe(home) },
  }
  await fresh.stop()

  // R-06: a start the sidecar's parser rejects fails fast (error + exit 1) instead of leaving main to its ready timeout.
  arms.invalidStart = await invalidStart()
  report.events = events
  report.passed = true
}

async function invalidStart() {
  const root = join(run, "invalidStart")
  mkdirSync(root, { recursive: true })
  const child = utilityProcess.fork(join(app.getAppPath(), "out/main/sidecar.js"), [], { cwd: root, env: { PATH: process.env.PATH ?? "/usr/bin:/bin", HOME: root, NO_COLOR: "1" }, stdio: "pipe" })
  children.push(child)
  let error: string | undefined
  let exited: number | undefined
  child.on("message", (message) => { if (message?.type === "error") error = message.error.message })
  child.on("exit", (code) => { exited = code })
  const began = performance.now()
  // Wire-level negative sample: unknown input, never typed as a StartCommand.
  const malformed: unknown = { type: "start", hostname: "127.0.0.1", port: 1, password, packageManagerEnvironment: {}, credentials: {} }
  child.postMessage(malformed)
  await waitFor(() => exited !== undefined, "invalid start exit", 10_000)
  return { exit: exited, error, ms: performance.now() - began }
}

function finish(error?: unknown) {
  if (error) report.error = error instanceof Error ? error.message : String(error)
  report.events = events
  for (const child of children) child.kill()
  writeFileSync(reportPath, JSON.stringify(report, null, 2))
  app.exit(report.error ? 1 : 0)
}

// Finish loading the harness entry before starting its ready callback.
const readyDeadline = setTimeout(() => finish(new Error("G0 harness did not reach app.ready")), 15_000)
void app.whenReady().then(async () => {
  clearTimeout(readyDeadline)
  record("main-ready", { pid: process.pid })
  await runGate()
}).then(() => finish(), finish)
