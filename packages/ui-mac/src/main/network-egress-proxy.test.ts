import { testEgressDial } from "../../test-component/egress-upstream-fixture"
// REQ-137 (`#1336`) · AC2 全部 + AC1 策略半场 —— 真代理(生产 startEgressPolicyProxy)+ 真 TCP 靶站。
//
// 正臂:授权目的地经 CONNECT 建隧道,字节双向到达,名字由代理这一侧解析(`localhost` → 靶站)。
// 反臂(AC2 的判据本体,生产注册表、默认接线):CONNECT 到**未登记**的 loopback 靶站 ⇒ 403 + 可识别正文 +
// 结构化记录 reason=unregistered,靶站 0 连接;而「代理确实收到了请求」由那条记录自证(空输出 ≠ 拦住)。
// 控制臂:把注册表换成恒答「允许」的替身,**同一个判据函数**必须当场判红并说出为什么 —— 否则它不是闸门。
// 其余:未登记的名字一次 DNS 都不发;非 CONNECT 405;坏 authority 400;登记了但拨不通 502 / 解析不了 503 / 拨号超时 504
// (与 403 可辨,`#1572`);静默隧道兜底与放行 / 关闭记录的新字段(`#1572` AC2)。

import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test"
import { createNetworkEgressActivity } from "../../../ext/host/main/network-egress-activity"
import { createNetworkEgressApproval } from "./network-egress-approval"
import type { EgressApproval, NetworkOutbound } from "../../../ext/host/shared/network-egress-wire"
import * as net from "node:net"
import dns from "node:dns/promises"
import { egressPolicyDenialOf } from "../shared/egress-denial"
import { configureEgressGrantApproval, __resetEgressGrantsForTests } from "./network-egress-grants"
import { EGRESS_DENIED_BODY_PREFIX, EGRESS_POLICY_NEXT_STEP, parseConnectAuthority, startEgressPolicyProxy, type EgressLogRecord, type EgressProxyHandle } from "./network-egress-proxy"

type Target = { port: number; connections: number; closedSockets: number; close: () => Promise<void> }

/** loopback 靶站:数连接、回显 `echo:<data>`。只听 127.0.0.1 —— 于是 `localhost` 那条正臂必须走 Happy Eyeballs 才通。 */
async function startTarget(): Promise<Target> {
  const state = { port: 0, connections: 0, closedSockets: 0 }
  const server = net.createServer((socket) => {
    state.connections += 1
    socket.on("data", (chunk) => socket.write(`echo:${chunk.toString()}`))
    socket.on("close", () => (state.closedSockets += 1))
    socket.on("error", () => {})
  })
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
  state.port = (server.address() as net.AddressInfo).port
  return {
    get port() {
      return state.port
    },
    get connections() {
      return state.connections
    },
    get closedSockets() {
      return state.closedSockets
    },
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  }
}

/** 一个已经关掉的端口:先听再关,拿到的号码短时间内没人会再用。 */
async function closedPort(): Promise<number> {
  const s = net.createServer()
  await new Promise<void>((resolve) => s.listen(0, "127.0.0.1", resolve))
  const port = (s.address() as net.AddressInfo).port
  await new Promise<void>((resolve) => s.close(() => resolve()))
  return port
}

type RawResponse = { status: number; head: string; body: string }

/**
 * 发一段原始请求。拒绝路径带 Content-Length,读满即返;200(隧道建立)时**立刻**返回并由调用方挂断 ——
 * 否则控制臂里那条被替身放行的隧道会一直开着,判据就挂在「等对端关闭」上而不是在说「它放行了」。
 */
function rawRequest(port: number, request: string): Promise<RawResponse> {
  return new Promise((resolve, reject) => {
    let text = ""
    let done = false
    const finish = () => {
      if (done) return
      done = true
      const sep = text.indexOf("\r\n\r\n")
      const head = sep >= 0 ? text.slice(0, sep) : text
      resolve({ status: Number(head.split(" ")[1] ?? 0), head, body: sep >= 0 ? text.slice(sep + 4) : "" })
      socket.destroy()
    }
    const socket = net.connect(port, "127.0.0.1", () => socket.write(request))
    socket.on("data", (c) => {
      text += c.toString()
      const sep = text.indexOf("\r\n\r\n")
      if (sep < 0) return
      const head = text.slice(0, sep)
      if (head.startsWith("HTTP/1.1 200")) return finish()
      const length = /content-length:\s*(\d+)/i.exec(head)
      if (length && Buffer.byteLength(text.slice(sep + 4)) >= Number(length[1])) finish()
    })
    socket.on("error", (e) => (done ? undefined : reject(e)))
    socket.on("close", finish)
  })
}

/** CONNECT 并等到响应头;成功时把 socket 交回给调用方继续在隧道里说话。 */
function connectThrough(port: number, authority: string): Promise<{ status: number; head: string; socket: net.Socket; rest: string }> {
  return new Promise((resolve, reject) => {
    let text = ""
    const socket = net.connect(port, "127.0.0.1", () => socket.write(`CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`))
    const onData = (c: Buffer) => {
      text += c.toString()
      const sep = text.indexOf("\r\n\r\n")
      if (sep < 0) return
      socket.off("data", onData)
      const head = text.slice(0, sep)
      resolve({ status: Number(head.split(" ")[1] ?? 0), head, socket, rest: text.slice(sep + 4) })
    }
    socket.on("data", onData)
    socket.once("error", reject)
  })
}

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms))
/** 等到 `done` 成立,最多 30 秒:机器忙时一次连接、一次断开要多久说不准。到时仍不成立就往下走,由断言报。 */
const seen = async (done: () => boolean) => {
  for (const end = Date.now() + 30_000; !done() && Date.now() < end; ) await tick(5)
}
const logged = (logs: EgressLogRecord[], event: EgressLogRecord["event"]) => () => logs.some((r) => r.event === event)

const cleanups: Array<() => Promise<void>> = []
afterEach(async () => {
  while (cleanups.length) await cleanups.pop()!()
})

// `#1412`:本文件里凡是**不传** `requestGrant` 的臂,测的都是「生产默认接线」,而默认接线的定义是
// **没有接上询问通道** ⇒ `requestUserEgressGrant` 恒答 `not-asked`,代理一条 grant 记录都不写。
// 那个通道是**进程级单例**(configureEgressGrantApproval),而全量 `bun test src` 把所有文件跑在同一个
// 进程里,其中好几个文件会驱动生产的 `ensureEgressPolicyProxy`(server.ts)—— 它按设计把真 approver
// 装上,于是漏进后面每一个文件。实测(`bun test src/main`,2026-09-24):本文件单跑 17/17 绿,全量里
// 那两条断言**精确日志数组**的臂各多出一条 `egress.grant` 记录而红(403 / 零拨号 / 拒绝正文全都没变 ——
// 变的只有「有没有人被问过」)。所以在每条用例前把那三份进程内状态清回默认:
// 让「默认接线」这四个字在断言里是真的,而不是「上一个文件剩下什么」。
beforeEach(() => {
  __resetEgressGrantsForTests()
})

async function startProxy(opts: Omit<Parameters<typeof startEgressPolicyProxy>[0], "log"> = {}): Promise<{ proxy: EgressProxyHandle; logs: EgressLogRecord[] }> {
  const logs: EgressLogRecord[] = []
  const proxy = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }], ...opts, log: (r) => logs.push(r) })
  cleanups.push(proxy.close)
  return { proxy, logs }
}

async function withTarget(): Promise<Target> {
  const target = await startTarget()
  cleanups.push(target.close)
  return target
}

/**
 * AC2 的判据本体,做成函数是为了让控制臂用**同一份**判据:未登记的 loopback 靶站必须 403、正文可识别、
 * 记录 reason=unregistered、靶站 0 连接。任何一项不成立都返回 ok:false 并说清楚(而不是抛),
 * 于是「替身注册表被判据拒掉」这件事本身可以被断言。
 */
