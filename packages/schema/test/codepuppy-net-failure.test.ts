// `#1572` AC3 + AC6 —— 分类映射表(方案 docs/design/req236-network-diagnosis.md §2.2 N1)逐行、两列(经出网代理 / 其它路径)。
//
// 错误形状的来源(不是手写别人的文法):
//  · `Proxy response (NNN) !== 200 when HTTP Tunneling` 与它外面那两层(`TypeError: fetch failed` ← `Error: Request was
//    cancelled.`)逐字取自打包版实测 docs/verification/2026-09-10-req159-1334-packaged-network-fence/results/choke.json:1013
//    与 docs/architecture/2026-09-23-webfetch-egress-decision-chain.md:153(`AbortError UND_ERR_ABORTED`);
//  · `Connect Timeout Error (attempted address: …, timeout: 10000ms)` 逐字取自 owner 本机 opencode.log(方案 §1.5(d));
//  · ENOTFOUND / ECONNREFUSED 由本文件当场在本机制造(真 dns.lookup / 真 net.connect),不抄字面量;
//  · Effect HTTP 的包法用装着的 effect 版本真构造 HttpClientError(原错误挂在 `cause` 与 `reason.cause`)。
// 真运行时(Electron 内嵌 Node + 真出网代理 + 真 webfetch)的端到端形状由
// packages/ui-mac/src/main/net-failure-real-stack.test.ts 钉住;本文件钉映射表本身。

import { describe, expect, test } from "bun:test"
import { lookup } from "node:dns/promises"
import { connect, createServer, type AddressInfo } from "node:net"
import { HttpClientError, HttpClientRequest, HttpClientResponse } from "effect/http"
import {
  classifyNetFailure,
  EGRESS_DIAL_FAILURE_STATUS,
  engineNetFailurePath,
  isCodepuppyFailureCode,
  isNetFailureLayer,
  parseFailureCode,
  withFailureCode,
  type NetFailurePath,
} from "../src/codepuppy-net-failure.js"

const PROXY: NetFailurePath = { via: "egress-proxy", proxyOrigin: "http://127.0.0.1:61234" }
const OTHER: NetFailurePath = { via: "other" }

/** 打包版实测的三层包法:`TypeError: fetch failed` ← `Error: Request was cancelled.` ← undici 的 AbortError。 */
function proxyTunnelFailure(status: number) {
  const inner = Object.assign(new Error(`Proxy response (${status}) !== 200 when HTTP Tunneling`), {
    name: "AbortError",
    code: "UND_ERR_ABORTED",
  })
  return new TypeError("fetch failed", { cause: new Error("Request was cancelled.", { cause: inner }) })
}

function connectTimeout(attempted: string) {
  const inner = Object.assign(new Error(`Connect Timeout Error (attempted address: ${attempted}, timeout: 10000ms)`), {
    name: "ConnectTimeoutError",
    code: "UND_ERR_CONNECT_TIMEOUT",
  })
  return new TypeError("fetch failed", { cause: inner })
}

/** Effect FetchHttpClient 的包法(装着的 effect 版本):message 只剩 `Transport error (GET <url>)`,原错误在 cause。 */
function effectTransport(cause: unknown, url = "https://example.test/path?token=SECRET-NEEDLE-7f3a") {
  return new HttpClientError.HttpClientError({
    reason: new HttpClientError.TransportError({ request: HttpClientRequest.get(url), cause }),
  })
}

async function realDnsFailure(): Promise<unknown> {
  return lookup("ac1572-nx.invalid").then(
    () => {
      throw new Error("ac1572-nx.invalid resolved — the DNS fixture is not a failure on this machine (本次测量作废)")
    },
    (error: unknown) => error,
  )
}

async function realRefused(): Promise<unknown> {
  const server = createServer()
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
  const port = (server.address() as AddressInfo).port
  await new Promise<void>((resolve) => server.close(() => resolve()))
  return new Promise((resolve) => connect(port, "127.0.0.1").once("error", resolve))
}

