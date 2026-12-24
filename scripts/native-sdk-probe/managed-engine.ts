// The managed engine on the standalone Node 24, seen from outside: a built engine.mjs, the real extension, the fence of its
// tools and a folder of its own, against models of this process. Nothing here talks to a public name.
import "./isolation"
import { spawn, spawnSync, type ChildProcess } from "node:child_process"
import { createHash, randomUUID } from "node:crypto"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { homedir } from "node:os"
import { dirname, join, relative, resolve } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { normalizeEngineConfigDocument } from "../../packages/core/src/config/codepuppy-document-check"
import { publishRuntimeTrust } from "../../packages/ext/test/runtime-fixture"
import { packageManagerScannerCode } from "../../packages/ui-mac/scripts/package-manager-build"
import { buildFenceAddon } from "../../packages/ui-mac/scripts/build-fence-addon"
import { credentialLayout, customProviderSecretName, readCredentialTable, secretFilePath, secretFileRef } from "../../packages/ui-mac/src/main/codepuppy-secret-files"
import { CUSTOM_PROVIDER_TRUTH_VERSION, customProviderTruthPath, type CustomProviderRecord } from "../../packages/ui-mac/src/main/custom-provider-truth"
import { buildPackageManagerControlReply } from "../../packages/ui-mac/src/main/codepuppy-sidecar-messages"
import { engineAuthorization } from "../../packages/ui-mac/src/main/engine-authorization"
import { writeEngineConfigForFork } from "../../packages/ui-mac/src/main/engine-explicit-config"
import { resolveEngineStoragePaths } from "../../packages/ui-mac/src/main/engine-paths"
import { startEgressPolicyProxy } from "../../packages/ui-mac/src/main/network-egress-proxy"
import { trialCompileProfile } from "../../packages/ui-mac/src/main/process-fence-compile"
import { planProcessFence } from "../../packages/ui-mac/src/main/process-fence-plan"
import { projectTrustIdentity } from "../../packages/ui-mac/src/main/project-trust-truth"
import { sidecarEgressProxyEnv } from "../../packages/ui-mac/src/main/sidecar-env"
import { layoutPaths } from "../../packages/ui-mac/src/main/user-data-layout"
import { testBootstrap } from "../../packages/ui-mac/test-component/codepuppy-bootstrap-fixture"
import { writeScopeReplyWithoutFence } from "../../packages/ui-mac/test-component/codepuppy-engine"
import { packageStoreFixture } from "../../packages/ui-mac/test-component/package-store-fixture"
import type { DriverInput, ModuleCall } from "./driver"

export const repo = resolve(import.meta.dir, "../..")
const mac = join(repo, "packages/ui-mac")
const requireMac = createRequire(join(mac, "package.json"))
const EXT = join(repo, "packages/ext/dist")
/** The standalone Node 24 a native package ships. */
export const NODE = process.env.NODE24 ?? join(homedir(), ".cache/cp-native-u30/node24/bin/node")

/**
 * A folder for one run, inside node_modules because the bundled driver finds `jsonc-parser` from there. `PROBE_BOX` names
 * one that stays, whose engines are not built again while they are those of this checkout.
 */
export function sandbox() {
  const cache = join(mac, "node_modules/.cache")
  const kept = process.env.PROBE_BOX && join(cache, process.env.PROBE_BOX)
  mkdirSync(kept || cache, { recursive: true })
  if (kept) return { path: realpathSync(kept), remove: () => {} }
  const path = realpathSync(mkdtempSync(join(cache, "engine-sdk-")))
  return { path, remove: () => rmSync(path, { recursive: true, force: true }) }
}

