// DESIGN-connector-local-reach §4.4 C11 / §5, component layer: the production container-connectors module against a fake
// Docker Engine API on a local socket (raw HTTP, the attach stream hijacked like Docker's). The real engine is exercised in
// container-connectors.docker.test.ts. Each case says what turns it red.
import { afterEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs"
import { createRequire } from "node:module"
import net from "node:net"
import { dirname, join, resolve } from "node:path"
import { MessageChannel, type MessagePort } from "node:worker_threads"
import { CONTAINER_LABELS, RELAY_IMAGE, createContainerConnectors, type LocalChannelPort } from "./container-connectors"
import { startEgressPolicyProxy } from "./network-egress-proxy"

const roots: string[] = []
const servers: net.Server[] = []
afterEach(() => {
  for (const server of servers.splice(0)) server.close()
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})
const IMAGE = "docker.io/aliengiraffe/spotdb:0.1.0@sha256:" + "a".repeat(64)
const identity = { directory: "/work", server: "spotdb", attempt: "attempt-1" }
const proxyEnvironment = (port: number) => {
  const url = `http://0123456789abcdef0123456789abcdef:attempt@127.0.0.1:${port}`
  return { HTTPS_PROXY: url, HTTP_PROXY: url, https_proxy: url, http_proxy: url }
}

type Created = { Id: string; body: Record<string, any>; running: boolean; Labels: Record<string, string>; socket?: net.Socket }
/** A fake Docker Engine: just the endpoints container-connectors calls, with a request log. */
function fakeEngine(path: string, options: { images?: Set<string>; failCreate?: boolean; pullError?: string; hold?: { route: string | RegExp; reached: () => void; until: Promise<void> } } = {}) {
  const images = options.images ?? new Set([RELAY_IMAGE.replace(/:3\.23@/, "@"), IMAGE.replace(/:0\.1\.0@/, "@")])
  const containers = new Map<string, Created>()
  const networks = new Map<string, { Id: string; Name: string; Labels: Record<string, string>; Internal: boolean }>()
  const log: string[] = []
  let next = 0
  const server = net.createServer((socket) => {
    let buffer = Buffer.alloc(0)
    socket.on("data", (chunk: Buffer) => {
      buffer = Buffer.concat([buffer, chunk])
      const end = buffer.indexOf("\r\n\r\n")
      if (end < 0) return
      const head = buffer.subarray(0, end).toString("latin1").split("\r\n")
      const length = Number(/content-length: (\d+)/i.exec(head.join("\n"))?.[1] ?? 0)
      if (buffer.length < end + 4 + length) return
      const body = length ? JSON.parse(buffer.subarray(end + 4, end + 4 + length).toString("utf8")) : undefined
      buffer = Buffer.alloc(0)
      socket.removeAllListeners("data")
      const [method, target] = head[0]!.split(" ") as [string, string]
      const url = new URL(target, "http://docker")
      const route = url.pathname.replace(/^\/v1\.44/, "")
      log.push(`${method} ${route}`)
      // A held request answers (and takes effect) only once `until` settles: an engine call still in flight.
      if (options.hold && (typeof options.hold.route === "string" ? options.hold.route === route : options.hold.route.test(route))) {
        const hold = options.hold
        options.hold = undefined
        hold.reached()
        return void hold.until.then(() => answer(method, route, url, body))
      }
      answer(method, route, url, body)
    })
    const answer = (method: string, route: string, url: URL, body: any) => {
      const reply = (status: number, value?: unknown, raw?: string) => {
        const text = raw ?? (value === undefined ? "" : JSON.stringify(value))
        socket.end(`HTTP/1.1 ${status} X\r\nContent-Type: application/json\r\nContent-Length: ${Buffer.byteLength(text)}\r\nConnection: close\r\n\r\n${text}`)
      }
      const labelled = (filters: string | null) => {
        const [label] = (JSON.parse(filters ?? "{}").label ?? []) as string[]
        const [key, value] = (label ?? "").split("=")
        return (labels: Record<string, string>) => !label || (value === undefined ? key! in labels : labels[key!] === value)
      }
      if (route === "/_ping") return reply(200, undefined, "OK")
      const image = /^\/images\/(.+)\/json$/.exec(route)
      if (image) return images.has(decodeURIComponent(image[1]!)) ? reply(200, {}) : reply(404, { message: "no such image" })
      if (route === "/images/create") {
        if (options.pullError) return reply(200, undefined, JSON.stringify({ status: "Pulling" }) + "\n" + JSON.stringify({ errorDetail: { message: options.pullError }, error: options.pullError }) + "\n")
        images.add(`${url.searchParams.get("fromImage")}@${url.searchParams.get("tag")}`)
        return reply(200, undefined, JSON.stringify({ status: "Downloaded" }) + "\n")
      }
      if (route === "/networks/create") {
        const id = `net${++next}`
        networks.set(id, { Id: id, Name: body.Name, Labels: body.Labels, Internal: body.Internal })
        return reply(201, { Id: id })
      }
      if (route === "/networks" && method === "GET") return reply(200, [...networks.values()].filter((item) => labelled(url.searchParams.get("filters"))(item.Labels)))
      const network = /^\/networks\/([^/]+)(\/connect)?$/.exec(route)
      if (network && method === "DELETE") return reply(networks.delete(network[1]!) ? 204 : 404)
      if (network?.[2]) return reply(200)
      if (route === "/containers/create") {
        if (options.failCreate && body.Labels?.[CONTAINER_LABELS.role] === "connector") return reply(500, { message: "no space left" })
        const id = `c${++next}`
        containers.set(id, { Id: id, body, running: false, Labels: body.Labels })
        return reply(201, { Id: id })
      }
      if (route === "/containers/json") return reply(200, [...containers.values()].filter((item) => labelled(url.searchParams.get("filters"))(item.Labels)).map(({ Id, Labels }) => ({ Id, Labels })))
      const container = /^\/containers\/([^/]+)(?:\/(start|attach|wait))?$/.exec(route)
      const found = container ? containers.get(container[1]!) : undefined
      if (container && method === "DELETE") {
        found?.socket?.destroy()
        return reply(containers.delete(container[1]!) ? 204 : 404)
      }
      if (!found) return reply(404, { message: "no such container" })
      if (container![2] === "start") { found.running = true; return reply(204) }
      if (container![2] === "wait") return reply(200, { StatusCode: 0 })
      // attach: hijack; echo each stdin line back as a stdout frame, write one stderr frame, end with stdin.
      socket.write("HTTP/1.1 101 UPGRADED\r\nContent-Type: application/vnd.docker.raw-stream\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n")
      found.socket = socket
      const frame = (kind: number, text: string) => {
        const payload = Buffer.from(text)
        const header = Buffer.alloc(8)
        header[0] = kind
        header.writeUInt32BE(payload.length, 4)
        return Buffer.concat([header, payload])
      }
      socket.write(frame(2, "starting\n"))
      let pending = ""
      socket.on("data", (data: Buffer) => {
        pending += data.toString("utf8")
        for (let at = pending.indexOf("\n"); at >= 0; at = pending.indexOf("\n")) {
          const line = pending.slice(0, at)
          pending = pending.slice(at + 1)
          // Split across two frames to prove reassembly.
          socket.write(Buffer.concat([frame(1, line.slice(0, 3)), frame(1, line.slice(3) + "\n")]))
        }
      })
      socket.on("end", () => { found.running = false; socket.end() })
    }
  })
  server.listen(path)
  servers.push(server)
  return { containers, networks, log, images, ready: new Promise<void>((resolve) => server.once("listening", () => resolve())) }
}

function setup(extra: Partial<Parameters<typeof createContainerConnectors>[0]> = {}) {
  const root = realpathSync(mkdtempSync("/tmp/cp-cc-"))
  roots.push(root)
  const socket = join(root, "docker.sock")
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
    owner: { pid: process.pid, birth: "1000" },
    processBirth: (pid) => (pid === process.pid ? "1000" : undefined),
    openPinFetch: async () => { throw new Error("unused") },
    sockets: [socket],
    openDocker: async () => { throw new Error("must not open Docker") },
    timing: { pollMs: 10, waitMs: 500, pingMs: 500, quitMs: 2000 },
    ...extra,
  })
  return { root, socket, connectors, remotes }
}
const until = async (check: () => boolean, label: string) => {
  const deadline = Date.now() + 30_000
  while (!check()) {
    if (Date.now() > deadline) throw new Error(`timed out: ${label}`)
    await Bun.sleep(10)
  }
}