describe("AC3 映射表:经出网代理 / 其它路径两列", () => {
  test("Proxy response (403) ⇒ 经出网代理 policy;别处的代理回 403 不归因", () => {
    expect(classifyNetFailure(proxyTunnelFailure(403), PROXY)).toEqual({ layer: "policy", code: "403" })
    expect(classifyNetFailure(proxyTunnelFailure(403), OTHER)).toBeUndefined()
  })

  test("Proxy response (503) 与 ENOTFOUND / EAI_AGAIN / EAI_NONAME ⇒ dns(两列相同)", async () => {
    const dns = await realDnsFailure()
    const code = (dns as { code?: string }).code
    expect(code === "ENOTFOUND" || code === "EAI_AGAIN" || code === "EAI_NONAME").toBe(true)
    for (const path of [PROXY, OTHER]) {
      expect(classifyNetFailure(proxyTunnelFailure(EGRESS_DIAL_FAILURE_STATUS.dns), path)).toEqual({
        layer: "dns",
        code: "503",
      })
      expect(classifyNetFailure(new TypeError("fetch failed", { cause: dns }), path)).toEqual({
        layer: "dns",
        code: code!,
      })
      for (const literal of ["EAI_AGAIN", "EAI_NONAME"])
        expect(classifyNetFailure(Object.assign(new Error("getaddrinfo"), { code: literal }), path)).toEqual({
          layer: "dns",
          code: literal,
        })
    }
  })

  test("Proxy response (502) / (504) 与 ECONNREFUSED / EHOSTUNREACH / ENETUNREACH ⇒ tcp(两列相同)", async () => {
    const refused = await realRefused()
    expect((refused as { code?: string }).code).toBe("ECONNREFUSED")
    for (const path of [PROXY, OTHER]) {
      expect(classifyNetFailure(proxyTunnelFailure(EGRESS_DIAL_FAILURE_STATUS.tcp), path)).toEqual({
        layer: "tcp",
        code: "502",
      })
      expect(classifyNetFailure(proxyTunnelFailure(EGRESS_DIAL_FAILURE_STATUS.timeout), path)).toEqual({
        layer: "tcp",
        code: "504",
      })
      expect(classifyNetFailure(refused, path)).toEqual({ layer: "tcp", code: "ECONNREFUSED" })
      for (const literal of ["EHOSTUNREACH", "ENETUNREACH"])
        expect(classifyNetFailure(Object.assign(new Error("connect"), { code: literal }), path)).toEqual({
          layer: "tcp",
          code: literal,
        })
    }
  })

  test("UND_ERR_CONNECT_TIMEOUT:经出网代理且尝试地址是目标 ⇒ tls-silent;其它路径 ⇒ connect-timeout", () => {
    const target = connectTimeout("alpha-cloud.tidelabs.click:443")
    expect(classifyNetFailure(target, PROXY)).toEqual({ layer: "tls-silent", code: "UND_ERR_CONNECT_TIMEOUT" })
    expect(classifyNetFailure(target, OTHER)).toEqual({ layer: "connect-timeout", code: "UND_ERR_CONNECT_TIMEOUT" })
  })

  test("UND_ERR_CONNECT_TIMEOUT:尝试地址是代理本身 ⇒ connect-timeout;读不出尝试地址也不声称握手(I6)", () => {
    expect(classifyNetFailure(connectTimeout("127.0.0.1:61234"), PROXY)).toEqual({
      layer: "connect-timeout",
      code: "UND_ERR_CONNECT_TIMEOUT",
    })
    const bare = Object.assign(new Error("Connect Timeout Error"), { code: "UND_ERR_CONNECT_TIMEOUT" })
    expect(classifyNetFailure(bare, PROXY)).toEqual({ layer: "connect-timeout", code: "UND_ERR_CONNECT_TIMEOUT" })
  })

  test("ECONNRESET 且握手前断开、ERR_SSL_* ⇒ tls-failed;别的 ECONNRESET 不归因", () => {
    const reset = Object.assign(
      new Error("Client network socket disconnected before secure TLS connection was established"),
      { code: "ECONNRESET" },
    )
    const ssl = Object.assign(new Error("ssl3_get_record:wrong version number"), {
      code: "ERR_SSL_WRONG_VERSION_NUMBER",
    })
    for (const path of [PROXY, OTHER]) {
      expect(classifyNetFailure(reset, path)).toEqual({ layer: "tls-failed", code: "ECONNRESET" })
      expect(classifyNetFailure(ssl, path)).toEqual({ layer: "tls-failed", code: "ERR_SSL_WRONG_VERSION_NUMBER" })
      expect(
        classifyNetFailure(Object.assign(new Error("read ECONNRESET"), { code: "ECONNRESET" }), path),
      ).toBeUndefined()
    }
  })

  test("CERT_* / ERR_TLS_CERT_ALTNAME_INVALID / UNABLE_TO_VERIFY_LEAF_SIGNATURE / *SELF_SIGNED* ⇒ tls-cert", () => {
    for (const code of [
      "CERT_HAS_EXPIRED",
      "ERR_TLS_CERT_ALTNAME_INVALID",
      "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
      "DEPTH_ZERO_SELF_SIGNED_CERT",
      "SELF_SIGNED_CERT_IN_CHAIN",
    ])
      for (const path of [PROXY, OTHER])
        expect(
          classifyNetFailure(new TypeError("fetch failed", { cause: Object.assign(new Error(code), { code }) }), path),
        ).toEqual({ layer: "tls-cert", code })
  })

  test("有 HTTP 状态的应答 ⇒ http(Effect StatusCode 的 response.status、APICallError 的 statusCode、MCP SDK 的数字 code)", () => {
    for (const path of [PROXY, OTHER]) {
      expect(classifyNetFailure({ name: "AI_APICallError", message: "Bad Request", statusCode: 400 }, path)).toEqual({
        layer: "http",
        code: "400",
      })
      expect(
        classifyNetFailure(
          Object.assign(new Error("Streamable HTTP error: Error POSTing to endpoint (HTTP 404)"), { code: 404 }),
          path,
        ),
      ).toEqual({ layer: "http", code: "404" })
      // Effect HTTP 的 StatusCodeError(装着的 effect 真构造,状态从 response 读)。
      const request = HttpClientRequest.get("https://example.test/")
      const statusError = new HttpClientError.HttpClientError({
        reason: new HttpClientError.StatusCodeError({
          request,
          response: HttpClientResponse.fromWeb(request, new Response(null, { status: 503 })),
        }),
      })
      expect(classifyNetFailure(statusError, path)).toEqual({ layer: "http", code: "503" })
      // JSON-RPC 的负数错误码不是 HTTP 状态
      expect(
        classifyNetFailure(Object.assign(new Error("MCP error -32001: Request timed out"), { code: -32001 }), path),
      ).toBeUndefined()
    }
  })

  test("整体预算耗尽 ⇒ timeout:AbortSignal.timeout 的 TimeoutError、MCP 的 Operation timed out after Nms", async () => {
    const aborted = await fetch("http://127.0.0.1:9/", { signal: AbortSignal.timeout(0) }).then(
      () => undefined,
      (error: unknown) => error,
    )
    expect((aborted as { name?: string }).name).toBe("TimeoutError")
    for (const path of [PROXY, OTHER]) {
      expect(classifyNetFailure(aborted, path)).toEqual({ layer: "timeout", code: "TimeoutError" })
      expect(classifyNetFailure(new Error("Operation timed out after 30000ms"), path)).toEqual({
        layer: "timeout",
        code: "timeout",
      })
    }
  })

  // 形状取自 OpenCode 2.6.7 实跑(packages/ai/src/route/executor.ts `timeoutError`、executor-service.ts `httpError`):头部计时器
  // 不带 cause;分块计时器带 `BodyTimeoutError`(name / _tag 都是 TimeoutError)与 http 上下文;任务的 poll 截止不是联网失败。
  test("OpenCode 2 模型请求自己的计时器 ⇒ timeout;带别的 cause 时由 cause 决定;poll 不归因", () => {
    const header = { _tag: "Timeout", name: "AI.Error.Timeout", message: "Timed out waiting for response headers", operation: "request", scope: "headers", timeoutMs: 100 }
    const body = Object.assign(new Error("Timed out waiting for response data"), { name: "TimeoutError", _tag: "TimeoutError", scope: "chunk", timeoutMs: 100 })
    const chunk = { ...header, message: "Timed out waiting for response data", operation: "read", scope: "chunk", http: { status: 200 }, cause: body }
    for (const path of [PROXY, OTHER]) {
      expect(classifyNetFailure(header, path)).toEqual({ layer: "timeout", code: "Timeout" })
      expect(classifyNetFailure(chunk, path)).toEqual({ layer: "timeout", code: "TimeoutError" })
      expect(classifyNetFailure({ ...header, cause: new Error("boom") }, path)).toBeUndefined()
      expect(classifyNetFailure({ ...header, message: "Generation g did not finish within 1s", operation: undefined, scope: "poll" }, path)).toBeUndefined()
    }
  })

  test("认不出 ⇒ undefined(I4)", () => {
    for (const value of [
      new Error("boom"),
      new TypeError("fetch failed"),
      new Error("Request was cancelled."),
      "fetch failed",
      undefined,
      null,
      42,
      { code: "EPIPE" },
    ])
      for (const path of [PROXY, OTHER]) expect(classifyNetFailure(value, path)).toBeUndefined()
  })

  test("Effect HTTP 包法:原错误挂在 cause / reason.cause,分类照样认得出;5 层之外不再走", () => {
    expect(classifyNetFailure(effectTransport(proxyTunnelFailure(503)), PROXY)).toEqual({ layer: "dns", code: "503" })
    expect(classifyNetFailure(effectTransport(connectTimeout("example.test:443")), PROXY)).toEqual({
      layer: "tls-silent",
      code: "UND_ERR_CONNECT_TIMEOUT",
    })
    const deep = [1, 2, 3, 4, 5].reduce<unknown>(
      (cause) => new Error("wrap", { cause }),
      Object.assign(new Error("x"), { code: "ENOTFOUND" }),
    )
    expect(classifyNetFailure(deep, PROXY)).toBeUndefined()
    const cycle: { message: string; cause?: unknown } = { message: "loop" }
    cycle.cause = cycle
    expect(classifyNetFailure(cycle, PROXY)).toBeUndefined()
  })
})