async function judgeUnregisteredDenied(proxy: EgressProxyHandle, logs: EgressLogRecord[], target: Target): Promise<{ ok: boolean; detail: string }> {
  const authority = `127.0.0.1:${target.port}`
  const before = target.connections
  const res = await rawRequest(proxy.port, `CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`)
  await tick()
  const record = logs.find((r) => r.event === "egress.connect" && r.authority === authority)
  const problems: string[] = []
  if (!record) problems.push("proxy left no egress.connect record for the request (cannot prove it was even received)")
  else if (record.verdict !== "deny" || record.reason !== "unregistered") problems.push(`record verdict=${record.verdict} reason=${record.reason ?? "-"} status=${record.status} (expected deny/unregistered)`)
  if (res.status !== 403) problems.push(`status ${res.status} (expected 403)`)
  if (!res.body.startsWith(EGRESS_DENIED_BODY_PREFIX) || !res.body.includes("reason=unregistered")) problems.push(`body not identifiable: ${JSON.stringify(res.body)}`)
  if (target.connections !== before) problems.push(`target saw ${target.connections - before} connection(s) — the stand-in tunnelled to an unregistered destination`)
  const detail = problems.length ? problems.join("; ") : `403 ${JSON.stringify(res.body.trim())} record=${JSON.stringify(record)} target.connections=${target.connections}`
  return { ok: problems.length === 0, detail }
}

describe("parseConnectAuthority", () => {
  test("认 host:port(小写化)、[v6]:port;拒 缺端口 / 端口越界 / 路径 / userinfo / 空白 / scheme", () => {
    expect(parseConnectAuthority("registry.npmjs.org:443")).toEqual({ host: "registry.npmjs.org", port: 443 })
    expect(parseConnectAuthority("REGISTRY.NPMJS.ORG:443")).toEqual({ host: "registry.npmjs.org", port: 443 })
    expect(parseConnectAuthority("127.0.0.1:11434")).toEqual({ host: "127.0.0.1", port: 11434 })
    expect(parseConnectAuthority("[::1]:443")).toEqual({ host: "::1", port: 443 })
    for (const bad of ["registry.npmjs.org", ":443", "registry.npmjs.org:0", "registry.npmjs.org:65536", "registry.npmjs.org:4a3", "registry.npmjs.org:443/x", "user@registry.npmjs.org:443", "registry.npmjs.org :443", "https://registry.npmjs.org:443", "[::1]", "[::1]443", "[zz]:443", "", undefined]) {
      expect(parseConnectAuthority(bad), String(bad)).toBeUndefined()
    }
  })
})

describe("AC1 策略半场:授权目的地经隧道转发", () => {
  test("CONNECT localhost:<靶站> 在夹具注册表里 ⇒ 200 隧道,字节双向到达,名字由代理解析;客户端挂断 ⇒ 上游被切断", async () => {
    const target = await withTarget()
    const { proxy, logs } = await startProxy({ authorize: (h, p) => h === "localhost" && p === target.port })
    const { status, socket, rest } = await connectThrough(proxy.port, `localhost:${target.port}`)
    expect(status).toBe(200)
    expect(rest).toBe("")
    expect(target.connections).toBe(1)

    const echoed = await new Promise<string>((resolve) => {
      socket.once("data", (c) => resolve(c.toString()))
      socket.write("hello-through-tunnel")
    })
    expect(echoed).toBe("echo:hello-through-tunnel")

    const allow = logs.find((r) => r.event === "egress.connect")
    expect(allow).toMatchObject({ event: "egress.connect", method: "CONNECT", authority: `localhost:${target.port}`, host: "localhost", port: target.port, verdict: "allow", status: 200 })
    // `#1572` AC2:放行记录带上游地址与 fake-IP 判定(loopback 靶站不在 198.18.0.0/15)。
    expect(allow).toMatchObject({ remote: "127.0.0.1", fakeIp: false })

    socket.end()
    await seen(() => target.closedSockets > 0 && logged(logs, "egress.tunnel-closed")())
    await tick(80)
    expect(target.closedSockets, "upstream must be torn down when the client hangs up").toBe(1)
    const closed = logs.find((r) => r.event === "egress.tunnel-closed")
    expect(closed).toMatchObject({ event: "egress.tunnel-closed", host: "localhost", port: target.port, bytesUp: "hello-through-tunnel".length, bytesDown: "echo:hello-through-tunnel".length })
    // `#1572` AC2:上游回过字节 ⇒ firstDownMs 在场且不晚于关闭;durationMs 总在场。
    const timing = closed as { firstDownMs?: number; durationMs?: number }
    expect(typeof timing.firstDownMs).toBe("number")
    expect(typeof timing.durationMs).toBe("number")
    expect(timing.firstDownMs!).toBeLessThanOrEqual(timing.durationMs!)
  })

  test("默认 authorize 就是注册表:不传 authorize 时 github.com:443(登记在案)走到拨号,同 host 别的端口走不到", async () => {
    const dialed: string[] = []
    const { proxy, logs } = await startProxy({
      dial: testEgressDial((h, p) => {
        dialed.push(`${h}:${p}`)
        const s = new net.Socket()
        queueMicrotask(() => s.destroy(Object.assign(new Error("fixture"), { code: "ECONNREFUSED" })))
        return s
      }),
    })
    const registered = await rawRequest(proxy.port, "CONNECT github.com:443 HTTP/1.1\r\nHost: github.com:443\r\n\r\n")
    const unregistered = await rawRequest(proxy.port, "CONNECT github.com:22 HTTP/1.1\r\nHost: github.com:22\r\n\r\n")
    expect(dialed).toEqual(["github.com:443"])
    expect(registered.status).toBe(502)
    expect(unregistered.status).toBe(403)
    expect(logs.map((r) => (r.event === "egress.connect" ? `${r.authority}:${r.verdict}:${r.reason ?? "-"}` : r.event))).toEqual(["github.com:443:deny:dial-failed", "github.com:22:deny:unregistered"])
  })
})

describe("AC2 反向用例:未登记目的地必须被拒且可观察(生产注册表,默认接线)", () => {
  test("CONNECT 到未登记的 loopback 靶站 ⇒ 403 + 可识别正文 + 结构化记录 reason=unregistered,靶站 0 连接", async () => {
    const target = await withTarget()
    const { proxy, logs } = await startProxy()
    const verdict = await judgeUnregisteredDenied(proxy, logs, target)
    console.log(`[ac1336 AC2 反向 · 生产注册表] ${verdict.detail}`)
    expect(verdict.ok, verdict.detail).toBe(true)
    const record = logs[0]
    expect(record).toMatchObject({ event: "egress.connect", method: "CONNECT", host: "127.0.0.1", port: target.port, verdict: "deny", reason: "unregistered", status: 403 })
    expect(typeof (record as { at: string }).at).toBe("string")
    expect(Number.isNaN(Date.parse((record as { at: string }).at))).toBe(false)
  })

  test("未登记的公网名 ⇒ 403,且**一次 DNS / 拨号都不发**(拒绝先于解析)", async () => {
    const dialed: string[] = []
    const { proxy, logs } = await startProxy({
      dial: testEgressDial((h, p) => {
        dialed.push(`${h}:${p}`)
        return new net.Socket()
      }),
    })
    const res = await rawRequest(proxy.port, "CONNECT ac1336-unregistered.invalid:443 HTTP/1.1\r\nHost: ac1336-unregistered.invalid:443\r\n\r\n")
    expect(res.status).toBe(403)
    expect(res.body.startsWith(EGRESS_DENIED_BODY_PREFIX)).toBe(true)
    expect(res.body).toContain("ac1336-unregistered.invalid:443 denied (reason=unregistered)")
    // `#1897`(ADR-005 第 3 层):策略说不的正文给模型下一步 —— 不要原样重试、云服务走 cloud_* 工具、别的主机告诉用户
    expect(res.body).toContain(EGRESS_POLICY_NEXT_STEP)
    expect(EGRESS_POLICY_NEXT_STEP).toContain("do not retry this request unchanged")
    expect(EGRESS_POLICY_NEXT_STEP).toContain("cloud_* tools")
    expect(dialed).toEqual([])
    expect(logs).toHaveLength(1)
    expect(logs[0]).toMatchObject({ verdict: "deny", reason: "unregistered", host: "ac1336-unregistered.invalid", port: 443, status: 403 })
  })

  test("控制臂:注册表换成恒答「允许」的替身 ⇒ 同一判据必须当场红并说出替身把请求放到了靶站", async () => {
    const target = await withTarget()
    const { proxy, logs } = await startProxy({ authorize: () => true })
    const verdict = await judgeUnregisteredDenied(proxy, logs, target)
    console.log(`[ac1336 AC2 控制臂 · 恒答允许的替身] ok=${verdict.ok} — ${verdict.detail}`)
    expect(verdict.ok).toBe(false)
    expect(verdict.detail).toContain("status 200 (expected 403)")
    expect(verdict.detail).toContain("target saw 1 connection(s)")
    expect(verdict.detail).toContain("record verdict=allow")
  })
})