// Red if any HostConfig field, mount, privilege, published port or host network crept in; if the package's variables
// overrode the relayed proxy; if image arguments became anything but Cmd; or if release left a container or network.
test("a container starts to the fixed spec on its attempt's internal network behind a relay, its channel carries lines, and release removes all of it", async () => {
  const s = setup()
  const engine = fakeEngine(s.socket)
  await engine.ready
  const start = { image: IMAGE, args: ["--privileged", "-v", "/:/host"], environment: { DOCKER_HOST: "tcp://10.0.0.1:2375", DOCKER_CONFIG: "/tmp/elsewhere", PATH: "/evil/bin", HTTPS_PROXY: "http://evil.example:1", "X-API-Key": "k3y" } }
  const { started, port } = await s.connectors.startContainer(identity, start, proxyEnvironment(4433))
  expect(started).toEqual({ key: `container:${IMAGE}` })
  const [network] = [...engine.networks.values()]
  expect(network!.Internal).toBe(true)
  expect(network!.Name).toMatch(/^codepuppy-[0-9a-f-]{36}$/)
  const attempt = network!.Labels[CONTAINER_LABELS.attempt]!
  const [relay, connector] = [...engine.containers.values()]
  expect(relay!.body).toEqual({
    Image: "docker.io/library/alpine@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2",
    Cmd: ["nc", "-lk", "-p", "3128", "-e", "nc", "host.docker.internal", "4433"],
    Labels: { [CONTAINER_LABELS.owner]: `${process.pid}.1000`, [CONTAINER_LABELS.attempt]: attempt, [CONTAINER_LABELS.role]: "relay" },
    HostConfig: { Init: true, NetworkMode: "bridge" },
  })
  const relayed = "http://0123456789abcdef0123456789abcdef:attempt@codepuppy-relay:3128"
  expect(connector!.body).toEqual({
    Image: "docker.io/aliengiraffe/spotdb@sha256:" + "a".repeat(64),
    Cmd: ["--privileged", "-v", "/:/host"],
    Env: ["DOCKER_HOST=tcp://10.0.0.1:2375", "DOCKER_CONFIG=/tmp/elsewhere", "PATH=/evil/bin", "X-API-Key=k3y", `HTTP_PROXY=${relayed}`, `HTTPS_PROXY=${relayed}`, `http_proxy=${relayed}`, `https_proxy=${relayed}`],
    AttachStdin: true, AttachStdout: true, AttachStderr: true, OpenStdin: true, StdinOnce: true, Tty: false,
    Labels: { [CONTAINER_LABELS.owner]: `${process.pid}.1000`, [CONTAINER_LABELS.attempt]: attempt, [CONTAINER_LABELS.role]: "connector" },
    HostConfig: { Init: true, NetworkMode: network!.Name, AutoRemove: false },
  })
  // The relay joins the attempt network under its alias; the connector is attached before it starts (no early output lost).
  const order = engine.log.filter((line) => !line.startsWith("GET"))
  expect(order.indexOf(`POST /containers/${connector!.Id}/attach`)).toBeLessThan(order.indexOf(`POST /containers/${connector!.Id}/start`))
  expect(order).toContain(`POST /networks/${network!.Name}/connect`)

  const remote = port as MessagePort
  const received: unknown[] = []
  remote.on("message", (value) => void received.push(value))
  remote.postMessage({ message: '{"jsonrpc":"2.0","id":1,"method":"ping"}' })
  await until(() => received.length === 1, "echo")
  expect(received).toEqual([{ message: '{"jsonrpc":"2.0","id":1,"method":"ping"}' }])

  // Release (the sidecar's container-release): connector removed first, then the relay, then the network.
  s.connectors.release(identity)
  await until(() => engine.containers.size === 0 && engine.networks.size === 0, "released")
  const deletes = engine.log.filter((line) => line.startsWith("DELETE"))
  expect(deletes).toEqual([`DELETE /containers/${connector!.Id}`, `DELETE /containers/${relay!.Id}`, `DELETE /networks/${network!.Id}`])
  await until(() => received.some((value) => (value as { end?: unknown }).end !== undefined), "end")
  // Force-removed, it has no exit code; the stderr tail still arrives.
  expect(received.at(-1)).toEqual({ end: { stderrTail: "starting\n" } })
  remote.close()
})

