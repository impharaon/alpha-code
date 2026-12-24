// Runs inside the process of the managed engine, in the order of the shipped sidecar: execution host, startup document,
// credentials, configuration injection, the real extension, then startEngine() of the built engine.mjs.
// `managed-engine.ts` bundles it for the standalone Node; `engine-embed` stays external and is the built engine.
import { readFileSync } from "node:fs"
import { createRequire } from "node:module"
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
if (input.plugin) {
  content.plugins.push(input.plugin)
  registerRuntimePluginFixture(input.plugin)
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
  const file = libraries.find((name) => name.endsWith("codepuppy-engine-native.node"))
  // The module the engine has loaded, not another one: a library is in a process once.
  const module = file ? (createRequire(import.meta.url)(file) as Native) : undefined
  mark("sdk", { libraries, file, opened: module?.opened(), held: module?.held() })
})
mark("ready", { url: engine.url, engineVersion: ENGINE_VERSION, node: process.versions.node, modules: process.versions.modules, electron: process.versions.electron ?? null })
