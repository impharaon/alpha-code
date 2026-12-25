import { afterEach, expect, spyOn, test } from "bun:test"
import { createServer, type Socket } from "node:net"
import http from "node:http"
import dns from "node:dns/promises"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { dialEgressUpstream, parseEgressRoutes, type UpstreamRoute } from "./network-egress-upstream"

const cleanups: Array<() => unknown> = []
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup() })

async function peer(receive: (socket: Socket) => void) {
  const sockets = new Set<Socket>()
  const server = createServer((socket) => { sockets.add(socket); socket.on("error", () => {}); socket.once("close", () => sockets.delete(socket)); receive(socket) })
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
  cleanups.push(() => new Promise<void>((resolve) => { sockets.forEach((socket) => socket.destroy()); server.close(() => resolve()) }))
  return (server.address() as { port: number }).port
}

async function httpPeer(status = 200) {
  const requests: string[] = []
  const sockets = new Set<Socket>()
  const server = http.createServer()
  server.on("connection", (socket) => { sockets.add(socket); socket.once("close", () => sockets.delete(socket)) })
  // Input is Node's actual parsed CONNECT from the production dialer, not a fabricated request fixture.
  server.on("connect", (request, socket) => { requests.push(request.url!); socket.write(`HTTP/1.1 ${status} Test\r\n\r\nready-tail`) })
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
  cleanups.push(() => new Promise<void>((resolve) => { sockets.forEach((socket) => socket.destroy()); server.close(() => resolve()) }))
  return { requests, route: { kind: "http", host: "127.0.0.1", port: (server.address() as { port: number }).port } as const }
}

function data(socket: Socket) {
  return new Promise<string>((resolve) => { socket.once("data", (chunk) => resolve(chunk.toString())); socket.resume() })
}

test("系统路由按 Chromium token 顺序解码，畸形配置不猜 DIRECT", () => {
  expect(parseEgressRoutes("PROXY p.test:80; HTTPS s.test:443; SOCKS p.test:1080; SOCKS4 p.test:1081; SOCKS5 [::1]:1082; DIRECT").map((route) => route.kind)).toEqual(["http", "https", "socks4", "socks4", "socks5", "direct"])
  for (const value of ["", "UNKNOWN p:80", "PROXY u:p@proxy:80", "DIRECT;", "HTTPS p:0", "SOCKS5 p:65536"]) expect(() => parseEgressRoutes(value)).toThrow("EPROXYCONFIG")
})

test("真实 HTTP 上游就绪、尾字节、路由后备与每条连接只记一次政策放行", async () => {
  const bad = await httpPeer(407)
  const good = await httpPeer()
  let passes = 0
  const tunnel = await dialEgressUpstream({ host: "198.18.0.1", port: 443 }, [bad.route, good.route], { kind: "allow-all", onPass: () => { passes++ } }, new AbortController().signal)
  cleanups.push(() => tunnel.socket.destroy())
  expect(await data(tunnel.socket)).toBe("ready-tail")
  expect(bad.requests).toEqual(["198.18.0.1:443"])
  expect(good.requests).toEqual(bad.requests)
  expect(passes).toBe(1)
  await expect(dialEgressUpstream({ host: "example.com", port: 443 }, [bad.route], { kind: "existing-authorization" }, new AbortController().signal)).rejects.toMatchObject({ code: "EPROXYAUTH" })
})

test("目标 lookup 的混合非公网答案拒绝且零上游拨号；通过的地址固定到实际 CONNECT", async () => {
  const actual = await dns.lookup("localhost", { all: true })
  expect(actual.length).toBeGreaterThan(0)
  const lookup = spyOn(dns, "lookup").mockResolvedValue([{ address: "8.8.8.8", family: 4 }, ...actual])
  cleanups.push(() => lookup.mockRestore())
  const upstream = await httpPeer()
  let passes = 0
  const policy = { kind: "allow-all" as const, onPass: () => { passes++ } }
  await expect(dialEgressUpstream({ host: "lookup.egress.test", port: 443 }, [upstream.route], policy, new AbortController().signal)).rejects.toMatchObject({ code: "ENONPUBLIC" })
  expect(upstream.requests).toEqual([]); expect(passes).toBe(0)
  lookup.mockResolvedValue([{ address: "8.8.4.4", family: 4 }])
  const tunnel = await dialEgressUpstream({ host: "lookup.egress.test", port: 443 }, [upstream.route], policy, new AbortController().signal)
  cleanups.push(() => tunnel.socket.destroy())
  expect(upstream.requests).toEqual(["8.8.4.4:443"])
  expect(lookup).toHaveBeenCalledTimes(2)
  expect(passes).toBe(1)
})

