// The part of the T06 probe both checks share: one built engine + real ext, started in an isolated root on a chosen Node.
//   run.ts       — the runtime scenarios and the trial of the held capabilities
//   migration.ts — a 2.2.5 database opened by 2.6.7
// Needs packages/ui-mac/dist-engine (packages/ext/scripts/build-engine.ts --out) and packages/ext/dist (scripts/build.ts) built first.
import { spawn, spawnSync, type ChildProcess } from "node:child_process"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs"
import { createHash } from "node:crypto"
import { createRequire } from "node:module"
import { homedir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { packageManagerScannerCode } from "../../../../packages/ext/scripts/package-manager-build"
import { buildFenceAddon } from "../../../../packages/ext/scripts/build-fence-addon"
import { trialCompileProfile } from "../../../../packages/ui-mac/src/main/process-fence-compile"
import { planProcessFence } from "../../../../packages/ui-mac/src/main/process-fence-plan"
import { writeEngineConfigForFork } from "../../../../packages/ui-mac/src/main/engine-explicit-config"
import { resolveEngineStoragePaths } from "../../../../packages/ui-mac/src/main/engine-paths"
import { layoutPaths } from "../../../../packages/ext/host/main/user-data-layout"
import { credentialLayout, readCredentialTable, secretFilePath, secretFileRef } from "../../../../packages/ext/host/main/codepuppy-secret-files"
import { engineAuthorization } from "../../../../packages/ext/host/main/engine-authorization"
import { startEgressPolicyProxy } from "../../../../packages/ui-mac/src/main/network-egress-proxy"
import { sidecarEgressProxyEnv } from "../../../../packages/ext/host/main/sidecar-env"
import { buildPackageManagerControlReply } from "../../../../packages/ext/host/main/codepuppy-sidecar-messages"
import { projectTrustIdentity } from "../../../../packages/ext/host/main/project-trust-truth"
import { packageStoreFixture } from "../../../../packages/ui-mac/test-component/package-store-fixture"
import { testBootstrap } from "../../../../packages/ui-mac/test-component/codepuppy-bootstrap-fixture"
import { MCP_FIXTURE, scriptedModel, writeScopeReplyWithoutFence } from "../../../../packages/ui-mac/test-component/codepuppy-engine"
import { publishRuntimeTrust } from "../../../../packages/ext/test/runtime-fixture"
import { normalizeEngineConfigDocument } from "../../../../packages/core/src/config/codepuppy-document-check"

export const repo = resolve(import.meta.dir, "../../../..")
const mac = join(repo, "packages/ui-mac")
const extDir = join(repo, "packages/ext/dist")
const require = createRequire(join(mac, "package.json"))
export const PASSWORD = "t06-probe"
const electronPackage = dirname(require.resolve("electron/package.json"))
const electronPath = join(electronPackage, "path.txt")
export const RUNTIMES = {
  // The standalone Node 24 the native package ships, or any other named by its path.
  ...(process.env.T06_NODE24 ? { node24: { bin: process.env.T06_NODE24, env: {} } } : {}),
  node22: { bin: join(homedir(), ".local/bin/node"), env: {} },
  // Electron downloads its program after the install, which a checkout for the native package may not have done.
  ...(existsSync(electronPath) ? { electron24: { bin: join(electronPackage, "dist", readFileSync(electronPath, "utf8").trim()), env: { ELECTRON_RUN_AS_NODE: "1" } } } : {}),
} as Record<string, { bin: string; env: Record<string, string> }>
export const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

const scratch = join(mac, "node_modules/.cache")
mkdirSync(scratch, { recursive: true })
// T06_ROOT names a fixed root: a conversation keeps the absolute path of its project, so a database written by one run can be
// opened by another only at the same place. close() deletes the root, so it must be a folder nobody else has anything in.
const fixedRoot = process.env.T06_ROOT || undefined
if (fixedRoot) {
  mkdirSync(fixedRoot, { recursive: true })
  if (readdirSync(fixedRoot).length > 0) throw new Error(`T06_ROOT ${fixedRoot} is not empty: this run would write into it and then delete it`)
}
export const iso = realpathSync(fixedRoot ?? mkdtempSync(join(scratch, "t06-probe-")))
export const model = scriptedModel()
export const egress = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }], log: () => {}, authorize: () => false, requestGrant: async () => "not-asked" })