describe("AC6 分类不泄密:输出只有层名与错误码", () => {
  test("URL 查询、authorization、令牌都不进输出(以一根必在的针自证扫描有效)", () => {
    const secret = "SECRET-NEEDLE-7f3a"
    const inputs = [
      effectTransport(proxyTunnelFailure(403), `https://example.test/?token=${secret}`),
      effectTransport(connectTimeout("example.test:443"), `https://example.test/?q=${secret}`),
      Object.assign(new Error(`authorization: Bearer ${secret}`), { code: "ENOTFOUND" }),
      { message: `Bad Request ${secret}`, statusCode: 401, responseBody: `{"token":"${secret}"}` },
    ]
    // 针必在:输入本身的文本里带着它,否则「输出里没有」什么都证明不了。
    const haystack = inputs
      .map((input) => `${(input as { message?: string }).message} ${JSON.stringify(input)}`)
      .join(" ")
    expect(haystack).toContain(secret)
    for (const input of inputs) {
      const out = classifyNetFailure(input, PROXY)
      expect(out).toBeDefined()
      expect(Object.keys(out!).sort()).toEqual(["code", "layer"])
      const text = JSON.stringify(out)
      expect(text).not.toContain(secret)
      expect(text.toLowerCase()).not.toContain("authorization")
      expect(text).not.toContain("?")
    }
  })
})

