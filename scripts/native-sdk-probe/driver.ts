// Runs inside the process of the managed engine, in the order of the shipped sidecar: execution host, startup document,
// credentials, configuration injection, the ways out of this machine, the real extension, then startEngine() of the built engine.mjs.
// `managed-engine.ts` bundles it for the standalone Node; `engine-embed` stays external and is the built engine.
import { createHash } from "node:crypto"
import { existsSync, readFileSync } from "node:fs"
import http from "node:http"
import { createRequire } from "node:module"
import tls from "node:tls"
import { pathToFileURL } from "node:url"
import { registerRuntimePluginFixture } from "../../packages/plugin/test/runtime-plugin-fixture"
import { injectCodePuppyConfig } from "../../packages/ui-mac/src/main/codepuppy-config-injection"
import { withEngineAuthorization } from "../../packages/ui-mac/src/main/engine-authorization"
import { engineProjectTrust } from "../../packages/ui-mac/src/main/engine-project-trust"
import { buildEngineServerOptions } from "../../packages/ui-mac/src/main/engine-server-options"
import { installExecutionHost } from "../../packages/ui-mac/src/main/execution-host"
import { publishInProcessEngine } from "../../packages/ui-mac/src/main/in-process-engine"
import { publishTestBootstrap } from "../../packages/ui-mac/test-component/codepuppy-bootstrap-fixture"
import { handOverCredentials } from "../../packages/ui-mac/test-component/credential-table"
import type { Native } from "../../packages/codepuppy-engine-native/engine/native"
import { codepuppyBootstrap } from "../../packages/util/src/codepuppy-bootstrap"

export type DriverInput = {
  bootstrap: Parameters<typeof publishTestBootstrap>[0]
  profile: string
  worker: string
  password: string
  /** Models by provider, in the words of the engine's configuration. The platform has no others here: its table comes from a catalog this folder does not have. */
  models: Record<string, Record<string, object>>
  /** Where a provider answers instead of at its real address. The app knows only the real one of a provider it ships. */
  addresses: Record<string, string>
  /** The client certificate a provider asks for, in the words of the engine's configuration. */
  certificates?: Record<string, { cert: string; key: string }>
  /** A plugin that stands for one of the user's. */
  plugin?: string
}

const input = JSON.parse(readFileSync(process.env.PROBE_INPUT!, "utf8")) as DriverInput
const mark = (name: string, value: unknown) => console.log(`PROBE ${JSON.stringify({ name, value })}`)

const execution = await installExecutionHost({ profile: input.profile, workerFile: input.worker, originalProxyEnvironment: {}, post: () => {} })
publishTestBootstrap(input.bootstrap)
const paths = codepuppyBootstrap().paths
const storage = paths.engineStorage
Object.assign(process.env, { XDG_DATA_HOME: storage.dataHome, XDG_CACHE_HOME: storage.cacheHome, XDG_STATE_HOME: storage.stateHome, OPENCODE_CONFIG_DIR: storage.config })
handOverCredentials(paths.userData)
const injection = injectCodePuppyConfig(paths.userData, paths.extPlugin!, "stable", paths.userConfig ?? null)
if (!injection.ok) throw new Error(injection.error.message)
const content = JSON.parse(injection.config.content) as { providers: Record<string, any>; policies: unknown[]; plugins: string[] }
const provider = (id: string) => {
  if (!content.providers[id]) throw new Error(`the engine is not given the provider ${id}`)
  return content.providers[id]
}
provider("codepuppy").models = {}
for (const [id, models] of Object.entries(input.models)) {
  for (const [name, model] of Object.entries(models)) provider(id).models[name] = { ...provider(id).models[name], ...model }
}
for (const [id, baseURL] of Object.entries(input.addresses)) provider(id).settings.baseURL = baseURL
for (const [id, certificate] of Object.entries(input.certificates ?? {})) provider(id).settings.tls = certificate
if (input.plugin) {
  content.plugins.push(input.plugin)
  registerRuntimePluginFixture(input.plugin)
}

