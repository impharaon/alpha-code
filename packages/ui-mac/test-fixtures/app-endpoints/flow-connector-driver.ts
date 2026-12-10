// app-connector-flow.test.ts, the connector's launch as the desktop wires it. This process plays the sidecar: its own
// XDG_STATE_HOME is the engine's redirect (sidecar.ts prepareSidecarEnv, set by the test), its spawn floor is the production one,
// and its ConnectorLaunchHost asks main's bridge for the app's endpoints, answered by main's own snapshot of this Mac's listening
// processes (app-endpoints.ts). Each arm launches the connector the way core does once the host answered (connection.ts: the
// host's environment over the launch's own), then makes one real MCP tools/call over stdio.
import cp from "node:child_process"
import { readFileSync } from "node:fs"
import readline from "node:readline"
import type { LauncherEnvironment, LaunchIdentity } from "../../../util/src/codepuppy-connector-launch"
import { createAppBundles } from "../../src/main/app-bundles"
import { createAppEndpoints, loadListeningProcesses } from "../../src/main/app-endpoints"
import { createConnectorLaunchMainBridge } from "../../src/main/connector-launch-host"
import { createConnectorLaunchSidecarHost } from "../../src/main/connector-launch-sidecar"
import { installExecutionSpawnFloor } from "../../src/main/execution-spawn-floor"
import { processFenceRulesReachBundle, processFenceWriteRules } from "../../src/main/process-fence-profile"
import { readRuntimeSnapshot } from "../../src/shared/extension-runtime-snapshot-read"

type Arm = { identity: LaunchIdentity; requested: { command: string[]; environment: Record<string, string> }; launchers: LauncherEnvironment }
const input = JSON.parse(readFileSync(0, "utf8")) as { addon: string; profile: string; globalRoot: string; connector: string; stateDirectory: string; userStateHome: string; arms: Record<string, Arm> }
const floor = installExecutionSpawnFloor(input.profile)
const bundles = createAppBundles()
const rules = processFenceWriteRules(input.profile)
const endpointsInput = {
  listeningProcesses: loadListeningProcesses(input.addon),
  bundleId: async (path: string) => (await bundles.bundleInfo(path))?.bundleId,
  fenceWritable: (bundle: string) => processFenceRulesReachBundle(rules, bundle),
  stateHome: input.userStateHome,
}
const appEndpoints = createAppEndpoints(endpointsInput)

function sidecarHost(launchers: LauncherEnvironment) {
  let toSidecar: (message: unknown, ports?: unknown[]) => void = () => {}
  const unused = () => Promise.reject(new Error("not part of this flow"))
  const main = createConnectorLaunchMainBridge({
    sidecarGeneration: "1", runtimeRoot: launchers.runtimeRoot, changed: () => true,
    resolveAssets: async () => launchers, runtimeDependencies: unused, beginEgress: unused, endEgress: () => {},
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

async function toolsCall(environment: Record<string, string>) {
  const args = [input.connector, input.stateDirectory]
  const child = cp.spawn(process.execPath, args, { env: environment, stdio: ["pipe", "pipe", "pipe"] })
  const waiting = new Map<number, (message: { result?: unknown; error?: unknown }) => void>()
  readline.createInterface({ input: child.stdout }).on("line", (line) => {
    const message = JSON.parse(line)
    waiting.get(message.id)?.(message)
  })
  const stderr: Buffer[] = []
  child.stderr.on("data", (chunk) => stderr.push(chunk))
  const request = (id: number, method: string, params: unknown) =>
    new Promise<{ result?: unknown; error?: unknown }>((resolve, reject) => {
      waiting.set(id, resolve)
      child.once("exit", (code) => reject(new Error(`connector exited ${code}: ${Buffer.concat(stderr).toString()}`)))
      child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n")
    })
  try {
    await request(1, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "app-connector-flow", version: "1.0.0" } })
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n")
    return (await request(2, "tools/call", { name: "status", arguments: {} })).result
  } finally {
    child.kill("SIGKILL")
  }
}

const seen: Record<string, unknown> = {}
for (const [name, arm] of Object.entries(input.arms)) {
  const launch = [process.execPath, input.connector, input.stateDirectory] as const
  const grant = await sidecarHost(arm.launchers).reach!(arm.identity, arm.requested, launch)
  try {
    seen[name] = await toolsCall({ ...(process.env as Record<string, string>), ...grant?.environment })
  } finally {
    grant?.revoke()
  }
}
console.log(JSON.stringify(seen))