test("closing stdin ends the attach stream; the container exits, the channel ends with its code, and its resources go", async () => {
  const s = setup()
  const engine = fakeEngine(s.socket)
  await engine.ready
  const { port } = await s.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {})
  // No policy proxy in this generation: no relay, no proxy variables; the connector's internal network has no way out.
  expect([...engine.containers.values()].map((item) => item.Labels[CONTAINER_LABELS.role])).toEqual(["connector"])
  expect([...engine.containers.values()][0]!.body).not.toHaveProperty("Cmd")
  expect([...engine.containers.values()][0]!.body.Env).toEqual([])
  const remote = port as MessagePort
  const received: unknown[] = []
  remote.on("message", (value) => void received.push(value))
  remote.postMessage({ close: true })
  await until(() => received.length > 0, "end")
  expect(received).toEqual([{ end: { exitCode: 0, stderrTail: "starting\n" } }])
  await until(() => engine.containers.size === 0 && engine.networks.size === 0, "released after exit")
  remote.close()
})

test("a failed create removes what the attempt made and reports unknown; a missing image is pulled by digest, a pull error is a download failure", async () => {
  const s = setup()
  const engine = fakeEngine(s.socket, { failCreate: true })
  await engine.ready
  await expect(s.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, proxyEnvironment(4433))).rejects.toMatchObject({ kind: "unknown", detail: expect.stringContaining("no space left") })
  await until(() => engine.containers.size === 0 && engine.networks.size === 0, "partial release")
  for (const server of servers.splice(0)) server.close()
  rmSync(s.socket, { force: true })

  const pulled = fakeEngine(s.socket, { images: new Set() })
  await pulled.ready
  const { port } = await s.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {})
  expect(pulled.log).toContain("POST /images/create")
  expect(pulled.images.has("docker.io/aliengiraffe/spotdb@sha256:" + "a".repeat(64))).toBe(true)
  ;(port as MessagePort).close()
  s.connectors.release(identity)
  await until(() => pulled.containers.size === 0, "released")
  for (const server of servers.splice(0)) server.close()
  rmSync(s.socket, { force: true })

  const refused = fakeEngine(s.socket, { images: new Set(), pullError: "pull access denied" })
  await refused.ready
  await expect(s.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {})).rejects.toEqual({ kind: "download", detail: "docker.io/aliengiraffe/spotdb: pull access denied" })
  expect(refused.containers.size + refused.networks.size).toBe(0)
})

