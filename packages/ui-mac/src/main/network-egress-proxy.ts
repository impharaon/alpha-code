import { pluginMcpLoopback, pluginMcpEndpoint, PLUGIN_MCP_SSE_ENDPOINT_HEADER, type McpProxyBinding } from "@opencode/util/codepuppy-plugin-mcp"
// REQ-137 (`#1336`) —— 本地 loopback CONNECT 策略代理:目的地闸门的**咽喉点**。
//
// 强制层(seatbelt `(deny network*)` + 只放行本代理端口,`#1337`)把 sidecar 那棵树的全部出网逼到这里;
// 本文件做策略:对每条 `CONNECT host:port` 只问一句「授权了吗」—— 授权 ⇒ 建隧道(TLS 端到端,不看隧道
// 内容、不注入任何证书,老勘破 §4.2),没授权 ⇒ 403 + 结构化记录。
// 问的那一句是 `isEgressAuthorizedForSidecar`(network-egress-derived.ts)= **静态半场**
// (network-egress-registry.ts 的冻结常量表)∪ **动态半场**(`#1379`:由用户有效配置里的 BYOK baseURL
// 派生,每次 fork 前整份替换)∪ **用户批准的半场**(`#1412`,network-egress-grants.ts)。
// 本文件不自己判任何一格,也不持有第二份清单。
//
// ── 判出「没授权」之后还有一步(`#1412`)─────────────────────────────────────────────
// `webfetch` 的 URL 与 `bash` 里命令自带的目的地由模型在调用那一刻产生,没有任何配置来源可登记
// (`#1414` §3),于是它们整类撞在这道 403 上。所以拒绝之前多一问:`requestGrant` —— 把这个
// **目的地**交给用户裁决(main 的原生对话框,围栏之外)。答「允许」才建隧道,答别的、没人答、
// 没接通道 ⇒ 仍然是下面那条 403 unregistered,字节逐字不变。顺序仍是「解析 → 查表 → (问) → 才拨号」:
// 未获批的名字一次 DNS 都不发。
//
// ── DNS 在这里、而且只在这里发生 ─────────────────────────────────────────────────────
// 围栏刻意不放行 mDNSResponder(`#1334` Q3:走代理的客户端由代理解析,想直连的死在解析这一步)。所以
// 本进程(Electron main,不在围栏内)按 CONNECT 行里的**名字**去 `net.connect` —— getaddrinfo 在这一侧跑。
// 顺序是 解析 authority → 查注册表 → 才拨号:未登记的名字**一次 DNS 都不发**(否定用例里 dial 零调用)。
//
// ── 失败形态各自可辨 ──────────────────────────────────────────────────────────────────
//   403 unregistered      策略拒绝(唯一的「闸门说不」)
//   400 bad-authority     CONNECT 行不是 `host:port`(缺端口 / 越界 / 带路径 …)—— 不猜默认端口
//   405 method-not-connect 非 CONNECT 请求(绝对 URI 的明文 HTTP)—— 本代理只做隧道,不做明文转发
//   503 dial-failed       登记了但域名解析不了(ENOTFOUND / EAI_AGAIN / EAI_NONAME)
//   502 dial-failed       登记了但拒连 / 不可达(ECONNREFUSED / EHOSTUNREACH …)
//   504 dial-failed       登记了但拨号超时(dialTimeoutMs 内既不通也不拒)
// 三种 dial-failed 都**不是**策略拒绝,别混。`#1572`:它们按层用不同状态码(@opencode/schema/codepuppy-net-failure 的
// EGRESS_DIAL_FAILURE_STATUS)—— node 的 undici 把 CONNECT 的非 200 正文丢掉、只留状态码,状态码本身就得把层分开。
// 拒绝体带可识别前缀:bun 的 fetch 会把代理的 403 当目标响应返回(§4.2),正文是应用侧唯一的归因线索。
//
// ── 隧道开了不等于远端可达(`#1572`)──────────────────────────────────────────────────
// 200 只证明「策略放行 + 本进程拨通了 TCP」;在 fake-IP(198.18.0.0/15)下连 TCP 都只是本机 TUN 接住的。
// 放行记录因此带上游地址与 fakeIp,关闭记录带 firstDownMs(上游第一个字节,TLS Alert 也算,不是握手成功)。
// 静默兜底:客户端字节流以 TLS 记录头开始、上游 tlsSilentMs(默认 15 s)内零字节 ⇒ 关掉两端并记 egress.tunnel-silent。
// 它是产品期限,只会更早关闭、永不新建连接或改变授权;tlsSilentMs = 0 撤销。
//
// electron-free:日志、授权、拨号都可注入,默认值才是生产接线(authorize = 注册表,dial = net.connect)。
// 这样 network-egress-proxy.test.ts 能在 bun 里对真 TCP 靶站跑正反两臂,并证明「换成恒答允许的替身,判据会红」。