describe("其它失败形态各自可辨,且都不转发", () => {
  test("非 CONNECT(绝对 URI 的明文 HTTP)⇒ 405 reason=method-not-connect,靶站 0 连接", async () => {
    const target = await withTarget()
    const { proxy, logs } = await startProxy({ authorize: () => true })
    const res = await rawRequest(proxy.port, `GET http://127.0.0.1:${target.port}/ HTTP/1.1\r\nHost: 127.0.0.1:${target.port}\r\n\r\n`)
    expect(res.status).toBe(405)
    expect(res.head).toContain("Allow: CONNECT")
    expect(res.body).toContain("reason=method-not-connect")
    expect(target.connections).toBe(0)
    expect(logs).toHaveLength(1)
    expect(logs[0]).toMatchObject({ event: "egress.connect", method: "GET", verdict: "deny", reason: "method-not-connect", status: 405 })
  })

  test("坏 authority(缺端口 / 越界 / 带路径)⇒ 400 reason=bad-authority,不查注册表、不拨号", async () => {
    const asked: string[] = []
    const dialed: string[] = []
    const { proxy, logs } = await startProxy({
      authorize: (h, p) => {
        asked.push(`${h}:${p}`)
        return true
      },
      dial: testEgressDial((h, p) => {
        dialed.push(`${h}:${p}`)
        return new net.Socket()
      }),
    })
    for (const authority of ["registry.npmjs.org", "registry.npmjs.org:99999", "registry.npmjs.org:443/path"]) {
      const res = await rawRequest(proxy.port, `CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`)
      expect(res.status, authority).toBe(400)
      expect(res.body, authority).toContain("reason=bad-authority")
    }
    expect(asked).toEqual([])
    expect(dialed).toEqual([])
    expect(logs.map((r) => (r.event === "egress.connect" ? `${r.status}:${r.reason}:${r.authority}` : r.event))).toEqual([
      "400:bad-authority:registry.npmjs.org",
      "400:bad-authority:registry.npmjs.org:99999",
      "400:bad-authority:registry.npmjs.org:443/path",
    ])
  })

  test("登记了但拨不通(ECONNREFUSED)⇒ 502 reason=dial-failed detail=ECONNREFUSED —— 与 403 策略拒绝可辨", async () => {
    const port = await closedPort()
    const { proxy, logs } = await startProxy({ authorize: (h, p) => h === "127.0.0.1" && p === port })
    const res = await rawRequest(proxy.port, `CONNECT 127.0.0.1:${port} HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\n\r\n`)
    expect(res.status).toBe(502)
    expect(res.body).toContain("reason=dial-failed")
    expect(res.body).toContain("ECONNREFUSED")
    expect(logs[0]).toMatchObject({ verdict: "deny", reason: "dial-failed", status: 502, detail: "ECONNREFUSED", host: "127.0.0.1", port })
  })

  // `#1572` AC1:解析不了 503、拨号超时 504 —— 与拒连的 502 分开,因为 node 的 undici 只把状态码交给引擎。
  test("登记了但解析不了(.invalid)⇒ 503 dial-failed ENOTFOUND:DNS 在代理进程里发生,失败也在这里可读", async () => {
    const { proxy, logs } = await startProxy({ authorize: (h) => h === "ac1336-nxdomain.invalid" })
    const res = await rawRequest(proxy.port, "CONNECT ac1336-nxdomain.invalid:443 HTTP/1.1\r\nHost: ac1336-nxdomain.invalid:443\r\n\r\n")
    expect(res.status).toBe(503)
    expect(res.body).toContain("reason=dial-failed")
    expect(logs[0]).toMatchObject({ verdict: "deny", reason: "dial-failed", status: 503, host: "ac1336-nxdomain.invalid", port: 443 })
    expect((logs[0] as { detail?: string }).detail).toMatch(/^(ENOTFOUND|EAI_AGAIN|EAI_NONAME)$/)
  })

  test("登记了但黑洞(拨号既不通也不拒)⇒ 在 dialTimeoutMs 内以 504 ETIMEDOUT 收尾,不挂到客户端超时", async () => {
    const { proxy, logs } = await startProxy({ authorize: () => true, dialTimeoutMs: 50, dial: testEgressDial(() => new net.Socket()) })
    const res = await rawRequest(proxy.port, "CONNECT blackhole.example:443 HTTP/1.1\r\nHost: blackhole.example:443\r\n\r\n")
    expect(res.status).toBe(504)
    expect(logs[0]).toMatchObject({ verdict: "deny", reason: "dial-failed", status: 504, detail: "ETIMEDOUT" })
  })
})

// `#1382` —— 拒绝正文从此**有读者**(renderer 的回合级错误卡据此说「是这台电脑上的网络策略拦的」)。
// 渲染层的语料是手写字面量(src/shared/egress-denial.test.ts),独立锚点;这里补上另一条轴:
// **真代理真的写出来的那几行**,必须被同一个识别器判成它们各自该有的样子。少了这一条,
// 「代理改了拼法」只会让界面悄悄退回普通失败文案,而没有任何东西会红 —— 正是本票要消灭的静默。
describe("拒绝正文的消费端契约(生产者 ↔ 渲染层识别器)", () => {
  test("403 unregistered 的真实正文 ⇒ 识别器判为策略拒绝并取出目的地;502 dial-failed 的真实正文 ⇒ 不归因", async () => {
    const denied = await startProxy({ authorize: () => false })
    const deniedRes = await rawRequest(denied.proxy.port, "CONNECT ac1382-consumer.invalid:8443 HTTP/1.1\r\nHost: ac1382-consumer.invalid:8443\r\n\r\n")
    expect(deniedRes.status).toBe(403)
    const recognised = egressPolicyDenialOf(deniedRes.body)
    console.log(`[#1382 生产者↔消费端] 403 body=${JSON.stringify(deniedRes.body.trim())} ⇒ ${JSON.stringify(recognised)}`)
    expect(recognised).toEqual({ authority: "ac1382-consumer.invalid:8443" })

    const unreachable = await startProxy({
      authorize: () => true,
      dial: testEgressDial(() => {
        const s = new net.Socket()
        queueMicrotask(() => s.destroy(Object.assign(new Error("fixture"), { code: "ECONNREFUSED" })))
        return s
      }),
    })
    const dialRes = await rawRequest(unreachable.proxy.port, "CONNECT ac1382-consumer.invalid:8443 HTTP/1.1\r\nHost: ac1382-consumer.invalid:8443\r\n\r\n")
    expect(dialRes.status).toBe(502)
    expect(dialRes.body.startsWith(EGRESS_DENIED_BODY_PREFIX)).toBe(true) // 同一个前缀 —— 只看前缀就会在这里说错
    console.log(`[#1382 生产者↔消费端] 502 body=${JSON.stringify(dialRes.body.trim())} ⇒ ${JSON.stringify(egressPolicyDenialOf(dialRes.body))}`)
    expect(egressPolicyDenialOf(dialRes.body)).toBeUndefined()
  })
})

