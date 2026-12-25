// app-connector-flow.test.ts, U-53 as main runs it: the package-manager generation main opens, with the declared add-on commands
// read from the installed snapshot and the bundled runners from main's descriptor, as server.ts wires them. Each run is the
// assistant's shell under the real kernel fence (flow-fenced-shell.mjs), with the approval its card gave (`approved`).
import { spawn } from "node:child_process"
import http from "node:http"
import { once } from "node:events"
import { readFileSync, writeFileSync } from "node:fs"
import type { AddressInfo } from "node:net"
import { join } from "node:path"
import type { LauncherEnvironment } from "../../../util/src/codepuppy-connector-launch"
import { handlePackageManagerProcess, openPackageManagerGeneration } from "../../src/main/package-manager-execution"
import { renderProcessFenceProfile, resolveEngineRoots } from "../../../ext/host/main/process-fence-profile"
import { declaredAddonCommands } from "../../../ext/host/shared/extension-runtime-snapshot"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"

const input = JSON.parse(readFileSync(0, "utf8")) as {
  scratch: string; addon: string; shell: string; globalRoot: string; userData: string; engineStateHome: string; home: string; cwd: string; pathEnv: string
  launchers: LauncherEnvironment; runs: { name: string; command: string; approved: string[][] }[]
}
// The fenced shell's package-manager requests reach main through this port, as through the policy proxy.
const proxy = http.createServer((req, res) => void handlePackageManagerProcess(req, res))
proxy.listen(0, "127.0.0.1")
await once(proxy, "listening")
const port = (proxy.address() as AddressInfo).port
const profile = join(input.scratch, "addon-fence.sb")
writeFileSync(profile, renderProcessFenceProfile({ workspaces: [input.cwd], codepuppyGlobalRoot: input.globalRoot, userDataPath: input.userData, stateHome: input.engineStateHome, roots: resolveEngineRoots({}, input.home), egressProxyPort: port, homebrewFence: [], configFence: [], credentialStores: [] }))
const generation = openPackageManagerGeneration({
  env: { HOME: input.home, PATH: input.pathEnv }, installations: [], port, addon: input.addon,
  addons: () => declaredAddonCommands(readRuntimeSnapshot(input.globalRoot)),
  runners: async () => input.launchers,
})
const seen: Record<string, { nodes: number; exit: number; stderr: string }> = {}
for (const run of input.runs) {
  const reply = await generation.control({ op: "authorize", input: { shellID: "shell", sessionID: "session", messageID: "message", callID: run.name, command: run.command, cwd: input.cwd, shell: "/bin/bash", fenced: true, approvedCommands: run.approved } })
  if (!reply.ok || !reply.lease) throw new Error(`no lease for ${run.name}`)
  const lease = reply.lease
  const source = join(input.scratch, `source-${lease.executionID}`)
  writeFileSync(source, lease.executionSource)
  const child = spawn(process.execPath, [input.shell, input.addon, profile, source, Buffer.from(lease.shellPrivateInput.data).toString("hex"), input.cwd, input.pathEnv, input.home], { env: { ELECTRON_RUN_AS_NODE: "1" }, stdio: ["pipe", "pipe", "pipe"] })
  const out: Buffer[] = []
  const err: Buffer[] = []
  child.stdout.on("data", (chunk) => out.push(chunk))
  child.stderr.on("data", (chunk) => err.push(chunk))
  await generation.control({ op: "bind", executionID: lease.executionID, pid: child.pid! })
  child.stdin.end("go\n")
  await once(child, "close")
  await generation.control({ op: "finish", executionID: lease.executionID })
  const result = JSON.parse(Buffer.concat(out).toString().trim() || JSON.stringify({ fatal: Buffer.concat(err).toString() }))
  if (result.fatal !== undefined) throw new Error(`${run.name}: ${result.fatal}`)
  seen[run.name] = { nodes: lease.nodes.length, exit: result.exit, stderr: result.stderr }
}
proxy.closeAllConnections()
proxy.close()
await generation.close()
console.log(JSON.stringify(seen))