const sha256 = (...parts: (string | Uint8Array)[]) => parts.reduce((hash, part) => hash.update(String(part.length)).update(part), createHash("sha256")).digest("hex")
/** Everything a build of this checkout reads: what is committed, what is changed and what is new. */
export function buildInputs(plugin = "", checkout = repo) {
  const git = (...args: string[]) => {
    const { status, stdout, stderr } = spawnSync("git", args, { cwd: checkout, encoding: "utf8", maxBuffer: 1 << 28 })
    if (status !== 0) throw new Error(`git ${args[0]} failed: ${stderr}`)
    return stdout
  }
  const read = ["packages", "scripts", "bun.lock", "package.json"]
  const added = git("ls-files", "--others", "--exclude-standard", "-z", "--", ...read).split("\0").filter(Boolean)
  return sha256(plugin && relative(checkout, plugin), git("ls-tree", "HEAD", ...read), git("diff", "--no-ext-diff", "--binary", "HEAD", "--", ...read), ...added.flatMap((file) => [file, readFileSync(join(checkout, file))]))
}
const outputOf = (out: string) => sha256(...(readdirSync(out, { recursive: true }) as string[]).sort().filter((file) => statSync(join(out, file)).isFile()).flatMap((file) => [file, readFileSync(join(out, file))]))
const stampOf = (out: string) => `${out}.stamp.json`
/** An engine that was built from these inputs and is still as it was built. */
export const isKept = (out: string, inputs: string) => {
  try { return isDeepStrictEqual(JSON.parse(readFileSync(stampOf(out), "utf8")), { inputs, output: outputOf(out) }) } catch { return false }
}
export const keep = (out: string, inputs: string) => writeFileSync(stampOf(out), JSON.stringify({ inputs, output: outputOf(out) }))

/**
 * Builds the engine with the product's own script into `out`. `plugin` is a module whose default export makes one Vite
 * plugin for that folder; it is added in front of the script's own, by the two lines a build of this kind needs there.
 */
export function buildEngine(out: string, plugin?: string, env: Record<string, string> = {}) {
  const inputs = buildInputs(plugin)
  if (process.env.PROBE_BOX && isKept(out, inputs)) return { ok: true, output: "kept" }
  const script = join(mac, "scripts/build-engine.ts")
  const preload = join(out, "..", `build-${randomUUID()}.ts`)
  mkdirSync(dirname(preload), { recursive: true })
  const edits = [
    [`export const ENGINE_OUT_DIR = path.join(uiMac, "dist-engine")`, `export const ENGINE_OUT_DIR = ${JSON.stringify(out)}`],
    ...(plugin ? [[`config.plugins = [\n`, `config.plugins = [\n  (await import(${JSON.stringify(plugin)})).default(ENGINE_OUT_DIR),\n`]] : []),
  ]
  writeFileSync(preload, `Bun.plugin({ name: "engine-build", setup(build) {
    build.onLoad({ filter: /ui-mac\\/scripts\\/build-engine\\.ts$/ }, async (args) => {
      let contents = await Bun.file(args.path).text()
      for (const [from, to] of ${JSON.stringify(edits)}) {
        if (contents.split(from).length !== 2) throw new Error("build-engine.ts has not exactly one " + from)
        contents = contents.replace(from, () => to)
      }
      return { contents, loader: "ts" }
    })
  } })\n`)
  const built = spawnSync(process.execPath, ["--preload", preload, script], { cwd: mac, env: { ...process.env, ...env }, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 })
  rmSync(preload)
  if (built.status === 0) keep(out, inputs)
  return { ok: built.status === 0, output: built.stdout + built.stderr }
}

/** The four names the main process gives every chunk; engine.mjs is not loadable without them. */
const SHIM = `import __cjs_mod__ from "node:module";\nconst __filename = import.meta.filename;\nconst __dirname = import.meta.dirname;\nconst require = __cjs_mod__.createRequire(import.meta.url);\n`

/** What a process needs beside the engine: the bundled driver, the worker of the tools and the fence. */
export async function hostFiles(built: string, folder: string) {
  cpSync(built, folder, { recursive: true })
  writeFileSync(join(folder, "engine.mjs"), SHIM + readFileSync(join(built, "engine.mjs"), "utf8"))
  const result = await Bun.build({
    entrypoints: [join(import.meta.dir, "driver.ts"), join(mac, "src/main/execution-file-worker.ts")],
    outdir: join(folder, "driver"), naming: "[name].js", target: "node", format: "esm",
    plugins: [{
      name: "built-engine",
      setup(build) {
        build.onResolve({ filter: /engine-embed$/ }, (args) => (args.importer.endsWith("/driver.ts") ? { path: join(folder, "engine.mjs"), external: true } : undefined))
        build.onResolve({ filter: /^jsonc-parser$/ }, () => ({ path: requireMac.resolve("jsonc-parser"), external: true }))
        build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: "scanner", namespace: "scanner" }))
        build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
      },
    }],
  })
  if (!result.success) throw new Error(String(result.logs))
  buildFenceAddon({ out: join(folder, "resources/codepuppy-fence/codepuppy_fence.node"), buildId: "engine-sdk" })
  return folder
}

