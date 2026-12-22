// The engine of this repository behind the desktop's bridge, for the live tests of the desktop. It
// follows `packages/ui-mac/src/main/sidecar.ts` step by step with that file's own modules, on Bun and
// from source: the bootstrap gate, the credential table, the configuration built from the data root
// and `@codepuppy/ext`, without which it does not report ready either. Left out is what needs built
// files or the desktop's own process: the fence, connector launchers, remote-skill consent and the
// proxy environment.
import * as fs from "node:fs"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { injectCodePuppyConfig } from "../../../../../../packages/ui-mac/src/main/codepuppy-config-injection"
import { withEngineAuthorization } from "../../../../../../packages/ui-mac/src/main/engine-authorization"
import { engineProjectTrust } from "../../../../../../packages/ui-mac/src/main/engine-project-trust"
import { buildEngineServerOptions } from "../../../../../../packages/ui-mac/src/main/engine-server-options"
import { createHostCodeRequester } from "../../../../../../packages/ui-mac/src/main/host-code-requester"
import { publishInProcessEngine, type EngineFetch } from "../../../../../../packages/ui-mac/src/main/in-process-engine"
import { acceptCodePuppyBootstrap, assertEngineReadsBootstrap } from "../../../../../../packages/ui-mac/src/main/sidecar-bootstrap-gate"
import { createCredentialRequester, publishAcknowledged } from "../../../../../../packages/ui-mac/src/main/sidecar-credentials"
import { assertExtPluginActive } from "../../../../../../packages/ui-mac/src/main/sidecar-ext-ready"
import { prewarmInitialLocation } from "../../../../../../packages/ui-mac/src/main/sidecar-location-prewarm"
import { sidecarNativeSources } from "../../../../../../packages/ui-mac/src/main/sidecar-native-sources"
import { parseSidecarCommand, type StartCommand } from "../../../../../../packages/ui-mac/src/main/sidecar-protocol"
import { buildReadyMessage } from "../../../../../../packages/ui-mac/src/main/sidecar-ready-message"
import { stopSidecarEngine, type StoppableEngine } from "../../../../../../packages/ui-mac/src/main/sidecar-stop"
import { readRuntimeSnapshot } from "../../../../../../packages/ui-mac/src/shared/extension-runtime-snapshot-read"
import { createPackageManagerEnvironmentRequester, installPackageManagerEnvironment } from "../../../../../../packages/ui-mac/src/shared/package-manager-environment"
import { bindRuntimePluginHost, createRuntimePluginHost, runtimePluginRefusals } from "../../../../../../packages/plugin/src/codepuppy-runtime-plugins"
import {
  installCodePuppyCredentialSource,
  installCodePuppyInlineConfigSource,
  publishCodePuppyCredentials,
} from "../../../../../../packages/util/src/codepuppy-credentials"

const port = (process as any).parentPort
const post = (message: unknown) => port.postMessage(message)
const credentials = createCredentialRequester(post)
let packageManager: ReturnType<typeof createPackageManagerEnvironmentRequester> | undefined
let engine: StoppableEngine | undefined

async function start(command: StartCommand) {
  try {
    const bootstrap = acceptCodePuppyBootstrap(command.bootstrap)
    const { paths } = bootstrap
    publishCodePuppyCredentials(command.credentials)
    installCodePuppyCredentialSource(() => credentials.pull())
    const snapshot = command.runtimeSnapshot ??
      readRuntimeSnapshot(paths.globalRoot) ?? { v: 1 as const, revision: 0, packages: [], projectTrust: [], enabledSkillDirs: [] }
    const hostCode = createHostCodeRequester(post)
    port.on("message", (event: { data: unknown }) => hostCode.receive(event.data as never))
    bindRuntimePluginHost(
      createRuntimePluginHost({ purpose: bootstrap.purpose, snapshot, begin: hostCode.begin, settle: hostCode.settle }),
    )
    packageManager = createPackageManagerEnvironmentRequester(post, command.packageManagerEnvironment)
    installPackageManagerEnvironment(command.packageManagerEnvironment, () => packageManager!.pull())
    // The engine reads these while it is imported.
    Object.assign(process.env, {
      XDG_DATA_HOME: paths.engineStorage.dataHome,
      XDG_CACHE_HOME: paths.engineStorage.cacheHome,
      XDG_STATE_HOME: paths.engineStorage.stateHome,
      OPENCODE_CONFIG_DIR: paths.engineStorage.config,
    })
    const configure = () =>
      injectCodePuppyConfig(paths.userData, paths.extPlugin, bootstrap.registryChannel, paths.userConfig ?? null)
    const injection = configure()
    installCodePuppyInlineConfigSource(() => configure().config.content)
    const module = await import("../../../../../../packages/ui-mac/engine/engine-embed")
    assertEngineReadsBootstrap(module)
    const ext = paths.extPlugin
      ? import(pathToFileURL(join(paths.extPlugin, "server.js")).href).then(() => undefined)
      : Promise.resolve()
    ext.catch((error) => console.warn("@codepuppy/ext did not load", error))
    let inProcess: EngineFetch | undefined
    engine = await module.startEngine(
      buildEngineServerOptions({
        hostname: command.hostname,
        port: command.port,
        password: command.password,
        engineVersion: module.ENGINE_VERSION,
        databasePath: paths.database,
        configDirectory: paths.engineConfigDirectory,
        config: injection.config,
        models: { file: injection.models.file, fetch: bootstrap.engine.modelsFetch },
        filewatcher: bootstrap.engine.filewatcher,
        platform: process.platform,
      }),
      {
        packageManagerEnvironment: command.packageManagerEnvironment,
        refreshPackageManagerEnvironment: () => packageManager!.pull(),
        onDispatch: (dispatch) => {
          inProcess = withEngineAuthorization(dispatch, command.password)
          publishInProcessEngine(inProcess)
        },
        projectTrust: engineProjectTrust,
        nativeSources: sidecarNativeSources(ext),
      },
    )
    fs.mkdirSync(paths.initialDirectory, { recursive: true })
    const prewarmed = await prewarmInitialLocation({ request: inProcess! as never }, paths.initialDirectory, { password: command.password })
    await ext
    await assertExtPluginActive(inProcess!, paths.initialDirectory, paths.extPlugin)
    post(buildReadyMessage(injection, prewarmed))
    post({ type: "engine.heartbeat", refusals: runtimePluginRefusals() })
  } catch (error) {
    post({ type: "error", error: { message: error instanceof Error ? error.message : String(error) } })
    setImmediate(() => process.exit(1))
  }
}

async function stop() {
  credentials.close("sidecar stopping")
  packageManager?.close()
  try {
    await stopSidecarEngine(engine)
  } finally {
    post({ type: "stopped" })
    setImmediate(() => process.exit(0))
  }
}

port.on("message", (event: { data: unknown }) => {
  if (packageManager?.receive(event.data)) return
  const parsed = parseSidecarCommand(event.data)
  if (parsed.kind === "ignored") return
  if (parsed.kind === "invalid-start") {
    post({ type: "error", error: { message: `invalid start command: ${parsed.detail}` } })
    return void setImmediate(() => process.exit(1))
  }
  const command = parsed.command
  if (command.type === "start") return void start(command)
  if (command.type === "stop") return void stop()
  if (command.type !== "credentials") return
  if ("revision" in command) publishAcknowledged(command, post)
  else if ("id" in command) credentials.receive(command)
  else publishCodePuppyCredentials(command.credentials)
})
