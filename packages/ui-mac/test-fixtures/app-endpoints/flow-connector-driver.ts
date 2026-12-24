// app-connector-flow.test.ts, the connector's launch as the desktop wires it. This process plays the sidecar: its own
// XDG_STATE_HOME is the engine's redirect (sidecar.ts prepareSidecarEnv, set by the test), its spawn floor is the production one,
// and its ConnectorLaunchHost asks main's bridge for the app's endpoints, answered by main's own snapshot of this Mac's listening
// processes (app-endpoints.ts). Each arm starts the installed connector through the engine's production connection
// (core mcp/connection.ts: the host's reach for the exact argv, its environment over the launch's) and makes one real MCP
// tools/call. Only the npm download is stood in: the package's prepared command is this fixture's connector, in the environment
// preparation projects from main's descriptor.
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { Effect, Layer, Result } from "effect"
import { ChildProcessSpawner } from "effect/process"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import { Environment } from "@opencode/core/environment/index"
import { KeyedMutex } from "@opencode/core/effect/keyed-mutex"
import { McpConnection } from "@opencode/core/mcp/connection"
import { McpTarget } from "@opencode/core/mcp/target"
import { connectorRunnerEnvironment } from "@opencode/core/mcp/codepuppy-connector-launch"
import { connectorLocalLaunch } from "@opencode/core/mcp/codepuppy-local-launch"
import { CrossSpawnSpawner } from "@opencode/util/cross-spawn-spawner"
import { LayerNode } from "@opencode/util/effect/layer-node"
import type { CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import type { LauncherEnvironment, LaunchIdentity } from "../../../util/src/codepuppy-connector-launch"
import { createAppBundles } from "../../src/main/app-bundles"
import { createAppEndpoints, loadListeningProcesses } from "../../src/main/app-endpoints"
import { createConnectorLaunchMainBridge } from "../../src/main/connector-launch-host"
import { createConnectorLaunchSidecarHost } from "../../../ext/host/main/connector-launch-sidecar"
import { connectorRuntimeDependencyReader } from "../../src/main/connector-runtime-dependencies"
import { installExecutionSpawnFloor } from "../../../ext/host/main/execution-spawn-floor"
import { processFenceRulesReachBundle, processFenceWriteRules } from "../../../ext/host/main/process-fence-profile"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"

type Arm = { identity: LaunchIdentity; requested: { command: string[]; environment: Record<string, string> }; launchers: LauncherEnvironment }
const input = JSON.parse(readFileSync(0, "utf8")) as { addon: string; profile: string; globalRoot: string; connector: string; stateDirectory: string; arms: Record<string, Arm> }
const floor = installExecutionSpawnFloor(input.profile)
const bundles = createAppBundles()
const rules = processFenceWriteRules(input.profile)
const appEndpoints = createAppEndpoints({
  listeningProcesses: loadListeningProcesses(input.addon),
  bundleId: async (path: string) => (await bundles.bundleInfo(path))?.bundleId,
  fenceWritable: (bundle: string) => processFenceRulesReachBundle(rules, bundle),
})

/** This generation's sidecar host over a paired main bridge; main answers with its descriptor and its endpoints snapshot. */
function sidecarHost(launchers: LauncherEnvironment) {
  let toSidecar: (message: unknown, ports?: unknown[]) => void = () => {}
  const unused = () => Promise.reject(new Error("not part of this flow"))
  const main = createConnectorLaunchMainBridge({
    sidecarGeneration: "1", runtimeRoot: launchers.runtimeRoot, changed: () => true,
    resolveAssets: async () => launchers,
    // A registry connector declares no host programs (its runner is the bundled one).
    runtimeDependencies: connectorRuntimeDependencyReader({ installed: async () => undefined, environment: () => ({}) }),
    beginEgress: unused, endEgress: () => {},
    appEndpoints: (_identity, app) => appEndpoints(app),
    post: (message, transfer) => queueMicrotask(() => toSidecar(structuredClone(message), transfer)),
  })
  const sidecar = createConnectorLaunchSidecarHost({
    sidecarGeneration: "1", launchers,
    post: (message) => queueMicrotask(() => main.receive(structuredClone(message))),
    snapshot: () => readRuntimeSnapshot(input.globalRoot),
    floor: (command, args, reach) => floor.reach(command, args, reach),
  })
  toSidecar = (message, ports) => void sidecar.receive(message, ports)
  return sidecar.host
}

/** The engine's MCP host environment, as its connection pool builds it (core mcp/pool.ts). */
const engineEnvironment = Layer.effect(
  Environment.Service,
  Effect.gen(function* () {
    return Environment.local(yield* ChildProcessSpawner.ChildProcessSpawner)
  }),
).pipe(Layer.provide(LayerNode.compile(CrossSpawnSpawner.node)))

/** One installed connector, started through McpConnection with this generation's local-launch context, asked once, stopped. */
const callThroughEngine = (arm: Arm) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const environment = yield* Environment.Service
        const scope = yield* Effect.scope
        const config = new ConfigMCP.Local({ type: "local", command: arm.requested.command, environment: arm.requested.environment } as never)
        const host = sidecarHost(arm.launchers)
        const bootstrap = { launchers: arm.launchers, sidecarGeneration: 1 } as unknown as CodePuppyBootstrap
        const localLaunch = connectorLocalLaunch({ config, directory: arm.identity.directory, bootstrap, declared: undefined, host: () => host })
        if (!localLaunch?.packagePreparation) throw new Error("the installed connector is expected to be a package runner's launch")
        const key = createHash("sha256").update(arm.identity.server).digest("hex")
        const failures: unknown[] = []
        const connection = McpConnection.make({
          spec: { name: arm.identity.server, target: Result.getOrThrow(McpTarget.parse(arm.identity.server, config)), directory: arm.identity.directory },
          endpointLoads: KeyedMutex.makeUnsafe<string>(), environment, scope, fetch: globalThis.fetch,
          authProvider: Effect.succeed(undefined), elicitation: { create: () => Effect.die("unused"), complete: () => Effect.void },
          lock: (effect) => effect, callbacks: (effect) => Effect.runFork(effect), fork: (effect) => Effect.runFork(effect),
          localLaunch: {
            ...localLaunch,
            // The npm download stood in: the prepared command and the runner environment preparation binds (main's descriptor).
            // This connector's executable is this Electron binary, which runs as Node only when told so.
            packagePreparation: () =>
              Effect.succeed({
                runner: "npm-exec" as const, key, cwd: arm.identity.directory,
                command: [process.execPath, input.connector, input.stateDirectory] as [string, ...string[]],
                environment: { ...connectorRunnerEnvironment({ runner: "npm-exec", launchers: arm.launchers, key, inherited: {}, declared: arm.requested.environment, packageBins: [] }), ELECTRON_RUN_AS_NODE: "1" },
              }),
          },
          events: { connecting: Effect.void, connected: Effect.void, failed: (status: unknown) => Effect.sync(() => void failures.push(status)), settled: Effect.void, closed: () => Effect.void, changed: () => Effect.void },
        })
        yield* connection.start
        if (!connection.client) return { failures }
        const result = yield* connection.client.callTool({ name: "status", args: {} })
        yield* connection.stop
        return { content: result.content, isError: result.isError }
      }),
    ).pipe(Effect.provide(engineEnvironment)),
  )

const seen: Record<string, unknown> = {}
for (const [name, arm] of Object.entries(input.arms)) seen[name] = await callThroughEngine(arm)
console.log(JSON.stringify(seen))