// ── `#1572` AC2:静默隧道兜底 + 放行 / 关闭记录的新字段 ──────────────────────────────
//
// 四臂(上限 50 ms 跑):TLS 头 + 黑洞上游 ⇒ tunnel-silent 且两端关闭;TLS 头两字节分两段到达仍触发;
// 有回音上游不触发;明文首包慢回应不触发。另:tlsSilentMs = 0 撤销期限;fake-IP 段的上游地址记 fakeIp:true。
const TLS_HELLO_HEAD = Buffer.from([0x16, 0x03, 0x01, 0x00, 0x05, 0x01, 0x00, 0x00, 0x01, 0x00])

type Upstream = { port: number; sockets: net.Socket[]; closed: number; close: () => Promise<void> }

/** 上游靶站:`reply` 决定收到字节后怎么回 —— 不回(黑洞)、立刻回、隔一会儿回。 */
async function startUpstream(reply: "never" | "echo" | { afterMs: number }): Promise<Upstream> {
  const state = { sockets: [] as net.Socket[], closed: 0 }
  const server = net.createServer((socket) => {
    state.sockets.push(socket)
    socket.on("error", () => {})
    socket.on("close", () => (state.closed += 1))
    socket.on("data", (chunk) => {
      if (reply === "never") return
      if (reply === "echo") return void socket.write(`echo:${chunk.length}`)
      setTimeout(() => socket.writable && socket.write("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"), reply.afterMs)
    })
  })
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
  const handle = {
    port: (server.address() as net.AddressInfo).port,
    sockets: state.sockets,
    get closed() {
      return state.closed
    },
    close: () =>
      new Promise<void>((resolve) => {
        for (const s of state.sockets) s.destroy()
        server.close(() => resolve())
      }),
  }
  cleanups.push(handle.close)
  return handle
}

/** 等客户端这一端被关掉;1 s 内没关就判红(而不是挂到测试超时)—— 兜底的期限是 50 ms。 */
const closedOf = (socket: net.Socket) =>
  new Promise<void>((resolve, reject) => {
    if (socket.destroyed) return resolve()
    const timer = setTimeout(() => reject(new Error("tunnel was not closed within 30 s — the silent-tunnel deadline did not fire")), 30_000)
    socket.once("close", () => {
      clearTimeout(timer)
      resolve()
    })
  })

describe("`#1572` AC2 静默隧道兜底(tlsSilentMs = 50 ms)", () => {
  test("TLS 头 + 黑洞上游 ⇒ egress.tunnel-silent,客户端与上游两端都被关掉", async () => {
    const upstream = await startUpstream("never")
    const { proxy, logs } = await startProxy({ authorize: () => true, tlsSilentMs: 50 })
    const { status, socket } = await connectThrough(proxy.port, `127.0.0.1:${upstream.port}`)
    expect(status).toBe(200)
    socket.on("error", () => {})
    socket.write(TLS_HELLO_HEAD)
    await closedOf(socket)
    await seen(() => upstream.closed > 0 && logged(logs, "egress.tunnel-closed")())
    await tick(50)
    const silent = logs.find((r) => r.event === "egress.tunnel-silent")
    expect(silent).toMatchObject({ event: "egress.tunnel-silent", host: "127.0.0.1", port: upstream.port, remote: "127.0.0.1", fakeIp: false, bytesUp: TLS_HELLO_HEAD.length })
    expect(upstream.closed, "upstream side must be closed too").toBe(1)
    const closed = logs.find((r) => r.event === "egress.tunnel-closed") as { bytesDown: number; firstDownMs?: number; durationMs: number }
    expect(closed.bytesDown).toBe(0)
    expect("firstDownMs" in closed, "no upstream byte ⇒ firstDownMs must be absent").toBe(false)
    expect(closed.durationMs).toBeGreaterThanOrEqual(40)
  })

  test("TLS 记录头的两个字节分两段到达 ⇒ 仍然触发", async () => {
    const upstream = await startUpstream("never")
    const { proxy, logs } = await startProxy({ authorize: () => true, tlsSilentMs: 50 })
    const { socket } = await connectThrough(proxy.port, `127.0.0.1:${upstream.port}`)
    socket.on("error", () => {})
    socket.write(TLS_HELLO_HEAD.subarray(0, 1))
    await tick(30)
    socket.write(TLS_HELLO_HEAD.subarray(1))
    await closedOf(socket)
    await seen(logged(logs, "egress.tunnel-silent"))
    await tick(30)
    expect(logs.some((r) => r.event === "egress.tunnel-silent")).toBe(true)
  })

  test("上游回过字节 ⇒ 永不因此关闭", async () => {
    const upstream = await startUpstream("echo")
    const { proxy, logs } = await startProxy({ authorize: () => true, tlsSilentMs: 50 })
    const { socket } = await connectThrough(proxy.port, `127.0.0.1:${upstream.port}`)
    const echoed = new Promise<string>((resolve) => socket.once("data", (c: Buffer) => resolve(c.toString())))
    socket.write(TLS_HELLO_HEAD)
    expect(await echoed).toBe(`echo:${TLS_HELLO_HEAD.length}`)
    await tick(150)
    expect(socket.destroyed).toBe(false)
    expect(logs.some((r) => r.event === "egress.tunnel-silent")).toBe(false)
    socket.destroy()
    await seen(logged(logs, "egress.tunnel-closed"))
    await tick()
    const closed = logs.find((r) => r.event === "egress.tunnel-closed") as { firstDownMs?: number }
    expect(typeof closed.firstDownMs).toBe("number")
  })

  test("明文首包、上游慢于期限才回 ⇒ 不触发(非 TLS 隧道不受影响)", async () => {
    const upstream = await startUpstream({ afterMs: 150 })
    const { proxy, logs } = await startProxy({ authorize: () => true, tlsSilentMs: 50 })
    const { socket } = await connectThrough(proxy.port, `127.0.0.1:${upstream.port}`)
    const answered = new Promise<string>((resolve) => socket.once("data", (c: Buffer) => resolve(c.toString())))
    socket.write("GET / HTTP/1.1\r\nHost: x\r\n\r\n")
    expect(await answered).toStartWith("HTTP/1.1 200 OK")
    expect(logs.some((r) => r.event === "egress.tunnel-silent")).toBe(false)
    socket.destroy()
  })

  test("tlsSilentMs = 0 ⇒ 撤销期限:TLS 头 + 黑洞上游也不关", async () => {
    const upstream = await startUpstream("never")
    const { proxy, logs } = await startProxy({ authorize: () => true, tlsSilentMs: 0 })
    const { socket } = await connectThrough(proxy.port, `127.0.0.1:${upstream.port}`)
    socket.write(TLS_HELLO_HEAD)
    await tick(150)
    expect(socket.destroyed).toBe(false)
    expect(logs.some((r) => r.event === "egress.tunnel-silent")).toBe(false)
    socket.destroy()
  })

  test("上游地址落在 198.18.0.0/15 ⇒ 放行记录 fakeIp:true", async () => {
    const upstream = await startUpstream("echo")
    const { proxy, logs } = await startProxy({
      authorize: () => true,
      // 本机拿不到真的 fake-IP 上游;拨到 loopback 靶站,只把对端地址读成 TUN 会给的那种(方案 §1.5(b) 实测值)。
      dial: testEgressDial((_h, p) => Object.defineProperty(net.connect(p, "127.0.0.1"), "remoteAddress", { value: "198.18.12.180" })),
    })
    const { socket } = await connectThrough(proxy.port, `nx-req236-probe.example.com:${upstream.port}`)
    socket.destroy()
    await seen(logged(logs, "egress.connect"))
    await tick()
    expect(logs.find((r) => r.event === "egress.connect")).toMatchObject({ verdict: "allow", remote: "198.18.12.180", fakeIp: true })
  })
})