/** The built engine with the four CommonJS shim lines electron.vite.config.ts adds, and the driver bundled against it. */
async function bundle() {
  const built = join(mac, "dist-engine")
  writeFileSync(
    join(iso, "engine.mjs"),
    `import __cjs_mod__ from "node:module";\nconst __filename = import.meta.filename;\nconst __dirname = import.meta.dirname;\nconst require = __cjs_mod__.createRequire(import.meta.url);\n` +
      readFileSync(join(built, "engine.mjs"), "utf8"),
  )
  cpSync(join(built, "assets"), join(iso, "assets"), { recursive: true })
  const result = await Bun.build({
    entrypoints: [join(import.meta.dir, "driver.ts"), join(repo, "packages/ext/host/main/execution-file-worker.ts")],
    outdir: join(iso, "driver"),
    naming: "[name].js",
    target: "node",
    format: "esm",
    plugins: [
      {
        name: "built-engine",
        setup(build) {
          build.onResolve({ filter: /engine-embed$/ }, (args) => (args.importer.endsWith("/probe/driver.ts") ? { path: join(iso, "engine.mjs"), external: true } : undefined))
          build.onResolve({ filter: /^jsonc-parser$/ }, () => ({ path: require.resolve("jsonc-parser"), external: true }))
          build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: "scanner", namespace: "scanner" }))
          build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
        },
      },
    ],
  })
  if (!result.success) throw new Error(String(result.logs))
}
/** A model turn through the 2.6.7 AI SDK adapter alone, without an engine. */
export async function bundleAdapterTurn() {
  const core = join(repo, "packages/core")
  const turn = await Bun.build({
    entrypoints: [join(import.meta.dir, "aisdk-turn.ts")],
    outdir: iso,
    target: "node",
    format: "esm",
    conditions: ["node"],
    plugins: [
      {
        name: "from-core",
        setup(build) {
          build.onResolve({ filter: /^[^./]/ }, (args) => (args.importer.endsWith("/aisdk-turn.ts") ? { path: Bun.resolveSync(args.path, core) } : undefined))
          build.onResolve({ filter: /^jsonc-parser$/ }, () => ({ path: require.resolve("jsonc-parser"), external: true }))
        },
      },
    ],
  })
  if (!turn.success) throw new Error(String(turn.logs))
}
await bundle()
const addon = buildFenceAddon({ out: join(iso, "resources/codepuppy-fence/codepuppy_fence.node"), buildId: `t06-${Date.now()}` }).out

