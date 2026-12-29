// The engine of this repository behind the desktop's bridge, for the live tests of the desktop. It
// follows `packages/ext/host/main/sidecar.ts` step by step with that file's own modules, on Bun and
// from source: the bootstrap gate, the credential table, the configuration built from the data root
// and `@codepuppy/ext`, without which it does not report ready either. What its build has a request for
// a folder outside of the project say is said here too: what it is for. Left out is what needs built
// files or the desktop's own process: the fence, remote-skill consent and the proxy environment. The
// host of the connectors' starts is there for an installation that says it carries their launchers.
import * as fs from "node:fs"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { projectDirectoryAccessSource, sources } from "../../../../../../packages/ext/engine/file-access-transform"
import { injectCodePuppyConfig } from "../../../../../../packages/ext/host/main/codepuppy-config-injection"
import { createConnectorLaunchSidecarHost } from "../../../../../../packages/ext/host/main/connector-launch-sidecar"
import { withEngineAuthorization } from "../../../../../../packages/ext/host/main/engine-authorization"
import { engineProjectTrust } from "../../../../../../packages/ext/host/main/engine-project-trust"
import { buildEngineServerOptions } from "../../../../../../packages/ext/host/main/engine-server-options"
import { createHostCodeRequester } from "../../../../../../packages/ext/host/main/host-code-requester"
import { publishInProcessEngine, type EngineFetch } from "../../../../../../packages/ext/host/main/in-process-engine"
import { serveMcpRuntime } from "../../../../../../packages/ext/host/main/mcp-runtime-message"
import { acceptCodePuppyBootstrap, assertEngineReadsBootstrap } from "../../../../../../packages/ext/host/main/sidecar-bootstrap-gate"
import { createCredentialRequester, publishAcknowledged } from "../../../../../../packages/ext/host/main/sidecar-credentials"
import { assertExtPluginActive } from "../../../../../../packages/ext/host/main/sidecar-ext-ready"
import { prewarmInitialLocation } from "../../../../../../packages/ext/host/main/sidecar-location-prewarm"
import { startHeartbeat } from "../../../../../../packages/ext/host/main/sidecar-heartbeat"
import { sidecarNativeSources } from "../../../../../../packages/ext/host/main/sidecar-native-sources"
import { parseSidecarCommand, type StartCommand } from "../../../../../../packages/ext/host/main/sidecar-protocol"
import { buildReadyMessage } from "../../../../../../packages/ext/host/main/sidecar-ready-message"
import { stopSidecarEngine, type StoppableEngine } from "../../../../../../packages/ext/host/main/sidecar-stop"
import { readRuntimeSnapshot } from "../../../../../../packages/ext/host/shared/extension-runtime-snapshot-read"
import { createPackageManagerEnvironmentRequester, installPackageManagerEnvironment } from "../../../../../../packages/ext/host/shared/package-manager-environment"
import { bindRuntimePluginHost, createRuntimePluginHost } from "../../../../../../packages/plugin/src/codepuppy-runtime-plugins"
import { publishConnectorLaunchHost } from "../../../../../../packages/util/src/codepuppy-connector-launch"
import {
  installCodePuppyCredentialSource,
  installCodePuppyInlineConfigSource,
  publishCodePuppyCredentials,
} from "../../../../../../packages/util/src/codepuppy-credentials"
import { mcpRuntimes, onMcpRuntimeEvent } from "../../../../../../packages/util/src/codepuppy-mcp-runtime"

// `packages/ext/scripts/build-engine.ts` does the same to these files. Without it nobody hears whether a tool reads
// or writes there, and all of it passes for reading.
Bun.plugin({
  name: "directory-access",
  setup(build) {
    build.onLoad({ filter: new RegExp(`/packages/core/src/(?:${sources.join("|")})\\.ts$`) }, async ({ path }) => ({
      contents: projectDirectoryAccessSource(await Bun.file(path).text(), path)!,
      loader: "ts",
    }))
  },
})