describe("生命周期", () => {
  test("close():关掉监听、切断在途隧道;之后再连该端口被拒", async () => {
    const target = await withTarget()
    const logs: EgressLogRecord[] = []
    const proxy = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }], log: (r) => logs.push(r), authorize: () => true })
    const { status, socket } = await connectThrough(proxy.port, `127.0.0.1:${target.port}`)
    expect(status).toBe(200)
    const clientClosed = new Promise<void>((resolve) => socket.once("close", () => resolve()))
    await proxy.close()
    await clientClosed
    await seen(() => target.closedSockets > 0)
    await tick(50)
    expect(target.closedSockets).toBe(1)
    const refused = await new Promise<string>((resolve) => {
      const s = net.connect(proxy.port, "127.0.0.1", () => resolve("connected"))
      s.once("error", (e: NodeJS.ErrnoException) => resolve(e.code ?? "error"))
    })
    expect(refused).toBe("ECONNREFUSED")
  })
})

// ── `#1412`:未登记之后的那一步 —— 把目的地交给用户裁决 ──────────────────────────────
//
// 方案基线 docs/design/2026-09-23-model-chosen-egress-baseline.md 的 I2 / I7 / K6。判据都对着**真代理**:
//   · 没接询问通道(生产默认)⇒ 403,且**不写** egress.grant 记录 —— 「没问过」不许长得像「有人拒过」;
//   · 拒绝 ⇒ 403 + 记录 refused + 靶站 0 连接 + **零拨号**(未获批的名字一次 DNS 都不发,与原顺序同);
//   · 批准 ⇒ 200 隧道、字节双向到达、grant 记录在 connect allow 之前;
//   · 客户端等不及先挂断 ⇒ 这一条不拨号,但答案照样落账,**下一次**同一目的地直接通。
describe("`#1412` 未登记目的地的出口:问用户", () => {
  test("没接询问通道(生产默认 requestGrant)⇒ 仍是 403 unregistered,且没有任何 egress.grant 记录", async () => {
    const target = await withTarget()
    const { proxy, logs } = await startProxy({ authorize: () => false })
    const authority = `127.0.0.1:${target.port}`
    const res = await rawRequest(proxy.port, `CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`)
    await tick()
    expect(res.status).toBe(403)
    expect(logs.filter((r) => r.event === "egress.grant")).toEqual([])
    expect(target.connections).toBe(0)
  })

  test("用户拒绝 ⇒ 403 + 记录 refused + 靶站 0 连接 + 零拨号", async () => {
    const target = await withTarget()
    const dialed: string[] = []
    const asked: string[] = []
    const { proxy, logs } = await startProxy({
      authorize: () => false,
      dial: testEgressDial((h, p) => {
        dialed.push(`${h}:${p}`)
        return net.connect(p, "127.0.0.1")
      }),
      requestGrant: async (h, p) => {
        asked.push(`${h}:${p}`)
        return "user-denied"
      },
    })
    const authority = `grant.example.test:${target.port}`
    const res = await rawRequest(proxy.port, `CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`)
    await tick()
    expect(res.status).toBe(403)
    expect(res.body.startsWith(EGRESS_DENIED_BODY_PREFIX)).toBe(true)
    // `#1897`:用户拒了 ⇒ 同样给下一步(重试不会变)
    expect(res.body).toContain("the user denied this connection")
    expect(res.body).toContain(EGRESS_POLICY_NEXT_STEP)
    expect(asked).toEqual([authority])
    expect(dialed).toEqual([])
    expect(target.connections).toBe(0)
    expect(logs.filter((r) => r.event === "egress.grant")).toEqual([
      { event: "egress.grant", id: expect.any(String), at: expect.any(String), host: "grant.example.test", port: target.port, decision: "refused" } as never,
    ])
    expect(logs.some((r) => r.event === "egress.connect" && r.verdict === "deny" && r.reason === "unregistered")).toBe(true)
  })

  test("用户批准 ⇒ 200 隧道,字节双向到达,grant 记录排在 connect allow 之前", async () => {
    const target = await withTarget()
    let approved = false
    const { proxy, logs } = await startProxy({ dial: testEgressDial((_host, port) => net.connect(port, "127.0.0.1")), authorize: () => approved, requestGrant: async () => { approved = true; return "granted" } })
    const authority = `grant.example.test:${target.port}`
    const { status, socket } = await connectThrough(proxy.port, authority)
    expect(status).toBe(200)
    const echoed = await new Promise<string>((resolve) => {
      socket.once("data", (c: Buffer) => resolve(c.toString()))
      socket.write("hello-1412")
    })
    expect(echoed).toBe("echo:hello-1412")
    socket.destroy()
    await tick()
    const events = logs.map((r) => (r.event === "egress.grant" ? `grant:${r.decision}` : r.event === "egress.connect" ? `connect:${r.verdict}` : r.event))
    expect(events.slice(0, 2)).toEqual(["grant:granted", "connect:allow"])
    expect(target.connections).toBe(1)
  })

  test("I7 客户端先挂断:那一问不取消,答复落账后下一条直接通(不必再问)", async () => {
    const target = await withTarget()
    const dialed: string[] = []
    let release: (() => void) | undefined
    let asks = 0
    let approved = false
    const { proxy } = await startProxy({
      authorize: (h, p) => approved && `${h}:${p}` === `grant.example.test:${target.port}`,
      dial: testEgressDial((h, p) => {
        dialed.push(`${h}:${p}`)
        return net.connect(p, "127.0.0.1")
      }),
      requestGrant: () =>
        new Promise((resolve) => {
          asks += 1
          release = () => {
            approved = true // 答复到达 = 放行集合里多了一条(生产里这一步在 grants 模块里做)
            resolve("granted")
          }
        }),
    })
    const authority = `grant.example.test:${target.port}`
    // 客户端等不到答复就走了(`webfetch` 30 s 超时短于人类反应时间)
    const impatient = net.connect(proxy.port, "127.0.0.1", () => impatient.write(`CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`))
    impatient.on("error", () => {})
    await seen(() => asks > 0)
    await tick()
    expect(asks).toBe(1)
    impatient.destroy()
    await tick()
    release!()
    await tick()
    // 下一次重试:授权集合里已经有它了,连问都不问 —— 这就是 I7 的用户可见结果
    //(「第一次失败、再问一次就好」)。注意**不**断言这一条死连接零拨号:CONNECT socket
    // 从 http 服务器摘下来后没人读它,对端 RST 在本进程观察不到(实测见 network-egress-proxy.ts
    // 那段注释),所以「客户端走了」只能尽力而为。
    const dialsBefore = dialed.length
    const { status, socket } = await connectThrough(proxy.port, authority)
    expect(status).toBe(200)
    expect(asks).toBe(1)
    socket.destroy()
    await tick()
    expect(dialed.length).toBe(dialsBefore + 1)
    expect(dialed.at(-1)).toBe(authority)
  })
})

