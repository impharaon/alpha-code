// Isolated Electron Node driver for process-fence-engine.test.ts. The compiled production engine supplies
// its L1 adapters; install the production execution host before importing it, just like sidecar.start().
// CP1321_FETCH chooses the normal in-process handoff or a TCP control. Scheme B leaves the engine unfenced.
import { resolveEngineStoragePaths } from "../../src/main/engine-paths"
import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { join } from "node:path"
import { readFileSync } from "node:fs"
import { pathToFileURL } from "node:url"
import { injectCodePuppyConfig } from "../../../ext/host/main/codepuppy-config-injection"
import { buildEngineServerOptions } from "../../../ext/host/main/engine-server-options"
import { engineAuthorization, withEngineAuthorization } from "../../../ext/host/main/engine-authorization"
import { publishInProcessEngine } from "../../../ext/host/main/in-process-engine"
import { publishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { engineProjectTrust } from "../../../ext/host/main/engine-project-trust"
import { installExecutionHost } from "../../../ext/host/main/execution-host"

const env = process.env
const userData = env.CP1321_USER_DATA!
const extDir = env.CP1321_EXT_DIR || undefined
const password = env.CP1321_PASSWORD!
const mode = env.CP1321_FETCH ?? "in-process"

// `#1698`:sidecar 在注入、装 ext 之前发布启动文档;这里照做(全局根是测试交下来的那一个,引擎全局配置目录取沙箱 HOME 下的 opencode)
const execution = await installExecutionHost({
  profile: readFileSync(env.CODEPUPPY1321_FENCE_PROFILE!, "utf8"), workerFile: env.CP1321_WORKER!, originalProxyEnvironment: {}, post: () => {},
})
console.error("engine-embed-driver: execution host installed")
const paths = resolveEngineStoragePaths({ packaged: false, channel: "dev", env, home: env.HOME!, userDataPath: userData })
publishTestBootstrap({ engineStorage: paths, database: paths.database, engineConfigDirectory: paths.config,
  globalRoot: env.CODEPUPPY_GLOBAL_DIR!,
  userData,
  ...(extDir ? { extPlugin: extDir, extBundledManifest: join(extDir, "bundled-tools.json") } : {}),
})
const storage = codepuppyBootstrap().paths.engineStorage
Object.assign(process.env, { XDG_DATA_HOME: storage.dataHome, XDG_CACHE_HOME: storage.cacheHome, XDG_STATE_HOME: storage.stateHome, OPENCODE_CONFIG_DIR: storage.config })
const injection = injectCodePuppyConfig(userData, extDir, "stable", codepuppyBootstrap().paths.userConfig ?? null)
if (!injection.ok) console.error(`engine-embed-driver: injection failed: ${injection.error.message}`)
if (extDir) await import(pathToFileURL(join(extDir, "server.js")).href)
const { startEngine } = await import("../../../ext/engine/engine-embed")
const engine = await startEngine(
  buildEngineServerOptions({
    hostname: "127.0.0.1",
    port: 0,
    password,
    engineVersion: "test",
    databasePath: storage.database,
    configDirectory: storage.config,
    config: injection.config,
    models: { ...(injection.models.file ? { file: injection.models.file } : {}), fetch: false },
    filewatcher: false,
    platform: process.platform,
  }),
  { onDispatch: (dispatch) => void (mode === "in-process" && publishInProcessEngine(withEngineAuthorization(dispatch, password))), packageManagerEnvironment: {}, projectTrust: engineProjectTrust },
)
if (mode === "tcp")
  publishInProcessEngine(async (request) => {
    const url = new URL(request.url)
    const headers = new Headers(request.headers)
    headers.set("authorization", engineAuthorization(password))
    return fetch(new URL(url.pathname + url.search, engine.url), {
      method: request.method,
      headers,
      body: request.method === "GET" || request.method === "HEAD" ? undefined : await request.arrayBuffer(),
    })
  })
process.on("SIGTERM", () => {
  void engine.close().then(() => execution.close()).finally(() => process.exit(0))
})
console.log(`engine-embed-driver: listening ${engine.url} (fetch=${mode})`)