import { randomBytes, randomUUID } from "node:crypto"
import dns from "node:dns/promises"
import * as http from "node:http"
import * as net from "node:net"
import { classifyNetFailure, EGRESS_DIAL_FAILURE_STATUS, withFailureCode, PLUGIN_MCP_SERVICE_UNAVAILABLE } from "@opencode/schema/codepuppy-net-failure"
import { egressDenialLine, egressDenialDescription, type EgressDenialDetail } from "../shared/egress-denial"
import { isEgressAuthorizedForSidecar } from "./network-egress-derived"
import { canonicalEgressHost, admitUserEgressGrant, currentEgressPass, recordEgressPass, denyEgressPass, type EgressPassBasis, requestUserEgressGrant, userEgressLease, onUserEgressLeaseRevoked, type EgressGrantOutcome } from "./network-egress-grants"
import { connectorAttemptOf } from "./connector-egress-attribution"
import type { LaunchIdentity } from "../../../util/src/codepuppy-connector-launch"
import { isLoopbackHost } from "./network-egress-registry"
import type { EgressPass } from "../shared/network-egress-wire"
import { dialEgressUpstream, resolveEgressRoutes } from "./network-egress-upstream"

// 拒绝正文的格式住在 `shared/egress-denial.ts`,因为 `#1382` 起它**有读者**了(renderer 的
// 时间线要据此说「是这台电脑上的网络策略拦的」)。写的人和读的人共用同一个拼串函数,
// 两处字面量无声漂移那一类就不存在;漂移了界面只会退回普通失败文案,没有任何东西会变红。
export { EGRESS_DENIED_BODY_PREFIX } from "../shared/egress-denial"

export type EgressDenyReason = "unregistered" | "bad-authority" | "method-not-connect" | "dial-failed"

export type EgressLogRecord =
  | EgressPass
  | {
      /**
       * `#1412`:一条未登记的目的地被交给用户裁决之后的结局。它与 `egress.connect` 分开记,
       * 因为它回答的是另一个问题 ——「这一代里,用户放行过哪些原本不在名单上的地址」。
       */
      event: "egress.grant"
      id: string
      at: string
      host: string
      port: number
      decision: "granted" | "refused"
    }
  | {
      event: "egress.connect"
      id: string
      at: string
      method: string
      /** 请求行里的原文(CONNECT 的 authority,或非 CONNECT 的 url)。 */
      authority: string
      host?: string
      port?: number
      verdict: "allow" | "deny"
      reason?: EgressDenyReason
      /** 回给客户端的状态码:200 隧道 / 403 / 400 / 405 / 503 / 502 / 504。 */
      status: number
      /** dial-failed 的错误码(ENOTFOUND / ECONNREFUSED / ETIMEDOUT …)。 */
      detail?: string
      /** `#1572` 放行记录:上游 socket 的对端地址。 */
      remote?: string
      /** `#1572` 放行记录:对端地址落在 fake-IP 段(198.18.0.0/15)—— 这个 200 只说明本机 TUN 接了 TCP。 */
      fakeIp?: boolean
    }
  | {
      event: "egress.tunnel-closed"
      id: string
      at: string
      host: string
      port: number
      bytesUp: number
      bytesDown: number
      /** `#1572`:200 之后第一个上游字节的毫秒数;上游一个字节都没回就不写。TLS Alert 也算,不是握手成功的证据。 */
      firstDownMs?: number
      /** `#1572`:200 到关闭的毫秒数。 */
      durationMs: number
    }
  | {
      /** `#1572`:客户端以 TLS 记录头开口、上游 tlsSilentMs 内零字节 ⇒ 代理关掉两端(产品期限)。 */
      event: "egress.tunnel-silent"
      id: string
      at: string
      host: string
      port: number
      remote?: string
      fakeIp: boolean
      bytesUp: number
    }

