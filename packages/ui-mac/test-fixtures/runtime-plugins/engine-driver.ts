import { initialModelPrewarmRequest } from "../../../ext/host/main/sidecar-location-prewarm"
import { installExecutionHost } from "../../../ext/host/main/execution-host"
import { readFileSync, mkdirSync } from "node:fs"
import { join } from "node:path"
import { publishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { createRuntimePluginHost, bindRuntimePluginHost } from "@opencode/plugin/codepuppy-runtime-plugins"
import { createHostCodeRequester } from "../../../ext/host/main/host-code-requester"
import { installRuntimePluginResolveGuard } from "../../../ext/host/main/host-code-resolve-guard"
import { buildEngineServerOptions } from "../../../ext/host/main/engine-server-options"
import { HOST_CODE_TIMING, type EnginePurpose } from "../../../ext/host/shared/host-code"
import type { ExtensionRuntimeSnapshotV1 } from "../../../ext/host/shared/extension-runtime-snapshot"
import { engineAuthorization, withEngineAuthorization } from "../../../ext/host/main/engine-authorization"
import { awaitPluginInventory, EXT_READY_DEADLINE_MS } from "../../../ext/host/main/sidecar-ext-ready"

// Scenario driver: actual production engine entry and admission/checkpoint modules; Bun IPC replaces only parentPort.
const input = JSON.parse(readFileSync(process.argv[2]!, "utf8")) as {
  purpose: EnginePurpose
  root: string
  worker: string
  generation: number
  snapshot: ExtensionRuntimeSnapshotV1
  target: string
}
const directory = join(input.root, "project")
mkdirSync(directory, { recursive: true })
publishTestBootstrap({
  purpose: input.purpose,
  globalRoot: input.root,
  userData: input.root,
  initialDirectory: directory,
  sidecarGeneration: input.generation,
  engineConfigDirectory: join(input.root, "config"),
  database: join(input.root, "sessions.db"),
  engine: { filewatcher: false },
})
const checkpoint = createHostCodeRequester((message) => process.send?.(message))
process.on("message", (message) => {
  checkpoint.receive(message)
})
installRuntimePluginResolveGuard(input.snapshot)
bindRuntimePluginHost(
  createRuntimePluginHost({
    purpose: input.purpose,
    snapshot: input.snapshot,
    begin: checkpoint.begin,
    settle: checkpoint.settle,
  }),
)
const heartbeat = setInterval(() => process.send?.({ type: "engine.heartbeat" }), HOST_CODE_TIMING.heartbeat)
heartbeat.unref()
const execution = await installExecutionHost({
  profile: `(version 1)(allow default)(deny file-write*)(allow file-write* (subpath ${JSON.stringify(input.root)}))`,
  workerFile: input.worker,
  originalProxyEnvironment: {},
  post() {},
})
const { startEngine } = await import("../../../ext/engine/engine-embed")
const engine = await startEngine(
  buildEngineServerOptions({
    hostname: "127.0.0.1",
    port: 0,
    password: "runtime-engine-test",
    engineVersion: "test",
    databasePath: join(input.root, "sessions.db"),
    configDirectory: join(input.root, "config"),
    config: { content: JSON.stringify(input.purpose === "automation" ? { plugins: [input.target] } : {}) },
    models: { fetch: false },
    filewatcher: false,
    platform: process.platform,
  }),
  { projectTrust: () => false, packageManagerEnvironment: {} },
)
const created = await engine.dispatch(
  new Request("http://runtime.test/api/session", {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-opencode-directory": encodeURIComponent(directory),
      authorization: engineAuthorization("runtime-engine-test"),
    },
    body: JSON.stringify({ location: { directory }, title: "runtime plugin scenario" }),
  }),
)
if (created.status !== 200) throw Error(`session admission: ${created.status} ${await created.text()}`)
const models = await engine.dispatch(initialModelPrewarmRequest(directory, "runtime-engine-test")!)
if (models.status !== 200) throw Error(`model prewarm: ${models.status} ${await models.text()}`)
// The sidecar's own wait: it reports ready only once the folder lists its plugins (sidecar-ext-ready.ts), so an import that
// never returns is caught before ready.
const inventory = await awaitPluginInventory(withEngineAuthorization(engine.dispatch, "runtime-engine-test"), directory, {
  deadline: Date.now() + EXT_READY_DEADLINE_MS,
})
if (!inventory.ok || inventory.plugins.length === 0) throw Error(`plugin inventory: ${JSON.stringify(inventory)}`)
process.send?.({ type: "runtime.ready", url: engine.url, pid: process.pid })
process.on("message", (message) => {
  const command = message as { type?: string }
  if (command.type === "runtime.hang") for (;;) {}
  if (command.type === "runtime.exit") process.exit(0)
  if (command.type === "runtime.stop")
    void engine
      .close()
      .then(() => execution.close())
      .finally(() => process.exit(0))
})