export type Options = {
  /** A folder of `hostFiles`. */
  host: string
  /** An empty folder that outlives a restart. */
  root: string
  /** Where the platform's gateway answers. */
  platform: string
  /** Models by provider, in the words of the engine's configuration. What the app says of one stays unless it is said here. */
  models?: Record<string, Record<string, object>>
  /** Keys of the user for providers the app ships, by the name of the key (`byok-adapters.ts`), and where each answers here. */
  keys?: Record<string, { key: string; provider: string; baseURL: string }>
  /** Servers the user added, each with its key if there is one. */
  custom?: Array<CustomProviderRecord & { key?: string }>
  /** The client certificate a provider asks for. */
  certificates?: DriverInput["certificates"]
  /** The source of a plugin of the user's. */
  plugin?: string
  /** More environment for the engine's process. */
  env?: Record<string, string>
}
export const PLATFORM_KEY = "not-a-secret-platform"
const PASSWORD = "engine-sdk"
type Message = { id: string; type: string; content?: Array<Record<string, any>>; [key: string]: any }

/** The package ledger of main is one for its whole process, so engines are prepared one after the other. */
let preparing: Promise<unknown> = Promise.resolve()
function prepared(options: Options) {
  const mine = preparing.then(() => prepare(options))
  preparing = mine.catch(() => {})
  return mine
}

/** Main's half before the fork: the user's folder, the explicit configuration, the trust of the workspace and the fence. */
async function prepare({ host, root, ...options }: Options) {
  const at = (name: string) => join(root, name)
  const [home, workspace, userData] = [at("home"), at("workspace"), at("userData")]
  for (const folder of [home, workspace, join(userData, "engine-scratch-cwd")]) mkdirSync(folder, { recursive: true })
  const ledger = packageStoreFixture(userData)
  // Everything that is not on this machine goes to this proxy, and none of it further.
  const elsewhere: string[] = []
  const egress = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }], log: () => {}, authorize: (name, port) => { elsewhere.push(`${name}:${port}`); return false }, requestGrant: async () => "not-asked" })
  const globalRoot = ledger.paths.engine
  const env = { HOME: home, OPENCODE_TEST_HOME: home, XDG_DATA_HOME: join(home, ".local/share"), XDG_CACHE_HOME: join(home, ".cache"), XDG_CONFIG_HOME: join(home, ".config"), XDG_STATE_HOME: userData }
  const storage = resolveEngineStoragePaths({ packaged: false, channel: "dev", env, home, userDataPath: userData })
  const { keys = {}, custom = [] } = options
  const secrets = { CODEPUPPY_API_KEY: PLATFORM_KEY, ...Object.fromEntries(Object.entries(keys).map(([name, { key }]) => [name, key])), ...Object.fromEntries(custom.flatMap(({ id, key }) => (key === undefined ? [] : [[customProviderSecretName(id), key]]))) }
  const truth = customProviderTruthPath(userData)
  mkdirSync(dirname(truth), { recursive: true })
  writeFileSync(truth, JSON.stringify({ v: CUSTOM_PROVIDER_TRUTH_VERSION, providers: custom.map(({ key: _, ...record }) => record) }))
  for (const [name, value] of Object.entries(secrets)) {
    const file = secretFilePath(userData, name)
    mkdirSync(dirname(file), { recursive: true })
    writeFileSync(file, value, { mode: 0o600 })
  }
  const bootstrap = {
    registryChannel: "dev" as const, engineStorage: storage, database: storage.database, engineConfigDirectory: storage.config, globalRoot, userData,
    userConfig: layoutPaths(userData).config, runtimeSnapshot: layoutPaths(userData).runtimeSnapshot,
    extPlugin: EXT, extBundledManifest: join(EXT, "bundled-tools.json"),
    platform: { credentialRef: secretFileRef(userData, "CODEPUPPY_API_KEY"), modelProxyBaseURL: options.platform },
    policyAccount: `acct:${createHash("sha256").update("engine-sdk").digest("hex")}`,
    engine: { modelsFetch: false as const, filewatcher: false },
  }
  writeEngineConfigForFork(testBootstrap(bootstrap), readCredentialTable(credentialLayout({ userDataPath: userData }).tables), normalizeEngineConfigDocument)
  if (!existsSync(join(workspace, ".git"))) spawnSync("git", ["init", "-q"], { cwd: workspace })
  publishRuntimeTrust(globalRoot, projectTrustIdentity(realpathSync(workspace))!.directory, true)
  const plan = planProcessFence(
    {
      standaloneConfigDirectory: join(home, ".config/opencode"), engineStorage: storage, userDataPath: userData, sidecarEnv: env,
      addon: { packaged: true, resourcesPath: join(host, "resources"), moduleDir: "/unused", exists: existsSync },
      egressProxyPort: egress.port, carriedWorkspaces: [workspace], engineConfigDirectory: storage.config,
      homebrewFence: [], credentialStores: credentialLayout({ userDataPath: userData }).fence,
    },
    {
      homeDir: () => home, codepuppyGlobalRoot: () => globalRoot, appStateRoot: () => at("codepuppy-state"), realpath: (path) => realpathSync.native(path),
      defaultWorkspace: () => workspace, readWorkspaces: () => [], mkdirp: (path) => void mkdirSync(path, { recursive: true }), compile: trialCompileProfile, log: () => {},
      isDirectory: (path) => { try { return statSync(path).isDirectory() } catch { return false } },
    },
  )
  await ledger.close()
  let plugin: string | undefined
  if (options.plugin) {
    plugin = at("plugin")
    mkdirSync(plugin, { recursive: true })
    writeFileSync(join(plugin, "server.js"), options.plugin)
  }
  const input: DriverInput = {
    bootstrap, profile: plan.profile, worker: join(host, "driver/execution-file-worker.js"), password: PASSWORD, plugin,
    models: options.models ?? { codepuppy: { m: { name: "m" } } },
    addresses: Object.fromEntries(Object.values(keys).map(({ provider, baseURL }) => [provider, baseURL])), certificates: options.certificates,
  }
  const file = at("input.json")
  writeFileSync(file, JSON.stringify(input), { mode: 0o600 })
  return {
    egress, elsewhere, workspace, storage, plugin, cwd: join(userData, "engine-scratch-cwd"),
    env: { PATH: process.env.PATH!, ...env, TMPDIR: process.env.TMPDIR ?? "/tmp", ...sidecarEgressProxyEnv(egress.port), NO_COLOR: "1", OPENCODE_NODE_PTY_PATH: requireMac.resolve("@lydell/node-pty"), PROBE_INPUT: file, ...options.env },
  }
}