export type EgressProxyDeps = {
  /** 结构化记录的出口。生产接线把它写进 main 的日志;测试收进数组。 */
  log: (record: EgressLogRecord) => void
  /** 默认 = 静态表 ∪ 本代派生的动态半场。**只有测试**该传这个 —— 生产传别的东西就等于绕开 AC2。 */
  authorize?: (host: string, port: number) => boolean
  /** 默认 = `net.connect({ host, port })`(DNS 在本进程)。测试用它做零拨号断言。 */
  dial?: typeof dialEgressUpstream
  resolveEgressRoutes?: typeof resolveEgressRoutes
  /**
   * `#1412` —— 未登记目的地的**唯一出口**:问用户。默认 = network-egress-grants.ts 的编排,
   * 而它在**没有接上询问通道时恒答 `not-asked`** ⇒ 不接线的行为与本票之前逐字相同(403 unregistered,零额外记录)。
   * 本代理自己不判任何一格,也不持第二份清单:它只是在拒绝之前多问一句,然后照答复办。
   */
  requestGrant?: (host: string, port: number, signal?: AbortSignal, attempt?: LaunchIdentity) => Promise<EgressGrantOutcome>
  /**
   * #1994 (design §4.5.2): the live connector attempt a CONNECT's attribution mark names (default: the attribution registry), the
   * lease that admits a destination for it, and lease revocations. The attempt only selects which operation's lease applies.
   */
  attemptOf?: (authorization: string | string[] | undefined) => LaunchIdentity | undefined
  leaseFor?: (host: string, port: number, attempt?: LaunchIdentity) => string | undefined
  onLeaseRevoked?: (listener: (leaseId: string) => void) => () => void
  /** 拨号超时(默认 10 s):登记了但黑洞的目的地要快速、可读地失败,不能挂到客户端超时。 */
  dialTimeoutMs?: number
  /** `#1572` 静默兜底期限(默认 15 s):TLS 隧道上游零字节多久就关。0 = 不设期限。 */
  tlsSilentMs?: number
  /**
   * #1760 R5:每个已判定的 CONNECT 交出它的 Proxy-Authorization 原值与结果,只用于把结果归到在途的连接器 attempt。
   * 不参与放行判定,头不转发、不进日志。
   */
  attribute?: (authorization: string | string[] | undefined, fact: { host: string; port: number; outcome: "refused" | "granted" | "not-asked" }) => void
  /**
   * MCP App views (§4.5): a per-view listener that additionally admits only the view's declared origins
   * (intersected with — never replacing — the host policy) and dials only public addresses.
   */
  mcpApp?: { admits: (host: string, port: number) => boolean }
  /** #1760 R5: true for a connector attempt's attribution header (live or ended); such a header is not a plugin MCP capability. */
  attributionHeader?: (authorization: string | string[] | undefined) => boolean
}

export type EgressProxyHandle = {
  host: "127.0.0.1"
  port: number
  /** 关掉监听并切断在途隧道;resolve 时端口已释放。 */
  close: () => Promise<void>
  bindPluginMcp(input: Omit<McpProxyBinding, "proxyUrl" | "proxyAuthorization">, transport?: "http" | "sse"): McpProxyBinding
  revokePluginMcp(binding: McpProxyBinding): void
}

const REGISTRY_PATH = "packages/ui-mac/src/main/network-egress-registry.ts"

const PORT_SHAPE = /^[0-9]{1,5}$/
const NAME_SHAPE = /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$/
const V6_SHAPE = /^[0-9a-f:.]+$/

/**
 * CONNECT 的 authority 形式(RFC 9110 §7.1):`host:port`,端口**必填**。host 小写化;`[v6]` 去括号。
 * 认不出 ⇒ undefined(调用方回 400),不猜默认端口 —— 猜出来的端口不是客户端要的,也不是注册表登记的。
 */