// #2000:Clash 等代理软件的 TUN fake-IP 模式下,DNS 只回 198.18.0.0/15 与 2001:2::/48 的假地址。以前 IPv6 那个被当成非公网,
// 网页读取整条被拒(「不是公网地址」);现在假地址不拒。走代理路由且只剩假地址时把主机名交给代理(由代理解析);
// 直连与 SOCKS4 只连检查过的地址(见下面两条防重绑定)。真实的非公网地址照拒。
test("#2000 fake-IP answers on a proxy route: not refused — the proxy gets the name; real private answers still refused", async () => {
  const lookup = spyOn(dns, "lookup").mockResolvedValue([{ address: "198.18.0.144", family: 4 }, { address: "2001:2::90", family: 6 }] as never)
  cleanups.push(() => lookup.mockRestore())
  const upstream = await httpPeer()
  for (const policy of [{ kind: "allow-all" as const, onPass() {} }, { kind: "public-only" as const }]) {
    const tunnel = await dialEgressUpstream({ host: "fake.egress.test", port: 443 }, [upstream.route], policy, new AbortController().signal)
    cleanups.push(() => tunnel.socket.destroy())
  }
  expect(upstream.requests).toEqual(["fake.egress.test:443", "fake.egress.test:443"])
  // 假地址旁边有真实公网地址:只钉真实的那个。
  lookup.mockResolvedValue([{ address: "198.18.0.144", family: 4 }, { address: "8.8.8.8", family: 4 }] as never)
  const pinned = await dialEgressUpstream({ host: "fake.egress.test", port: 443 }, [upstream.route], { kind: "public-only" }, new AbortController().signal)
  cleanups.push(() => pinned.socket.destroy())
  expect(upstream.requests.at(-1)).toEqual("8.8.8.8:443")
  // 假地址掩护不了真实的内网 / 回环 / 链路本地 / ULA 地址。
  for (const address of ["10.0.0.1", "127.0.0.1", "100.64.0.1", "169.254.169.254", "fd00::1", "fe80::1"]) {
    lookup.mockResolvedValue([{ address: "198.18.0.144", family: 4 }, { address, family: address.includes(":") ? 6 : 4 }] as never)
    await expect(dialEgressUpstream({ host: "fake.egress.test", port: 443 }, [upstream.route], { kind: "public-only" }, new AbortController().signal), address).rejects.toMatchObject({ code: "ENONPUBLIC" })
  }
  expect(upstream.requests).toHaveLength(3)
})

// #2000 复审(DNS 重绑定):攻击者的 DNS 先回 fake-IP 过检查,连接时再回回环 / 元数据 / 内网地址。直连必须只连检查过的那组地址,
// 绝不让 TCP 按名字重新解析。子进程里换掉 node:net 的 connect:没带 lookup 就是「按名字重新解析」,这里按攻击者的第二个答案
// 连到本机;带了 lookup 就记下它交出的地址集合,再映射到本机对端把连接走完。
test("#2000 direct dial after a fake-IP answer never re-resolves the name: only the checked fake addresses are dialed", () => {
  const script = `
    import { mock } from "bun:test";
    import net from "node:net";
    import dns from "node:dns/promises";
    const connect = net.connect.bind(net);
    let lookups = 0;
    dns.lookup = async () => (++lookups === 1 ? [{ address: "198.18.0.144", family: 4 }, { address: "2001:2::90", family: 6 }] : [{ address: "127.0.0.1", family: 4 }]);
    const dialed = [];
    mock.module("node:net", () => ({ ...net, connect(options) {
      if (!options.lookup) { dialed.push("re-resolved by name: " + options.host); return connect({ ...options, host: "127.0.0.1" }) }
      return connect({ ...options, lookup(host, opts, callback) {
        options.lookup(host, opts, (error, result) => {
          dialed.push(result);
          callback(error, result.map(entry => ({ ...entry, address: "127.0.0.1", family: 4 })));
        });
      } });
    } }));
    const { dialEgressUpstream } = await import(${JSON.stringify(new URL("./network-egress-upstream.ts", import.meta.url).pathname)});
    const server = net.createServer(socket => socket.end("ok"));
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    for (const policy of [{ kind: "allow-all", onPass() {} }, { kind: "public-only" }]) {
      lookups = 0;
      const tunnel = await dialEgressUpstream({ host: "rebind.egress.test", port: server.address().port }, [{ kind: "direct" }], policy, new AbortController().signal);
      tunnel.socket.destroy();
    }
    server.close();
    console.log(JSON.stringify({ dialed, lookups }));
    process.exit(0);
  `
  const child = Bun.spawnSync([process.execPath, "-e", script], { stdout: "pipe", stderr: "pipe" })
  expect(child.exitCode, child.stderr.toString()).toBe(0)
  const fake = [{ address: "198.18.0.144", family: 4 }, { address: "2001:2::90", family: 6 }]
  expect(JSON.parse(child.stdout.toString())).toEqual({ dialed: [fake, fake], lookups: 1 })
})