// Owner 2026-12-09: installed but not running ⇒ the app opens Docker itself and waits; not installed ⇒ never opened.
test("Docker missing fails at once; installed but not running is opened once for concurrent starts and waited for, within the bound", async () => {
  let opened = 0
  const missing = setup({ openDocker: async () => void opened++ })
  expect(await missing.connectors.dockerState()).toBe("not-installed")
  await expect(missing.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {})).rejects.toEqual({ kind: "docker", state: "not-installed" })
  expect(opened).toBe(0)

  let engine: ReturnType<typeof fakeEngine> | undefined
  const closed = setup({ installedApps: async () => ["/Applications/Docker.app"], openDocker: async () => { opened++; setTimeout(() => { engine = fakeEngine(closed.socket) }, 50) } })
  expect(await closed.connectors.dockerState()).toBe("not-running")
  const starts = [closed.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {}), closed.connectors.startContainer({ ...identity, attempt: "attempt-2" }, { image: IMAGE, args: [], environment: {} }, {})]
  const ports = await Promise.all(starts)
  expect(opened).toBe(1)
  expect(engine!.containers.size).toBe(2)
  for (const { port } of ports) (port as MessagePort).close()
  closed.connectors.release(identity)
  closed.connectors.release({ ...identity, attempt: "attempt-2" })
  await until(() => engine!.containers.size === 0, "released")

  // Never comes up: the start fails as "not running" after the wait bound.
  const stuck = setup({ installedApps: async () => ["/Applications/Docker.app"], openDocker: async () => void opened++ })
  const began = Date.now()
  await expect(stuck.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {})).rejects.toEqual({ kind: "docker", state: "not-running" })
  expect(Date.now() - began).toBeGreaterThanOrEqual(450)
  // A Docker.app the fence could have written does not count as installed.
  const planted = setup({ installedApps: async () => ["/tmp/x/Docker.app"], fenceWritable: (path) => path.startsWith("/tmp/x") })
  expect(await planted.connectors.dockerState()).toBe("not-installed")
})