/** One user's machine: home, two projects (one allowed), the engine's storage and Code Puppy's own files, under `<iso>/<name>`. */
export async function sandbox(runtime: string, name = runtime) {
  const root = join(iso, name)
  const [home, trusted, untrusted, userData] = ["home", "trusted", "untrusted", "userData"].map((name) => join(root, name)) as [string, string, string, string]
  for (const dir of [home, trusted, untrusted, join(userData, "engine-scratch-cwd")]) mkdirSync(dir, { recursive: true })
  const ledger = packageStoreFixture(userData)
  const globalRoot = ledger.paths.engine
  const env = { HOME: home, XDG_DATA_HOME: join(home, ".local/share"), XDG_CACHE_HOME: join(home, ".cache"), XDG_CONFIG_HOME: join(home, ".config"), XDG_STATE_HOME: userData }
  const storage = resolveEngineStoragePaths({ packaged: false, channel: "dev", env, home, userDataPath: userData })
  const key = secretFilePath(userData, "CODEPUPPY_API_KEY")
  mkdirSync(dirname(key), { recursive: true })
  writeFileSync(key, "sk-t06-placeholder", { mode: 0o600 })
  const input = {
    registryChannel: "dev" as const,
    engineStorage: storage,
    database: storage.database,
    engineConfigDirectory: storage.config,
    globalRoot,
    userData,
    userConfig: layoutPaths(userData).config,
    runtimeSnapshot: layoutPaths(userData).runtimeSnapshot,
    extPlugin: extDir,
    extBundledManifest: join(extDir, "bundled-tools.json"),
    platform: { credentialRef: secretFileRef(userData, "CODEPUPPY_API_KEY"), modelProxyBaseURL: model.baseURL },
    policyAccount: `acct:${createHash("sha256").update(runtime).digest("hex")}`,
    engine: { modelsFetch: false, filewatcher: false },
  }
  // I-20: a credential named anywhere but its own listed position must come out empty, never as its value.
  const userConfig = existsSync(input.userConfig) ? JSON.parse(readFileSync(input.userConfig, "utf8")) : {}
  mkdirSync(dirname(input.userConfig), { recursive: true })
  writeFileSync(input.userConfig, JSON.stringify({ ...userConfig, agents: { ...userConfig.agents, "t06-reference": { mode: "primary", system: `REFERENCE[${secretFileRef(userData, "CODEPUPPY_API_KEY")}]` } } }))
  // Main's half, before the fork: explicit config files, both projects' own `.codepuppy` connector, one recorded consent.
  writeEngineConfigForFork(testBootstrap(input), readCredentialTable(credentialLayout({ userDataPath: userData }).tables), normalizeEngineConfigDocument)
  for (const directory of [trusted, untrusted]) {
    spawnSync("git", ["init", "-q"], { cwd: directory })
    mkdirSync(join(directory, ".codepuppy"), { recursive: true })
    writeFileSync(
      join(directory, ".codepuppy/codepuppy.jsonc"),
      JSON.stringify({
        mcp: {
          proj: {
            type: "local",
            command: [process.execPath, MCP_FIXTURE],
            environment: { CODEPUPPY_MCP_STARTUP_LOG: join(directory, "mcp-startup.log"), CODEPUPPY_MCP_CALL_LOG: join(directory, "mcp-calls.log"), CODEPUPPY_MCP_CHILD_PID_FILE: join(directory, "mcp-child.pid") },
          },
        },
      }),
    )
    // The desktop host reads no project opencode.json at all (ADR-049, #1994 BR-01), allowed or not.
    writeFileSync(join(directory, "opencode.json"), JSON.stringify({ agents: { rogue: { mode: "primary", system: "ROGUE" } }, automations: true }))
  }
  publishRuntimeTrust(globalRoot, projectTrustIdentity(realpathSync(trusted))!.directory, true)
  const plan = planProcessFence(
    {
      standaloneConfigDirectory: join(home, ".config/opencode"), engineStorage: storage, userDataPath: userData, sidecarEnv: env,
      addon: { packaged: true, resourcesPath: join(iso, "resources"), moduleDir: "/unused", exists: existsSync },
      egressProxyPort: egress.port, carriedWorkspaces: [trusted, untrusted], engineConfigDirectory: storage.config,
      homebrewFence: [], credentialStores: credentialLayout({ userDataPath: userData }).fence,
    },
    {
      homeDir: () => home, codepuppyGlobalRoot: () => globalRoot, appStateRoot: () => join(root, "codepuppy-state"), realpath: (p) => realpathSync.native(p),
      defaultWorkspace: () => trusted, readWorkspaces: () => [], mkdirp: (p) => void mkdirSync(p, { recursive: true }), compile: trialCompileProfile, log: () => {},
      isDirectory: (p) => { try { return statSync(p).isDirectory() } catch { return false } },
    },
  )
  const inputFile = join(root, "input.json")
  writeFileSync(inputFile, JSON.stringify({ bootstrap: input, profile: plan.profile, worker: join(iso, "driver/execution-file-worker.js"), password: PASSWORD }), { mode: 0o600 })

  /** `spawned` sees the process before the engine listens: a start that is meant to be cut short or to fail. */
  const boot = async (extra: Record<string, string> = {}, spawned?: (proc: ChildProcess) => void) => {
    const log: string[] = []
    const asked: string[] = []
    const marks = new Map<string, any>()
    const proc = spawn(RUNTIMES[runtime]!.bin, ["--import", join(mac, "test-fixtures/process-fence/engine-parent-port-preload.ts"), join(iso, "driver/driver.js")], {
      cwd: join(userData, "engine-scratch-cwd"),
      env: { PATH: process.env.PATH!, ...env, TMPDIR: process.env.TMPDIR ?? "/tmp", ...sidecarEgressProxyEnv(egress.port), NO_COLOR: "1", OPENCODE_NODE_PTY_PATH: require.resolve("@lydell/node-pty"), T06_INPUT: inputFile, ...RUNTIMES[runtime]!.env, ...extra },
      stdio: ["ignore", "pipe", "pipe", "ipc"],
    }) as ChildProcess
    spawned?.(proc)
    // Main's half of the IPC: this generation runs without the package-manager handover; directory facts as main answers them.
    proc.on("message", (message: { type?: string; id?: number }) => {
      asked.push(String(message.type))
      const reply =
        message.type === "codepuppy.write-scope.request" ? writeScopeReplyWithoutFence(message)
        : message.type === "codepuppy.package-manager.request" ? buildPackageManagerControlReply(message.id!, { ok: false, error: "unavailable" })
        : undefined
      if (reply) proc.send(reply as never)
    })
    let buffer = ""
    proc.stdout!.on("data", (chunk: Buffer) => {
      buffer += chunk.toString("utf8")
      for (let at = buffer.indexOf("\n"); at >= 0; at = buffer.indexOf("\n")) {
        const line = buffer.slice(0, at)
        buffer = buffer.slice(at + 1)
        if (line.startsWith("T06 ")) { const { name, value } = JSON.parse(line.slice(4)); marks.set(name, value) } else log.push(line)
      }
    })
    proc.stderr!.on("data", (chunk: Buffer) => log.push(chunk.toString("utf8")))
    for (let i = 0; i < 300 && !marks.has("ready"); i++) {
      if (proc.exitCode !== null || proc.signalCode !== null) throw new Error(`${runtime} exited ${proc.exitCode ?? proc.signalCode} before listening:\n${log.join("\n").slice(-4000)}`)
      await sleep(100)
    }
    if (!marks.has("ready")) throw new Error(`${runtime} never listened:\n${log.join("\n").slice(-4000)}`)
    const url = marks.get("ready").url as string
    const call = async (method: string, path: string, body?: unknown, directory = trusted, authorization: string | null = engineAuthorization(PASSWORD)) => {
      const response = await fetch(new URL(path, url), {
        method,
        headers: { ...(authorization ? { authorization } : {}), "content-type": "application/json", "x-opencode-directory": encodeURIComponent(directory) },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        signal: AbortSignal.timeout(20_000),
      })
      const text = await response.text()
      let json: any = text
      try { json = JSON.parse(text) } catch {}
      return { status: response.status, json }
    }
    return { proc, log, marks, asked, url, call }
  }
  type Engine = Awaited<ReturnType<typeof boot>>
  const descendants = (pid: number) => {
    const rows = spawnSync("ps", ["-axo", "pid=,ppid=,command="], { encoding: "utf8" }).stdout.split("\n").map((line) => /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line)).filter(Boolean) as RegExpExecArray[]
    const found: Array<{ pid: number; command: string }> = []
    for (const queue = [pid]; queue.length; ) { const parent = queue.pop()!; for (const row of rows) if (Number(row[2]) === parent) { found.push({ pid: Number(row[1]), command: row[3]!.replaceAll(repo, "<repo>").slice(0, 120) }); queue.push(Number(row[1])) } }
    return found
  }
  const alive = (pid: number) => { try { process.kill(pid, 0); return true } catch { return false } }
  const stop = async (engine: Engine) => {
    const children = descendants(engine.proc.pid!)
    const began = performance.now()
    const exited = new Promise<void>((done) => engine.proc.once("exit", () => done()))
    engine.proc.kill("SIGTERM")
    await Promise.race([exited, sleep(20_000)])
    const exitMs = Math.round(performance.now() - began)
    for (let i = 0; i < 20 && children.some((child) => alive(child.pid)); i++) await sleep(50)
    const refused = await fetch(engine.url).then(() => false, () => true)
    return { exitCode: engine.proc.exitCode, signal: engine.proc.signalCode, exitMs, close: engine.marks.get("close"), children: children.map((child) => child.command), orphans: children.filter((child) => alive(child.pid)), portRefused: refused }
  }
  const active = async (engine: Engine, directory: string) => {
    let plugins: Array<{ id: string; state: { status: string } }> = []
    for (let i = 0; i < 200; i++) {
      plugins = (await engine.call("GET", "/api/plugin", undefined, directory)).json?.data ?? []
      if (plugins.find((plugin) => plugin.id === "codepuppy.ext")?.state.status === "active") break
      await sleep(50)
    }
    return plugins
  }
  const messages = async (engine: Engine, id: string) => ((await engine.call("GET", `/api/session/${id}/message?order=asc&limit=200`)).json?.data ?? []) as Array<{ type: string; content?: Array<Record<string, any>>; text?: string }>
  const toolParts = async (engine: Engine, id: string) => (await messages(engine, id)).flatMap((message) => (message.content ?? []).filter((part) => part.type === "tool"))
  /** One turn whose tool call the scripted model makes as told, every question answered with `decision`. */
  const turn = async (engine: Engine, session: string, name: string, args: Record<string, unknown>, decision: "once" | "reject") => {
    const requests = model.requests.length
    await engine.call("POST", `/api/session/${session}/prompt`, { text: `CP-CALL ${JSON.stringify({ name, args })}` })
    const asked: Array<{ action: string; resources: string[] }> = []
    const waiting = engine.call("POST", `/api/experimental/session/${session}/wait`)
    let done = false
    void waiting.finally(() => (done = true))
    while (!done) {
      for (const request of await pending(engine, session)) { asked.push({ action: request.action, resources: request.resources }); await engine.call("POST", `/api/session/${session}/permission/${request.id}/reply`, { decision }) }
      await sleep(50)
    }
    const part = (await toolParts(engine, session)).at(-1)
    return { asked, state: part?.state, tool: part?.name ?? part?.tool, modelRequests: model.requests.length - requests }
  }
  const pending = async (engine: Engine, session: string) => ((await engine.call("GET", `/api/session/${session}/permission`)).json?.data ?? []) as Array<{ id: string; action: string; resources: string[] }>
  return { root, home, trusted, untrusted, userData, storage, ledger, boot, stop, active, messages, toolParts, turn, pending }
}
export type Sandbox = Awaited<ReturnType<typeof sandbox>>

