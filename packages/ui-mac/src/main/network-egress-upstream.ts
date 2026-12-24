import { connect, isIP, type Socket } from "node:net"
import dns from "node:dns/promises"
import type { LookupAddress } from "node:dns"
import http from "node:http"
import https from "node:https"
import type { Destination } from "../../../ext/host/shared/network-egress-wire"
import { admitEgressPass, isFakeIpAddress, isNonPublicEgressAddress } from "./network-egress-grants"
import { isLoopbackHost } from "./network-egress-registry"
import { SIDECAR_EGRESS_NO_PROXY, type EgressProxyEnvV1 } from "../../../ext/host/main/sidecar-env"

export type { EgressProxyEnvV1 } from "../../../ext/host/main/sidecar-env"

export type UpstreamProxyDecision =
  | { kind: "env"; httpsProxy?: string; httpProxy?: string; allProxy?: string }
  | { kind: "system" }
  | { kind: "direct" }

export function upstreamProxyDecision(): UpstreamProxyDecision {
  const httpsProxy = process.env.HTTPS_PROXY?.trim() || process.env.https_proxy?.trim()
  const httpProxy = process.env.HTTP_PROXY?.trim() || process.env.http_proxy?.trim()
  const allProxy = process.env.ALL_PROXY?.trim() || process.env.all_proxy?.trim()
  if (httpsProxy || httpProxy || allProxy) return { kind: "env", httpsProxy, httpProxy, allProxy }
  return { kind: process.platform === "darwin" ? "system" : "direct" }
}

export async function egressProxyEnvFor(origins: readonly string[]): Promise<EgressProxyEnvV1> {
  const decision = upstreamProxyDecision()
  const bypass = { NO_PROXY: SIDECAR_EGRESS_NO_PROXY, no_proxy: SIDECAR_EGRESS_NO_PROXY }
  if (decision.kind === "direct") return bypass
  if (decision.kind === "env") return { ...bypass, HTTP_PROXY: decision.httpProxy || decision.allProxy || decision.httpsProxy, HTTPS_PROXY: decision.httpsProxy || decision.allProxy || decision.httpProxy }
  const { session } = await import("electron")
  // One child has one HTTP(S) proxy environment; PAC may bypass one source or list SOCKS first.
  const routes = await Promise.all(origins.map(async origin => {
    try { return isLoopbackHost(new URL(origin).hostname) ? [] : parseEgressRoutes(await session.defaultSession.resolveProxy(origin)) }
    catch { return [] } // System discovery must not prevent the engine from starting.
  }))
  const route = routes.flat().filter(route => route.kind !== "direct").find(route => route.kind === "http" || route.kind === "https")
  if (!route) return bypass
  const url = `${route.kind}://${isIP(route.host) === 6 ? `[${route.host}]` : route.host}:${route.port}`
  return { ...bypass, HTTP_PROXY: url, HTTPS_PROXY: url }
}

export type UpstreamRoute = { kind: "direct" } | { kind: "http" | "https" | "socks4" | "socks5"; host: string; port: number }
export type UpstreamTunnel = { socket: Socket; route: UpstreamRoute }
// "public-only" (MCP App views, §4.5): the destination is already authorized, but the dial is pinned to
// addresses that resolved public at connect time, closing the DNS-rebinding window.
export type EgressDialPolicy = { kind: "existing-authorization" } | { kind: "allow-all"; onPass(): void } | { kind: "public-only" }

const failure = (code: string) => Object.assign(new Error(code), { code })
const authority = (target: Destination) => `${isIP(target.host) === 6 ? `[${target.host}]` : target.host}:${target.port}`