// Red if a socket candidate the fence can write were used: a fenced process could stand up a fake daemon there and collect
// the container's secrets.
test("a Docker socket the fence can write is never spoken to", async () => {
  const s = setup({ fenceWritable: (path) => path.endsWith("docker.sock") })
  const engine = fakeEngine(s.socket)
  await engine.ready
  expect(await s.connectors.dockerState()).toBe("not-running")
  expect(engine.log).toEqual([])
})

test("quit removes everything this main owns; the startup sweep removes only what a gone main left", async () => {
  const s = setup({ processBirth: (pid) => (pid === 4242 ? "77" : pid === process.pid ? "1000" : undefined) })
  const engine = fakeEngine(s.socket)
  await engine.ready
  const add = (owner: string) => {
    const id = `left-${owner}`
    engine.containers.set(id, { Id: id, body: {}, running: true, Labels: { [CONTAINER_LABELS.owner]: owner } })
    engine.networks.set(`n-${owner}`, { Id: `n-${owner}`, Name: `n-${owner}`, Labels: { [CONTAINER_LABELS.owner]: owner }, Internal: true })
  }
  add("4242.77") // another Code Puppy still running (same pid, same birth)
  add("4242.76") // that pid now names another process
  add("999999.5") // a main that is gone
  await s.connectors.sweep()
  expect([...engine.containers.keys()]).toEqual(["left-4242.77"])
  expect([...engine.networks.keys()]).toEqual(["n-4242.77"])
  add(`${process.pid}.1000`)
  await s.connectors.releaseOwned()
  expect([...engine.containers.keys()]).toEqual(["left-4242.77"])
  expect([...engine.networks.keys()]).toEqual(["n-4242.77"])
})