const port = (process as any).parentPort
const post = (message: unknown) => port.postMessage(message)
const credentials = createCredentialRequester(post)
const connectors = serveMcpRuntime({ runtimes: mcpRuntimes, subscribe: onMcpRuntimeEvent, post })
let packageManager: ReturnType<typeof createPackageManagerEnvironmentRequester> | undefined
let launches: ReturnType<typeof createConnectorLaunchSidecarHost> | undefined
let engine: StoppableEngine | undefined

async function start(command: StartCommand) {
  try {
    const bootstrap = acceptCodePuppyBootstrap(command.bootstrap)
    const { paths } = bootstrap
    publishCodePuppyCredentials(command.credentials)
    installCodePuppyCredentialSource(() => credentials.pull())
    const goesBy = startHeartbeat(post, paths.globalRoot)
    const snapshot = command.runtimeSnapshot ??
      readRuntimeSnapshot(paths.globalRoot) ?? { v: 1 as const, revision: 0, packages: [], projectTrust: [], enabledSkillDirs: [] }
    goesBy(snapshot.revision)
    const hostCode = createHostCodeRequester(post)
    port.on("message", (event: { data: unknown }) => hostCode.receive(event.data as never))
    bindRuntimePluginHost(
      createRuntimePluginHost({ purpose: bootstrap.purpose, snapshot, begin: hostCode.begin, settle: hostCode.settle }),
    )
    packageManager = createPackageManagerEnvironmentRequester(post, command.packageManagerEnvironment)
    installPackageManagerEnvironment(command.packageManagerEnvironment, () => packageManager!.pull())
    if (bootstrap.launchers && bootstrap.sidecarGeneration !== undefined) {
      launches = createConnectorLaunchSidecarHost({
        sidecarGeneration: String(bootstrap.sidecarGeneration),
        launchers: bootstrap.launchers,
        post,
        snapshot: () => readRuntimeSnapshot(paths.globalRoot),
      })
      publishConnectorLaunchHost(launches.host)
    }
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
    const module = await import("../../../../../../packages/ext/engine/engine-embed")
    assertEngineReadsBootstrap(module)
    // The engine takes the files of a plugin out of Bun's cache to read them anew, and from source some of them are its
    // own. What it has not loaded by then gets their classes a second time, and a connector that asks for a sign-in
    // passes for one that failed. In the app the plugin is one file.
    await import("../../../../../../packages/core/src/mcp/client")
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
  } catch (error) {
    post({ type: "error", error: { message: error instanceof Error ? error.message : String(error) } })
    setImmediate(() => process.exit(1))
  }
}

async function stop() {
  credentials.close("sidecar stopping")
  packageManager?.close()
  launches?.close()
  connectors.close()
  try {
    await stopSidecarEngine(engine)
  } finally {
    post({ type: "stopped" })
    setImmediate(() => process.exit(0))
  }
}

port.on("message", (event: { data: unknown; ports?: readonly unknown[] }) => {
  if (launches?.receive(event.data, event.ports)) return
  if (packageManager?.receive(event.data)) return
  if (connectors.receive(event.data)) return
  const parsed = parseSidecarCommand(event.data)
  if (parsed.kind === "ignored") return
  if (parsed.kind === "invalid-start") {
    post({ type: "error", error: { message: `invalid start command: ${parsed.detail}` } })
    return void setImmediate(() => process.exit(1))
  }
  const command = parsed.command
  if (command.type === "start") return void start(command)
  if (command.type === "stop") return void stop()
  // It works under none, so another one is in force for it at once.
  if (command.type === "fence-revision") return post({ type: "fence-revision-ack", revision: command.revision })
  if (command.type !== "credentials") return
  if ("revision" in command) publishAcknowledged(command, post)
  else if ("id" in command) credentials.receive(command)
  else publishCodePuppyCredentials(command.credentials)
})