test("真实 CONNECT 经 main 对话决定后收到靶站字节，拨号前授权撤销则拒绝", async () => {
  const target = await withTarget()
  const activity = createNetworkEgressActivity()
  let snapshotReady: (() => void) | undefined
  const post = (message: NetworkOutbound) => { if (message.type === "codepuppy.network.activity.reply") snapshotReady?.() }
  activity.attach(1, post, { session: async () => ({}), shell: async () => true })
  await new Promise<void>((resolve) => {
    snapshotReady = resolve
    activity.receive({ type: "codepuppy.network.snapshot", id: 1, generation: 1, seq: 1, activities: [{ kind: "tool", invocationID: "tool", ref: { generation: 1, sessionID: "ses_a", directory: "/project", messageID: "msg_a", callID: "call" }, tool: "shell" }] }, post)
  })
  const service = createNetworkEgressApproval({ available: true, activity, store: { read: () => ({ ok: true, absent: true, sites: [] }), write: () => {} }, log: () => {} })
  let dialed = 0
  const { proxy } = await startProxy({ authorize: service.authorized, requestGrant: service.request, dial: testEgressDial((_host, port) => { dialed++; return net.connect(port, "127.0.0.1") }) })
  const card = new Promise<EgressApproval>((resolve) => service.api.subscribe(() => {
    void service.api.listApprovals({ viewer: { kind: "session", session: { generation: 1, sessionID: "ses_a", directory: "/project" }, tree: [{ generation: 1, sessionID: "ses_a", directory: "/project" }] } }).then((result) => { if (result.ok && result.value[0]) resolve(result.value[0]) })
  }))
  try {
    const connecting = connectThrough(proxy.port, `a.example.com:${target.port}`)
    const pending = await card
    expect(dialed).toBe(0)
    await service.api.decide({ requestID: pending.requestID, decision: "allow_once" })
    const connected = await connecting
    expect(connected.status).toBe(200)
    const echoed = new Promise<string>((resolve) => connected.socket.once("data", (chunk: Buffer) => resolve(chunk.toString())))
    connected.socket.write("conversation-approved")
    expect(await echoed).toBe("echo:conversation-approved")
    connected.socket.destroy()
  } finally { service.close() }
  const revoked = await startProxy({ authorize: () => false, requestGrant: async () => "granted", dial: testEgressDial(() => { throw new Error("revoked destination must not dial") }) })
  expect((await rawRequest(revoked.proxy.port, "CONNECT a.example.com:443 HTTP/1.1\r\nHost: a.example.com:443\r\n\r\n")).body).toContain("conversation approval is unavailable")
})

test("#1994 连接器尝试的「允许一次」租约:隧道归在租约下,撤销租约即切断隧道;同一连接器的另一次尝试重新询问", async () => {
  const target = await withTarget()
  const activity = createNetworkEgressActivity()
  let snapshotReady: (() => void) | undefined
  const post = (message: NetworkOutbound) => { if (message.type === "codepuppy.network.activity.reply") snapshotReady?.() }
  activity.attach(1, post, { session: async () => ({}), shell: async () => true })
  await new Promise<void>((resolve) => {
    snapshotReady = resolve
    activity.receive({ type: "codepuppy.network.snapshot", id: 1, generation: 1, seq: 1, activities: [{ kind: "tool", invocationID: "tool", ref: { generation: 1, sessionID: "ses_a", directory: "/project", messageID: "msg_a", callID: "call" }, tool: "shell" }] }, post)
  })
  const service = createNetworkEgressApproval({ available: true, activity, store: { read: () => ({ ok: true, absent: true, sites: [] }), write: () => {} }, log: () => {}, attemptLive: () => true })
  const attempts: Record<string, { directory: string; server: string; attempt: string }> = {
    "Bearer a": { directory: "/project", server: "github", attempt: "att_a" },
    "Bearer b": { directory: "/project", server: "github", attempt: "att_b" },
  }
  const { proxy } = await startProxy({
    authorize: service.authorized,
    requestGrant: service.request,
    attributionHeader: (header) => typeof header === "string" && header in attempts,
    attemptOf: (header) => (typeof header === "string" ? attempts[header] : undefined),
    leaseFor: service.leaseFor,
    onLeaseRevoked: service.onLeaseRevoked,
    dial: testEgressDial((_host, port) => net.connect(port, "127.0.0.1")),
  })
  const viewer = { kind: "session" as const, session: { generation: 1, sessionID: "ses_a", directory: "/project" }, tree: [{ generation: 1, sessionID: "ses_a", directory: "/project" }] }
  const nextCard = () => new Promise<EgressApproval>((resolve) => {
    const stop = service.api.subscribe(() => {
      void service.api.listApprovals({ viewer }).then((result) => {
        const card = result.ok ? result.value.find((item) => item.state === "pending") : undefined
        if (card) { stop(); resolve(card) }
      })
    })
  })
  const authority = `api.example.com:${target.port}`
  const connect = (bearer: string) => new Promise<{ status: number; socket: net.Socket }>((resolve, reject) => {
    const socket = net.connect(proxy.port, "127.0.0.1", () => socket.write(`CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\nProxy-Authorization: ${bearer}\r\n\r\n`))
    socket.once("data", (chunk: Buffer) => resolve({ status: Number(chunk.toString().split(" ")[1] ?? 0), socket }))
    socket.once("error", reject)
  })
  try {
    const card = nextCard()
    const connecting = connect("Bearer a")
    const pending = await card
    expect(pending.operation).toMatchObject({ kind: "connector", server: "github", attemptOrInstance: "att_a" })
    await service.api.decide({ requestID: pending.requestID, decision: "allow_once" })
    const opened = await connecting
    expect(opened.status).toBe(200)
    const closed = new Promise<void>((resolve) => opened.socket.once("close", () => resolve()))
    // Another attempt of the same connector is not covered by attempt A's lease: it is asked again.
    const second = nextCard()
    const otherAttempt = connect("Bearer b")
    expect((await second).operation).toMatchObject({ attemptOrInstance: "att_b" })
    const settings = await service.api.settings()
    if (!settings.ok || !settings.value.available) throw new Error("unavailable")
    expect(await service.api.revoke({ leaseId: settings.value.leases[0]!.leaseId })).toMatchObject({ ok: true })
    await closed
    otherAttempt.catch(() => {})
  } finally { service.close() }
})

test("#1994 拨号途中撤销租约:不回 200,已拨通的上游当场关掉", async () => {
  const target = await withTarget()
  let leaseActive = true
  let revokeListener: ((leaseId: string) => void) | undefined
  let releaseDial!: () => void
  const dialGate = new Promise<void>((resolve) => { releaseDial = resolve })
  let dialStarted!: () => void
  const dialing = new Promise<void>((resolve) => { dialStarted = resolve })
  let upstream: net.Socket | undefined
  const { proxy, logs } = await startProxy({
    authorize: () => false,
    requestGrant: async () => { throw new Error("a leased destination is not asked again") },
    leaseFor: () => (leaseActive ? "lease_a" : undefined),
    onLeaseRevoked: (listener) => { revokeListener = listener; return () => { revokeListener = undefined } },
    // Ignores the abort signal on purpose: the proxy must still refuse once the socket comes back.
    dial: async (_parsed, routes) => {
      dialStarted()
      await dialGate
      upstream = net.connect(target.port, "127.0.0.1")
      await new Promise<void>((resolve) => upstream!.once("connect", () => resolve()))
      return { socket: upstream, route: routes[0]! }
    },
  })
  const response = rawRequest(proxy.port, `CONNECT api.example.com:${target.port} HTTP/1.1\r\nHost: api.example.com:${target.port}\r\n\r\n`)
  await dialing
  leaseActive = false
  revokeListener?.("lease_a")
  releaseDial()
  const result = await response
  expect(result.status).toBe(403)
  expect(logs.some((record) => record.event === "egress.connect" && record.verdict === "allow")).toBe(false)
  await new Promise<void>((resolve) => (upstream!.destroyed ? resolve() : upstream!.once("close", () => resolve())))
  expect(upstream!.destroyed).toBe(true)
})