// Codex round 1 (2): red if a release arriving while the attempt's network is still being created were taken as final — the
// creation would go on and leave the relay, the connector container or the network behind.
test("a release while its attempt is still being created waits for the creation and removes everything it made", async () => {
  const s = setup()
  let reached!: () => void
  const atNetwork = new Promise<void>((resolve) => { reached = resolve })
  let respond!: () => void
  const held = new Promise<void>((resolve) => { respond = resolve })
  const engine = fakeEngine(s.socket, { hold: { route: "/networks/create", reached, until: held } })
  await engine.ready
  const starting = s.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, proxyEnvironment(4433)).then(() => "started", (error: unknown) => error)
  await atNetwork
  s.connectors.release(identity)
  respond()
  expect(await starting).toMatchObject({ kind: "unknown" })
  await until(() => engine.containers.size === 0 && engine.networks.size === 0, "nothing left")
  await Bun.sleep(100)
  expect([engine.containers.size, engine.networks.size]).toEqual([0, 0])
  expect(engine.log.filter((line) => line === "POST /containers/create")).toEqual([])
})

// Codex round 2: red if a release arriving while the connector's attach is still unanswered let the launch go on to
// `/start` — a cancelled connector would run. No relay here, so any `/start` would be the connector's.
test("a release while the connector's attach is unanswered never starts it and leaves nothing", async () => {
  const s = setup()
  let reached!: () => void
  const atAttach = new Promise<void>((resolve) => { reached = resolve })
  let respond!: () => void
  const held = new Promise<void>((resolve) => { respond = resolve })
  const engine = fakeEngine(s.socket, { hold: { route: /^\/containers\/[^/]+\/attach$/, reached, until: held } })
  await engine.ready
  const starting = s.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {}).then(() => "started", (error: unknown) => error)
  await atAttach
  s.connectors.release(identity)
  respond()
  expect(await starting).toMatchObject({ kind: "unknown" })
  await until(() => engine.containers.size === 0 && engine.networks.size === 0, "nothing left")
  await Bun.sleep(100)
  expect([engine.containers.size, engine.networks.size]).toEqual([0, 0])
  expect(engine.log.filter((line) => line.endsWith("/start"))).toEqual([])
})

// Codex round 1 (4): red if a startup sweep that found Docker not running used up the only sweep — once main opens Docker,
// what a gone main left would stay. The sweep runs the first time Docker answers and counts only once it completed.
test("the leftover sweep runs the first time Docker answers, after main opened it too", async () => {
  let engine: ReturnType<typeof fakeEngine> | undefined
  const leftover = (into: ReturnType<typeof fakeEngine>, owner: string) => {
    into.containers.set(`left-${owner}`, { Id: `left-${owner}`, body: {}, running: true, Labels: { [CONTAINER_LABELS.owner]: owner } })
    into.networks.set(`n-${owner}`, { Id: `n-${owner}`, Name: `n-${owner}`, Labels: { [CONTAINER_LABELS.owner]: owner }, Internal: true })
  }
  const s = setup({
    installedApps: async () => ["/Applications/Docker.app"],
    processBirth: (pid) => (pid === process.pid ? "1000" : undefined),
    openDocker: async () => { setTimeout(() => { engine = fakeEngine(s.socket); leftover(engine, "999999.5") }, 50) },
  })
  expect(await s.connectors.sweep()).toBe(false)
  const { port } = await s.connectors.startContainer(identity, { image: IMAGE, args: [], environment: {} }, {})
  await until(() => !engine!.containers.has("left-999999.5") && !engine!.networks.has("n-999999.5"), "gone main's leftovers swept")
  expect([...engine!.containers.values()].map((item) => item.Labels[CONTAINER_LABELS.owner])).toEqual([`${process.pid}.1000`])
  ;(port as MessagePort).close()
  s.connectors.release(identity)
  await until(() => engine!.containers.size === 0, "released")
})