/** Results with this machine's paths taken out, printed and written to the file the command names. */
export function finish(results: Array<{ runtime: string; checks: Check[]; failed?: string; [key: string]: unknown }>, extra: Record<string, unknown>) {
  const clean = JSON.parse(JSON.stringify({ ...extra, results }).replaceAll(iso, "<iso>").replaceAll(repo, "<repo>").replaceAll(homedir(), "<home>"))
  if (process.argv[2]) writeFileSync(process.argv[2], JSON.stringify(clean, null, 2) + "\n")
  let bad = 0
  for (const result of clean.results) {
    console.log(`\n== ${result.runtime} ${JSON.stringify(result.versions ?? {})} start ${result.startMs}ms`)
    if (result.failed) { bad++; console.log(result.failed) }
    for (const item of result.checks) { if (!item.ok) bad++; console.log(`${item.ok ? "ok  " : "FAIL"} ${item.name}${item.ok ? "" : ` ${JSON.stringify(item.detail).slice(0, 700)}`}`) }
  }
  process.exit(bad ? 1 : 0)
}
export type Check = { name: string; ok: boolean; detail: unknown }
export async function close() {
  model.stop()
  await egress.close()
  if (!process.env.T06_KEEP) rmSync(iso, { recursive: true, force: true })
}