describe("engineNetFailurePath:引擎请求走不走本机出网代理", () => {
  // 形状同 ui-mac sidecar-env.ts 的 sidecarEgressProxyEnv:代理变量 + NO_PROXY + 决定者写下的标记。
  const env = {
    HTTPS_PROXY: "http://127.0.0.1:61234",
    HTTP_PROXY: "http://127.0.0.1:61234",
    NO_PROXY: "127.0.0.1,localhost,::1",
  }
  // `#1698`:决定者给出的出网代理来自启动文档的 network.egressProxy,由调用方传入
  const egress = "http://127.0.0.1:61234"

  test("代理变量在场、目标不在 NO_PROXY ⇒ egress-proxy,proxyOrigin 取自代理变量", () => {
    expect(engineNetFailurePath("https://mcp.exa.ai/mcp", env, egress)).toEqual({
      via: "egress-proxy",
      proxyOrigin: "http://127.0.0.1:61234",
    })
    expect(engineNetFailurePath(new URL("http://example.test/"), env, egress)).toEqual({
      via: "egress-proxy",
      proxyOrigin: "http://127.0.0.1:61234",
    })
  })

  test("NO_PROXY 里的名字(含 [::1])、没有代理变量、URL 不合法 ⇒ other", () => {
    for (const target of ["http://127.0.0.1:4096/x", "https://localhost/", "http://[::1]:8080/"])
      expect(engineNetFailurePath(target, env, egress)).toEqual({ via: "other" })
    expect(engineNetFailurePath("https://mcp.exa.ai/", {}, egress)).toEqual({ via: "other" })
    expect(engineNetFailurePath("not a url", env, egress)).toEqual({ via: "other" })
    expect(engineNetFailurePath(undefined, env, egress)).toEqual({ via: "other" })
  })

  // 非 darwin 不起出网代理,sidecar 的代理变量原样是用户自己的代理:不从代理变量反推,只认决定者给出的出网代理。
  test("有代理变量、没有出网代理(或它指向别处)⇒ other —— 用户自己的代理回 403 不是本机策略", () => {
    const user = { HTTPS_PROXY: "http://127.0.0.1:7897", HTTP_PROXY: "http://127.0.0.1:7897", NO_PROXY: "localhost" }
    expect(engineNetFailurePath("https://mcp.exa.ai/mcp", user)).toEqual({ via: "other" })
    expect(
      engineNetFailurePath("https://mcp.exa.ai/mcp", user, "http://127.0.0.1:61234"),
    ).toEqual({
      via: "other",
    })
    expect(
      classifyNetFailure(proxyTunnelFailure(403), engineNetFailurePath("https://mcp.exa.ai/mcp", user)),
    ).toBeUndefined()
  })
})