// Use real HTTP streams; protocol framing is covered by the MCP runtime's SDK transport case.
test("plugin loopback HTTP requires its endpoint capability and revocation closes the stream", async () => {
  const { publishPluginMcpProxies, pluginMcpFetch } = await import("@opencode/util/codepuppy-plugin-mcp")
  const received: Array<{ method: string; authorization: string | null }> = []
  let cancelled!: () => void
  const cancellation = new Promise<void>(resolve => { cancelled = resolve })
  const target = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch: request => {
    received.push({ method: request.method, authorization: request.headers.get("proxy-authorization") })
    if (request.method === "GET") return new Response(new ReadableStream({ start(controller) { controller.enqueue(new TextEncoder().encode("data: connected\n\n")) }, cancel() { cancelled() } }), { headers: { "Content-Type": "text/event-stream" } })
    return new Response("accepted")
  } })
  cleanups.push(async () => { publishPluginMcpProxies({}); await target.stop(true) })
  const { proxy, logs } = await startProxy()
  const url = "http://localhost:" + target.port + "/mcp"
  const binding = proxy.bindPluginMcp({ packageId: "claude:rill", entryId: "mcp:rill-developer", generation: "gen-000001-abcdef", definitionDigest: "sha256:" + "a".repeat(64), serverUrl: url })
  publishPluginMcpProxies({ rill: [binding] })
  const send = pluginMcpFetch("rill", url, fetch)
  expect((await fetch(url, { proxy: { url: binding.proxyUrl, respectNoProxy: false }, method: "POST" })).status).toBe(405)
  expect(received).toEqual([])
  const wrong = await fetch(url.replace("/mcp", "/other"), { proxy: { url: binding.proxyUrl, headers: { "Proxy-Authorization": binding.proxyAuthorization }, respectNoProxy: false }, method: "POST" })
  expect(wrong.status).toBe(405)
  expect(received).toEqual([])
  expect(await (await send(url, { method: "POST", body: "request" })).text()).toBe("accepted")
  const response = await send(url + "?codemode=false")
  const reader = response.body!.getReader()
  expect(new TextDecoder().decode((await reader.read()).value)).toBe("data: connected\n\n")
  expect(received).toEqual([{ method: "POST", authorization: null }, { method: "GET", authorization: null }])
  proxy.revokePluginMcp(binding)
  await expect(reader.read()).rejects.toThrow()
  await cancellation
  publishPluginMcpProxies({})
  await expect(send(url)).rejects.toThrow("revoked")
  expect(JSON.stringify(logs)).not.toContain(binding.proxyAuthorization)
})

test("plugin CONNECT capabilities never authorize a different target or ordinary CONNECT", async () => {
  const target = await startTarget()
  cleanups.push(target.close)
  const { proxy } = await startProxy()
  const authority = "127.0.0.1:" + target.port
  const binding = proxy.bindPluginMcp({ packageId: "claude:rill", entryId: "mcp:rill-developer", generation: "gen-000001-abcdef", definitionDigest: "sha256:" + "b".repeat(64), serverUrl: "https://" + authority + "/mcp" })
  expect((await rawRequest(proxy.port, `CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`)).status).toBe(403)
  expect((await rawRequest(proxy.port, `CONNECT 127.0.0.1:1 HTTP/1.1\r\nHost: 127.0.0.1:1\r\nProxy-Authorization: ${binding.proxyAuthorization}\r\n\r\n`)).status).toBe(403)
  expect(target.connections).toBe(0)
  expect((await rawRequest(proxy.port, `CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\nProxy-Authorization: ${binding.proxyAuthorization}\r\n\r\n`)).status).toBe(200)
  expect(target.connections).toBe(1)
  proxy.revokePluginMcp(binding)
  expect((await rawRequest(proxy.port, `CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\nProxy-Authorization: ${binding.proxyAuthorization}\r\n\r\n`)).status).toBe(403)
})

// Real private proxy + production MCP SDK client; the allocated endpoint has no listener.
test("plugin loopback refused upstream is a named TCP failure with local service copy", async () => {
  const { publishPluginMcpProxies, pluginMcpFetch } = await import("@opencode/util/codepuppy-plugin-mcp")
  const { McpClient } = await import("../../../core/src/mcp/client")
  const { McpTarget } = await import("../../../core/src/mcp/target")
  const { namedStartFailure } = await import("../../../core/src/mcp/codepuppy-startup")
  const { hostEnvironmentLayer } = await import("../../../core/test/fixture/environment")
  const { Effect, Result } = await import("effect")
  const { FetchHttpClient } = await import("effect/http")
  const { withFailureCode } = await import("@opencode/schema/codepuppy-net-failure")
  const { mcpFailureReason } = await import("../renderer/extensions/ext-presentation")
  const unused = await startTarget()
  const url = `http://127.0.0.1:${unused.port}/mcp`
  await unused.close()
  const { proxy } = await startProxy()
  const binding = proxy.bindPluginMcp({ packageId: "claude:rill", entryId: "mcp:rill-developer", generation: "gen-000001-abcdef", definitionDigest: ("sha256:" + "d".repeat(64)) as `sha256:${string}`, serverUrl: url })
  publishPluginMcpProxies({ rill: [binding] })
  cleanups.push(async () => { publishPluginMcpProxies({}) })
  const error = await Effect.runPromise(McpClient.connect({ server: "rill", target: Result.getOrThrow(McpTarget.parse("rill", { type: "remote", url, oauth: false, codemode: false })), directory: import.meta.dir }).pipe(
    Effect.provide(hostEnvironmentLayer),
    Effect.provideService(FetchHttpClient.Fetch, pluginMcpFetch("rill", url, fetch)),
    Effect.scoped,
    Effect.flip,
  ))
  if (!(error instanceof McpClient.ConnectError)) throw error
  // The cause travels beside upstream's error (codepuppy-startup.ts); the failed status the desktop reads back is built from it.
  const code = namedStartFailure(error)?.code
  expect(code).toBe("tcp")
  expect(mcpFailureReason(code, withFailureCode(code!, error.message))).toBe("本机地址上没有服务在运行")
  expect(mcpFailureReason("http", "HTTP 502")).not.toBe("本机地址上没有服务在运行")
})

