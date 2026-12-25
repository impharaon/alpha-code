import cp from "node:child_process"
import net from "node:net"
import { join } from "node:path"
import { readFileSync } from "node:fs"
import { installExecutionSpawnFloor } from "../../../ext/host/main/execution-spawn-floor"

// DESIGN-connector-local-reach §4.3: two live loopback listeners and two live local sockets. The floor's reach grant opens the
// granted port and socket for the granted launch (and the processes it starts) only; an ordinary command from the same engine,
// every other port and every other socket (Docker's included, when this Mac has one) stay refused by the fence.
const input = JSON.parse(readFileSync(0, "utf8")) as { profile: string; scratch: string; docker?: string }
const listen = (path?: string) =>
  new Promise<net.Server>((resolve) => {
    const server = net.createServer((socket) => socket.end())
    if (path) server.listen(path, () => resolve(server))
    else server.listen(0, "127.0.0.1", () => resolve(server))
  })
const [declared, undeclared] = await Promise.all([listen(), listen()])
const granted = join(input.scratch, "granted.sock")
const other = join(input.scratch, "other.sock")
const sockets = await Promise.all([listen(granted), listen(other)])
const port = (server: net.Server) => (server.address() as net.AddressInfo).port
const connect = (target: number | string) =>
  new Promise<string>((resolve) => {
    const socket = typeof target === "number" ? net.connect({ host: "127.0.0.1", port: target }) : net.connect({ path: target })
    socket.on("connect", () => (socket.destroy(), resolve("connected")))
    socket.on("error", (error: NodeJS.ErrnoException) => resolve(String(error.code)))
  })
const probe =
  'const a=process.argv[1];const s=/^[0-9]+$/.test(a)?require("node:net").connect({host:"127.0.0.1",port:Number(a)}):require("node:net").connect({path:a});s.on("connect",()=>{console.log("connected");s.destroy()});s.on("error",e=>console.log(e.code))'
const node = process.execPath
const floor = installExecutionSpawnFloor(input.profile)
const run = (file: string, args: string[], env: Record<string, string> = {}) =>
  cp.spawnSync(file, args, { env: { ...process.env, ...env }, encoding: "utf8" }).stdout.trim()
const reach = { loopbackPorts: [port(declared)], unixSockets: [granted] }
const grantFor = (file: string, args: string[]) => floor.reach(file, args, reach).environment
const probeArgs = (target: number | string) => ["-e", probe, String(target)]

const connectorArgs = probeArgs(port(declared))
const connectorGrant = grantFor(node, connectorArgs)
const childArgs = ["-c", `"$0" -e '${probe}' ${port(declared)}`, node]
const records = {
  // Unfenced controls: every listener is up.
  listening: [await connect(port(declared)), await connect(port(undeclared)), await connect(granted), await connect(other)],
  connector: run(node, connectorArgs, connectorGrant),
  connectorChild: run("/bin/sh", childArgs, grantFor("/bin/sh", childArgs)),
  connectorOtherPort: run(node, probeArgs(port(undeclared)), grantFor(node, probeArgs(port(undeclared)))),
  connectorSocket: run(node, probeArgs(granted), grantFor(node, probeArgs(granted))),
  connectorOtherSocket: run(node, probeArgs(other), grantFor(node, probeArgs(other))),
  command: run(node, connectorArgs),
  commandSocket: run(node, probeArgs(granted)),
  replayed: run(node, connectorArgs, connectorGrant),
  otherCommand: run(node, ["-e", probe, String(port(declared)), "extra"], grantFor(node, connectorArgs)),
  ...(input.docker ? { dockerUnfenced: await connect(input.docker), dockerFromCommand: run(node, probeArgs(input.docker)), dockerFromConnector: run(node, probeArgs(input.docker), grantFor(node, probeArgs(input.docker))) } : {}),
}
for (const server of [declared, undeclared, ...sockets]) server.close()
console.log(JSON.stringify(records))
