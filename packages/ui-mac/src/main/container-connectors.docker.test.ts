// DESIGN-connector-local-reach §5, C11 on this Mac's real Docker Desktop (skipped when Docker is not running; never opens it):
// the production container-connectors module starts connector containers through the Engine API and proxies their stdio.
//   · the package's DOCKER_HOST / DOCKER_CONFIG / PATH only reach the container's Env; a `docker-credential-desktop` on PATH
//     (and a DOCKER_CONFIG naming it) is never run;
//   · image arguments `--privileged -v /:/host` are only the image's Cmd: inspect shows no privilege and no mount;
//   · the connector reaches neither the internet nor the host directly; through the relay the policy proxy receives a CONNECT
//     carrying this attempt's mark. Control arm: a container on the default bridge reaches the host port directly;
//   · release, the container's own exit and quit each leave no container or network of the attempt. Control arm: before any
//     release the same query sees the container running.
// Every container and network created here carries this run's owner label and is removed in afterAll.
import { afterAll, expect, test } from "bun:test"
import { existsSync, lstatSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import http from "node:http"
import net from "node:net"
import { join } from "node:path"
import { MessageChannel, type MessagePort } from "node:worker_threads"
import { CONTAINER_LABELS, DOCKER_API, RELAY_IMAGE, createContainerConnectors, dockerSocketCandidates, type LocalChannelPort } from "./container-connectors"

const owner = { pid: process.pid, birth: `smoke${Date.now()}` }
const ownerLabel = `${owner.pid}.${owner.birth}`
const root = realpathSync(mkdtempSync("/tmp/cp-cd-"))
const remotes: MessagePort[] = []
const connectors = createContainerConnectors({
  fenceWritable: () => false,
  installedApps: async () => [],
  channel: () => {
    const pair = new MessageChannel()
    remotes.push(pair.port2)
    const local: LocalChannelPort = { post: (value) => pair.port1.postMessage(value), onMessage: (listener) => void pair.port1.on("message", listener), onClose: (listener) => void pair.port1.on("close", listener), close: () => pair.port1.close() }
    return { local, remote: pair.port2 }
  },
  owner,
  // No process identity reader: this test never sweeps the machine's Docker (another run's or the app's containers stay).
  openPinFetch: async () => { throw new Error("unused") },
  openDocker: async () => { throw new Error("this test never opens Docker") },
})
const ready = process.platform === "darwin" && (await connectors.dockerState()) === "ready"
// The test's own inspection reaches the same daemon through a candidate that is the socket itself.
const socketPath = dockerSocketCandidates().find((candidate) => { try { return lstatSync(candidate).isSocket() } catch { return false } })

function engine(method: string, path: string, body?: unknown): Promise<{ status: number; json: any }> {
  return new Promise((resolve, reject) => {
    const payload = body === undefined ? undefined : Buffer.from(JSON.stringify(body))
    const request = http.request({ socketPath, method, path: DOCKER_API + path, headers: { Host: "docker", ...(payload ? { "Content-Type": "application/json", "Content-Length": payload.length } : {}) } }, (response) => {
      const chunks: Buffer[] = []
      response.on("data", (chunk: Buffer) => chunks.push(chunk))
      response.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8")
        let json: unknown = text
        try { json = JSON.parse(text) } catch { /* plain */ }
        resolve({ status: response.statusCode ?? 0, json })
      })
    })
    request.on("error", reject)
    request.end(payload)
  })
}
const filter = (label: string) => encodeURIComponent(JSON.stringify({ label: [label] }))
const containersOf = async (label: string) => (await engine("GET", `/containers/json?all=1&filters=${filter(label)}`)).json as { Id: string; State: string; Labels: Record<string, string> }[]
const networksOf = async (label: string) => (await engine("GET", `/networks?filters=${filter(label)}`)).json as { Id: string }[]

afterAll(async () => {
  for (const remote of remotes) remote.close()
  if (ready) {
    await connectors.releaseOwned()
    for (const container of await containersOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)) await engine("DELETE", `/containers/${container.Id}?force=1&v=1`)
    for (const network of await networksOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)) await engine("DELETE", `/networks/${network.Id}`)
  }
  rmSync(root, { recursive: true, force: true })
})