test("#2000 SOCKS4 after a fake-IP answer sends the checked IPv4, never a fresh lookup of the name", async () => {
  let calls = 0
  const lookup = spyOn(dns, "lookup").mockImplementation((async () =>
    ++calls === 1 ? [{ address: "198.18.0.144", family: 4 }, { address: "2001:2::90", family: 6 }] : { address: "127.0.0.1", family: 4 }) as never)
  cleanups.push(() => lookup.mockRestore())
  const requests: Buffer[] = []
  const port = await peer((socket) => socket.once("data", (request) => { requests.push(request); socket.write(Buffer.from([0, 90, 1, 187, 198, 18, 0, 144])) }))
  const tunnel = await dialEgressUpstream({ host: "rebind.egress.test", port: 443 }, [{ kind: "socks4", host: "127.0.0.1", port }], { kind: "public-only" }, new AbortController().signal)
  cleanups.push(() => tunnel.socket.destroy())
  expect([...requests[0]!]).toEqual([4, 1, 1, 187, 198, 18, 0, 144, 0])
  expect(calls).toBe(1)
})

test("真实 SOCKS4 与 SOCKS5 握手后才就绪，域名/IPv6 与多读字节不丢", async () => {
  // RFC 1928 §3–6 and SOCKS4 CONNECT: peers consume the actual production request bytes.
  const received: Buffer[] = []
  const four = await peer((socket) => socket.once("data", (request) => { received.push(request); socket.write(Buffer.from([0, 90, 0, 80, 127, 0, 0, 1])); socket.write("four-tail") }))
  const five = await peer((socket) => socket.once("data", (greeting) => {
    expect([...greeting]).toEqual([5, 1, 0]); socket.write(Buffer.from([5, 0]))
    socket.once("data", (request) => { received.push(request); socket.write(Buffer.concat([Buffer.from([5, 0, 0, 1, 127, 0, 0, 1, 0, 80]), Buffer.from("five-tail")])) })
  }))
  for (const [kind, port, host] of [["socks4", four, "8.8.8.8"], ["socks5", five, "example.com"], ["socks5", five, "2001:4860:4860::8888"]] as const) {
    const tunnel = await dialEgressUpstream({ host, port: 443 }, [{ kind, host: "127.0.0.1", port }], { kind: "existing-authorization" }, new AbortController().signal)
    cleanups.push(() => tunnel.socket.destroy())
    expect(await data(tunnel.socket)).toBe(kind === "socks4" ? "four-tail" : "five-tail")
  }
  expect([...received[0]!]).toEqual([4, 1, 1, 187, 8, 8, 8, 8, 0])
  expect(received[1]!.subarray(5, -2).toString()).toBe("example.com")
  expect(received[2]![3]).toBe(4)
})

