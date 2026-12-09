import cp from "node:child_process"
import net from "node:net"
import { readFileSync } from "node:fs"
import { installExecutionSpawnFloor } from "../../src/main/execution-spawn-floor"

// #2000: two live loopback listeners. The floor's loopback grant opens the declared port for the granted launch (and the
// processes it starts) only; an ordinary command from the same engine and every other port stay refused by the fence.
const input = JSON.parse(readFileSync(0, "utf8")) as { profile: string }
const listen = () =>
  new Promise<net.Server>((resolve) => {
    const server = net.createServer((socket) => socket.end())
    server.listen(0, "127.0.0.1", () => resolve(server))
  })
const [declared, undeclared] = await Promise.all([listen(), listen()])
const port = (server: net.Server) => (server.address() as net.AddressInfo).port
const connect = (target: number) =>
  new Promise<string>((resolve) => {
    const socket = net.connect({ host: "127.0.0.1", port: target })
    socket.on("connect", () => (socket.destroy(), resolve("connected")))
    socket.on("error", (error: NodeJS.ErrnoException) => resolve(String(error.code)))
  })
const probe =
  'const s=require("node:net").connect({host:"127.0.0.1",port:Number(process.argv[1])});s.on("connect",()=>{console.log("connected");s.destroy()});s.on("error",e=>console.log(e.code))'
const node = process.execPath
const floor = installExecutionSpawnFloor(input.profile)
const run = (file: string, args: string[], env: Record<string, string> = {}) =>
  cp.spawnSync(file, args, { env: { ...process.env, ...env }, encoding: "utf8" }).stdout.trim()
const grantFor = (file: string, args: string[]) => floor.loopback(file, args, [port(declared)]).environment

const connectorArgs = ["-e", probe, String(port(declared))]
const connectorGrant = grantFor(node, connectorArgs)
const childArgs = ["-c", `"$0" -e '${probe}' ${port(declared)}`, node]
const otherArgs = ["-e", probe, String(port(undeclared))]
const records = {
  // Unfenced controls: both listeners are up.
  listening: [await connect(port(declared)), await connect(port(undeclared))],
  connector: run(node, connectorArgs, connectorGrant),
  connectorChild: run("/bin/sh", childArgs, grantFor("/bin/sh", childArgs)),
  connectorOtherPort: run(node, otherArgs, grantFor(node, otherArgs)),
  command: run(node, connectorArgs),
  replayed: run(node, connectorArgs, connectorGrant),
  otherCommand: run(node, ["-e", probe, String(port(declared)), "extra"], grantFor(node, connectorArgs)),
}
declared.close()
undeclared.close()
console.log(JSON.stringify(records))