export async function managedEngine(options: Options) {
  const { egress, elsewhere, workspace, storage, plugin, cwd, env } = await prepared(options)
  const log: string[] = []
  const marks = new Map<string, any>()
  const child = spawn(NODE, ["--import", join(mac, "test-fixtures/process-fence/engine-parent-port-preload.ts"), join(options.host, "driver/driver.js")], { cwd, env, stdio: ["ignore", "pipe", "pipe", "ipc"] }) as ChildProcess
  const exited = new Promise<number | null>((done) => child.once("exit", (code) => done(code)))
  // Main's half of the pipe: no package manager in this generation, and directories as main judges them without a fence.
  child.on("message", (message: { type?: string; id?: number }) => {
    const reply = message.type === "codepuppy.write-scope.request" ? writeScopeReplyWithoutFence(message)
      : message.type === "codepuppy.package-manager.request" ? buildPackageManagerControlReply(message.id!, { ok: false, error: "unavailable" }) : undefined
    if (reply) child.send(reply as never)
  })
  let unread = ""
  child.stdout!.on("data", (chunk: Buffer) => {
    unread += chunk.toString("utf8")
    for (let end = unread.indexOf("\n"); end >= 0; end = unread.indexOf("\n")) {
      const line = unread.slice(0, end)
      unread = unread.slice(end + 1)
      if (!line.startsWith("PROBE ")) { log.push(line); continue }
      const { name, value } = JSON.parse(line.slice(6))
      marks.set(name, value)
    }
  })
  child.stderr!.on("data", (chunk: Buffer) => void log.push(chunk.toString("utf8")))
  const marked = async (name: string, ms = 40_000) => {
    const deadline = Date.now() + ms
    while (!marks.has(name)) {
      if (child.exitCode !== null || Date.now() > deadline) return undefined
      await Bun.sleep(20)
    }
    return marks.get(name)
  }
  const ready = await marked("ready")
  if (!ready) {
    child.kill("SIGKILL")
    await egress.close()
    throw new EngineDidNotStart(await exited, log.join("\n"))
  }

  const url = ready.url as string
  const authorization = engineAuthorization(PASSWORD)
  const call = async (method: string, path: string, body?: unknown, ms = 30_000) => {
    const response = await fetch(new URL(path, url), {
      method, headers: { authorization, "content-type": "application/json", "x-opencode-directory": encodeURIComponent(workspace) },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }), signal: AbortSignal.timeout(ms),
    })
    const text = await response.text()
    try { return { status: response.status, json: JSON.parse(text) } } catch { return { status: response.status, json: text as any } }
  }
  for (let tries = 0; tries < 400; tries++) {
    const plugins = ((await call("GET", "/api/plugin")).json?.data ?? []) as Array<{ id: string; state: { status: string } }>
    if (plugins.length && ["codepuppy.ext", ...(plugin ? ["probe.user-plugin"] : [])].every((id) => plugins.find((item) => item.id === id)?.state.status === "active")) break
    await Bun.sleep(25)
  }
  const events: Array<{ type: string; data?: any }> = []
  const listening = new AbortController()
  const feed = await fetch(new URL("/api/event", url), { headers: { authorization, "x-opencode-directory": encodeURIComponent(workspace) }, signal: listening.signal })
  void (async () => {
    let buffer = ""
    for await (const chunk of feed.body as any) {
      buffer += Buffer.from(chunk).toString("utf8")
      for (let end = buffer.indexOf("\n\n"); end >= 0; end = buffer.indexOf("\n\n")) {
        const data = buffer.slice(0, end).split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5).trim()).join("")
        buffer = buffer.slice(end + 2)
        if (data) events.push(JSON.parse(data))
      }
    }
  })().catch(() => {})

  return {
    ready, log, events, workspace, call, storage,
    /** What the engine wanted to reach outside of this machine. The proxy let none of it out. */
    elsewhere,
    /** `null` leaves the session without a name, and the engine asks a model for one. */
    session: async (model: { providerID: string; id: string; variant?: string }, title: string | null = "probe", agent = "codepuppy-ask") => {
      const created = await call("POST", "/api/session", { location: { directory: workspace }, model, agent, ...(title === null ? {} : { title }) })
      if (created.status !== 200) throw new Error(`no session: ${JSON.stringify(created)}`)
      return created.json.data.id as string
    },
    prompt: (id: string, text: string) => call("POST", `/api/session/${id}/prompt`, { text }),
    /** Waits for the session to rest, `ms` at most, and answers every question it asks on the way. */
    settled: async (id: string, decision: "once" | "reject" = "once", ms = 180_000) => {
      let resting = false
      const asked: string[] = []
      const waiting = call("POST", `/api/experimental/session/${id}/wait`, undefined, ms).finally(() => (resting = true))
      // It is awaited below. Until then a wait that breaks ends the loop.
      waiting.catch(() => {})
      while (!resting) {
        for (const request of ((await call("GET", `/api/session/${id}/permission`)).json?.data ?? []) as Array<{ id: string; action: string }>) {
          asked.push(request.action)
          await call("POST", `/api/session/${id}/permission/${request.id}/reply`, { decision })
        }
        await Bun.sleep(20)
      }
      await waiting
      return asked
    },
    messages: async (id: string) => ((await call("GET", `/api/session/${id}/message?order=asc&limit=200`)).json?.data ?? []) as Message[],
    /** The native files the process has loaded, and what the module of the Rust AI SDK counted if it is one of them. */
    sdk: async () => { marks.delete("sdk"); child.kill("SIGUSR2"); return (await marked("sdk")) as { libraries: string[]; file?: string; opened?: number; held?: number; calls: ModuleCall[] } },
    /** Main gets another key for the platform and hands it to the engine while it runs. */
    renewPlatformKey: async (key: string) => {
      writeFileSync(secretFilePath(join(options.root, "userData"), "CODEPUPPY_API_KEY"), key, { mode: 0o600 })
      marks.delete("credentials")
      child.kill("SIGHUP")
      if (!(await marked("credentials"))) throw new Error("the engine did not take the new key")
    },
    stop: async () => {
      listening.abort()
      child.kill("SIGTERM")
      const code = await Promise.race([exited, Bun.sleep(15_000).then(() => "did not stop" as const)])
      child.kill("SIGKILL")
      await egress.close()
      return code
    },
  }
}
export type ManagedEngine = Awaited<ReturnType<typeof managedEngine>>

export class EngineDidNotStart extends Error {
  constructor(readonly code: number | null, readonly output: string) {
    super(`the engine did not start (exit ${code}):\n${output.slice(-4000)}`)
  }
}