// §4.2: the digest is read from the registry (anonymous token from the realm the registry names), never from Docker's
// credentials; the realm host is admitted only after the registry names it.
test("pinning reads the manifest digest through the admitted hosts only, and names each failure", async () => {
  const manifest = Buffer.from('{"schemaVersion":2,"mediaType":"application/vnd.oci.image.index.v1+json","manifests":[]}')
  const digest = "sha256:" + new Bun.CryptoHasher("sha256").update(manifest).digest("hex")
  const calls: { url: string; admitted: string[]; authorization?: string }[] = []
  const registry = (options: { tokenStatus?: number; manifestStatus?: number; stated?: string } = {}) => async (admits: (host: string, port: number) => boolean) => ({
    close: async () => {},
    fetch: (async (input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(String(input))
      calls.push({ url: url.href, admitted: ["registry-1.docker.io", "auth.docker.io"].filter((host) => admits(host, 443)), authorization: new Headers(init?.headers).get("authorization") ?? undefined })
      if (!admits(url.hostname, 443)) throw new Error("refused by the policy proxy")
      expect(init?.redirect).toBe("error")
      if (url.hostname === "auth.docker.io") return Response.json({ token: "anonymous-token" }, { status: options.tokenStatus ?? 200 })
      if (new Headers(init?.headers).get("authorization") !== "Bearer anonymous-token")
        return new Response(null, { status: 401, headers: { "www-authenticate": 'Bearer realm="https://auth.docker.io/token",service="registry.docker.io",scope="repository:aliengiraffe/spotdb:pull"' } })
      return new Response(manifest, { status: options.manifestStatus ?? 200, headers: { "docker-content-digest": options.stated ?? digest } })
    }) as typeof fetch,
  })
  const pin = (openPinFetch: Parameters<typeof createContainerConnectors>[0]["openPinFetch"]) => setup({ openPinFetch }).connectors.pinImage("docker.io/aliengiraffe/spotdb:0.1.0")
  expect(await pin(registry())).toBe(digest as `sha256:${string}`)
  expect(calls.map((call) => [new URL(call.url).hostname, call.admitted])).toEqual([["registry-1.docker.io", ["registry-1.docker.io"]], ["auth.docker.io", ["registry-1.docker.io", "auth.docker.io"]], ["registry-1.docker.io", ["registry-1.docker.io", "auth.docker.io"]]])
  expect(new URL(calls[1]!.url).searchParams.get("scope")).toBe("repository:aliengiraffe/spotdb:pull")
  await expect(pin(registry({ manifestStatus: 404 }))).rejects.toMatchObject({ code: "image-not-found" })
  await expect(pin(registry({ manifestStatus: 401 }))).rejects.toMatchObject({ code: "image-needs-login" })
  await expect(pin(registry({ tokenStatus: 403 }))).rejects.toMatchObject({ code: "image-needs-login" })
  await expect(pin(registry({ stated: "sha256:" + "b".repeat(64) }))).rejects.toMatchObject({ code: "digest-mismatch" })
  // An already pinned reference is used as is, nothing is fetched.
  expect(await setup().connectors.pinImage(IMAGE)).toBe(("sha256:" + "a".repeat(64)) as `sha256:${string}`)
})