export function parseConnectAuthority(authority: string | undefined): { host: string; port: number } | undefined {
  if (typeof authority !== "string" || authority.length === 0 || /[\s/?#@\\]/.test(authority)) return undefined
  let hostPart: string
  let portPart: string
  if (authority.startsWith("[")) {
    const close = authority.indexOf("]")
    if (close < 0 || authority[close + 1] !== ":") return undefined
    hostPart = authority.slice(1, close).toLowerCase()
    portPart = authority.slice(close + 2)
    if (!V6_SHAPE.test(hostPart) || !hostPart.includes(":")) return undefined
  } else {
    const colon = authority.lastIndexOf(":")
    if (colon <= 0) return undefined
    hostPart = authority.slice(0, colon).toLowerCase()
    portPart = authority.slice(colon + 1)
    if (!NAME_SHAPE.test(hostPart)) return undefined
  }
  if (!PORT_SHAPE.test(portPart)) return undefined
  const port = Number(portPart)
  if (port < 1 || port > 65535) return undefined
  return { host: hostPart, port }
}

const loopbackLookup: net.LookupFunction = (_hostname, options, callback) => options.all
  ? callback(null, [{ address: "::1", family: 6 }, { address: "127.0.0.1", family: 4 }])
  : callback(null, options.family === 6 ? "::1" : "127.0.0.1", options.family === 6 ? 6 : 4)

/** A bound plugin MCP CONNECT to `localhost`: loopback only, never DNS (bindPluginMcp admits only its declared loopback endpoint). */
function connectLoopback(port: number, signal: AbortSignal): Promise<net.Socket> {
  signal.throwIfAborted()
  return new Promise((resolve, reject) => {
    const socket = net.connect({ host: "localhost", port, autoSelectFamily: true, lookup: loopbackLookup })
    const abort = () => socket.destroy(signal.reason instanceof Error ? signal.reason : undefined)
    signal.addEventListener("abort", abort, { once: true })
    socket.on("error", () => {})
    socket.once("error", reject)
    socket.once("connect", () => { signal.removeEventListener("abort", abort); socket.off("error", reject); resolve(socket) })
  })
}

/**
 * `#1897`(ADR-005 第 3 层):策略说不、重试也不会变的那几格,拒绝正文末尾给模型下一步 —— 不要原样重试;Code Puppy 自己的云服务
 * 走 `cloud_*` 工具(云控制面只由主进程访问,sidecar 的放行集合不含它);别的主机告诉用户被拦的是哪一个。
 * 等审批超时 / 审批不可用两格本身就是「批了再试」,不加。
 */
export const EGRESS_POLICY_NEXT_STEP =
  "do not retry this request unchanged; Code Puppy's own cloud services are reached through the cloud_* tools, not from inside the engine — for any other host, tell the user which host was blocked"
/** Abort reason when the lease that admitted a destination is revoked while its dial is in flight (#1994). */
const LEASE_REVOKED = "ELEASEREVOKED"
const retryAfterApproval = (detail?: string) => detail === "approval-timeout" || detail === "approval-unavailable"

function denialBody(reason: EgressDenyReason, authority: string, detail?: string): string {
  const why =
    reason === "unregistered"
      ? // `#1379`:拒绝理由要说得出**为什么**,否则用户只看到一个泛化的网络错误。两个半场各说一句。
        // 措辞刻意窄:动态半场只认**目录里自带、且这台机器握着密钥**的那些供应商 —— 写在配置文件里的
        // 自建节点不算(`#1380` R1 Blocker:那些文件在围栏的可写集里)。说宽了就是把披露做成假话。
        (detail ? egressDenialDescription(detail as EgressDenialDetail) : `blocked by this app's local egress policy — the destination is neither a registered app endpoint (${REGISTRY_PATH}) nor one of the built-in model providers this machine holds a key for`) +
        (retryAfterApproval(detail) ? "" : ` — ${EGRESS_POLICY_NEXT_STEP}`)
      : reason === "bad-authority"
        ? "CONNECT authority must be host:port"
        : reason === "method-not-connect"
          ? "this proxy only serves CONNECT tunnels"
          : `registered destination could not be reached${detail ? ` (${detail})` : ""}`
  return egressDenialLine(authority, reason, why)
}

const STATUS_TEXT: Record<number, string> = {
  400: "Bad Request",
  403: "Forbidden",
  405: "Method Not Allowed",
  502: "Bad Gateway",
  503: "Service Unavailable",
  504: "Gateway Timeout",
}

/** `#1572` 拨号失败按层选状态码:解析不了 503、拨号超时 504、其余(拒连 / 不可达)502。是不是 DNS 由分类模块说了算。 */
function dialFailureStatus(err: NodeJS.ErrnoException): number {
  if (classifyNetFailure(err, { via: "other" })?.layer === "dns") return EGRESS_DIAL_FAILURE_STATUS.dns
  if (err.code === "ETIMEDOUT") return EGRESS_DIAL_FAILURE_STATUS.timeout
  return EGRESS_DIAL_FAILURE_STATUS.tcp
}

/** fake-IP 段 198.18.0.0/15(含 IPv4-mapped 写法)。 */
function isFakeIp(address: string | undefined): boolean {
  return /^(?:::ffff:)?198\.1[89]\./i.test(address ?? "")
}

function writeDenial(socket: net.Socket, status: number, body: string): void {
  const head = [
    `HTTP/1.1 ${status} ${STATUS_TEXT[status] ?? "Error"}`,
    "Content-Type: text/plain; charset=utf-8",
    `Content-Length: ${Buffer.byteLength(body)}`,
    "Connection: close",
    "Proxy-Agent: codepuppy-egress-policy",
    "",
    "",
  ].join("\r\n")
  socket.end(head + body)
}

export async function startEgressPolicyProxy(deps: EgressProxyDeps): Promise<EgressProxyHandle> {
  const authorize = deps.authorize ?? isEgressAuthorizedForSidecar
  const requestGrant = deps.requestGrant ?? requestUserEgressGrant
  const attemptOf = deps.attemptOf ?? connectorAttemptOf
  const leaseFor = deps.leaseFor ?? userEgressLease
  // Tunnels a lease admitted. Revoking it closes those still not admitted by anything else (a site, the table, another lease).
  const leased = new Map<string, Set<{ admitted: () => boolean; close: () => void }>>()
  const stopLeases = (deps.onLeaseRevoked ?? onUserEgressLeaseRevoked)((leaseId) => {
    for (const tunnel of [...(leased.get(leaseId) ?? [])]) if (!tunnel.admitted()) tunnel.close()
    leased.delete(leaseId)
  })
  const dial = deps.dial ?? dialEgressUpstream
  const resolveRoutes = deps.resolveEgressRoutes ?? resolveEgressRoutes
  const dialTimeoutMs = deps.dialTimeoutMs ?? 10_000
  const tlsSilentMs = deps.tlsSilentMs ?? 15_000
  const log = deps.log
  const runID = randomUUID()
  let seq = 0
  const bindings = new Map<string, { binding: McpProxyBinding; transport: "http" | "sse"; streams: Set<{ destroy(): void }>; events: Set<http.ServerResponse>; posts: Set<string> }>()
  const bound = (authorization: string | string[] | undefined) => typeof authorization === "string" ? bindings.get(authorization) : undefined
  const bindStream = (capability: NonNullable<ReturnType<typeof bound>>, stream: { destroy(): void; once(event: "close", callback: () => void): unknown }) => {
    capability.streams.add(stream)
    stream.once("close", () => capability.streams.delete(stream))
  }
  const live = new Set<net.Socket>()
  const track = (s: net.Socket) => {
    live.add(s)
    s.once("close", () => live.delete(s))
  }

  const server = http.createServer((req, res) => {
    if (req.method === "POST" && req.url === "/codepuppy/package-manager/process") {
      void import("./package-manager-execution").then(({ handlePackageManagerProcess }) => handlePackageManagerProcess(req, res)).catch(() => res.destroy())
      return
    }
    const capability = bound(req.headers["proxy-authorization"])
    const url = URL.canParse(req.url ?? "") ? new URL(req.url!) : undefined
    if (capability && url && capability.transport === "sse" && capability.events.size && req.method === "POST" && req.headers[PLUGIN_MCP_SSE_ENDPOINT_HEADER] === capability.binding.serverUrl && pluginMcpLoopback(url) && url.origin === new URL(capability.binding.serverUrl).origin)
      capability.posts.add(url.href)
    if (capability && url?.protocol === "http:" && (pluginMcpEndpoint(capability.binding, url) || req.method === "POST" && capability.posts.has(url.href))) {
      const headers: http.OutgoingHttpHeaders = { ...req.headers, host: url.host }
      delete headers["proxy-authorization"]
      delete headers["proxy-connection"]
      delete headers[PLUGIN_MCP_SSE_ENDPOINT_HEADER]
      // localhost resolves to loopback here; neither DNS nor a redirected peer may broaden the capability.
      const host = url.hostname === "[::1]" ? "::1" : url.hostname
      const upstream = http.request({ hostname: host, port: url.port || 80, path: url.pathname + url.search, method: req.method, headers, agent: false,
        ...(host === "localhost" ? { lookup: loopbackLookup, autoSelectFamily: true } : {}),
      }, response => {
        if (capability.transport === "sse" && req.method === "GET" && response.headers["content-type"]?.startsWith("text/event-stream")) {
          capability.events.add(res)
          res.once("close", () => { capability.events.delete(res); if (!capability.events.size) capability.posts.clear() })
        }
        res.writeHead(response.statusCode ?? 502, response.headers)
        response.pipe(res)
        res.once("close", () => response.destroy())
      })
      bindStream(capability, upstream)
      bindStream(capability, res)
      upstream.on("error", (error: NodeJS.ErrnoException) => {
        if (res.headersSent) { res.destroy(); return }
        const status = dialFailureStatus(error)
        const layer = classifyNetFailure(error, { via: "other" })?.layer ?? "tcp"
        log({ event: "egress.connect", id: `${runID}:${++seq}`, at: new Date().toISOString(), method: req.method ?? "", authority: url.host, host: url.hostname, port: Number(url.port || 80), verdict: "deny", reason: "dial-failed", status, detail: error.code })
        res.writeHead(status, { "Content-Type": "text/plain; charset=utf-8" })
        res.end(withFailureCode(layer, PLUGIN_MCP_SERVICE_UNAVAILABLE + ": " + denialBody("dial-failed", url.host, error.code)))
      })
      req.once("aborted", () => upstream.destroy())
      res.once("close", () => upstream.destroy())
      req.pipe(upstream)
      return
    }
    // 明文 HTTP 的绝对 URI 形式(`GET http://host/ …`)—— 本代理不做明文转发,fail-closed。
    log({ event: "egress.connect", id: `${runID}:${++seq}`, at: new Date().toISOString(), method: req.method ?? "", authority: req.url ?? "", verdict: "deny", reason: "method-not-connect", status: 405 })
    const body = denialBody("method-not-connect", `${req.method ?? ""} ${req.url ?? ""}`)
    res.writeHead(405, { "Content-Type": "text/plain; charset=utf-8", "Content-Length": Buffer.byteLength(body), Connection: "close", Allow: "CONNECT", "Proxy-Agent": "codepuppy-egress-policy" })
    // `Connection: close` 是给客户端看的;实际把连接收掉这件事不交给运行时的 keep-alive 策略(bun 实测不关)。
    res.end(body, () => res.socket?.end())
  })

  // Helper stdin is a live duplex stream, governed by the original Shell timeout.
  server.requestTimeout = 0

  server.on("connect", (req, duplex, head) => {
    const id = `${runID}:${++seq}`
    const authority = req.url ?? ""
    // @types/node 把它标成 Duplex;运行时是 net.Socket(http.Server 的连接就是 TCP socket)。
    const clientSocket = duplex as net.Socket
    track(clientSocket)
    clientSocket.on("error", () => {})
    const controller = new AbortController()
    let settled = false
    let timer: ReturnType<typeof setTimeout> | undefined
    let remaining = dialTimeoutMs
    let budgetAt = 0
    const stopped = () => settled || controller.signal.aborted || clientSocket.destroyed
    const pause = () => { clearTimeout(timer); remaining -= Date.now() - budgetAt }
    const resume = () => {
      budgetAt = Date.now()
      timer = setTimeout(() => controller.abort(Object.assign(new Error("dial timeout"), { code: "ETIMEDOUT" })), remaining)
    }
    const deny = (status: number, reason: EgressDenyReason, parsed?: { host: string; port: number }, detail?: string) => {
      if (settled || clientSocket.destroyed) return
      settled = true
      clearTimeout(timer)
      log({ event: "egress.connect", id, at: new Date().toISOString(), method: "CONNECT", authority, host: parsed?.host, port: parsed?.port, verdict: "deny", reason, status, detail })
      writeDenial(clientSocket, status, denialBody(reason, authority, detail))
    }

    const parsed = parseConnectAuthority(authority)
    if (!parsed) return deny(400, "bad-authority")
    const attribute = (outcome: "refused" | "granted" | "not-asked") => deps.attribute?.(req.headers["proxy-authorization"], { host: parsed.host, port: parsed.port, outcome })
    const attempt = attemptOf(req.headers["proxy-authorization"])
    const admitted = (host: string, port: number) => authorize(host, port) || leaseFor(host, port, attempt) !== undefined
    const capability = bound(req.headers["proxy-authorization"])
    const endpoint = capability && new URL(capability.binding.serverUrl)
    if (capability && endpoint?.protocol === "https:" && parsed.host === endpoint.hostname.replace(/^\[|\]$/g, "") && parsed.port === Number(endpoint.port || 443)) {
      void openTunnel(parsed, capability)
      return
    }
    // #1760 R5: a connector attempt's attribution mark is not a capability; its CONNECT takes the ordinary policy below.
    if (req.headers["proxy-authorization"] !== undefined && !deps.attributionHeader?.(req.headers["proxy-authorization"])) return deny(403, "unregistered", parsed)
    if (deps.mcpApp && !deps.mcpApp.admits(parsed.host, parsed.port)) return deny(403, "unregistered", parsed, "undeclared")
    if (!admitted(parsed.host, parsed.port) && !admitUserEgressGrant(parsed.host, parsed.port)) {
      attribute("refused")
      return deny(403, "unregistered", parsed)
    }
    void openTunnel(parsed)
    return

    async function openTunnel(parsed: { host: string; port: number }, capability?: NonNullable<ReturnType<typeof bound>>): Promise<void> {
      let basis: EgressPassBasis | undefined
      const fail = (err: NodeJS.ErrnoException) => {
        if (settled || clientSocket.destroyed) return
        // Abort owns the timeout result; subsequent async completions cannot settle again.
        if (controller.signal.aborted && err !== controller.signal.reason) return
        if (err.code === LEASE_REVOKED) return deny(403, "unregistered", parsed, "lease-revoked")
        if (err.code === "ENONPUBLIC" && basis) denyEgressPass(id, parsed, basis)
        deny(err.code === "ENONPUBLIC" ? 403 : dialFailureStatus(err), err.code === "ENONPUBLIC" ? "unregistered" : "dial-failed", parsed, err.code === "ENONPUBLIC" ? "non-public" : err.code ?? err.message)
      }
      controller.signal.addEventListener("abort", () => fail(controller.signal.reason), { once: true })
      clientSocket.once("close", () => { if (!settled) { settled = true; controller.abort() } })
      resume()
      try {
        for (;;) {
          let upstream: net.Socket
          if (capability) {
            // The capability is its declared loopback endpoint (bindPluginMcp): no registry, approval,
            // system proxy route or public-address pass applies, and localhost never goes through DNS.
            upstream = parsed.host === "localhost" ? await connectLoopback(parsed.port, controller.signal) : (await dial(parsed, [{ kind: "direct" }], { kind: "existing-authorization" }, controller.signal)).socket
          } else {
            basis = admitted(parsed.host, parsed.port) ? undefined : await currentEgressPass(controller.signal)
            if (stopped()) return
            if (!basis && !admitted(parsed.host, parsed.port)) {
              // Human decision time is outside the existing dial budget. Reuse the same
              // card path both initially and when a route lookup invalidates allow-all.
              pause()
              let outcome: EgressGrantOutcome
              try { outcome = await requestGrant(parsed.host, parsed.port, controller.signal, attempt) }
              catch { if (!stopped()) { attribute("refused"); deny(403, "unregistered", parsed, "approval-unavailable") } return }
              if (stopped()) return
              if (outcome !== "granted") {
                // Any decision the protection made (denied, timed out, nobody to ask) is "refused"; only an absent channel is not-asked.
                attribute(outcome === "not-asked" ? "not-asked" : "refused")
                if (outcome !== "not-asked") log({ event: "egress.grant", id, at: new Date().toISOString(), host: parsed.host, port: parsed.port, decision: "refused" })
                deny(403, "unregistered", parsed, outcome === "not-asked" ? undefined : outcome)
                return
              }
              resume()
              basis = admitted(parsed.host, parsed.port) ? undefined : await currentEgressPass(controller.signal)
              if (stopped()) return
              if (admitted(parsed.host, parsed.port)) { attribute("granted"); log({ event: "egress.grant", id, at: new Date().toISOString(), host: parsed.host, port: parsed.port, decision: "granted" }) }
              else if (!basis) { deny(403, "unregistered", parsed, "approval-unavailable"); return }
            }
            const routes = await resolveRoutes(parsed, controller.signal)
            if (stopped()) return
            basis = admitted(parsed.host, parsed.port) ? undefined : await currentEgressPass(controller.signal)
            if (stopped()) return
            if (!admitted(parsed.host, parsed.port) && !basis) continue
            const address = server.address()
            const filtered = (await Promise.all(routes.map(async (route) => {
              if (route.kind === "direct" || !address || typeof address === "string" || route.port !== address.port) return route
              const host = canonicalEgressHost(route.host) ?? route.host
              if (isLoopbackHost(host)) return
              const addresses = net.isIP(host) ? [host] : (await dns.lookup(host, { all: true }).catch(() => [])).map((entry) => entry.address)
              return addresses.some((entry) => isLoopbackHost(canonicalEgressHost(entry) ?? entry)) ? undefined : route
            }))).filter((route): route is NonNullable<typeof route> => route !== undefined)
            if (stopped()) return
            if (!filtered.length && routes.length) throw Object.assign(new Error("proxy loop"), { code: "EPROXYLOOP" })
            const passBasis = basis
            // #1994: a lease can be revoked while the dial is in flight. The attempt sits under its lease before dialing, so
            // revocation aborts it; admission is checked again once the socket exists, and a lost lease never reaches 200.
            const dialLease = leaseFor(parsed.host, parsed.port, attempt)
            let revoked = false
            const dialing = { admitted: () => admitted(parsed.host, parsed.port), close: () => {
              revoked = true
              controller.abort(Object.assign(new Error("lease revoked"), { code: LEASE_REVOKED }))
            } }
            const dialingUnder = dialLease === undefined ? undefined : leased.get(dialLease) ?? new Set()
            if (dialLease !== undefined && dialingUnder) { dialingUnder.add(dialing); leased.set(dialLease, dialingUnder) }
            try {
              upstream = (await dial(parsed, filtered, passBasis ? { kind: "allow-all", onPass: () => {
                const record: EgressPass = { event: "egress.policy-pass", id, at: new Date().toISOString(), destination: parsed, basis: "allow-all", attribution: { kind: "unknown" }, ...passBasis }
                log(record)
                recordEgressPass(record)
              } } : deps.mcpApp ? { kind: "public-only" } : { kind: "existing-authorization" }, controller.signal)).socket
            } finally {
              if (dialLease !== undefined && dialingUnder) {
                dialingUnder.delete(dialing)
                if (!dialingUnder.size && leased.get(dialLease) === dialingUnder) leased.delete(dialLease)
              }
            }
            if (revoked || (dialLease !== undefined && !passBasis && !admitted(parsed.host, parsed.port))) {
              upstream.destroy()
              deny(403, "unregistered", parsed, "lease-revoked")
              return
            }
          }
          if (stopped()) { upstream.destroy(); return }
          track(upstream)
          if (capability) { bindStream(capability, upstream); bindStream(capability, clientSocket) }
          else {
            const leaseId = leaseFor(parsed.host, parsed.port, attempt)
            if (leaseId !== undefined) {
              const tunnels = leased.get(leaseId) ?? new Set()
              const tunnel = { admitted: () => admitted(parsed.host, parsed.port), close: () => { clientSocket.destroy(); upstream.destroy() } }
              tunnels.add(tunnel)
              leased.set(leaseId, tunnels)
              clientSocket.once("close", () => { tunnels.delete(tunnel); if (!tunnels.size && leased.get(leaseId) === tunnels) leased.delete(leaseId) })
            }
          }
          settled = true
          clearTimeout(timer)
          const remote = upstream.remoteAddress
          const fakeIp = isFakeIp(remote)
          log({ event: "egress.connect", id, at: new Date().toISOString(), method: "CONNECT", authority, host: parsed.host, port: parsed.port, verdict: "allow", status: 200, remote, fakeIp })
          clientSocket.write("HTTP/1.1 200 Connection Established\r\nProxy-Agent: codepuppy-egress-policy\r\n\r\n")
          const openedAt = Date.now()
          // 字节计数自己数(bun 的 http 连接 socket 上 bytesRead/bytesWritten 实测恒 0)。
          let bytesUp = head.length
          let bytesDown = 0
          let firstDownAt: number | undefined
          // `#1572` 静默兜底:head 与之后的客户端 data 当一条连续字节流,前两个字节是 TLS 记录头(0x16 0x03,
          // 允许跨块到达)才起计时;上游第一个字节、任一端关闭都清掉它。
          const prefix: number[] = []
          let silentTimer: ReturnType<typeof setTimeout> | undefined
          const watchTlsHead = (chunk: Buffer) => {
            if (prefix.length >= 2) return
            prefix.push(...chunk.subarray(0, 2 - prefix.length))
            if (prefix.length < 2 || prefix[0] !== 0x16 || prefix[1] !== 0x03) return
            if (tlsSilentMs <= 0 || firstDownAt !== undefined) return
            silentTimer = setTimeout(() => {
              log({ event: "egress.tunnel-silent", id, at: new Date().toISOString(), host: parsed.host, port: parsed.port, remote, fakeIp, bytesUp })
              clientSocket.destroy()
              upstream.destroy()
            }, tlsSilentMs)
          }
          watchTlsHead(head)
          clientSocket.on("data", (chunk: Buffer) => {
            bytesUp += chunk.length
            watchTlsHead(chunk)
          })
          upstream.on("data", (chunk: Buffer) => {
            if (firstDownAt === undefined) {
              firstDownAt = Date.now()
              clearTimeout(silentTimer)
            }
            bytesDown += chunk.length
          })
          if (head.length > 0) upstream.write(head)
          clientSocket.pipe(upstream)
          upstream.pipe(clientSocket)
          let closed = false
          const onClose = () => {
            if (closed) return
            closed = true
            clearTimeout(silentTimer)
            const closedAt = Date.now()
            log({
              event: "egress.tunnel-closed",
              id,
              at: new Date(closedAt).toISOString(),
              host: parsed.host,
              port: parsed.port,
              bytesUp,
              bytesDown,
              ...(firstDownAt === undefined ? {} : { firstDownMs: firstDownAt - openedAt }),
              durationMs: closedAt - openedAt,
            })
            clientSocket.destroy()
            upstream.destroy()
          }
          clientSocket.once("close", onClose)
          upstream.once("close", onClose)
          upstream.on("error", () => clientSocket.destroy())
          return
        }
      } catch (error) { fail(error as NodeJS.ErrnoException) }
      finally { clearTimeout(timer) }
    }
  })

  server.on("clientError", (_err, socket) => {
    if (socket.writable) socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
    else socket.destroy()
  })

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject)
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject)
      resolve()
    })
  })
  const address = server.address()
  if (!address || typeof address === "string") throw new Error("egress proxy: listen() gave no TCP address")

  return {
    host: "127.0.0.1",
    port: address.port,
    bindPluginMcp: (input, transport = "http") => {
      if (!pluginMcpLoopback(new URL(input.serverUrl))) throw Error("Plugin MCP binding requires its declared loopback endpoint")
      const binding = { ...input, proxyUrl: "http://127.0.0.1:" + address.port, proxyAuthorization: "Bearer " + randomBytes(32).toString("hex") }
      bindings.set(binding.proxyAuthorization, { binding, transport, streams: new Set(), events: new Set(), posts: new Set() })
      return binding
    },
    revokePluginMcp: binding => {
      const capability = bindings.get(binding.proxyAuthorization)
      bindings.delete(binding.proxyAuthorization)
      for (const stream of capability?.streams ?? []) stream.destroy()
    },
    close: () =>
      new Promise<void>((resolve) => {
        for (const capability of bindings.values()) for (const stream of capability.streams) stream.destroy()
        bindings.clear()
        stopLeases()
        leased.clear()
        for (const s of live) s.destroy()
        live.clear()
        server.close(() => resolve())
      }),
  }
}