// Tokens and protocol meanings: Chromium net/docs/proxy.md (the system Session's output).
export function parseEgressRoutes(value: string): UpstreamRoute[] {
  if (!value.trim()) throw failure("EPROXYCONFIG")
  return value.split(";").map((part): UpstreamRoute => {
    const token = part.trim()
    if (token === "DIRECT") return { kind: "direct" }
    const match = /^(PROXY|HTTP|HTTPS|SOCKS|SOCKS4|SOCKS5) (\[[0-9a-f:]+\]|[^\s/:@]+):([0-9]{1,5})$/i.exec(token)
    if (!match || Number(match[3]) < 1 || Number(match[3]) > 65535) throw failure("EPROXYCONFIG")
    if (match[2]!.startsWith("[") && isIP(match[2]!.slice(1, -1)) !== 6) throw failure("EPROXYCONFIG")
    const kind = match[1]!.toUpperCase()
    return { kind: kind === "PROXY" || kind === "HTTP" ? "http" : kind === "HTTPS" ? "https" : kind === "SOCKS5" ? "socks5" : "socks4", host: match[2]!.replace(/^\[|\]$/g, ""), port: Number(match[3]) }
  })
}

let systemSession: Promise<Electron.Session> | undefined
let configuredProxy: string | undefined
let configuring = Promise.resolve()
export async function resolveEgressRoutes(target: Destination, signal: AbortSignal): Promise<UpstreamRoute[]> {
  signal.throwIfAborted()
  if (isLoopbackHost(target.host)) return [{ kind: "direct" }]
  systemSession ??= (async () => {
    const { session } = await import("electron")
    const upstream = session.fromPartition("codepuppy-egress-upstream")
    return upstream
  })()
  try {
    const upstream = await abortable(systemSession, signal)
    const decision = upstreamProxyDecision()
    const key = JSON.stringify(decision)
    const pending = configuring.then(async () => {
      if (configuredProxy === key) return
      await upstream.setProxy(decision.kind === "env" ? {
        proxyRules: `http=${decision.httpProxy || decision.allProxy || decision.httpsProxy};https=${decision.httpsProxy || decision.allProxy || decision.httpProxy}`,
        proxyBypassRules: "<local>,127.0.0.1,localhost,[::1]",
      } : { mode: decision.kind })
      configuredProxy = key
    })
    configuring = pending.catch(() => {})
    await abortable(pending, signal)
    return parseEgressRoutes(await abortable(upstream.resolveProxy(`https://${authority(target)}/`), signal))
  } catch {
    signal.throwIfAborted()
    throw failure("EPROXYCONFIG")
  }
}

/**
 * 解析结果里任何一个真实的非公网地址(回环、内网、CGNAT、链路本地、ULA……)⇒ 拒。fake-IP(代理软件 TUN 模式回的假地址,
 * 198.18.0.0/15 与 2001:2::/48)不拒,和公网地址一样钉死:直连与 SOCKS4 只连检查过的这些地址,连 fake-IP 就是进代理软件的
 * TUN、由它按名字接走 —— 我们这边绝不再按主机名重新解析(否则攻击者先回假地址、再回内网地址,就绕过了上面的检查)。
 */
function checkedAddresses(addresses: LookupAddress[]): LookupAddress[] {
  if (!addresses.length) throw failure("ENONPUBLIC")
  if (addresses.some((entry) => isNonPublicEgressAddress(entry.address))) throw failure("ENONPUBLIC")
  return addresses
}

/**
 * 这条路由该拨的目的地。直连:目标名字 + 钉死的检查集合(connectSocket 的 lookup 只交出它)。HTTP / HTTPS / SOCKS5 代理:
 * 钉死的真实地址;答案全是 fake-IP 时把主机名交给代理 —— 由那个代理解析,不是我们。SOCKS4:检查集合里的 IPv4。
 */
function routeDestinations(target: Destination, route: UpstreamRoute, checked: LookupAddress[] | undefined): Destination[] {
  if (!checked || route.kind === "direct") return [target]
  const pin = (entries: LookupAddress[]) => entries.map((entry) => ({ host: entry.address, port: target.port }))
  if (route.kind === "socks4") return pin(checked.filter((entry) => entry.family === 4))
  const real = checked.filter((entry) => !isFakeIpAddress(entry.address))
  return real.length ? pin(real) : [target]
}

