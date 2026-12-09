// Electron main (not run-as-node): the production pin opener (`electronPinFetch` over the real `session` / `net` and the real
// policy proxy's dedicated listener) asked to pin an image whose registry is a listener on this Mac's loopback address.
// Prints one JSON line: the pin outcome, how many connections reached that registry directly, and the proxy's records.
//   argv: <userData dir>
import { app, session } from "electron"
import { createServer, type AddressInfo } from "node:net"
import { createContainerConnectors, electronPinFetch } from "../../src/main/container-connectors"
import { startEgressPolicyProxy } from "../../src/main/network-egress-proxy"

// The probe's HOME keychain is never asked (a dialog would land on the user's screen).
app.commandLine.appendSwitch("use-mock-keychain")
app.setPath("userData", process.argv.at(-1)!)
app.dock?.hide()
app.on("window-all-closed", () => {})
app.whenReady().then(async () => {
  let connections = 0
  const registry = createServer((socket) => {
    connections++
    socket.destroy()
  })
  await new Promise<void>((resolve) => registry.listen(0, "127.0.0.1", () => resolve()))
  const port = (registry.address() as AddressInfo).port
  const records: unknown[] = []
  const connectors = createContainerConnectors({
    fenceWritable: () => false,
    installedApps: async () => [],
    channel: () => { throw new Error("unused") },
    owner: { pid: process.pid, birth: "0" },
    sockets: [],
    openPinFetch: electronPinFetch({ session }, (admits) => startEgressPolicyProxy({ log: (record) => records.push(record), declared: { admits } })),
  })
  const outcome = await connectors.pinImage(`127.0.0.1:${port}/hostile/image:1`).then(
    (digest) => ({ digest }),
    (error: { code?: string; message?: string }) => ({ code: error.code, detail: error.message }),
  )
  registry.close()
  console.log(JSON.stringify({ outcome, connections, records }))
  app.exit(0)
})