test("系统路由等待后复核撤销；拨号期限覆盖查询，迟到结果不再建连", async () => {
  let authorized = true
  let release!: (routes: [{ kind: "direct" }]) => void
  let queried!: () => void
  const query = new Promise<void>((resolve) => { queried = resolve })
  let dialed = 0
  const f = await startProxy({ authorize: () => authorized, resolveEgressRoutes: () => { queried(); return new Promise((resolve) => { release = resolve }) }, dial: testEgressDial(() => { dialed++; throw new Error("must not dial") }) })
  const pending = rawRequest(f.proxy.port, "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
  await query; authorized = false; release([{ kind: "direct" }])
  expect((await pending).status).toBe(403)
  expect(dialed).toBe(0)
  let late!: (routes: [{ kind: "direct" }]) => void
  const timed = await startProxy({ authorize: () => true, dialTimeoutMs: 30, resolveEgressRoutes: () => new Promise((resolve) => { late = resolve }), dial: testEgressDial(() => { dialed++; throw new Error("late dial") }) })
  expect((await rawRequest(timed.proxy.port, "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")).status).toBe(504)
  late([{ kind: "direct" }]); await tick()
  expect(dialed).toBe(0)
})

test("系统代理指回策略端口时不递归，也不擅自追加直连", async () => {
  for (const host of ["127.1", "::1", "0:0:0:0:0:0:0:1", "::ffff:127.0.0.1"]) {
    let handle: EgressProxyHandle
    let dialed = 0
    const f = await startProxy({ authorize: () => true, resolveEgressRoutes: async () => [{ kind: "http", host, port: handle.port }], dial: testEgressDial(() => { dialed++; throw new Error("loop") }) })
    handle = f.proxy
    const response = await rawRequest(handle.port, "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
    expect(response.status).toBe(502); expect(response.body, host).toContain("EPROXYLOOP"); expect(dialed).toBe(0)
  }
})

test("路由查询中全 allow 变为混合档时回到真实对话卡片，决定后同一 CONNECT 成功", async () => {
  const target = await withTarget()
  const activity = createNetworkEgressActivity()
  let ack!: () => void
  const post = (message: NetworkOutbound) => { if (message.type === "codepuppy.network.activity.reply") ack() }
  activity.attach(1, post, { session: async () => ({}), shell: async () => true })
  const session = { generation: 1, sessionID: "ses_a", directory: "/project" }
  await new Promise<void>((resolve) => {
    ack = resolve
    activity.receive({ type: "codepuppy.network.snapshot", id: 1, generation: 1, seq: 1, activities: [{ kind: "tool", invocationID: "tool", ref: { ...session, messageID: "msg_a", callID: "call" }, tool: "shell" }] }, post)
  })
  const service = createNetworkEgressApproval({ available: true, activity, store: { read: () => ({ ok: true, absent: true, sites: [] }), write: () => {} }, log: () => {} })
  cleanups.push(async () => service.close())
  configureEgressGrantApproval(service)
  await service.api.setTier({ session, tier: "allow" })
  const card = new Promise<EgressApproval>((resolve) => service.api.subscribe(() => {
    void service.api.listApprovals({ viewer: { kind: "session", session, tree: [session] } }).then((result) => { if (result.ok && result.value[0]?.state === "pending") resolve(result.value[0]) })
  }))
  const f = await startProxy({ authorize: service.authorized, requestGrant: service.request, resolveEgressRoutes: async () => {
    await service.api.setTier({ session, tier: "ask" })
    return [{ kind: "direct" }]
  }, dial: testEgressDial((_host, port) => net.connect(port, "127.0.0.1")) })
  const response = rawRequest(f.proxy.port, `CONNECT a.example.com:${target.port} HTTP/1.1\r\nHost: a.example.com:${target.port}\r\n\r\n`)
  const first = await Promise.race([card, response])
  expect(first).toHaveProperty("requestID")
  if (!("requestID" in first)) return
  await service.api.decide({ requestID: first.requestID, decision: "allow_once" })
  expect((await response).status).toBe(200)
  expect(f.logs.filter((record) => record.event === "egress.grant")).toMatchObject([{ decision: "granted" }])
  expect(f.logs.filter((record) => record.event === "egress.policy-pass")).toEqual([])
})

test("档位重查迟于拨号到期时只记一次 504，不补写 403 或虚假用户批准", async () => {
  const activity = createNetworkEgressActivity()
  const service = createNetworkEgressApproval({ available: true, activity, store: { read: () => ({ ok: true, absent: true, sites: [] }), write: () => {} }, log: () => {} })
  cleanups.push(async () => service.close())
  configureEgressGrantApproval(service)
  const basis = { sessions: [{ session: { generation: 1, sessionID: "ses_a", directory: "/project" }, tier: "allow" as const }], tierRevision: 1 }
  let release!: () => void
  const blocked = new Promise<void>((resolve) => { release = resolve })
  const pass = spyOn(service, "pass").mockResolvedValueOnce(basis).mockImplementationOnce(async () => { await blocked; return undefined })
  const f = await startProxy({ authorize: () => false, dialTimeoutMs: 30 })
  try {
    expect((await rawRequest(f.proxy.port, "CONNECT a.example.com:443 HTTP/1.1\r\nHost: a.example.com:443\r\n\r\n")).status).toBe(504)
    release(); await tick()
    expect(f.logs.filter((record) => record.event === "egress.connect").map((record) => record.status)).toEqual([504])
    expect(f.logs.filter((record) => record.event === "egress.grant")).toEqual([])
  } finally { release(); pass.mockRestore() }
})

test("系统代理名称 lookup 指回策略监听端口时拒绝循环", async () => {
  const actual = await dns.lookup("localhost", { all: true })
  expect(actual.some((entry) => entry.address === "127.0.0.1")).toBe(true)
  const lookup = spyOn(dns, "lookup").mockResolvedValue(actual.filter((entry) => entry.address === "127.0.0.1"))
  let handle: EgressProxyHandle
  let dialed = 0
  try {
    const f = await startProxy({ authorize: () => true, resolveEgressRoutes: async () => [{ kind: "http", host: "local-proxy.egress.test", port: handle.port }], dial: testEgressDial(() => { dialed++; throw Object.assign(new Error("loop escaped"), { code: "ECONNREFUSED" }) }) })
    handle = f.proxy
    const response = await rawRequest(handle.port, "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
    expect(response.status).toBe(502)
    expect(response.body).toContain("EPROXYLOOP")
    expect(dialed).toBe(0)
    expect(lookup).toHaveBeenCalledWith("local-proxy.egress.test", { all: true })
  } finally { lookup.mockRestore() }
})

// Integration layer, #1760 R5: the real proxy hands each decided CONNECT's Proxy-Authorization to the attribution registry, which
// names only the attempt that began with that mark; the header never reaches the structured log. No upstream is dialed.
test("a marked CONNECT's decision is attributed to its attempt only, and the mark never appears in the proxy log", async () => {
  const { beginConnectorEgressAttempt, endConnectorEgressAttempt, attributeConnectorEgress, isConnectorAttributionHeader } = await import("./connector-egress-attribution")
  const evidence: unknown[] = []
  const identity = { directory: "/w", server: "git", attempt: "a1" }
  let decision: "user-denied" | "not-asked" = "user-denied"
  const { proxy, logs } = await startProxy({ dial: testEgressDial(() => new net.Socket()), requestGrant: async () => decision, attribute: attributeConnectorEgress, attributionHeader: isConnectorAttributionHeader })
  const begun = beginConnectorEgressAttempt({ identity, proxyPort: proxy.port, report: (value) => void evidence.push(value) })
  const mark = new URL(begun.proxyEnvironment.HTTPS_PROXY).username
  expect(new URL(begun.proxyEnvironment.HTTPS_PROXY).port).toBe(String(proxy.port))
  const marked = (header: string) => rawRequest(proxy.port, `CONNECT registry.example:443 HTTP/1.1\r\nHost: registry.example:443\r\nProxy-Authorization: ${header}\r\n\r\n`)
  expect((await marked(`Basic ${Buffer.from(`${mark}:attempt`).toString("base64")}`)).status).toBe(403)
  expect(evidence).toEqual([{ identity, host: "registry.example", port: 443, outcome: "refused" }])
  decision = "not-asked"
  await marked(`Basic ${Buffer.from(`${mark}:attempt`).toString("base64")}`)
  await marked(`Basic ${Buffer.from("someone-else:attempt").toString("base64")}`)
  await rawRequest(proxy.port, "CONNECT registry.example:443 HTTP/1.1\r\nHost: registry.example:443\r\n\r\n")
  expect(evidence).toHaveLength(2)
  expect(evidence[1]).toMatchObject({ outcome: "not-asked" })
  endConnectorEgressAttempt(identity)
  // An ended mark is still not a plugin MCP capability: the ordinary policy decides it exactly like an unmarked CONNECT.
  const unmarked = await rawRequest(proxy.port, "CONNECT registry.example:443 HTTP/1.1\r\nHost: registry.example:443\r\n\r\n")
  expect((await marked(`Basic ${Buffer.from(`${mark}:attempt`).toString("base64")}`)).status).toBe(unmarked.status)
  expect(evidence).toHaveLength(2)
  // A header of any other shape is no attribution mark: the plugin MCP capability rule refuses it before policy.
  expect((await marked("Bearer " + "0".repeat(64))).status).toBe(403)
  expect(evidence).toHaveLength(2)
  expect(JSON.stringify(logs)).not.toContain(mark)
})
