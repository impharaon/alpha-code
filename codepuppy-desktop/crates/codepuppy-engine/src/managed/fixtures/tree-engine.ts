// The engine of this repository behind the desktop's bridge, for the live test of `managed.rs`. It
// follows `packages/ui-mac/src/main/sidecar.ts` with that file's own parsers and requesters, on Bun
// and from source. Left out are the parts that need built files: the fence, the extension and the
// host-code runtime.
import { acceptCodePuppyBootstrap, assertEngineReadsBootstrap } from "../../../../../../packages/ui-mac/src/main/sidecar-bootstrap-gate"
import { createCredentialRequester, publishAcknowledged } from "../../../../../../packages/ui-mac/src/main/sidecar-credentials"
import { buildEngineServerOptions } from "../../../../../../packages/ui-mac/src/main/engine-server-options"
import { parseSidecarCommand, type StartCommand } from "../../../../../../packages/ui-mac/src/main/sidecar-protocol"
import { stopSidecarEngine, type StoppableEngine } from "../../../../../../packages/ui-mac/src/main/sidecar-stop"
import { createPackageManagerEnvironmentRequester } from "../../../../../../packages/ui-mac/src/shared/package-manager-environment"
import { installCodePuppyCredentialSource, publishCodePuppyCredentials } from "../../../../../../packages/util/src/codepuppy-credentials"

const port = (process as any).parentPort
const post = (message: unknown) => port.postMessage(message)
const credentials = createCredentialRequester(post)
let packageManager: ReturnType<typeof createPackageManagerEnvironmentRequester> | undefined
let engine: StoppableEngine | undefined

async function start(command: StartCommand) {
  try {
    const bootstrap = acceptCodePuppyBootstrap(command.bootstrap)
    publishCodePuppyCredentials(command.credentials)
    installCodePuppyCredentialSource(() => credentials.pull())
    packageManager = createPackageManagerEnvironmentRequester(post, command.packageManagerEnvironment)
    const module = await import("../../../../../../packages/ui-mac/engine/engine-embed")
    assertEngineReadsBootstrap(module)
    const provider = {
      package: "aisdk:@ai-sdk/openai-compatible",
      settings: { baseURL: bootstrap.platform.modelProxyBaseURL, apiKey: bootstrap.platform.credentialRef },
      models: { m: { name: "m" } },
    }
    engine = await module.startEngine(
      buildEngineServerOptions({
        hostname: command.hostname,
        port: command.port,
        password: command.password,
        engineVersion: module.ENGINE_VERSION,
        databasePath: bootstrap.paths.database,
        configDirectory: bootstrap.paths.engineConfigDirectory,
        config: { content: JSON.stringify({ providers: { stub: provider }, model: "stub/m" }) },
        models: { fetch: bootstrap.engine.modelsFetch },
        filewatcher: bootstrap.engine.filewatcher,
        platform: process.platform,
      }),
      {
        packageManagerEnvironment: command.packageManagerEnvironment,
        refreshPackageManagerEnvironment: () => packageManager!.pull(),
        projectTrust: () => false,
      },
    )
    post({ type: "ready", prewarmOutcome: "ready", prewarmMs: 0 })
    post({ type: "engine.heartbeat", refusals: [] })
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
})