export async function dialEgressUpstream(target: Destination, routes: UpstreamRoute[], policy: EgressDialPolicy, signal: AbortSignal): Promise<UpstreamTunnel> {
  signal.throwIfAborted()
  let checked: LookupAddress[] | undefined
  if (policy.kind === "allow-all") {
    const admitted = admitEgressPass(target)
    if (!admitted) throw failure("ENONPUBLIC")
    const addresses = isIP(admitted.host) ? [{ address: admitted.host, family: isIP(admitted.host) }] : await abortable(dns.lookup(admitted.host, { all: true }), signal)
    checked = checkedAddresses(addresses)
    signal.throwIfAborted()
    policy.onPass()
  } else if (policy.kind === "public-only") {
    const addresses = isIP(target.host) ? [{ address: target.host, family: isIP(target.host) }] : await abortable(dns.lookup(target.host, { all: true }), signal)
    checked = checkedAddresses(addresses)
    signal.throwIfAborted()
  }
  let last: unknown = failure("EPROXYCONFIG")
  for (const route of routes) {
    // DIRECT gives TCP the whole checked set for family fallback. Proxy protocols
    // receive pinned IPs too; SOCKS4 can only represent the IPv4 subset.
    const destinations = routeDestinations(target, route, checked)
    if (!destinations.length) last = failure("EPROXYCONNECT")
    for (const destination of destinations) {
      signal.throwIfAborted()
      try {
        const socket = route.kind === "direct" ? await connectSocket(destination, signal, checked)
          : route.kind === "http" || route.kind === "https" ? await httpTunnel(destination, route, signal)
            : await socksTunnel(destination, route, signal)
        if (signal.aborted) { socket.destroy(); throw signal.reason }
        const abort = () => socket.destroy()
        signal.addEventListener("abort", abort, { once: true })
        socket.once("close", () => signal.removeEventListener("abort", abort))
        return { socket, route }
      } catch (error) {
        signal.throwIfAborted()
        last = error
      }
    }
  }
  throw last
}

function abortable<T>(pending: Promise<T>, signal: AbortSignal): Promise<T> {
  signal.throwIfAborted()
  return new Promise((resolve, reject) => {
    const abort = () => reject(signal.reason)
    signal.addEventListener("abort", abort, { once: true })
    pending.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort))
  })
}

function connectSocket(target: Destination, signal: AbortSignal, checked?: LookupAddress[]): Promise<Socket> {
  signal.throwIfAborted()
  return new Promise((resolve, reject) => {
    const socket = connect({ host: target.host, port: target.port, autoSelectFamily: true, ...(checked ? { lookup: (_host, options, callback) => {
      if (options.all) callback(null, checked)
      else callback(null, checked[0]!.address, checked[0]!.family)
    } } : {}) })
    const abort = () => socket.destroy(signal.reason instanceof Error ? signal.reason : failure("ABORT_ERR"))
    signal.addEventListener("abort", abort, { once: true })
    socket.once("close", () => signal.removeEventListener("abort", abort))
    socket.on("error", () => {})
    socket.once("error", reject)
    // TCP owns cancellation until connect; the handshake then owns its socket,
    // and dialEgressUpstream takes over only after the tunnel is ready.
    socket.once("connect", () => { signal.removeEventListener("abort", abort); socket.off("error", reject); resolve(socket) })
  })
}

function httpTunnel(target: Destination, route: Exclude<UpstreamRoute, { kind: "direct" }>, signal: AbortSignal): Promise<Socket> {
  signal.throwIfAborted()
  return new Promise((resolve, reject) => {
    const request = (route.kind === "https" ? https : http).request({ method: "CONNECT", host: route.host, port: route.port, path: authority(target), headers: { Host: authority(target) }, ...(route.kind === "https" ? { servername: isIP(route.host) ? "" : route.host } : {}), signal })
    request.once("error", (error: NodeJS.ErrnoException) => reject(error.code === "ETIMEDOUT" ? error : failure("EPROXYCONNECT")))
    request.once("connect", (response, socket, head) => {
      socket.on("error", () => {})
      if (response.statusCode !== 200) { socket.destroy(); reject(failure(response.statusCode === 407 ? "EPROXYAUTH" : "EPROXYCONNECT")); return }
      if (signal.aborted) { socket.destroy(); reject(signal.reason); return }
      socket.pause()
      if (head.length) socket.unshift(head)
      resolve(socket)
    })
    request.end()
  })
}