describe("isNetFailureLayer:读回来的层名只认九个", () => {
  test("九个层名认,别的字符串 / 非字符串 / 原型链上的名字一律不认", () => {
    for (const layer of [
      "policy",
      "dns",
      "tcp",
      "connect-timeout",
      "tls-silent",
      "tls-failed",
      "tls-cert",
      "http",
      "timeout",
    ])
      expect(isNetFailureLayer(layer)).toBe(true)
    for (const value of ["transport", "unattributed", "toString", "constructor", "", 1, null, undefined, {}])
      expect(isNetFailureLayer(value)).toBe(false)
  })
})

// #1666 Unit B:引擎写进 `error` / `message` 的登记码前缀,桌面适配层读回。
describe("具名失败码前缀:引擎写、适配层读", () => {
  const codes = [
    "policy",
    "dns",
    "tcp",
    "connect-timeout",
    "tls-silent",
    "tls-failed",
    "tls-cert",
    "http",
    "timeout",
    "workspace_missing",
    "workspace_not_git",
    "dependency_missing",
    "docker_missing",
    "docker_stopped",
    "download_failed",
    "spawn_failed",
    "handshake_timeout",
    "auth",
    "protocol",
    "transport",
  ] as const

  test("每个登记码都能往返,原文原样回来", () => {
    for (const code of codes) {
      const text = `spawn python3 ENOENT: ${code}`
      expect(parseFailureCode(withFailureCode(code, text))).toEqual({ code, text })
    }
  })

  test("上游原文、未登记的码、不合格式的前缀一律读不出", () => {
    for (const text of [
      "Invalid MCP server URL: not a url",
      "dns: getaddrinfo ENOTFOUND example.test",
      "[codepuppy:unattributed] x",
      "[codepuppy:toString] x",
      "[codepuppy:dns]x",
      " [codepuppy:dns] x",
      "[failure_code=route_usage_stopped] x",
      "",
    ])
      expect(parseFailureCode(text)).toBeUndefined()
    for (const value of ["toString", "unattributed", "invalid_url", "", 1, null]) expect(isCodepuppyFailureCode(value)).toBe(false)
  })

  // DESIGN-v033-plugins-preview-office §4.3 / R7:主机名进前缀的 `|host` 段。
  test("主机名或 IP 字面量随前缀往返", () => {
    for (const host of ["api.example.test", "localhost", "127.0.0.1", "[::1]", "[2001:db8::1]", "xn--fiqs8s.example"]) {
      const text = "connect ECONNREFUSED"
      const written = withFailureCode("tcp", text, host)
      expect(written).toBe(`[codepuppy:tcp|${host}] ${text}`)
      expect(parseFailureCode(written)).toEqual({ code: "tcp", host, text })
    }
  })

  test("主机段不合文法:整个前缀按无 host 写入与读回", () => {
    for (const host of ["bad host", "a]b", "-leading.example", "x".repeat(254), "a..b", "http://a.example", "a|b", ""]) {
      const written = withFailureCode("dns", "x", host)
      expect(written).toBe("[codepuppy:dns] x")
      expect(parseFailureCode(written)).toEqual({ code: "dns", text: "x" })
    }
    for (const prefix of ["[codepuppy:tcp|bad host] x", "[codepuppy:tcp|-x] x", "[codepuppy:tcp|] x"])
      expect(parseFailureCode(prefix)).toEqual({ code: "tcp", text: "x" })
    expect("host" in parseFailureCode("[codepuppy:tcp|bad host] x")!).toBe(false)
  })
})

// #1654 N11(a) 落库原文与 webfetch.ts 的 timeoutOrElse:普通 Error,不是 TimeoutError。
test("#1654 AC1 webfetch Request timed out is an overall timeout on either path", () => {
  for (const path of [PROXY, OTHER]) {
    expect(classifyNetFailure(new Error("Request timed out"), path)).toEqual({ layer: "timeout", code: "timeout" })
    expect(classifyNetFailure(new Error("Request timed out elsewhere"), path)).toBeUndefined()
  }
})


test("governed network prefixes keep their layer through a transport error cause", () => {
  const error = new Error("transport failed", { cause: new Error(withFailureCode("tcp", "private upstream unavailable")) })
  expect(classifyNetFailure(error, OTHER)).toEqual({ layer: "tcp", code: "tcp" })
})