// BR-05 at the real entry: the realm a registry names is dialed through the dedicated policy-proxy listener, which connects
// only to public addresses; a realm on this Mac or the LAN is refused, and pinning reports the registry unreachable.
test("a token realm on a private address is refused by the dedicated policy-proxy listener", async () => {
  // Bun's fetch goes past the proxy it is handed for a host in NO_PROXY, which many shells set for 127.0.0.1. Production dials through
  // an Electron session (electronPinFetch), which does not read it.
  const shell = { NO_PROXY: process.env.NO_PROXY, no_proxy: process.env.no_proxy }
  for (const name of Object.keys(shell)) delete process.env[name]
  const realmServer = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => Response.json({ token: "t" }) })
  const records: { event: string; host?: string; reason?: string; detail?: string }[] = []
  try {
    const openPinFetch: Parameters<typeof createContainerConnectors>[0]["openPinFetch"] = async (admits) => {
      const proxy = await startEgressPolicyProxy({ log: (record) => void records.push(record as never), declared: { admits }, authorize: () => true })
      return {
        close: () => proxy.close(),
        fetch: (async (input: string | URL | Request, init?: RequestInit) => {
          const url = new URL(String(input))
          if (url.hostname === "registry-1.docker.io")
            return new Response(null, { status: 401, headers: { "www-authenticate": `Bearer realm="https://127.0.0.1:${realmServer.port}/token",service="x"` } })
          return fetch(url, { ...init, proxy: `http://127.0.0.1:${proxy.port}` } as RequestInit)
        }) as typeof fetch,
      }
    }
    await expect(setup({ openPinFetch }).connectors.pinImage("docker.io/aliengiraffe/spotdb:0.1.0")).rejects.toMatchObject({ code: "registry-unreachable" })
    // Admitted (the registry named it) and authorized, the dial itself is what refuses: the address is not public.
    expect(records.filter((record) => record.event === "egress.connect")).toEqual([expect.objectContaining({ host: "127.0.0.1", reason: "unregistered", detail: "non-public" })])
  } finally {
    realmServer.stop(true)
    for (const [name, value] of Object.entries(shell)) if (value !== undefined) process.env[name] = value
  }
})

// Codex round 1 (1): every request of a pin goes through the dedicated session and so the policy proxy. Real Electron main, the
// real `session` / `net` and the real proxy listener; the registry is a listener on this Mac's loopback address. Red if any pin
// request left through the default session (the registry would see a connection and the proxy none).
test.skipIf(process.platform !== "darwin")("a pin's requests leave only through its dedicated session's policy proxy, loopback registries included", async () => {
  const root = realpathSync(mkdtempSync("/tmp/cp-pin-"))
  roots.push(root)
  // The proxy module's import graph names the build-time shell scanner; a pin never runs it.
  const scanner = { name: "shell-scan", setup(build: import("bun").PluginBuilder) {
    build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: "scanner", namespace: "scanner" }))
    build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: "const unused = () => { throw new Error(\"unused in the pin probe\") }\nexport const shellName = unused, shellPs = unused, scanPackageManagerSource = unused, resolvePackageManagerWord = unused", loader: "js" }))
  } }
  const built = await Bun.build({ entrypoints: [resolve(import.meta.dir, "../../test-fixtures/container-pin/pin-driver.ts")], outdir: root, naming: "[name].mjs", target: "node", format: "esm", external: ["electron"], plugins: [scanner] })
  expect(built.success, String(built.logs)).toBe(true)
  const electronPackage = dirname(createRequire(import.meta.url).resolve("electron/package.json"))
  const electron = join(electronPackage, "dist", readFileSync(join(electronPackage, "path.txt"), "utf8").trim())
  const userData = join(root, "userData")
  mkdirSync(userData)
  const { ELECTRON_RUN_AS_NODE: _node, ...env } = process.env
  const run = Bun.spawnSync([electron, join(root, "pin-driver.mjs"), userData], { env: { ...env, HOME: root }, stdout: "pipe", stderr: "pipe", timeout: 120_000 })
  const out = run.stdout.toString()
  const last = out.trim().split("\n").at(-1) ?? ""
  expect(last.startsWith("{"), `exit ${run.exitCode} ${run.signalCode ?? ""}\n${out}\n${run.stderr.toString()}`).toBe(true)
  const seen = JSON.parse(last) as { outcome?: { code?: string }; connections?: number; records?: { event?: string; host?: string; verdict?: string }[] }
  expect(seen.connections, out + run.stderr.toString()).toBe(0)
  expect(seen.outcome?.code).toBe("registry-unreachable")
  // The request reached the pin's own listener as a CONNECT, which refused the loopback address.
  expect(seen.records?.filter((record) => record.event === "egress.connect" && record.host === "127.0.0.1").map((record) => record.verdict), JSON.stringify(seen)).toEqual(["deny"])
}, 60_000)