async function socksTunnel(target: Destination, route: Exclude<UpstreamRoute, { kind: "direct" }>, signal: AbortSignal): Promise<Socket> {
  const socket = await connectSocket(route, signal)
  try {
    if (route.kind === "socks4") {
      const address = isIP(target.host) === 4 ? target.host : (await abortable(dns.lookup(target.host, { family: 4 }), signal)).address
      if (isIP(address) !== 4) throw failure("EPROXYCONNECT")
      const request = Buffer.alloc(9)
      request[0] = 4; request[1] = 1; request.writeUInt16BE(target.port, 2)
      address.split(".").forEach((part, index) => { request[4 + index] = Number(part) })
      socket.write(request)
      const reply = await readBytes(socket, 8, signal)
      if (reply[0] !== 0 || reply[1] !== 90) throw failure(reply[1] === 93 ? "EPROXYAUTH" : "EPROXYCONNECT")
      return socket
    }
    socket.write(Buffer.from([5, 1, 0]))
    const greeting = await readBytes(socket, 2, signal)
    if (greeting[0] !== 5 || greeting[1] !== 0) throw failure("EPROXYAUTH")
    const family = isIP(target.host)
    const host = family === 4 ? Buffer.from([1, ...target.host.split(".").map(Number)])
      : family === 6 ? Buffer.concat([Buffer.from([4]), ipv6Bytes(target.host)])
        : Buffer.concat([Buffer.from([3, Buffer.byteLength(target.host)]), Buffer.from(target.host)])
    const port = Buffer.alloc(2); port.writeUInt16BE(target.port)
    socket.write(Buffer.concat([Buffer.from([5, 1, 0]), host, port]))
    const reply = await readBytes(socket, 4, signal)
    if (reply[0] !== 5 || reply[1] !== 0 || reply[2] !== 0) throw failure("EPROXYCONNECT")
    const length = reply[3] === 1 ? 4 : reply[3] === 4 ? 16 : reply[3] === 3 ? (await readBytes(socket, 1, signal))[0]! : undefined
    if (length === undefined) throw failure("EPROXYCONNECT")
    await readBytes(socket, length + 2, signal)
    return socket
  } catch (error) { socket.destroy(); throw error }
}

function ipv6Bytes(address: string): Buffer {
  const normalized = new URL(`http://[${address}]/`).hostname.slice(1, -1)
  const [left, right] = normalized.split("::").map((part) => part ? part.split(":") : [])
  const words = right ? [...left!, ...Array(8 - left!.length - right.length).fill("0"), ...right] : left!
  const result = Buffer.alloc(16)
  words.forEach((word, index) => result.writeUInt16BE(parseInt(word, 16), index * 2))
  return result
}

function readBytes(socket: Socket, length: number, signal: AbortSignal): Promise<Buffer> {
  signal.throwIfAborted()
  return new Promise((resolve, reject) => {
    let buffered = Buffer.alloc(0)
    const cleanup = () => { socket.pause(); socket.off("data", data); socket.off("error", fail); socket.off("close", closed); signal.removeEventListener("abort", abort) }
    const fail = (error: Error) => { cleanup(); reject(error) }
    const closed = () => fail(failure("EPROXYCONNECT"))
    const abort = () => fail(signal.reason)
    const data = (chunk: Buffer) => {
      buffered = Buffer.concat([buffered, chunk])
      if (buffered.length < length) return
      cleanup()
      if (buffered.length > length) socket.unshift(buffered.subarray(length))
      resolve(buffered.subarray(0, length))
    }
    socket.on("data", data); socket.once("error", fail); socket.once("close", closed); signal.addEventListener("abort", abort, { once: true }); socket.resume()
  })
}