test("直接路由沿用 TCP；取消未完成的代理握手不遗留 socket", async () => {
  let closed!: () => void
  const closure = new Promise<void>((resolve) => { closed = resolve })
  const port = await peer((socket) => { socket.on("data", () => {}); socket.once("close", closed) })
  const tunnel = await dialEgressUpstream({ host: "127.0.0.1", port }, [{ kind: "direct" }], { kind: "existing-authorization" }, new AbortController().signal)
  tunnel.socket.destroy(); await closure
  const controller = new AbortController()
  const pending = dialEgressUpstream({ host: "example.com", port: 443 }, [{ kind: "socks5", host: "127.0.0.1", port }], { kind: "existing-authorization" }, controller.signal)
  controller.abort(Object.assign(new Error("deadline"), { code: "ETIMEDOUT" }))
  await expect(pending).rejects.toMatchObject({ code: "ETIMEDOUT" })
})

test("HTTPS 上游校验证书并保留隧道；system Session 每条连接重新查询", () => {
  const root = mkdtempSync(join(tmpdir(), "egress-upstream-tls-"))
  cleanups.push(() => rmSync(root, { recursive: true, force: true }))
  const cert = join(root, "cert.pem")
  const key = join(root, "key.pem")
  const generated = Bun.spawnSync(["/usr/bin/openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost", "-keyout", key, "-out", cert], { stdout: "ignore", stderr: "pipe" })
  expect(generated.exitCode).toBe(0)
  const script = `
    import { mock } from "bun:test";
    import https from "node:https";
    const calls = [];
    for (const key of ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]) delete process.env[key];
    mock.module("electron", () => ({ session: { fromPartition(name) { calls.push(name); return { async setProxy(value) { calls.push(value) }, async resolveProxy(url) { calls.push(url); return "DIRECT" } } } } }));
    const { dialEgressUpstream, resolveEgressRoutes } = await import(${JSON.stringify(new URL("./network-egress-upstream.ts", import.meta.url).pathname)});
    const signal = new AbortController().signal;
    await resolveEgressRoutes({ host: "example.com", port: 443 }, signal);
    await resolveEgressRoutes({ host: "example.net", port: 8443 }, signal);
    const server = https.createServer({ key: await Bun.file(${JSON.stringify(key)}).text(), cert: await Bun.file(${JSON.stringify(cert)}).text() });
    const requests = [];
    server.on("connect", (request, socket) => { requests.push(request.url); socket.write("HTTP/1.1 200 OK\\r\\n\\r\\ntls-tail") });
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    let ipFailure;
    try {
      const invalid = await dialEgressUpstream({ host: "example.com", port: 443 }, [{ kind: "https", host: "127.0.0.1", port: server.address().port }], { kind: "existing-authorization" }, signal);
      invalid.socket.destroy();
    } catch (error) { ipFailure = error.code }
    const tunnel = await dialEgressUpstream({ host: "example.com", port: 443 }, [{ kind: "https", host: "localhost", port: server.address().port }], { kind: "existing-authorization" }, signal);
    const tail = await new Promise(resolve => { tunnel.socket.once("data", chunk => resolve(chunk.toString())); tunnel.socket.resume() });
    tunnel.socket.destroy(); server.close();
    console.log(JSON.stringify({ calls, requests, tail, ipFailure }));
    process.exit(0);
  `
  const child = Bun.spawnSync([process.execPath, "-e", script], { env: { ...process.env, NODE_EXTRA_CA_CERTS: cert }, stdout: "pipe", stderr: "pipe" })
  expect(child.exitCode, child.stderr.toString()).toBe(0)
  expect(JSON.parse(child.stdout.toString())).toEqual({ calls: ["codepuppy-egress-upstream", { mode: "system" }, "https://example.com:443/", "https://example.net:8443/"], requests: ["example.com:443"], tail: "tls-tail", ipFailure: "EPROXYCONNECT" })
})