// What `sidecar.ts` does before it imports the engine (`ensureLoopbackNoProxy`, `useSystemCertificates`, `useEnvProxy`). Without it the
// requests of the engine would not go through the proxy of the environment.
for (const name of ["NO_PROXY", "no_proxy"])
  process.env[name] = [...new Set([...(process.env[name] ?? "").split(",").map((host) => host.trim()).filter(Boolean), "127.0.0.1", "localhost", "::1"])].join(",")
tls.setDefaultCACertificates([...new Set([...tls.getCACertificates("default"), ...tls.getCACertificates("system")])])
;(http as unknown as { setGlobalProxyFromEnv(): void }).setGlobalProxyFromEnv()

// The engine asks the module through its exports, so what it asks can be written down here, one entry for each call. Of the content
// only its hash is kept, and the name of the turn.
export type ModuleCall = { turn?: string; sent: string[]; answered: number[]; ended?: "end" | "failed"; closed: number }
const moduleFile = new URL("../assets/codepuppy-engine-native.node", import.meta.url).pathname
const module = existsSync(moduleFile) ? (createRequire(import.meta.url)(moduleFile) as { -readonly [name in keyof Native]: Native[name] }) : undefined
const calls: ModuleCall[] = []
if (module) {
  const { open, next, respond, close } = module
  const entries = new Map<unknown, ModuleCall>()
  module.open = (ask) => {
    const call = open(ask)
    const entry: ModuleCall = { turn: /T12<([^>]*)>/.exec(ask)?.[1], sent: [], answered: [], closed: 0 }
    calls.push(entry)
    entries.set(call, entry)
    return call
  }
  module.next = (call) => {
    const step = next(call)
    const { type, body } = JSON.parse(step) as { type: string; body: string }
    const entry = entries.get(call)!
    if (type === "send") entry.sent.push(createHash("sha256").update(body).digest("hex"))
    if (type === "end" || type === "failed") entry.ended = type
    return step
  }
  module.respond = (call, status, headers) => { entries.get(call)!.answered.push(status); respond(call, status, headers) }
  module.close = (call) => { entries.get(call)!.closed++; close(call) }
}

await import(pathToFileURL(`${paths.extPlugin!}/server.js`).href)
const { startEngine, ENGINE_VERSION } = await import("../../packages/ui-mac/engine/engine-embed")
const engine = await startEngine(
  buildEngineServerOptions({
    hostname: "127.0.0.1", port: 0, password: input.password, engineVersion: ENGINE_VERSION,
    databasePath: storage.database, configDirectory: storage.config,
    config: { ...injection.config, content: JSON.stringify(content) },
    models: { ...(injection.models.file ? { file: injection.models.file } : {}), fetch: false },
    filewatcher: false, platform: process.platform,
  }),
  { onDispatch: (dispatch) => publishInProcessEngine(withEngineAuthorization(dispatch, input.password)), packageManagerEnvironment: {}, projectTrust: engineProjectTrust },
)
process.on("SIGTERM", () => void engine.close().then(() => execution.close()).finally(() => process.exit(0)))
process.on("SIGUSR2", () => {
  Object.assign(process.report, { excludeNetwork: true })
  const libraries = (process.report.getReport() as { sharedObjects: string[] }).sharedObjects
  mark("sdk", { libraries, file: libraries.find((name) => name.endsWith("codepuppy-engine-native.node")), opened: module?.opened(), held: module?.held(), calls })
})
// Main renewed a credential and hands the whole table over again, as it does while the engine runs.
process.on("SIGHUP", () => { handOverCredentials(); mark("credentials", {}) })
mark("ready", { url: engine.url, engineVersion: ENGINE_VERSION, node: process.versions.node, modules: process.versions.modules, electron: process.versions.electron ?? null })