/** A stand-in policy proxy on the host's loopback: records each CONNECT line with its Proxy-Authorization, then answers 200. */
async function connectRecorder() {
  const seen: { line: string; authorization?: string }[] = []
  const server = net.createServer((socket) => {
    let head = ""
    socket.on("data", (chunk: Buffer) => {
      head += chunk.toString("latin1")
      if (!head.includes("\r\n\r\n")) return
      const lines = head.split("\r\n")
      seen.push({ line: lines[0]!, authorization: lines.find((line) => /^proxy-authorization:/i.test(line))?.split(":").slice(1).join(":").trim() })
      socket.end("HTTP/1.1 200 Connection established\r\n\r\n")
    })
  })
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()))
  return { seen, port: (server.address() as net.AddressInfo).port, close: () => server.close() }
}
const collect = (remote: MessagePort) => {
  const lines: string[] = []
  let end: { exitCode?: number; stderrTail: string } | undefined
  remote.on("message", (value: { message?: string; end?: typeof end }) => {
    if (typeof value.message === "string") lines.push(value.message)
    if (value.end) end = value.end
  })
  return { lines, ended: () => end }
}
const until = async (check: () => boolean | Promise<boolean>, label: string, ms = 30_000) => {
  const deadline = Date.now() + ms
  while (!(await check())) {
    if (Date.now() > deadline) throw new Error(`timed out: ${label}`)
    await Bun.sleep(100)
  }
}