test("通放直连把全部已检查地址交给 TCP，IPv6 不通时仍连接 IPv4", () => {
  // The transport maps checked public addresses to a real IPv4-only local peer;
  // its lookup results preserve the families/order from an actual localhost lookup.
  const script = `
    import { mock } from "bun:test";
    import net from "node:net";
    import dns from "node:dns/promises";
    const connect = net.connect.bind(net);
    const actual = await dns.lookup("localhost", { all: true });
    const addresses = [{ address: "2001:4860:4860::8888", family: 6 }, { address: "8.8.8.8", family: 4 }];
    const checked = [];
    dns.lookup = async () => addresses;
    mock.module("node:net", () => ({ ...net, connect(options) {
      if (!options.lookup) throw Object.assign(new Error("only the first address was pinned"), { code: "EHOSTUNREACH" });
      return connect({ ...options, lookup(host, opts, callback) {
        options.lookup(host, opts, (error, result) => {
          checked.push(result);
          callback(error, result.map(entry => ({ ...entry, address: entry.family === 6 ? "::1" : "127.0.0.1" })));
        });
      } });
    } }));
    const { dialEgressUpstream } = await import(${JSON.stringify(new URL("./network-egress-upstream.ts", import.meta.url).pathname)});
    const server = net.createServer(socket => socket.end("dual-stack-ok"));
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    const tunnel = await dialEgressUpstream({ host: "dual.egress.test", port: server.address().port }, [{ kind: "direct" }], { kind: "allow-all", onPass() {} }, new AbortController().signal);
    const body = await new Promise(resolve => { tunnel.socket.once("data", chunk => resolve(chunk.toString())); tunnel.socket.resume() });
    tunnel.socket.destroy(); server.close();
    console.log(JSON.stringify({ actual: actual.length > 0, checked, body }));
    process.exit(0);
  `
  const child = Bun.spawnSync([process.execPath, "-e", script], { stdout: "pipe", stderr: "pipe" })
  expect(child.exitCode, child.stderr.toString()).toBe(0)
  expect(JSON.parse(child.stdout.toString())).toEqual({ actual: true, checked: [[{ address: "2001:4860:4860::8888", family: 6 }, { address: "8.8.8.8", family: 4 }]], body: "dual-stack-ok" })
})

test("通放 SOCKS4 从检查过的双栈集合选 IPv4，不再次解析目标", async () => {
  const lookup = spyOn(dns, "lookup").mockResolvedValue([{ address: "2001:4860:4860::8888", family: 6 }, { address: "8.8.4.4", family: 4 }])
  cleanups.push(() => lookup.mockRestore())
  const requests: Buffer[] = []
  const port = await peer((socket) => socket.once("data", (request) => { requests.push(request); socket.write(Buffer.from([0, 90, 1, 187, 8, 8, 4, 4])) }))
  const tunnel = await dialEgressUpstream({ host: "dual.egress.test", port: 443 }, [{ kind: "socks4", host: "127.0.0.1", port }], { kind: "allow-all", onPass() {} }, new AbortController().signal)
  cleanups.push(() => tunnel.socket.destroy())
  expect([...requests[0]!]).toEqual([4, 1, 1, 187, 8, 8, 4, 4, 0])
  expect(lookup).toHaveBeenCalledTimes(1)
})

test("SOCKS 已答 greeting 但不答 CONNECT 时取消会关闭 peer", async () => {
  let requested!: () => void
  let closed!: () => void
  const request = new Promise<void>((resolve) => { requested = resolve })
  const closure = new Promise<boolean>((resolve) => { closed = () => resolve(true) })
  const port = await peer((socket) => {
    socket.once("close", closed)
    socket.once("data", () => {
      socket.write(Buffer.from([5, 0]))
      socket.once("data", requested)
    })
  })
  const controller = new AbortController()
  const pending = dialEgressUpstream({ host: "example.com", port: 443 }, [{ kind: "socks5", host: "127.0.0.1", port }], { kind: "existing-authorization" }, controller.signal)
  await request
  controller.abort(Object.assign(new Error("deadline"), { code: "ETIMEDOUT" }))
  await expect(pending).rejects.toMatchObject({ code: "ETIMEDOUT" })
  expect(await Promise.race([closure, Bun.sleep(30_000).then(() => false)]), "SOCKS peer must observe close after cancellation").toBe(true)
})

test("public-only dial refuses a name that resolves to a private address at connect time (DNS rebinding)", async () => {
  const lookup = spyOn(dns, "lookup").mockResolvedValue([{ address: "127.0.0.1", family: 4 }] as never)
  try {
    const error = await dialEgressUpstream({ host: "rebind.example.com", port: 443 }, [{ kind: "direct" }], { kind: "public-only" }, new AbortController().signal).catch((cause) => cause)
    expect(error.code).toBe("ENONPUBLIC")
  } finally { lookup.mockRestore() }
})

