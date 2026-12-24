// T06 runtime probe, engine side. Same order as the shipped sidecar and test-fixtures/process-fence/engine-embed-driver.ts:
// execution host → startup document → credentials → config injection → real ext → startEngine() of the built engine.mjs.
// Bundled by run.ts for plain Node and for Electron's Node; `engine-embed` stays external and resolves to the built engine.
import { readFileSync } from "node:fs"
import { pathToFileURL } from "node:url"
import { injectCodePuppyConfig } from "../../../../packages/ui-mac/src/main/codepuppy-config-injection"
import { buildEngineServerOptions } from "../../../../packages/ui-mac/src/main/engine-server-options"
import { withEngineAuthorization } from "../../../../packages/ui-mac/src/main/engine-authorization"
import { publishInProcessEngine } from "../../../../packages/ui-mac/src/main/in-process-engine"
import { engineProjectTrust } from "../../../../packages/ui-mac/src/main/engine-project-trust"
import { installExecutionHost } from "../../../../packages/ui-mac/src/main/execution-host"
import { publishTestBootstrap } from "../../../../packages/ui-mac/test-component/codepuppy-bootstrap-fixture"
import { handOverCredentials } from "../../../../packages/ui-mac/test-component/credential-table"
import { codepuppyBootstrap } from "../../../../packages/util/src/codepuppy-bootstrap"

const input = JSON.parse(readFileSync(process.env.T06_INPUT!, "utf8")) as {
  bootstrap: Parameters<typeof publishTestBootstrap>[0]
  profile: string
  worker: string
  password: string
}
/** T06 step 2: held plugins to load and switches to turn on for this start only, on top of what Code Puppy injects. */
const trial = JSON.parse(process.env.T06_TRIAL ?? "{}") as { plugins?: string[]; flags?: string[] }
const mark = (name: string, value: unknown) => console.log(`T06 ${JSON.stringify({ name, value })}`)
const started = performance.now()

const execution = await installExecutionHost({ profile: input.profile, workerFile: input.worker, originalProxyEnvironment: {}, post: () => {} })
publishTestBootstrap(input.bootstrap)
const paths = codepuppyBootstrap().paths
const storage = paths.engineStorage
Object.assign(process.env, { XDG_DATA_HOME: storage.dataHome, XDG_CACHE_HOME: storage.cacheHome, XDG_STATE_HOME: storage.stateHome, OPENCODE_CONFIG_DIR: storage.config })
handOverCredentials(paths.userData)
const injection = injectCodePuppyConfig(paths.userData, paths.extPlugin!, "stable", paths.userConfig ?? null)
mark("injection", injection.ok ? "ok" : injection.error.message)
const content = JSON.parse(injection.config.content) as { plugins: string[]; experimental: Record<string, boolean>; providers: Record<string, { models?: Record<string, unknown> }> }
content.plugins = content.plugins.filter((entry) => !trial.plugins?.some((id) => entry === `-${id}`))
for (const flag of trial.flags ?? []) content.experimental[flag] = true
// No applied platform catalog in the sandbox, so its model table is empty; one model is enough to send a turn.
content.providers.codepuppy!.models = { m: { name: "m" } }
await import(pathToFileURL(`${paths.extPlugin!}/server.js`).href)
// As sidecar.ts does: the version is the one compiled into the built engine, not one this probe supplies.
const { startEngine, ENGINE_VERSION } = await import("../../../../packages/ui-mac/engine/engine-embed")
let dispatched = false
const engine = await startEngine(
  buildEngineServerOptions({
    hostname: "127.0.0.1",
    port: 0,
    password: input.password,
    engineVersion: ENGINE_VERSION,
    databasePath: storage.database,
    configDirectory: storage.config,
    config: { ...injection.config, content: JSON.stringify(content) },
    models: { ...(injection.models.file ? { file: injection.models.file } : {}), fetch: false },
    filewatcher: false,
    platform: process.platform,
  }),
  {
    onDispatch: (dispatch) => {
      dispatched = true
      publishInProcessEngine(withEngineAuthorization(dispatch, input.password))
    },
    packageManagerEnvironment: {},
    projectTrust: engineProjectTrust,
  },
)
process.on("SIGTERM", () => {
  const closing = performance.now()
  void engine
    .close()
    .then(() => mark("close", { ok: true, ms: Math.round(performance.now() - closing) }), (error) => mark("close", { ok: false, error: String(error) }))
    .then(() => execution.close())
    .finally(() => process.exit(0))
})
mark("ready", {
  url: engine.url,
  dispatched,
  engineVersion: ENGINE_VERSION,
  startMs: Math.round(performance.now() - started),
  versions: { node: process.versions.node, electron: process.versions.electron, v8: process.versions.v8, modules: process.versions.modules, sqlite: process.versions.sqlite, openssl: process.versions.openssl, undici: process.versions.undici },
})
