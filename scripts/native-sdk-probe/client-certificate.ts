// A provider that asks for a client certificate, behind a proxy that asks who is there. Both are of this process: the request leaves the
// engine for the proxy of the environment, names itself there, and shows the certificate of `settings.tls` to the provider.
//   bun scripts/native-sdk-probe/client-certificate.ts
import "./isolation"
import { spawnSync } from "node:child_process"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import net, { type AddressInfo } from "node:net"
import { join } from "node:path"
import tls from "node:tls"
import { buildEngine, hostFiles, managedEngine, sandbox } from "./managed-engine"
import { PLAYS } from "./turns"

const HOST = "certificate.invalid"
const LOGIN = "probe:not-a-secret-of-the-proxy"

/** An authority of this run, and a certificate of it for the provider and for the engine. */
function certificates(folder: string) {
  mkdirSync(folder, { recursive: true })
  const openssl = (...args: string[]) => {
    const { status, stderr } = spawnSync("openssl", args, { cwd: folder, encoding: "utf8" })
    if (status !== 0) throw new Error(`openssl ${args[0]} failed: ${stderr}`)
  }
  const key = (name: string) => ["-newkey", "rsa:2048", "-nodes", "-keyout", `${name}.key`, "-subj", `/CN=${name}`]
  openssl("req", "-x509", ...key("authority"), "-days", "2", "-out", "authority.crt")
  for (const [name, use] of [["provider", `subjectAltName=DNS:${HOST}`], ["engine", "extendedKeyUsage=clientAuth"]] as const) {
    writeFileSync(join(folder, `${name}.ext`), use + "\n")
    openssl("req", "-new", ...key(name), "-out", `${name}.csr`)
    openssl("x509", "-req", "-in", `${name}.csr`, "-CA", "authority.crt", "-CAkey", "authority.key", "-CAcreateserial", "-days", "2", "-extfile", `${name}.ext`, "-out", `${name}.crt`)
  }
  const read = (name: string) => readFileSync(join(folder, name), "utf8")
  return { authority: join(folder, "authority.crt"), ca: read("authority.crt"), provider: { cert: read("provider.crt"), key: read("provider.key") }, engine: { cert: read("engine.crt"), key: read("engine.key") } }
}

export async function clientCertificate({ host, root }: { host: string; root: string }) {
  const { authority, ca, provider: own, engine: shown } = certificates(join(root, "certificates"))
  const shownTo: (string | null)[] = []
  let requests = 0
  const answer = PLAYS.text("platform", { turn: "", at: 0, path: "" }).parts!.join("")
  const provider = tls.createServer({ ...own, ca, requestCert: true, rejectUnauthorized: false }, (socket) => {
    shownTo.push(socket.authorized ? String(socket.getPeerCertificate().subject?.CN) : null)
    let text = ""
    socket.on("error", () => {})
    socket.on("data", (part: Buffer) => {
      text += part.toString("latin1")
      const [head, body] = text.split("\r\n\r\n", 2)
      if (body === undefined || body.length < Number(/^content-length: (\d+)/im.exec(head!)?.[1])) return
      text = ""
      requests++
      socket.end(`HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\ncontent-length: ${Buffer.byteLength(answer)}\r\n\r\n${answer}`)
    })
  })
  const tunnels: { to: string; login: string | null }[] = []
  const proxy = net.createServer((client) => {
    let head = ""
    client.on("error", () => {})
    const read = (part: Buffer) => {
      head += part.toString("latin1")
      if (!head.includes("\r\n\r\n")) return
      client.off("data", read)
      const [line] = head.split("\r\n")
      const login = /^proxy-authorization: Basic (\S+)/im.exec(head)?.[1]
      tunnels.push({ to: line!.split(" ")[1]!, login: login ? Buffer.from(login, "base64").toString() : null })
      if (tunnels.at(-1)!.login !== LOGIN) return void client.end('HTTP/1.1 407 Proxy Authentication Required\r\nproxy-authenticate: Basic realm="probe"\r\ncontent-length: 0\r\n\r\n')
      const upstream = net.connect((provider.address() as AddressInfo).port, "127.0.0.1", () => {
        client.write("HTTP/1.1 200 Connection established\r\n\r\n")
        client.pipe(upstream).pipe(client)
      })
      upstream.on("error", () => client.destroy())
      client.on("close", () => upstream.destroy())
    }
    client.on("data", read)
  })
  for (const server of [provider, proxy]) await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready))
  const way = `http://${LOGIN}@127.0.0.1:${(proxy.address() as AddressInfo).port}`
  const engine = await managedEngine({
    host, root, platform: "http://127.0.0.1:1/v1",
    custom: [{ id: "certificate", name: "A server that asks for a certificate", compat: "openai", baseURL: `https://${HOST}/v1`, models: ["m"], key: "not-a-secret-certificate" }],
    certificates: { certificate: shown },
    env: { HTTPS_PROXY: way, https_proxy: way, HTTP_PROXY: way, http_proxy: way, NODE_EXTRA_CA_CERTS: authority },
  })
  try {
    const id = await engine.session({ providerID: "certificate", id: "m" })
    await engine.prompt(id, "Who is there?")
    const ended = () => engine.events.some((event) => /^session\.(execution\.(succeeded|failed)|retry\.scheduled)$/.test(event.type) && JSON.stringify(event).includes(id))
    for (let tries = 0; tries < 1500 && !ended(); tries++) await Bun.sleep(10)
    await engine.call("POST", `/api/session/${id}/interrupt`)
    await engine.settled(id)
    const message = (await engine.messages(id)).findLast(({ type }) => type === "assistant")
    const outcome = { throughTheProxy: tunnels.some(({ to, login }) => to === `${HOST}:443` && login === LOGIN), certificateShown: shownTo, answered: message?.finish === "stop" }
    return { holds: outcome.throughTheProxy && outcome.answered && requests === 1 && shownTo.join() === "engine", ...outcome }
  } finally {
    await engine.stop()
    for (const server of [provider, proxy]) server.close()
  }
}

if (import.meta.main) {
  const box = sandbox()
  try {
    for (const [name, plugin] of Object.entries({ native267: undefined, native267RustAi: join(import.meta.dir, "rust-engine.ts") })) {
      const built = buildEngine(join(box.path, name, "engine"), plugin)
      if (!built.ok) throw new Error(built.output.slice(-3000))
      const found = await clientCertificate({ host: await hostFiles(join(box.path, name, "engine"), join(box.path, name, "host")), root: join(box.path, "roots", `${name}-${process.pid}`) })
      console.log(name, JSON.stringify(found))
      if (!found.holds) process.exitCode = 1
    }
  } finally {
    box.remove()
  }
}
