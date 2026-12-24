// Runs inside the process of the managed engine, in the order of the shipped sidecar: execution host, startup document,
// credentials, configuration injection, the real extension, then startEngine() of the built engine.mjs.
// `managed-engine.ts` bundles it for the standalone Node; `engine-embed` stays external and is the built engine.
import { readFileSync } from "node:fs"
import { pathToFileURL } from "node:url"
import { publishProviderAllowList, providerAllowList } from "../../../../packages/ext/src/provider-allow"
import { registerRuntimePluginFixture } from "../../../../packages/plugin/test/runtime-plugin-fixture"
import { injectCodePuppyConfig } from "../../../../packages/ui-mac/src/main/codepuppy-config-injection"
import { engineModelConfig, type CodePuppyModelConfig } from "../../../../packages/ui-mac/src/main/codepuppy-models"
import { withEngineAuthorization } from "../../../../packages/ui-mac/src/main/engine-authorization"
import { engineProjectTrust } from "../../../../packages/ui-mac/src/main/engine-project-trust"
import { buildEngineServerOptions } from "../../../../packages/ui-mac/src/main/engine-server-options"
import { installExecutionHost } from "../../../../packages/ui-mac/src/main/execution-host"
import { publishInProcessEngine } from "../../../../packages/ui-mac/src/main/in-process-engine"
import { publishTestBootstrap } from "../../../../packages/ui-mac/test-component/codepuppy-bootstrap-fixture"
import { handOverCredentials } from "../../../../packages/ui-mac/test-component/credential-table"
import { codepuppyBootstrap } from "../../../../packages/util/src/codepuppy-bootstrap"

export type DriverInput = {
  bootstrap: Parameters<typeof publishTestBootstrap>[0]
  profile: string
  worker: string
  password: string
  /** Nodes of the user, in the shape main projects them from; the platform's comes from the injection. */
  models: CodePuppyModelConfig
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
// The sandbox has no applied platform catalog, so the platform's own table of models is empty.
content.providers.codepuppy!.models = { m: { name: "m" } }
const own = engineModelConfig(input.models)
Object.assign(content.providers, own.providers)
content.policies.push(...own.policies.filter((policy) => policy.effect === "allow"))
publishProviderAllowList([...providerAllowList()!, ...input.models.enabled_providers])
if (input.plugin) {
  content.plugins.push(input.plugin)
  registerRuntimePluginFixture(input.plugin)
}
await import(pathToFileURL(`${paths.extPlugin!}/server.js`).href)
const { startEngine, ENGINE_VERSION } = await import("../../../../packages/ui-mac/engine/engine-embed")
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
  process.report.excludeNetwork = true
  mark("libraries", (process.report.getReport() as { sharedObjects: string[] }).sharedObjects)
})
mark("ready", { url: engine.url, engineVersion: ENGINE_VERSION, node: process.versions.node, modules: process.versions.modules, electron: process.versions.electron ?? null })