test.skipIf(!ready)("a connector container on real Docker: its own Env and Cmd only, isolated network, relay to the policy proxy, nothing left after release", async () => {
  const recorder = await connectRecorder()
  // A credential helper that would leave a marker if anything ran it, first on PATH, named by a DOCKER_CONFIG.
  const helpers = join(root, "bin")
  mkdirSync(helpers)
  const marker = join(root, "helper-ran")
  writeFileSync(join(helpers, "docker-credential-desktop"), `#!/bin/sh\ntouch '${marker}'\n`, { mode: 0o755 })
  writeFileSync(join(root, "config.json"), JSON.stringify({ credsStore: "desktop" }))
  const savedPath = process.env.PATH
  process.env.PATH = `${helpers}:${savedPath}`
  process.env.DOCKER_CONFIG = root
  const mark = "0123456789abcdef0123456789abcdef"
  const proxyUrl = `http://${mark}:attempt@127.0.0.1:${recorder.port}`
  const identity = { directory: root, server: "smoke", attempt: "a1" }
  const script = [
    "echo started",
    "if nc -w 3 1.1.1.1 443 </dev/null >/dev/null 2>&1; then echo direct=open; else echo direct=closed; fi",
    `if nc -w 3 host.docker.internal ${recorder.port} </dev/null >/dev/null 2>&1; then echo host=open; else echo host=closed; fi`,
    "auth=$(echo \"$HTTPS_PROXY\" | sed -E 's#^http://([^@]*)@.*#\\1#' | tr -d '\\n' | base64)",
    "printf 'CONNECT example.com:443 HTTP/1.1\\r\\nHost: example.com:443\\r\\nProxy-Authorization: Basic %s\\r\\n\\r\\n' \"$auth\" | nc -w 3 codepuppy-relay 3128 | head -1 | tr -d '\\r' | sed 's/^/relay=/'",
    "echo ready",
    "cat",
  ].join("\n")
  try {
    const { started, port } = await connectors.startContainer(identity, {
      image: RELAY_IMAGE,
      args: ["sh", "-c", script],
      environment: { DOCKER_HOST: "tcp://10.0.0.1:2375", DOCKER_CONFIG: "/tmp/elsewhere", PATH: "/usr/sbin:/usr/bin:/sbin:/bin", HTTPS_PROXY: "http://evil.example:1" },
    }, { HTTPS_PROXY: proxyUrl, HTTP_PROXY: proxyUrl, https_proxy: proxyUrl, http_proxy: proxyUrl })
    expect(started.key).toBe(`container:${RELAY_IMAGE}`)
    const remote = port as MessagePort
    const channel = collect(remote)
    await until(() => channel.lines.includes("ready"), "script ran")
    expect(channel.lines.slice(0, 4)).toEqual(["started", "direct=closed", "host=closed", "relay=HTTP/1.1 200 Connection established"])
    expect(recorder.seen).toEqual([{ line: "CONNECT example.com:443 HTTP/1.1", authorization: `Basic ${Buffer.from(`${mark}:attempt`).toString("base64")}` }])
    // stdin → stdout over the channel (JSON-RPC lines).
    remote.postMessage({ message: '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' })
    await until(() => channel.lines.includes('{"jsonrpc":"2.0","id":1,"method":"tools/list"}'), "echo")

    const mine = await containersOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)
    const connector = mine.find((item) => item.Labels[CONTAINER_LABELS.role] === "connector")!
    const attempt = connector.Labels[CONTAINER_LABELS.attempt]!
    // Control arm: before release the same query sees this attempt's containers running.
    expect((await containersOf(`${CONTAINER_LABELS.attempt}=${attempt}`)).map((item) => item.State).sort()).toEqual(["running", "running"])
    const inspected = (await engine("GET", `/containers/${connector.Id}/json`)).json
    expect(inspected.Config.Env).toEqual(expect.arrayContaining(["DOCKER_HOST=tcp://10.0.0.1:2375", "DOCKER_CONFIG=/tmp/elsewhere", `HTTPS_PROXY=http://${mark}:attempt@codepuppy-relay:3128`]))
    expect(inspected.Config.Env).not.toContain("HTTPS_PROXY=http://evil.example:1")
    expect(inspected.HostConfig).toMatchObject({ Privileged: false, Init: true, PublishAllPorts: false })
    expect(inspected.Mounts).toEqual([])
    expect(Object.keys(inspected.NetworkSettings.Networks)).toEqual([`codepuppy-${attempt}`])

    connectors.release(identity)
    await until(async () => (await containersOf(`${CONTAINER_LABELS.attempt}=${attempt}`)).length === 0 && (await networksOf(`${CONTAINER_LABELS.attempt}=${attempt}`)).length === 0, "released")
    expect(existsSync(marker)).toBe(false)

    // Control arm for isolation: the same host port is reachable from a container on the default bridge.
    const control = await engine("POST", "/containers/create", { Image: "docker.io/library/alpine@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2", Cmd: ["sh", "-c", `nc -w 3 host.docker.internal ${recorder.port} </dev/null && echo open`], Labels: { [CONTAINER_LABELS.owner]: ownerLabel }, HostConfig: { NetworkMode: "bridge" } })
    expect(control.status).toBe(201)
    await engine("POST", `/containers/${control.json.Id}/start`)
    expect((await engine("POST", `/containers/${control.json.Id}/wait`)).json.StatusCode).toBe(0)
    await engine("DELETE", `/containers/${control.json.Id}?force=1&v=1`)
  } finally {
    process.env.PATH = savedPath
    delete process.env.DOCKER_CONFIG
    recorder.close()
  }
}, 120_000)

test.skipIf(!ready)("image arguments are only the image's Cmd; a container that exits ends its channel with its code and leaves nothing; quit removes the rest", async () => {
  const exiting = { directory: root, server: "smoke", attempt: "a2" }
  const { port } = await connectors.startContainer(exiting, { image: RELAY_IMAGE, args: ["echo", "--privileged", "-v", "/:/host"], environment: {} }, {})
  const channel = collect(port as MessagePort)
  await until(() => channel.ended() !== undefined, "exited")
  expect(channel.lines).toEqual(["--privileged -v /:/host"])
  expect(channel.ended()).toEqual({ exitCode: 0, stderrTail: "" })
  await until(async () => (await containersOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)).length === 0 && (await networksOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)).length === 0, "removed after exit")

  // Quit: one still running is removed with its network by the owner label.
  await connectors.startContainer({ ...exiting, attempt: "a3" }, { image: RELAY_IMAGE, args: ["sleep", "300"], environment: {} }, {})
  expect((await containersOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)).map((item) => item.State)).toEqual(["running"])
  await connectors.releaseOwned()
  expect(await containersOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)).toEqual([])
  expect(await networksOf(`${CONTAINER_LABELS.owner}=${ownerLabel}`)).toEqual([])
}, 120_000)