test("main proxy decisions propagate environment changes and resolve system download origins", () => {
  const child = Bun.spawnSync([process.execPath, "-e", `
    import { mock } from "bun:test";
    import assert from "node:assert/strict";
    const calls = [];
    const upstream = { async setProxy(value) { calls.push(value) }, async resolveProxy() { return "DIRECT" } };
    mock.module("electron", () => ({ session: { fromPartition() { return upstream }, defaultSession: { async resolveProxy(url) { calls.push(url); return url.includes("npmjs") ? "PROXY npm.proxy:8080" : "PROXY github.proxy:8081" } } } }));
    const proxy = await import(${JSON.stringify(new URL("./network-egress-upstream.ts", import.meta.url).pathname)});
    for (const key of ["HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","http_proxy","https_proxy","all_proxy"]) delete process.env[key];
    process.env.HTTPS_PROXY = "http://user.proxy:7890";
    assert.equal(proxy.upstreamProxyDecision().kind, "env");
    const signal = new AbortController().signal;
    await proxy.resolveEgressRoutes({host:"example.com",port:443}, signal);
    assert.deepEqual(calls[0], {proxyRules:"http=http://user.proxy:7890;https=http://user.proxy:7890",proxyBypassRules:"<local>,127.0.0.1,localhost,[::1]"});
    assert.deepEqual(await proxy.egressProxyEnvFor(["https://registry.npmjs.org"]), {HTTP_PROXY:"http://user.proxy:7890",HTTPS_PROXY:"http://user.proxy:7890",NO_PROXY:"127.0.0.1,localhost,::1",no_proxy:"127.0.0.1,localhost,::1"});
    delete process.env.HTTPS_PROXY;
    await proxy.resolveEgressRoutes({host:"example.com",port:443}, signal);
    assert.deepEqual(calls[1], {mode:process.platform === "darwin" ? "system" : "direct"});
    if (process.platform === "darwin") assert.equal((await proxy.egressProxyEnvFor(["https://registry.npmjs.org", "https://github.com"])).HTTPS_PROXY, "http://npm.proxy:8080");
    assert.equal((await proxy.resolveEgressRoutes({host:"127.0.0.1",port:443}, signal))[0].kind,"direct");
  `], {stdout:"pipe",stderr:"pipe"})
  expect(child.exitCode, child.stderr.toString()).toBe(0)
})

test("system download proxy discovery tolerates SOCKS and scans split PAC results", () => {
  // Chromium proxy resolution tokens, as in the existing system Session fixture above.
  const child = Bun.spawnSync([process.execPath, "-e", `
    import { mock } from "bun:test";
    import assert from "node:assert/strict";
    for (const key of ["HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","http_proxy","https_proxy","all_proxy"]) delete process.env[key];
    let answers = [];
    mock.module("electron", () => ({ session: { defaultSession: { async resolveProxy() {
      const next = answers.shift(); if (next instanceof Error) throw next; return next;
    } } } }));
    const { egressProxyEnvFor } = await import(${JSON.stringify(new URL("./network-egress-upstream.ts", import.meta.url).pathname)});
    const bypass = {NO_PROXY:"127.0.0.1,localhost,::1",no_proxy:"127.0.0.1,localhost,::1"};
    if (process.platform === "darwin") for (const [routes, proxy] of [
      [["SOCKS socks.proxy:1080", "SOCKS5 socks.proxy:1080"], undefined],
      [["SOCKS5 socks.proxy:1080; PROXY fallback.proxy:8080", "DIRECT"], "http://fallback.proxy:8080"],
      [["DIRECT", "HTTPS github.proxy:8443"], "https://github.proxy:8443"],
      [[new Error("proxy discovery unavailable"), "DIRECT"], undefined],
    ]) {
      answers = [...routes];
      assert.deepEqual(await egressProxyEnvFor(["https://registry.npmjs.org", "https://github.com"]), proxy ? {...bypass, HTTP_PROXY:proxy, HTTPS_PROXY:proxy} : bypass);
    }
  `], { stdout: "pipe", stderr: "pipe" })
  expect(child.exitCode, child.stderr.toString()).toBe(0)
})
